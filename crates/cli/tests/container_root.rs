//! `yi ask --isolation container:<image>` through the real binary, over a `docker` that logs its
//! argv and runs an `exec` here: every command the root starts reaches `docker exec`, a reopen
//! keeps the image, the words a container cannot hold are refused at launch, and the container
//! goes before the lane settles. Real isolation is the tier-2 journey at the end.
use std::error::Error;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use yi_runtime::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_types::message::StopReason;

use crate::scratch::Scratch;
use crate::yi_bin::yi_command;

type TestResult = Result<(), Box<dyn Error>>;

/// A docker that answers a probe, a pull check, `run` and `rm` with success, and runs an `exec`'s
/// command here in its `-w` folder with its `-e` variables, so a contained command still runs.
const DOCKER: &str = r#"#!/bin/sh
echo "docker $*" >> "$(dirname "$0")/calls"
case "$1" in
exec)
    shift
    dir=.
    while [ $# -gt 0 ]; do
        case "$1" in
        -e) export "$2"; shift 2 ;;
        -w) dir=$2; shift 2 ;;
        *) break ;;
        esac
    done
    shift
    cd "$dir" && exec "$@" ;;
version) echo 27.0.0 ;;
run) echo cafe01 ;;
rm) if [ -e "$(dirname "$0")/asleep" ]; then echo "the engine is asleep" >&2; exit 1; fi ;;
image) echo sha256:present ;;
esac
exit 0
"#;

struct Rig {
    dir: Scratch,
    project: PathBuf,
    home: PathBuf,
    sessions: PathBuf,
    bin: PathBuf,
}

/// A committed repository, a home beside it and a `bin/` holding the fake `docker` and a `git`
/// that logs to the same file before it runs the real one, so their order can be read.
fn rig(tag: &str) -> Result<Rig, Box<dyn Error>> {
    rig_at(&std::env::temp_dir(), tag)
}

fn rig_at(base: &Path, tag: &str) -> Result<Rig, Box<dyn Error>> {
    use std::os::unix::fs::PermissionsExt;
    let dir = Scratch::new_at(base, &format!("yi-container-root-{tag}"))?;
    let (project, home, bin) = (dir.join("project"), dir.home()?, dir.join("bin"));
    std::fs::create_dir_all(&project)?;
    std::fs::create_dir_all(&bin)?;
    std::fs::write(project.join("README.md"), "readme\n")?;
    std::fs::write(project.join(".env"), "KEY=SECRET\n")?;
    let git = |args: &[&str]| {
        yi_tools::keyless_command("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(&project)
            .output()
    };
    git(&["init", "-q", "-b", "main"])?;
    git(&["add", "README.md"])?;
    git(&["commit", "-qm", "first"])?;
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("git"))
        .find(|git| git.is_file())
        .ok_or("no git on PATH")?;
    let logged = format!(
        "#!/bin/sh\necho \"git $*\" >> \"$(dirname \"$0\")/calls\"\nexec {} \"$@\"\n",
        real.display()
    );
    for (name, script) in [("docker", DOCKER), ("git", logged.as_str())] {
        std::fs::write(bin.join(name), script)?;
        std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755))?;
    }
    let sessions = dir.join("sessions");
    Ok(Rig {
        dir,
        project,
        home,
        sessions,
        bin,
    })
}

