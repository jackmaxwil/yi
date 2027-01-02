//! What a session holds, and what is left of it after each way it can end: processes below the
//! worker, and folders a page engine or a kernel made.
use std::collections::BTreeMap;
use std::error::Error;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::acp_protocol::{
    AcpClient, attached, cell, faux_script, new_faux_session, prompt_until_idle,
};
use crate::scratch::Scratch;
use crate::serve_signals::{alive, ps, signal};
use crate::yi_bin::{FAKE_SECURITY, yi_command};

type TestResult = Result<(), Box<dyn Error>>;

/// A page engine: answers every command on the pipe Moli is given, and ends as Moli does when
/// the pipe closes. It makes its profile folder, which only its owner removes.
const MOLI: &str = r#"#!/usr/bin/env python3
import json, os, sys
os.makedirs(sys.argv[sys.argv.index("--profile-dir") + 1], exist_ok=True)
known = {"Target.createTarget": {"targetId": "T"}, "Target.attachToTarget": {"sessionId": "S"}}
held = b""
while got := os.read(3, 65536):
    *asked, held = (held + got).split(b"\0")
    for raw in asked:
        ask = json.loads(raw)
        if ask["method"] == os.environ.get("MOLI_IGNORES"):
            continue
        said = {"id": ask["id"], "result": known.get(ask["method"], {})}
        if "sessionId" in ask:
            said["sessionId"] = ask["sessionId"]
        os.write(4, json.dumps(said).encode() + b"\0")
"#;

/// Boxes that start, serve and stop at once; each call is a line of `boxlite.log` beside it.
const BOXLITE: &str = r#"#!/bin/bash
echo "$@" >> "$0.log"
case " $* " in
  *" serve "*) exec sleep 300;;
  *" run "*) echo fakeid;;
  *" list "*) echo '[]';;
  *" exec "*) echo ran;;
esac
"#;

