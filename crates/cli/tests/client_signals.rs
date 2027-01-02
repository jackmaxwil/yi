//! A client told to stop: a signal, or its terminal closing, ends its running command and then
//! the client, which says which signal it was.
use std::error::Error;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::acp_protocol::faux_script;
use crate::scratch::Scratch;
use crate::serve_signals::alive;
use crate::yi_bin::{yi_command, yi_command_at};

type TestResult = Result<(), Box<dyn Error>>;

/// A terminal for one yi: it types `typed`, waits for `ready` (a file, or words on the screen),
/// does each of `acts` (a signal by name, or a word of its own), and prints how yi ended, what it ended as, and whether the screen it
/// took was given back. `HUP` starts as `hup`; a yi that outlives 12 s is killed and `hung`.
const TERMINAL: &str = r#"
import glob, json, os, pty, select, signal, sys, time
say = json.loads(sys.argv[1])
pid, master = pty.fork()
if pid == 0:
    signal.signal(signal.SIGHUP, signal.SIG_IGN if say["hup"] == "ignored" else signal.SIG_DFL)
    os.execv(sys.argv[2], sys.argv[2:])
seen, held, ended = b"", master, None
def read(wait):
    global seen
    if held is None:
        time.sleep(wait)
        return
    if select.select([held], [], [], wait)[0]:
        try:
            got = os.read(held, 65536)
        except OSError:
            time.sleep(wait)
            return
        if b"\x1b[6n" in got:
            os.write(held, b"\x1b[1;1R")
        seen += got
def gone():
    global ended
    if ended is None:
        done, status = os.waitpid(pid, os.WNOHANG)
        if done:
            ended = os.waitstatus_to_exitcode(status)
    return ended is not None
def until(met, limit):
    end = time.time() + limit
    while time.time() < end and not met():
        read(0.02)
    return met()
os.write(master, say["typed"].encode())
there = lambda what: bool(glob.glob(what, recursive=True)) if what[0] == "/" else what.encode() in seen
ready = lambda: there(say["ready"])
begun = until(lambda: ready() or gone(), 60) and ready()
start = time.time()
for act in say["acts"]:
    if act == "close":
        os.close(held)
        held = None
    elif act.startswith("type "):
        os.write(held, act[5:].encode())
    elif act.startswith("paste "):
        text = b"\x1b[200~" + b"a" * int(act[6:]) + b"\x1b[201~"
        while text:
            text = text[os.write(held, text[:512]):]
            read(0.001)
    elif act.startswith("stop "):
        os.kill(int(act[5:]), signal.SIGSTOP)
    elif act.startswith("until "):
        until(lambda: there(act[6:]), 30)
    elif act == "still":
        until(gone, 1)
        print("still" if ended is None else "ended early", file=sys.stderr)
    else:
        os.kill(pid, getattr(signal, "SIG" + act))
hung = not until(gone, 12)
took = time.time() - start
if hung:
    os.kill(pid, signal.SIGKILL)
    os.waitpid(pid, 0)
back = seen.rfind(b"\x1b[?2004l") > seen.rfind(b"\x1b[?2004h")
print(json.dumps({"begun": begun, "code": ended, "hung": hung, "took": took, "back": back,
                  "tail": seen[-2000:].decode("utf-8", "replace")}))
"#;

struct Seat {
    dir: Scratch,
    script: String,
}

impl Seat {
    /// A project whose one turn runs a command that writes its pid to `job` and then sleeps.
    fn new(tag: &str) -> Result<Self, Box<dyn Error>> {
        let dir = Scratch::new(&format!("yi-{tag}"))?;
        dir.home()?;
        std::fs::create_dir_all(dir.join("repo"))?;
        let job = dir.join("job").display().to_string();
        let command = format!("echo $$ > '{job}.new' && mv '{job}.new' '{job}' && exec sleep 90");
        let turns = [
            json!({"tool": "bash", "args": {"command": command, "timeout": 80_000}}),
            json!({"text": "done"}),
        ];
        let script = faux_script(&dir, &turns)?;
        Ok(Self { dir, script })
    }