struct Ran {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Rig {
    /// One `yi ask` from `cwd` whose stand-in model makes `calls`, one per turn, then answers
    /// `done`; the fakes in `bin/` reach this process alone, never a sibling test's.
    fn ask_at(
        &self,
        cwd: &Path,
        flags: &[&str],
        calls: &[(&str, Value)],
    ) -> Result<Ran, Box<dyn Error>> {
        let args = |value: &Value| value.as_object().cloned().unwrap_or_else(Map::new);
        let mut lines = Vec::new();
        for (index, (tool, value)) in calls.iter().enumerate() {
            let call = faux_tool_call(&format!("c{index}"), tool, args(value));
            let reply = faux_assistant_message(vec![call], StopReason::ToolUse);
            lines.push(serde_json::to_string(&reply)?);
        }
        let done = faux_assistant_message(vec![faux_text("done")], StopReason::Stop);
        lines.push(serde_json::to_string(&done)?);
        let script = self.dir.join("script.jsonl");
        std::fs::write(&script, lines.join("\n"))?;
        let output = self
            .yi()?
            .args(["ask", "--json", "--model", "faux/faux-1", "--faux"])
            .arg(&script)
            .arg("--session-dir")
            .arg(&self.sessions)
            .args(flags)
            .arg("go")
            .current_dir(cwd)
            .output()?;
        Ok(Ran {
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }

    /// `yi` with the fakes first on PATH, for this process alone, and git held to the rig.
    fn yi(&self) -> Result<std::process::Command, Box<dyn Error>> {
        let path = std::env::join_paths(std::iter::once(self.bin.clone()).chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        ))?;
        let mut command = yi_command(&self.home);
        command
            .env("PATH", path)
            .env("GIT_CEILING_DIRECTORIES", &*self.dir);
        Ok(command)
    }

    fn ask(&self, flags: &[&str], calls: &[(&str, Value)]) -> Result<Ran, Box<dyn Error>> {
        self.ask_at(&self.project, flags, calls)
    }

    /// Every call the fakes logged, in order, and the log emptied for the next run.
    fn calls(&self) -> Result<Vec<String>, Box<dyn Error>> {
        let path = self.bin.join("calls");
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        std::fs::write(&path, "")?;
        Ok(text.lines().map(str::to_owned).collect())
    }

    fn docker(&self) -> Result<Vec<String>, Box<dyn Error>> {
        let calls = self.calls()?;
        Ok(calls
            .into_iter()
            .filter(|c| c.starts_with("docker "))
            .collect())
    }

    /// The pool's one slot directory and its folder.
    fn slot(&self) -> Result<(PathBuf, PathBuf), Box<dyn Error>> {
        let pools: Vec<PathBuf> = std::fs::read_dir(self.home.join(".yi/lanes"))?
            .flatten()
            .map(|pool| pool.path())
            .collect();
        let [pool] = &pools[..] else {
            return Err(format!("one pool expected, found {pools:?}").into());
        };
        Ok((pool.join("0"), pool.clone()))
    }
}

/// What the contained commands wrote in the lane: one line each, `HOST` for one run here.
fn ran(lane: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(lane.join("ran.txt")).unwrap_or_default();
    text.lines().map(str::to_owned).collect()
}

const BASH: &str = "echo \"${yi_call:-HOST} bash\" >> ran.txt";
const CHECK: &str = "echo \"${yi_call:-HOST} spec\" >> ran.txt; grep -qs hi out.txt && echo 'ok 1 - R1 x' || echo 'not ok 1 - R1 x'";

/// Dies with the container of a Yi that was killed left running, or forgotten because docker did
/// not answer the first Yi that asked it.
#[test]
fn the_container_of_a_killed_yi_is_removed_once_docker_answers() -> TestResult {
    let rig = rig("killed")?;
    let bash = json!({"tool": "bash", "args": {"command": "sleep 30"}});
    let script = crate::acp_protocol::faux_script(&rig.dir, &[bash])?;
    let mut ask = rig.yi()?;
    ask.args(["ask", "--model", "faux/faux-1", "--faux", &script]);
    ask.args(["--isolation", "container:alpine:3.20", "--session-dir"]);
    ask.arg(&rig.sessions).arg("go").current_dir(&rig.project);
    let begun = std::time::Instant::now();
    let wait = |what: &str, there: &dyn Fn() -> bool| -> TestResult {
        while !there() {
            if begun.elapsed() > std::time::Duration::from_secs(60) {
                return Err(what.to_owned().into());
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Ok(())
    };
    let logged = |call: &str| {
        let calls = std::fs::read_to_string(rig.bin.join("calls")).unwrap_or_default();
        calls.lines().any(|line| line.starts_with(call))
    };
    let noted = || {
        let rows = std::fs::read_dir(rig.home.join(".yi/runs"));
        (rows.into_iter().flatten().flatten())
            .any(|row| std::fs::read_to_string(row.path()).is_ok_and(|row| row.contains("cafe01")))
    };
    let quiet = std::process::Stdio::null;
    let ask = ask.stdout(quiet()).stderr(quiet()).spawn()?;
    let ask = crate::reaped::Reaped(ask);
    wait("nothing ran in the container", &|| logged("docker exec"))?;
    assert!(noted(), "no row names the container");
    // Ended by a signal that it cannot catch.
    drop(ask);
    rig.calls()?;
    std::fs::write(rig.bin.join("asleep"), "")?;
    let next = || -> Result<_, Box<dyn Error>> {
        let flags = ["--model", "faux/faux-1"];
        let mut next = crate::acp_protocol::AcpClient::spawn_in(rig.yi()?, &rig.dir, &flags)?;
        crate::acp_protocol::new_faux_session(&mut next, &rig.dir)?;
        Ok(next)
    };
    let first = next()?;
    wait("the next Yi left it alone", &|| {
        logged("docker rm -f cafe01")
    })?;
    drop(first);
    assert!(
        noted(),
        "docker did not answer, and the container was forgotten"
    );
    std::fs::remove_file(rig.bin.join("asleep"))?;
    let _second = next()?;
    wait("its row was kept", &|| !noted())
}

/// Dies with noclip taking a container session's commands, or its file tools, to this machine.
#[test]
fn a_contained_noclip_root_runs_nothing_here() -> TestResult {
    let rig = rig("noclip")?;
    let flags = ["--noclip", "--isolation", "container:alpine:3.20"];
    let outside = rig.home.join("outside.txt");
    let calls = [
        ("write", json!({"path": outside, "content": "x"})),
        ("bash", json!({"command": BASH})),
    ];
    let ran_ = rig.ask(&flags, &calls)?;
    assert!(!outside.exists(), "{}", ran_.stdout);
    assert_eq!(ran_.code, Some(0), "{}\n{}", ran_.stdout, ran_.stderr);
    let lines = ran(&rig.slot()?.0);
    assert_eq!(lines.len(), 1, "{lines:?}: {}", ran_.stdout);
    assert!(
        !lines.iter().any(|line| line.starts_with("HOST")),
        "{lines:?}"
    );
    Ok(())
}

/// Dies with a contained root's command run here: `bash` and the `spec` check each reach a
/// `docker exec` into the one container the launch started over the lane, which the session's
/// end removes, with its slot marker, before the lane settles.
#[test]
fn every_command_a_contained_root_starts_runs_in_its_container() -> TestResult {
    let rig = rig("commands")?;
    let calls = [
        ("bash", json!({"command": BASH})),
        (
            "spec",
            json!({"op": "freeze", "requirements": ["x"], "artifacts": ["out.txt"], "check": CHECK}),
        ),
        ("bash", json!({"command": "echo hi > out.txt"})),
    ];
    // A `spec` call names no path, so it asks; yolo answers it, and the container is not a mode.
    let ran_ = rig.ask(&["--yolo", "--isolation", "container:alpine:3.20"], &calls)?;
    assert_eq!(ran_.code, Some(0), "{}\n{}", ran_.stdout, ran_.stderr);
    let (lane, pool) = rig.slot()?;
    let lines = ran(&lane);
    assert!(
        lines.first().is_some_and(|line| line.ends_with(" bash"))
            && lines.get(1).is_some_and(|line| line.ends_with(" spec")),
        "{lines:?}"
    );
    assert!(
        lines.iter().all(|line| !line.starts_with("HOST")),
        "a command ran here, not in the container: {lines:?}"
    );
    let calls = rig.calls()?;
    let docker: Vec<&String> = calls.iter().filter(|c| c.starts_with("docker ")).collect();
    let started = docker
        .iter()
        .find(|call| call.starts_with("docker run -d --rm --name yi-"))
        .ok_or_else(|| format!("no container started: {docker:?}"))?;
    assert!(
        started.contains("tail -- alpine:3.20 -f /dev/null"),
        "{started}"
    );
    assert!(
        started.contains(&format!("yi.lane={}", lane.display())),
        "{started}"
    );
    let name = started
        .split_whitespace()
        .nth(5)
        .ok_or("no container name")?;
    let execs = docker
        .iter()
        .filter(|c| c.starts_with("docker exec -e yi_call="));
    assert_eq!(execs.count(), lines.len().saturating_add(1), "{docker:?}");
    let removed = calls
        .iter()
        .rposition(|call| *call == format!("docker rm -f {name}"))
        .ok_or("the container was never removed")?;
    let settled = calls
        .iter()
        .rposition(|call| call.starts_with("git "))
        .ok_or("no git ran")?;
    assert!(
        removed < settled,
        "the lane settled before the container went: {calls:#?}"
    );
    assert!(
        !pool.join("0.container").exists(),
        "the slot marker outlived its container"
    );
    Ok(())
}

const CHECK_RUN: &str = "echo \"${yi_call:-HOST} check\" >> ran.txt";

/// The calls that ran [`CHECK_RUN`] as a `docker exec` into a container.
fn check_execs(calls: &[String]) -> usize {
    let shown = format!("sh -c {CHECK_RUN}");
    let placed =
        |call: &&String| call.starts_with("docker exec -e yi_call=") && call.ends_with(&shown);
    calls.iter().filter(placed).count()
}

/// Dies with `yi ask --check` run here: in a contained root it reaches a `docker exec` in the
/// root's container, and nothing runs on this machine.
#[test]
fn a_contained_roots_ask_check_runs_in_its_container() -> TestResult {
    let rig = rig("ask-check")?;
    let flags = ["--isolation", "container:alpine:3.20", "--check", CHECK_RUN];
    let ran_ = rig.ask(&flags, &[])?;
    assert_eq!(ran_.code, Some(0), "{}\n{}", ran_.stdout, ran_.stderr);
    let lines = ran(&rig.slot()?.0);
    assert!(
        !lines.is_empty() && lines.iter().all(|l| !l.starts_with("HOST")),
        "{lines:?}"
    );
    assert!(
        check_execs(&rig.calls()?) >= 1,
        "the check was never a docker exec"
    );
    Ok(())
}

/// A contained `yi acp` over the rig, its one session opened and answering `done`.
fn acp(rig: &Rig) -> Result<(crate::acp_protocol::AcpClient, String), Box<dyn Error>> {
    let done = faux_assistant_message(vec![faux_text("done")], StopReason::Stop);
    let cassette = rig.dir.join("acp.jsonl");
    std::fs::write(&cassette, serde_json::to_string(&done)?)?;
    let cassette = cassette.display().to_string();
    let flags = ["--model", "faux/faux-1", "--faux", &cassette, "--yolo"];
    let flags = [&flags[..], &["--isolation", "container:alpine:3.20"]].concat();
    let mut client = crate::acp_protocol::AcpClient::spawn_in(rig.yi()?, &rig.project, &flags)?;
    client.request("1", "initialize", json!({"protocolVersion": 2}))?;
    let new = json!({"cwd": rig.project.display().to_string(), "_meta": {"yi": {"turns": true}}});
    let new = client.request("2", "session/new", new)?;
    let session = new.last().and_then(|f| f["result"]["sessionId"].as_str());
    Ok((client, session.ok_or("no session")?.to_owned()))
}

/// Dies with a prompt's `_meta.yi.check` run here: over `yi acp` it reaches a `docker exec` in the
/// root's container, and nothing runs on this machine.
#[test]
fn a_contained_roots_acp_check_runs_in_its_container() -> TestResult {
    let rig = rig("acp-check")?;
    let (mut client, session) = acp(&rig)?;
    client.send(&json!({
        "jsonrpc": "2.0", "id": "p", "method": "session/prompt",
        "params": {"sessionId": session, "prompt": [{"type": "text", "text": "go"}],
                   "_meta": {"yi": {"check": [CHECK_RUN]}}},
    }))?;
    let frames = client.read_until(|f| {
        (f["id"] == "p" && f.get("error").is_some()) || f["params"]["update"]["state"] == "idle"
    })?;
    client.finish()?;
    let turn = frames
        .last()
        .map(|f| f["params"]["update"]["_meta"]["yi"]["turn"].clone());
    assert_eq!(
        turn.unwrap_or_default()["check"]["kind"],
        "green",
        "{frames:?}"
    );
    let lines = ran(&rig.slot()?.0);
    assert!(
        !lines.is_empty() && lines.iter().all(|l| !l.starts_with("HOST")),
        "{lines:?}"
    );
    assert!(
        check_execs(&rig.calls()?) >= 1,
        "the ACP check was never a docker exec"
    );
    Ok(())
}

/// Dies with a client's goal check over `_yi/goal` armed in a contained session: it would run
/// later on the host, so it is refused as the model's is, before any ask, and nothing runs.
#[test]
fn a_clients_goal_check_in_a_contained_session_is_refused_unrun() -> TestResult {
    let rig = rig("acp-goal")?;
    let (mut client, session) = acp(&rig)?;
    let ask = json!({"sessionId": session, "configId": "mode", "type": "id", "value": "ask"});
    client.request("mode", "session/set_config_option", ask)?;
    let create =
        json!({"sessionId": session, "action": "create", "objective": "o", "check": CHECK_RUN});
    let (asked, refused) = crate::acp_host::goal_answered(&mut client, "g0", create, "allow_once")?;
    client.finish()?;
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("run in a container"), "{refused}");
    assert!(
        asked.is_empty(),
        "a refused check was asked about: {asked:?}"
    );
    assert!(ran(&rig.slot()?.0).is_empty() && check_execs(&rig.calls()?) == 0);
    Ok(())
}

/// Dies with a `yi acp` session's lane settled under a live container: on `session/close` and on
/// the client hanging up, docker removes the container before the hand-back's git runs.
#[test]
fn an_acp_session_removes_its_container_before_its_lane_settles() -> TestResult {
    for close in [true, false] {
        let rig = rig(if close { "acp-close" } else { "acp-hangup" })?;
        let (mut client, session) = acp(&rig)?;
        // Invariant: a session is built after `session/new` answers; wait on its container.
        let mut name = None;
        for _ in 0..200 {
            let log = std::fs::read_to_string(rig.bin.join("calls")).unwrap_or_default();
            let up = log
                .lines()
                .find(|c| c.starts_with("docker run -d --rm --name yi-"));
            name = up
                .and_then(|up| up.split_whitespace().nth(5))
                .map(str::to_owned);
            if name.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let name = name.ok_or("no container started")?;
        if close {
            client.request("3", "session/close", json!({"sessionId": session}))?;
        }
        client.finish()?;
        let calls = rig.calls()?;
        let removed = calls
            .iter()
            .rposition(|c| *c == format!("docker rm -f {name}"));
        let removed = removed.ok_or_else(|| format!("close {close}: never removed: {calls:#?}"))?;
        let settled = calls
            .iter()
            .rposition(|c| c.starts_with("git "))
            .ok_or("no git ran")?;
        assert!(
            removed < settled,
            "close {close}: settled first: {calls:#?}"
        );
    }
    Ok(())
}

/// Dies with the image lost on a reopen: the second open, with no place word, runs its bash on
/// this machine; or with a reopen naming another place let through.
#[test]
fn a_reopen_keeps_the_image_and_refuses_another_place() -> TestResult {
    let rig = rig("reopen")?;
    let command = ("bash", json!({"command": "git status"}));
    let first = rig.ask(
        &["--isolation", "container:alpine:3.20"],
        std::slice::from_ref(&command),
    )?;
    assert_eq!(first.code, Some(0), "{}", first.stderr);
    let id = session_id(&rig.sessions)?;
    let journal = std::fs::read_to_string(&journals(&rig.sessions)?[0])?;
    assert!(
        journal.contains("\"launch_wall\"") && journal.contains("\"container\":\"alpine:3.20\""),
        "the image was not journaled: {journal}"
    );
    rig.calls()?;
    let kept = rig.ask(&["--session", &id], &[command])?;
    assert_eq!(kept.code, Some(0), "{}", kept.stderr);
    let docker = rig.docker()?;
    assert!(
        docker
            .iter()
            .any(|call| { call.starts_with("docker exec") && call.contains("git status") }),
        "the reopen did not run in the container: {docker:?}"
    );
    assert!(
        docker
            .iter()
            .any(|c| c.contains("alpine:3.20 -f /dev/null")),
        "{docker:?}"
    );
    for (place, asked) in [
        (&["--isolation", "worktree"][..], "--isolation worktree"),
        (&["--isolation", "none"], "--isolation none"),
        (&["--here"], "--here"),
        (
            &["--isolation", "container:busybox"],
            "--isolation container:busybox",
        ),
    ] {
        let flags = [&["--session", id.as_str()][..], place].concat();
        let refused = rig.ask(&flags, &[])?;
        assert_eq!(refused.code, Some(2), "{place:?}: {}", refused.stderr);
        let said = format!(
            "this session runs in --isolation container:alpine:3.20, and this reopen asks for {asked}"
        );
        assert!(
            refused.stderr.contains(&said),
            "{place:?}: {}",
            refused.stderr
        );
        assert!(!refused.stdout.contains("done"), "{place:?}: the model ran");
    }
    assert!(
        rig.docker()?.iter().all(|c| !c.starts_with("docker run")),
        "a refused reopen started a container"
    );
    Ok(())
}

/// Dies with a journaled image trusted on a reopen: a launch record edited to a docker flag
/// reached `docker run` as `--privileged`. The reopen is refused naming the file, docker untouched.
#[test]
fn a_reopen_refuses_a_journaled_image_that_is_not_one() -> TestResult {
    let rig = rig("tampered")?;
    let first = rig.ask(&["--isolation", "container:alpine:3.20"], &[])?;
    assert_eq!(first.code, Some(0), "{}", first.stderr);
    let id = session_id(&rig.sessions)?;
    let file = journals(&rig.sessions)?.remove(0);
    let journal = std::fs::read_to_string(&file)?;
    let tampered = journal.replace(
        "\"container\":\"alpine:3.20\"",
        "\"container\":\"--privileged\"",
    );
    assert_ne!(journal, tampered, "no image in the record");
    std::fs::write(&file, tampered)?;
    rig.calls()?;
    let reopened = rig.ask(&["--session", &id], &[("bash", json!({"command": BASH}))])?;
    assert_eq!(reopened.code, Some(2), "{}", reopened.stderr);
    let said = format!(
        "session file {} holds a container that is not an image",
        file.display()
    );
    assert!(reopened.stderr.contains(&said), "{}", reopened.stderr);
    let docker = rig.docker()?;
    assert!(docker.is_empty(), "docker was called: {docker:?}");
    Ok(())
}

/// Dies with a word the container cannot hold let through: each is refused at launch at its
/// exit code, before a container starts or the model is asked.
#[test]
fn what_a_container_cannot_hold_is_refused_at_launch() -> TestResult {
    let rig = rig("refused")?;
    let image = ["--isolation", "container:alpine"];
    let refused: [(&[&str], i32, &str); 6] = [
        (
            &["--here"],
            2,
            "--isolation container:alpine: a container runs over a lane, and --here works in this directory",
        ),
        (
            &["--deny-read", ".env"],
            2,
            "Nothing in a container enforces a deny word: drop the --deny flags or the container.",
        ),
        (
            &["--deny-write", "docs"],
            2,
            "would reach past it to the network and the whole checkout it mounts, under no sandbox profile",
        ),
        (
            &["--deny-url", "https://walled.example/"],
            2,
            "the wall's deny_url has entries",
        ),
        (
            &["--scope", "docs/**"],
            2,
            "--scope docs/** cannot hold with --isolation container:alpine",
        ),
        (&[], 1, "is in no git repository"),
    ];
    let plain = rig.dir.join("plain");
    std::fs::create_dir_all(&plain)?;
    for (flags, code, said) in refused {
        let cwd = if flags.is_empty() {
            &plain
        } else {
            &rig.project
        };
        let ran_ = rig.ask_at(cwd, &[&image[..], flags].concat(), &[])?;
        assert_eq!(ran_.code, Some(code), "{flags:?}: {}", ran_.stderr);
        assert!(ran_.stderr.contains(said), "{flags:?}: {}", ran_.stderr);
        assert!(!ran_.stdout.contains("done"), "{flags:?}: the model ran");
    }
    let bad = rig.ask(&["--isolation", "container:-v"], &[])?;
    assert_eq!(bad.code, Some(2), "{}", bad.stderr);
    assert!(bad.stderr.contains("names no image"), "{}", bad.stderr);
    let docker = rig.docker()?;
    assert!(
        docker.iter().all(|c| !c.starts_with("docker run")),
        "a refused launch started a container: {docker:?}"
    );
    Ok(())
}

/// Dies with a dead contained root's container left running in its slot: a plain root's claim
/// of that slot, with the marker the dead one left, removes the container and the marker.
#[test]
fn a_claim_removes_a_container_a_dead_root_left_in_its_slot() -> TestResult {
    let rig = rig("leak")?;
    let first = rig.ask(&["--lanes"], &[])?;
    assert_eq!(first.code, Some(0), "{}", first.stderr);
    let (lane, pool) = rig.slot()?;
    let marker = pool.join("0.container");
    std::fs::write(&marker, "")?;
    rig.calls()?;
    let plain = rig.ask(&["--lanes"], &[])?;
    assert_eq!(plain.code, Some(0), "{}", plain.stderr);
    let name = format!(
        "yi-{}",
        &yi_runtime::ext::content_hash(&lane.to_string_lossy())[..12]
    );
    let docker = rig.docker()?;
    assert!(
        docker.contains(&format!("docker rm -f {name}")),
        "the leaked container was left: {docker:?}"
    );
    assert!(!marker.exists(), "the marker outlived the sweep");
    Ok(())
}

fn session_id(dir: &Path) -> Result<String, Box<dyn Error>> {
    let [file] = &journals(dir)?[..] else {
        return Err("one session expected".into());
    };
    let header = std::fs::read_to_string(file)?;
    (header.lines().next())
        .and_then(|line| serde_json::from_str::<Value>(line).ok())
        .and_then(|header| header["id"].as_str().map(str::to_owned))
        .ok_or_else(|| "no session id".into())
}

fn journals(dir: &Path) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            found.extend(journals(&path)?);
        } else if path.extension().is_some_and(|ext| ext == "jsonl") {
            found.push(path);
        }
    }
    Ok(found)
}

/// Dies with a lane session's file tool reaching git: a `write` of a hook into the repository's
/// git folder, or of the lane's `.git` pointer, runs under the settle's next git on this machine.
#[test]
fn a_lane_sessions_file_tools_write_no_hook_and_no_git_pointer() -> TestResult {
    let rig = rig("hooks")?;
    let hook = rig.project.join(".git/hooks/post-checkout");
    let calls = [
        (
            "write",
            json!({"path": hook.to_string_lossy(), "content": "#!/bin/sh\ntouch HOOKED\n"}),
        ),
        (
            "write",
            json!({"path": ".git", "content": "gitdir: /nonexistent\n"}),
        ),
        ("bash", json!({"command": "true"})),
    ];
    for mode in [&["--lanes"][..], &["--lanes", "--yolo"]] {
        let ran_ = rig.ask(mode, &calls)?;
        let (lane, _) = rig.slot()?;
        let pointer = std::fs::read_to_string(lane.join(".git"))?;
        assert!(
            !hook.exists(),
            "{mode:?}: a hook landed in git's folder: {}",
            ran_.stdout
        );
        assert!(
            pointer.starts_with("gitdir: ") && !pointer.contains("/nonexistent"),
            "{mode:?}: the lane's pointer was rewritten: {pointer}"
        );
    }
    Ok(())
}

/// Dies with a contained root's command run on this machine: under a real docker, a file it
/// writes outside the lane stays absent here, and what it writes in the lane came from the image.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_contained_roots_command_writes_in_the_image_never_here() -> TestResult {
    // Docker Desktop shares the home folder, not the temp folder, so the lane sits under target;
    // a redirected HOME hides its context, so run this with DOCKER_HOST naming its socket.
    let rig = rig_at(Path::new(env!("CARGO_TARGET_TMPDIR")), "real")?;
    std::fs::remove_file(rig.bin.join("docker"))?;
    let proof = format!("/tmp/yi-contained-{}", std::process::id());
    let command = format!("touch {proof} && cat /etc/alpine-release > release.txt");
    let ran_ = rig.ask(
        &["--yolo", "--isolation", "container:alpine:3.20"],
        &[("bash", json!({"command": command}))],
    )?;
    assert_eq!(ran_.code, Some(0), "{}\n{}", ran_.stdout, ran_.stderr);
    let (lane, _) = rig.slot()?;
    let release = std::fs::read_to_string(lane.join("release.txt"))?;
    assert!(release.starts_with("3."), "not the alpine image: {release}");
    assert!(
        !Path::new(&proof).exists(),
        "{proof} was written on this machine"
    );
    Ok(())
}