fn program(path: &Path, text: &str) -> TestResult {
    std::fs::write(path, text)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

struct Worker {
    dir: Scratch,
    script: String,
    client: AcpClient,
    session: String,
}

fn worker(tag: &str, turns: &[Value], env: &[(&str, &str)]) -> Result<Worker, Box<dyn Error>> {
    let dir = Scratch::new(&format!("yi-ends-{tag}"))?;
    dir.home()?;
    let programs = dir.join("bin");
    std::fs::create_dir_all(&programs)?;
    program(&programs.join("moli"), MOLI)?;
    program(&programs.join("boxlite"), BOXLITE)?;
    let script = faux_script(&dir, turns)?;
    let mut client = start(&dir, &script, env)?;
    let session = new_faux_session(&mut client, &dir)?;
    Ok(Worker {
        dir,
        script,
        client,
        session,
    })
}

fn start(dir: &Scratch, script: &str, env: &[(&str, &str)]) -> Result<AcpClient, Box<dyn Error>> {
    let mut command = yi_command(&dir.join("home"));
    let path = std::env::var("PATH").unwrap_or_default();
    command.env("PATH", format!("{}:{path}", dir.join("bin").display()));
    command.env("YI_SECURITY_CLI", FAKE_SECURITY);
    let venv = Path::new(env!("CARGO_TARGET_TMPDIR")).join("drive-kernel-venv");
    command
        .env("YI_KERNEL_VENV", venv)
        .envs(env.iter().copied());
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", script];
    AcpClient::spawn_in(command, dir, &flags)
}

impl Worker {
    /// Another Yi in the same home.
    fn again(&self) -> Result<AcpClient, Box<dyn Error>> {
        start(&self.dir, &self.script, &[])
    }

    /// A cell's printed text; what it raised is the error.
    fn cell(&mut self, n: usize, code: &str) -> Result<String, Box<dyn Error>> {
        let frame = cell(&mut self.client, n, &self.session, code)?;
        let update = &frame["params"]["update"];
        match update["status"] == "completed" {
            true => Ok(update.to_string()),
            false => Err(format!("cell {n}: {update}").into()),
        }
    }

    fn mode(&mut self, value: &str) -> TestResult {
        let set =
            json!({"sessionId": self.session, "configId": "mode", "type": "id", "value": value});
        let said =
            self.client
                .request(&format!("mode-{value}"), "session/set_config_option", set)?;
        let said = said.last().ok_or("no answer")?;
        assert!(said["error"].is_null(), "{said}");
        Ok(())
    }

    fn close(&mut self) -> TestResult {
        let id = json!({"sessionId": self.session});
        self.client.request("close", "session/close", id)?;
        Ok(())
    }

    /// The processes below the worker, by pid.
    fn holds(&self) -> Result<BTreeMap<String, String>, Box<dyn Error>> {
        below(self.client.pid())
    }

    fn profiles(&self) -> Vec<PathBuf> {
        let root = self.dir.join("home/.yi/browser/profile");
        let found = std::fs::read_dir(root).into_iter().flatten().flatten();
        found.map(|entry| entry.path()).collect()
    }
}

/// Sends a cell without waiting for it, and waits until its first line has made `started`.
fn begin(worker: &mut Worker, n: usize, code: &str) -> Result<String, Box<dyn Error>> {
    let started = worker.dir.join(format!("started-{n}"));
    let code = format!(
        "open({:?}, 'w').close()\n{code}",
        started.display().to_string()
    );
    let params = json!({"sessionId": worker.session, "code": code});
    let sent = (worker.client).request(&format!("cell-{n}"), "_yi/kernel_execute", params)?;
    let call = (sent.last()).and_then(|frame| frame["result"]["callId"].as_str());
    let call = call.ok_or("no callId")?.to_owned();
    until("the cell to start", || started.exists())?;
    Ok(call)
}

/// The end of the cell `call`, which may be among the frames already read.
fn ended(worker: &mut Worker, call: &str) -> Result<Value, Box<dyn Error>> {
    let is = |frame: &Value| {
        let update = &frame["params"]["update"];
        update["toolCallId"] == call
            && update["sessionUpdate"] == "tool_call_update"
            && ["completed", "failed", "cancelled"]
                .iter()
                .any(|end| update["status"] == *end)
    };
    if let Some(frame) = worker.client.log.iter().find(|frame| is(frame)) {
        return Ok(frame["params"]["update"].clone());
    }
    let frames = worker.client.read_until(is)?;
    Ok(frames.last().ok_or("no frame")?["params"]["update"].clone())
}

fn until(what: &str, mut is: impl FnMut() -> bool) -> TestResult {
    let late = Instant::now() + Duration::from_secs(60);
    while !is() {
        if Instant::now() > late {
            return Err(format!("waited a minute for {what}").into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Whether a file under `dir` has this ending.
fn below_has(dir: &Path, ending: &str) -> bool {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    (entries.map(|entry| entry.path()))
        .any(|path| path.to_string_lossy().ends_with(ending) || below_has(&path, ending))
}

fn below(pid: u32) -> Result<BTreeMap<String, String>, Box<dyn Error>> {
    let table = ps(&["-A", "-o", "pid=,ppid=,command="])?;
    let rows: Vec<(&str, &str, &str)> = (table.lines())
        .filter_map(|line| {
            let (pid, rest) = line.trim_start().split_once(' ')?;
            let (parent, command) = rest.trim_start().split_once(' ')?;
            Some((pid, parent, command.trim()))
        })
        .collect();
    let (mut found, mut parents) = (BTreeMap::new(), vec![pid.to_string()]);
    while let Some(parent) = parents.pop() {
        for (pid, _, command) in rows.iter().filter(|(_, ppid, _)| *ppid == parent) {
            // The look itself, run by this test and not by the worker, is not below it.
            parents.push((*pid).to_owned());
            found.insert((*pid).to_owned(), (*command).to_owned());
        }
    }
    Ok(found)
}

/// Which of `held` still run once those `kept` does not name have had `secs` to end.
fn left(held: &BTreeMap<String, String>, secs: u64, kept: impl Fn(&str) -> bool) -> Vec<String> {
    let until = Instant::now() + Duration::from_secs(secs);
    loop {
        let running: Vec<String> = (held.iter())
            .filter(|(pid, command)| !kept(command) && alive(pid))
            .map(|(pid, command)| format!("{pid} {command}"))
            .collect();
        if running.is_empty() || Instant::now() > until {
            return running;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The ways a session stops holding what it holds.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Exit {
    Close,
    StricterMode,
    Shutdown,
    Killed,
    /// The kernel sleeps, and then the idle session is unloaded.
    Idle,
}

const KERNEL: &str = "ipykernel";
const ENGINE: &str = "--profile-dir";
const SERVER: &str = "sleep 301";
const OWN_SESSION: &str = "sleep 302";
const JOB: &str = "sleep 303";
const KID: &str = "sleep 304";
const ENDED_KID: &str = "sleep 305";
const BOX: &str = "sleep 300";
const HELPER: &str = "__broker";

/// What a stricter mode is not the end of: what neither the kernel nor the session's jobs run.
const OUTSIDE_THE_MODE: [&str; 4] = [KID, ENDED_KID, BOX, HELPER];

/// Ends by pid what a test found left, which is its own.
struct Mine(Vec<String>);

impl Drop for Mine {
    fn drop(&mut self) {
        for pid in self.0.iter().filter(|pid| alive(pid)) {
            let _it_ends_by_itself = signal(pid, "KILL");
        }
    }
}

fn holding_all(exit: Exit) -> Result<(Worker, BTreeMap<String, String>), Box<dyn Error>> {
    let kids = json!({"tool": "bash", "args": {"command": format!("exec {KID}"), "wait": 200}});
    let ends = json!({"tool": "bash", "args": {"command": format!("exec {ENDED_KID}"), "wait": 1}});
    let done = json!({"text": "done"});
    let turns = [ends, done.clone(), kids, done];
    let env = [(yi_types::IDLE_UNLOAD_VAR, "0")];
    let env = if exit == Exit::Idle { &env[..] } else { &[] };
    let mut worker = worker(&format!("{exit:?}").to_lowercase(), &turns, env)?;
    let secret = json!({"sessionId": worker.session, "name": "db.pass", "value": "größe-0123"});
    let given = worker.client.request("secret", "_yi/secret", secret)?;
    assert_eq!(given.last().ok_or("no answer")?["result"]["ok"], true);
    let opened = "import subprocess, yi, rlm\npage = await yi.browser.open()\nbox = await yi.boxlite.run('alpine', name='kept')";
    worker.cell(0, opened)?;
    let mut all = vec![KERNEL, ENGINE, BOX, HELPER];
    if exit != Exit::Idle {
        let work = format!(
            "a = subprocess.Popen('{SERVER}'.split())\nb = subprocess.Popen('{OWN_SESSION}'.split(), start_new_session=True)\njob = rlm.bash('exec {JOB}')\nold = await rlm.run('end', name='old', role='worker', tools=['bash'])\nprint(await old.result())\nawait rlm.run('wait', name='kid', role='worker', tools=['bash'], parent_close={{'policy': 'terminate', 'grace_ms': 0}})"
        );
        worker.cell(1, &work)?;
        all.extend([SERVER, OWN_SESSION, JOB, KID, ENDED_KID]);
    }
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let held = worker.holds()?;
        let missing = (all.iter()).find(|what| !held.values().any(|row| row.contains(*what)));
        match missing {
            None => {
                assert_eq!(
                    worker.profiles().len(),
                    1,
                    "{exit:?}: no page profile to lose"
                );
                return Ok((worker, held));
            }
            Some(what) if Instant::now() > until => {
                return Err(format!("{exit:?}: `{what}` never ran: {held:#?}").into());
            }
            Some(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// The exit matrix: a session holding one of each thing that outlives a call, ended every way
/// there is. Dies with a process or a folder left that a stricter mode is not said to leave.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn nothing_a_session_held_is_left_by_any_end_of_it() -> TestResult {
    use Exit::{Close, Idle, Killed, Shutdown, StricterMode};
    for exit in [Close, StricterMode, Shutdown, Killed, Idle] {
        let (mut worker, held) = holding_all(exit)?;
        let _mine = Mine(held.keys().cloned().collect());
        let pid = worker.client.pid().to_string();
        let _next;
        let stays = |names: &[&str], row: &str| names.iter().any(|name| row.contains(name));
        let kept: &[&str] = match exit {
            Close => {
                worker.close()?;
                &[]
            }
            StricterMode => {
                worker.mode("ask")?;
                &OUTSIDE_THE_MODE
            }
            Shutdown => {
                signal(&pid, "TERM")?;
                &[]
            }
            Killed => {
                signal(&pid, "KILL")?;
                // The next Yi to start ends what the kernel's own watcher could not.
                let mut next = worker.again()?;
                new_faux_session(&mut next, &worker.dir)?;
                _next = next;
                &[]
            }
            Idle => {
                let asleep = |row: &str| !(row.contains(KERNEL) || row.contains(ENGINE));
                assert_eq!(left(&held, 120, asleep), Vec::<String>::new(), "asleep");
                let cwd = json!({"cwd": worker.dir.display().to_string()});
                let until = Instant::now() + Duration::from_secs(30);
                for n in 0.. {
                    (worker.client).request(&format!("new-{n}"), "session/new", cwd.clone())?;
                    if !attached(&mut worker.client, &format!("list-{n}"))?
                        .contains(&worker.session)
                    {
                        break;
                    }
                    assert!(Instant::now() < until, "the idle session stayed loaded");
                }
                &[]
            }
        };
        let still = left(&held, 30, |row| stays(kept, row));
        assert_eq!(still, Vec::<String>::new(), "{exit:?} left these running");
        if exit == StricterMode {
            let gone: Vec<&String> = (held.iter())
                .filter(|(pid, row)| stays(kept, row) && !alive(pid))
                .map(|(_, row)| row)
                .collect();
            assert!(
                gone.is_empty(),
                "a stricter mode ended more than it says: {gone:?}"
            );
        }
        // A killed Yi's profile folder goes with the hourly sweep.
        if exit != Killed {
            until("the page's profile to go", || worker.profiles().is_empty())?;
        }
        if exit == Idle {
            let calls = std::fs::read_to_string(worker.dir.join("bin/boxlite.log"))?;
            assert!(
                calls.contains(" stop ") && !calls.contains(" rm "),
                "{calls}"
            );
        }
    }
    Ok(())
}

/// Dies with a server left to run that a child started in the time its parent's close gives it.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_server_a_child_starts_in_its_grace_ends_with_the_closed_session() -> TestResult {
    let serve = "echo > begun; until [ -e go ]; do sleep 0.1; done; nohup sleep 307 >/dev/null 2>&1 & echo $! > server";
    let serve = serve.replace("; nohup", "\nnohup");
    let turns = [
        json!({"tool": "bash", "args": {"command": serve, "wait": 60}}),
        json!({"text": "done"}),
    ];
    let mut worker = worker("grace", &turns, &[])?;
    worker.cell(0, "import rlm\nawait rlm.run('serve', name='kid', role='worker', tools=['bash'], parent_close={'policy': 'terminate', 'grace_ms': 20000})")?;
    let (begun, server) = (worker.dir.join("begun"), worker.dir.join("server"));
    until("the child's command", || begun.exists())?;
    worker.close()?;
    // Longer than the close took to end what it knew of.
    std::thread::sleep(Duration::from_secs(1));
    std::fs::write(worker.dir.join("go"), "")?;
    let pid = || std::fs::read_to_string(&server).unwrap_or_default();
    until("the server", || pid().ends_with('\n'))?;
    let pid = pid().trim().to_owned();
    let _mine = Mine(vec![pid.clone()]);
    until("the server to end", || !alive(&pid))?;
    worker.client.finish()
}

/// Dies with a helper process started for a session that keeps no secret: ten held ten of them.
#[test]
fn a_session_with_no_secret_starts_no_helper_for_one() -> TestResult {
    let mut worker = worker("helpers", &[json!({"text": "hello"})], &[])?;
    for n in 0..9 {
        let cwd = json!({"cwd": worker.dir.display().to_string()});
        (worker.client).request(&format!("new-{n}"), "session/new", cwd)?;
    }
    prompt_until_idle(&mut worker.client, "hello", &worker.session, "hello")?;
    let held = worker.holds()?;
    let helpers: Vec<&String> = held.values().filter(|row| row.contains(HELPER)).collect();
    assert!(helpers.is_empty(), "{helpers:?}");
    worker.client.finish()
}

/// Dies with the work running as the permission mode loosens killed by it: the cell and the job
/// finish, and only the next cell has the kernel the new mode allows, without the last one's page.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_looser_mode_lets_the_cell_and_the_job_it_found_finish() -> TestResult {
    let wait = "until [ -e go ]; do sleep 0.1; done";
    let asked = json!({"tool": "bash", "args": {"command": format!("{wait}; echo > asked-done"), "wait": 1}});
    let turns = [asked, json!({"text": "begun"}), json!({"text": "told"})];
    let mut worker = worker("loosen", &turns, &[])?;
    worker.mode("auto")?;
    prompt_until_idle(&mut worker.client, "job", &worker.session, "start it")?;
    let first = "import os, yi\npage = await yi.browser.open()\nprint('pid', os.getpid())";
    worker.cell(0, first)?;
    let held = worker.holds()?;
    let _mine = Mine(held.keys().cloned().collect());
    worker.cell(
        1,
        &format!("import rlm\njob = rlm.bash('{wait}; echo > job-done')"),
    )?;
    let slow = begin(
        &mut worker,
        2,
        "import time\nfor _ in range(600):\n    if os.path.exists('go'): break\n    time.sleep(0.1)\nprint('the cell', 'finished')",
    )?;
    worker.mode("yolo")?;
    let works = left(&held, 10, |row| !row.contains(KERNEL));
    assert!(
        !works.is_empty(),
        "a looser mode ended the kernel under a running cell"
    );
    std::fs::write(worker.dir.join("go"), "")?;
    let update = ended(&mut worker, &slow)?;
    assert!(update.to_string().contains("the cell finished"), "{update}");
    for job in ["asked-done", "job-done"] {
        let job = worker.dir.join(job);
        until("the job to finish", || job.exists())?;
    }
    let next = worker.cell(3, "print('kept', os.getpid())")?;
    let old = left(&held, 30, |_| false);
    assert!(
        old.is_empty(),
        "the stricter mode's kernel or page still runs: {old:?}"
    );
    assert_eq!(worker.profiles(), Vec::<PathBuf>::new());
    assert!(next.contains("browser page 1 (about:blank)"), "{next}");
    worker.client.finish()
}

/// Dies with a cell or a job running on past a stricter mode, or ended with no word of why.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_stricter_mode_ends_the_cell_and_the_job_and_says_so() -> TestResult {
    let mut worker = worker("tighten", &[], &[])?;
    worker.cell(0, "import rlm\njob = rlm.bash('exec sleep 306')")?;
    let slow = begin(&mut worker, 1, "import time\ntime.sleep(120)")?;
    let held = worker.holds()?;
    let _mine = Mine(held.keys().cloned().collect());
    assert!(
        held.values().any(|row| row.contains("sleep 306")),
        "{held:#?}"
    );
    worker.mode("auto")?;
    let update = ended(&mut worker, &slow)?.to_string();
    let why = "the permission mode became auto";
    assert!(update.contains(why), "the cell was not told: {update}");
    assert_eq!(left(&held, 30, |_| false), Vec::<String>::new());
    let next = worker.cell(2, "print('again')")?;
    assert!(next.contains(why) && next.contains("sleep 306"), "{next}");
    worker.client.finish()
}

/// Dies with a save that ends Python as it is read ending every later kernel of the session too.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_save_that_ends_python_is_set_aside_and_the_next_cell_runs() -> TestResult {
    let mut worker = worker("save", &[], &[])?;
    worker.cell(
        0,
        "import os\nclass Bad:\n    def __reduce__(self):\n        return os._exit, (1,)\nbad = Bad()\nkept = 41",
    )?;
    until("the kernel's save", || {
        below_has(&worker.dir.join("sessions/kernels"), ".dill")
    })?;
    let held = worker.holds()?;
    let _mine = Mine(held.keys().cloned().collect());
    worker.close()?;
    // The save is the closed session's until its kernel is gone.
    let old = left(&held, 30, |row| !row.contains(KERNEL));
    assert_eq!(old, Vec::<String>::new());
    let again = json!({"sessionId": worker.session, "cwd": worker.dir.display().to_string()});
    let back = worker.client.request("again", "session/resume", again)?;
    let back = back.last().ok_or("no answer")?;
    assert!(back["error"].is_null(), "{back}");
    let next = worker.cell(1, "print('runs', 'again')")?;
    assert!(next.contains("runs again"), "{next}");
    let path =
        (next.split_once("The save was kept at ")).and_then(|(_, rest)| rest.split_once(']'));
    let (path, _) = path.ok_or_else(|| format!("no note of the save set aside: {next}"))?;
    assert!(
        path.contains(".unreadable-1.") && Path::new(path).exists(),
        "{path}"
    );
    worker.client.finish()
}

/// Dies with a kernel that was killed leaving what its cells had started: its page, its server,
/// and the server in a session of its own, which no walk from the dead kernel finds.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_killed_kernels_programs_and_pages_end_and_the_next_cell_names_them() -> TestResult {
    let mut worker = worker("crash", &[], &[])?;
    let started = format!(
        "import subprocess, yi\npage = await yi.browser.open()\na = subprocess.Popen('{SERVER}'.split())\nb = subprocess.Popen('{OWN_SESSION}'.split(), start_new_session=True)"
    );
    worker.cell(0, &started)?;
    // A second cell ends after the first one's programs were looked for.
    worker.cell(1, "print('between')")?;
    let held = worker.holds()?;
    let _mine = Mine(held.keys().cloned().collect());
    let kernel = held.iter().find(|(_, row)| row.contains(KERNEL));
    signal(kernel.ok_or("no kernel")?.0, "KILL")?;
    assert_eq!(left(&held, 30, |_| false), Vec::<String>::new());
    assert_eq!(worker.profiles(), Vec::<PathBuf>::new());
    let next = worker.cell(2, "print('again')")?;
    for name in ["browser page 1", SERVER, OWN_SESSION] {
        assert!(next.contains(name), "`{name}` ended untold: {next}");
    }
    worker.client.finish()
}

/// Dies with a server a cell started ended because nobody ran a cell for a while: the other
/// session's kernel, idle for less long and with nothing running, is the one that sleeps.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_kernel_whose_server_runs_is_not_put_to_sleep() -> TestResult {
    let mut worker = worker("served", &[], &[(yi_types::IDLE_UNLOAD_VAR, "0")])?;
    worker.cell(
        0,
        &format!("import subprocess\na = subprocess.Popen('{SERVER}'.split())"),
    )?;
    let held = worker.holds()?;
    let _mine = Mine(held.keys().cloned().collect());
    let served = std::mem::take(&mut worker.session);
    let cwd = json!({"cwd": worker.dir.display().to_string()});
    let new = worker.client.request("second", "session/new", cwd)?;
    let new = new
        .last()
        .and_then(|frame| frame["result"]["sessionId"].as_str());
    worker.session = new.ok_or("no second session")?.to_owned();
    worker.cell(1, "print('idle from now')")?;
    let mut other = worker.holds()?;
    other.retain(|pid, row| row.contains(KERNEL) && !held.contains_key(pid));
    assert!(!other.is_empty(), "the second session has no kernel");
    assert_eq!(
        left(&other, 120, |_| false),
        Vec::<String>::new(),
        "no idle kernel slept"
    );
    worker.session = served;
    let said = worker.cell(2, "print('server', a.poll())")?;
    assert!(
        said.contains("server None"),
        "the server ended with its idle kernel: {said}"
    );
    worker.client.finish()
}

/// Dies with Esc reaching past the cell it stops: a server an earlier cell started goes on.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn an_interrupted_cell_leaves_an_earlier_cells_server_running() -> TestResult {
    let mut worker = worker("esc", &[], &[])?;
    worker.cell(
        0,
        &format!("import subprocess\na = subprocess.Popen('{SERVER}'.split())"),
    )?;
    let slow = begin(&mut worker, 1, "import time\ntime.sleep(120)")?;
    let held = worker.holds()?;
    let _mine = Mine(held.keys().cloned().collect());
    let stop = json!({"sessionId": worker.session});
    let said = worker.client.request("stop", "session/cancel", stop)?;
    assert!(
        said.last().is_some_and(|said| said["error"].is_null()),
        "{said:?}"
    );
    let update = ended(&mut worker, &slow)?;
    assert_eq!(update["status"], "cancelled", "{update}");
    let server = held.iter().find(|(_, row)| row.contains(SERVER));
    let server = server.ok_or("no server")?.0;
    worker.cell(2, "print(a.poll())")?;
    assert!(alive(server), "Esc ended the server");
    worker.client.finish()
}

/// A name whose save never ends, whatever interrupts it.
const NEVER_SAVED: &str = "import time
class Slow:
    def __reduce__(self):
        open('saving', 'w').close()
        while True:
            try: time.sleep(600)
            except KeyboardInterrupt: pass
slow = Slow()";

/// Dies with a job that outlives its worker because something slower was waited for first: a
/// commit's hook that will not end, a kernel's save that never does. Nobody else ends this worker.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_worker_told_to_leave_ends_its_jobs_first_and_itself_in_time() -> TestResult {
    let mut worker = worker("order", &[], &[])?;
    crate::acp_protocol::git_in(&worker.dir, &["init", "-q", "-b", "main"])?;
    let hook = "#!/bin/sh\ntrap '' INT TERM\ntouch hooked\nfor i in $(seq 40); do sleep 1; done\n";
    program(&worker.dir.join(".git/hooks/pre-commit"), hook)?;
    std::fs::write(worker.dir.join("new.txt"), "日本\n")?;
    worker.cell(0, &format!("import rlm\njob = rlm.bash('exec {JOB}')"))?;
    worker.cell(1, NEVER_SAVED)?;
    let at = json!({"sessionId": worker.session});
    let seen = worker.client.request("changes", "_yi/changes", at)?;
    let files = &seen.last().ok_or("no answer")?["result"]["files"];
    let file = (files.as_array().into_iter().flatten()).find(|file| file["path"] == "new.txt");
    let piece =
        json!({"path": "new.txt", "id": file.ok_or_else(|| format!("no file: {files}"))?["id"]});
    let commit = json!({"sessionId": worker.session, "message": "Say it", "pieces": [piece]});
    (worker.client).send(
        &json!({"jsonrpc": "2.0", "id": "commit", "method": "_yi/commit", "params": commit}),
    )?;
    let (hooked, saving) = (worker.dir.join("hooked"), worker.dir.join("saving"));
    until("the hook and the save to hang", || {
        hooked.exists() && saving.exists()
    })?;
    let held = worker.holds()?;
    let _mine = Mine(held.keys().cloned().collect());
    let pid = worker.client.pid().to_string();
    let told = Instant::now();
    signal(&pid, "TERM")?;
    assert_eq!(
        left(&held, 10, |row| !row.contains(JOB)),
        Vec::<String>::new()
    );
    assert!(
        held.iter()
            .any(|(pid, row)| row.contains(KERNEL) && alive(pid)),
        "the kernel's save was waited for before the job was ended"
    );
    let own = BTreeMap::from([(pid, "the worker".to_owned())]);
    let limit = yi_runtime::stop::SETTLE.saturating_sub(told.elapsed());
    assert_eq!(left(&own, limit.as_secs(), |_| false), Vec::<String>::new());
    assert_eq!(left(&held, 5, |_| false), Vec::<String>::new());
    assert!(!worker.dir.join(".git/index.lock").exists());
    Ok(())
}

/// Dies with a page whose engine died keeping its slot: after a few, no page could be opened.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_page_whose_engine_died_gives_its_slot_to_the_next() -> TestResult {
    let mut worker = worker("slots", &[], &[])?;
    worker.cell(0, "import yi\nfor _ in range(8): await yi.browser.open()")?;
    let held = worker.holds()?;
    let _mine = Mine(held.keys().cloned().collect());
    for (pid, _) in held.iter().filter(|(_, row)| row.contains(ENGINE)) {
        signal(pid, "KILL")?;
    }
    worker.cell(1, "page = await yi.browser.open()\nprint(page)")?;
    assert_eq!(worker.profiles().len(), 1, "a dead page's folder stayed");
    worker.client.finish()
}

/// Dies with a session another program makes refused for good, because it was once asked for a
/// moment too early.
#[test]
fn a_session_asked_for_before_it_was_made_is_known_once_it_is() -> TestResult {
    use yi_runtime::session_store::{CreateOptions, JsonlRepo, SessionRepo};
    let dir = Scratch::new("yi-ends-early")?;
    let (daemon, socket) = crate::daemon::spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut client = crate::serve_daemon::DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let ask = json!({"sessionId": "made-later"});
    let early = client.request("early", "session/close", ask.clone())?;
    assert_eq!(early["error"]["message"], "unknown sessionId", "{early}");
    let mut repo = JsonlRepo::new(dir.join("sessions"), dir.display().to_string());
    repo.create(CreateOptions {
        id: Some("made-later".to_owned()),
        ..CreateOptions::default()
    })?;
    let then = client.request("then", "session/close", ask)?;
    assert!(then["error"].is_null(), "{then}");
    Ok(())
}