    fn run(
        &self,
        args: &[&str],
        typed: &str,
        ready: &str,
        [hup, acts]: [&str; 2],
    ) -> Result<Value, Box<dyn Error>> {
        let home = self.dir.join("home");
        let acts: Vec<&str> = acts.split('|').collect();
        let say = json!({"typed": typed, "ready": ready, "hup": hup, "acts": acts});
        let output = yi_command_at(Path::new("python3"), &home)
            .args(["-c", TERMINAL, &say.to_string()])
            .arg(yi_command(&home).get_program())
            .args(args)
            .env("TERM", "xterm-256color")
            .env("EDITOR", self.dir.join("editor"))
            .env("YI_KERNEL_PYTHON", "/nonexistent/python3")
            .current_dir(self.dir.join("repo"))
            .output()?;
        let said = String::from_utf8_lossy(&output.stdout);
        let report = serde_json::from_str(&said);
        report.map_err(|error| {
            let why = String::from_utf8_lossy(&output.stderr);
            format!("{error}: {said}{why}").into()
        })
    }

    /// One client with the job running, and the job's pid.
    fn with_job(&self, client: &str, how: [&str; 2]) -> Result<(Value, String), Box<dyn Error>> {
        let sessions = self.dir.join("sessions").display().to_string();
        let job = self.dir.join("job").display().to_string();
        let mut args = vec![client, "--model", "faux/faux-1", "--faux", &self.script];
        args.extend(["--yolo", "--session-dir", &sessions]);
        let typed = match client {
            "rpc" => "{\"type\":\"prompt\",\"message\":\"go\"}\n",
            _ => "",
        };
        if client != "rpc" {
            args.push("go");
        }
        let report = self.run(&args, typed, &job, how)?;
        let pid = std::fs::read_to_string(&job).map_err(|_| format!("no command ran: {report}"))?;
        Ok((report, pid.trim().to_owned()))
    }
}

fn ended(report: &Value, code: i32, what: &str) -> TestResult {
    if report["begun"] != true || report["code"] != code {
        return Err(format!("{what}: wanted exit {code}, got {report}").into());
    }
    Ok(())
}

fn over(pid: &str, what: &str) -> TestResult {
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive(pid) {
        if Instant::now() > deadline {
            return Err(format!("{what}: its command {pid} outlived it").into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn each_signal(client: &str) -> TestResult {
    for (signal, code) in [("TERM", 143), ("INT", 130), ("HUP", 129)] {
        let what = format!("yi {client} on SIG{signal}");
        let seat = Seat::new(&format!("stop-{client}"))?;
        let (report, job) = seat.with_job(client, ["default", signal])?;
        over(&job, &what)?;
        ended(&report, code, &what)?;
        if client == "tui" {
            assert_eq!(report["back"], true, "{what} left its screen: {report}");
        }
    }
    Ok(())
}

/// Dies with a signal left at its default kill: the command a run started went on without it.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn each_signal_ends_an_ask_and_its_command() -> TestResult {
    each_signal("ask")
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn each_signal_ends_an_rpc_and_its_command() -> TestResult {
    each_signal("rpc")
}

/// Dies as the other two do, and with a terminal left raw.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn each_signal_ends_the_tui_and_its_command() -> TestResult {
    each_signal("tui")
}

/// Dies with a console a signal kills: its terminal stayed raw on the other screen.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn each_signal_ends_the_console_and_gives_the_terminal_back() -> TestResult {
    let seat = Seat::new("stop-console")?;
    let home = seat.dir.join("home");
    let (daemon, socket) = crate::daemon::spawn_daemon_in(&seat.dir, &home)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let socket = socket.display().to_string();
    let args = ["console", "--socket", &socket];
    for (signal, code) in [("TERM", 143), ("INT", 130), ("HUP", 129)] {
        let what = format!("the console on SIG{signal}");
        let report = seat.run(&args, "", "\x1b[?2004h", ["default", signal])?;
        ended(&report, code, &what)?;
        assert_eq!(report["back"], true, "{what} left its screen: {report}");
    }
    let report = seat.run(&args, "", "\x1b[?2004h", ["ignored", "close"])?;
    ended(&report, 129, "the console whose terminal closed")
}

/// Dies with a quit that waits for a daemon to read what it never will: this one is stopped, and
/// the prompt queued before the quit is larger than its socket holds.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_console_quits_on_a_daemon_that_stopped_reading() -> TestResult {
    let seat = Seat::new("stuck-daemon")?;
    let home = seat.dir.join("home");
    let (daemon, socket) = crate::daemon::spawn_daemon_in(&seat.dir, &home)?;
    let daemon = crate::reaped::Reaped(daemon);
    let socket = socket.display().to_string();
    let said = seat.dir.join("sessions/**/*.jsonl");
    let acts = [
        "type \x1b[C",
        "type hello\r",
        &format!("until {}", said.display()),
        // The turn ends, or the long prompt waits in the console for its end.
        "still",
        &format!("stop {}", daemon.0.id()),
        "paste 200000",
        "type \r",
        "type \x1bq",
    ]
    .join("|");
    let report = seat.run(
        &["console", "--socket", &socket],
        "",
        "\x1b[?2004h",
        ["default", &acts],
    )?;
    ended(&report, 0, "a quit from a daemon that stopped reading")?;
    assert_eq!(report["back"], true, "it left its screen: {report}");
    Ok(())
}

/// Dies with an input loop that reads a closed terminal forever, at a whole core: SIGHUP is
/// ignored here, so only the terminal says it is gone.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_closed_terminal_ends_a_tui_that_ignores_sighup() -> TestResult {
    let seat = Seat::new("lost-tui")?;
    let (report, job) = seat.with_job("tui", ["ignored", "close"])?;
    ended(&report, 129, "the tui whose terminal closed")?;
    over(&job, "the tui whose terminal closed")
}

/// Dies with a handler put over an ignored SIGHUP: `nohup yi ask &` must outlive its terminal.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn an_ask_started_under_nohup_outlives_a_sighup() -> TestResult {
    let seat = Seat::new("nohup-ask")?;
    let (report, job) = seat.with_job("ask", ["ignored", "HUP|still|TERM"])?;
    ended(&report, 143, "the SIGTERM after an ignored SIGHUP")?;
    over(&job, "the ask under nohup")
}

/// Dies with a signal nobody reads while yi waits on the person: at a permission question, and
/// behind an open editor, where the second signal is the way out.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_signal_ends_a_client_that_waits_on_the_person() -> TestResult {
    let seat = Seat::new("stop-waiting")?;
    let sessions = seat.dir.join("sessions").display().to_string();
    let mut args = vec!["ask", "--model", "faux/faux-1", "--faux", &seat.script];
    args.extend(["--session-dir", &sessions]);
    args.extend(["--confirm", "go"]);
    let asked = seat.run(&args, "", "Allow?", ["default", "INT"])?;
    ended(&asked, 130, "an ask at a permission question")?;

    let opened = seat.dir.join("opened").display().to_string();
    let editor = seat.dir.join("editor");
    std::fs::write(
        &editor,
        format!("#!/bin/sh\n: > '{opened}'\nexec sleep 30\n"),
    )?;
    std::fs::set_permissions(&editor, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    let args = ["tui", "--model", "faux/faux-1", "--session-dir", &sessions];
    let acts = format!("type \x07|until {opened}|TERM|still|TERM");
    let report = seat.run(&args, "", "\x1b[?2004h", ["default", &acts])?;
    ended(&report, 143, "the second signal behind an open editor")
}

/// Dies with a turn that outlives the program reading it: the end of stdin alone is a program
/// that waits for its answer, and a closed stdout is one that is gone.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn an_rpc_nobody_reads_ends_its_turn() -> TestResult {
    let seat = Seat::new("unread-rpc")?;
    let sessions = seat.dir.join("sessions").display().to_string();
    let child = yi_command(&seat.dir.join("home"))
        .args(["rpc", "--model", "faux/faux-1", "--faux", &seat.script])
        .args(["--yolo", "--session-dir", &sessions])
        .env("YI_KERNEL_PYTHON", "/nonexistent/python3")
        .current_dir(seat.dir.join("repo"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut child = crate::reaped::Reaped(child);
    let (stdin, stdout) = (child.0.stdin.take(), child.0.stdout.take());
    let mut stdin = stdin.ok_or("no stdin")?;
    let job = seat.dir.join("job");
    std::io::Write::write_all(&mut stdin, b"{\"type\":\"prompt\",\"message\":\"go\"}\n")?;
    let deadline = Instant::now() + Duration::from_secs(60);
    while !job.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let pid = std::fs::read_to_string(&job)?.trim().to_owned();
    drop(stdin);
    std::thread::sleep(Duration::from_secs(1));
    assert!(alive(&pid), "the end of its input alone ended the turn");
    drop(stdout);
    let code = crate::serve_signals::exit_within(&mut child.0, Duration::from_secs(12))?;
    assert_eq!(code, Some(1), "an unread run is not a success");
    over(&pid, "the rpc nobody reads")?;
    Ok(())
}
