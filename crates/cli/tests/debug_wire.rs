//! `_yi/debug` through the built binary: a Mac and a phone on one session hold one paused program,
//! over the server's socket. The program is the recording of a real `debugpy` run.
use std::error::Error;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_types::debug::{AcpDebugChanged, DEBUG_CHANGED, DebugStatus, DebugView};

use crate::acp_check::alive;
use crate::daemon::spawn_daemon;
use crate::reaped::Reaped;
use crate::scratch::Scratch;
use crate::serve_daemon::DaemonClient;

type TestResult = Result<(), Box<dyn Error>>;

/// `take.py`'s line that works out what is left, and the one a step over it reaches.
const LINE: u64 = 6;

pub fn fixture(name: &str) -> String {
    let at = Path::new(env!("CARGO_MANIFEST_DIR")).join("../runtime/tests/fixtures/dap");
    at.join(name).display().to_string()
}

/// A project whose own Python is `body` for the debugger, and nothing for any other question.
pub fn project(dir: &Scratch, body: &str) -> Result<PathBuf, Box<dyn Error>> {
    let root = dir.join("repo");
    std::fs::create_dir_all(root.join(".venv/bin"))?;
    std::fs::copy(fixture("take.py"), root.join("take.py"))?;
    let python = root.join(".venv/bin/python");
    let script = format!("#!/bin/sh\n[ \"$1\" = -m ] || exit 0\n{body}\n");
    std::fs::write(&python, script)?;
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755))?;
    Ok(root.canonicalize()?)
}

/// The recording of `debugpy`, as the adapter a project's Python starts.
pub fn recorded() -> String {
    let (adapter, log) = (fixture("adapter.py"), fixture("debugpy-take.jsonl"));
    format!("exec python3 '{adapter}' replay '{log}'")
}

struct App {
    client: DaemonClient,
    session: String,
    view: DebugView,
}

impl App {
    fn join(socket: &Path, root: &Path, held: Option<&str>) -> Result<Self, Box<dyn Error>> {
        let mut client = DaemonClient::connect(socket)?;
        let hello = json!({"protocolVersion": 1, "clientCapabilities": {}});
        client.request("hello", "initialize", hello)?;
        let mut params = json!({"cwd": root, "mcpServers": []});
        let session = match held {
            Some(id) => {
                params["sessionId"] = json!(id);
                client.request("resume", "session/resume", params)?;
                id.to_owned()
            }
            None => {
                let new = client.request("new", "session/new", params)?;
                let id = new["result"]["sessionId"].as_str();
                id.ok_or("no session")?.to_owned()
            }
        };
        Ok(Self {
            client,
            session,
            view: DebugView::default(),
        })
    }

    fn ask(&mut self, ask: Value) -> TestResult {
        let mut params = json!({"sessionId": self.session});
        let ask = ask.as_object().cloned().unwrap_or_default();
        params.as_object_mut().ok_or("params")?.extend(ask);
        self.client.send("ask", "_yi/debug", params)?;
        loop {
            let frame = self.heard()?;
            if frame["id"] == "ask" {
                let stands: AcpDebugChanged = serde_json::from_value(frame["result"].clone())
                    .map_err(|error| format!("{error}: {frame}"))?;
                self.view.take(stands);
                return Ok(());
            }
        }
    }

    /// The next frame, a notice about the debugger folded into what this app shows.
    fn heard(&mut self) -> Result<Value, Box<dyn Error>> {
        let frame = self.client.read_until(|_| true)?.remove(0);
        let update = &frame["params"]["update"];
        if update["sessionUpdate"] == DEBUG_CHANGED {
            self.view.take(serde_json::from_value(update.clone())?);
        }
        Ok(frame)
    }

    fn until(&mut self, done: impl Fn(&DebugView) -> bool) -> TestResult {
        while !done(&self.view) {
            let heard = self.heard();
            heard.map_err(|error| format!("{error}: {:#?}", self.view))?;
        }
        Ok(())
    }

    fn paused(&mut self, line: u64) -> TestResult {
        self.until(|view| {
            view.state.status == DebugStatus::Paused
                && !view.state.loading
                && view
                    .state
                    .frames
                    .first()
                    .is_some_and(|frame| frame.line == line)
        })
    }
}

fn holds(view: &DebugView, id: &str) -> bool {
    view.state.variables.iter().any(|held| held.id == id)
}

/// Dies with a debugger kept per client, a notice sent only to the one that asked, or a step from
/// one app that the other still shows as the line before.
#[test]
fn two_apps_hold_one_paused_program_in_step() -> TestResult {
    let dir = Scratch::new("yi-debug-wire")?;
    dir.home()?;
    let root = project(&dir, &recorded())?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = Reaped(daemon);
    let mut mac = App::join(&socket, &root, None)?;
    let session = mac.session.clone();
    let mut phone = App::join(&socket, &root, Some(&session))?;
    phone.ask(json!({"do": "look"}))?;
    assert_eq!(phone.view.state.status, DebugStatus::Idle);

    mac.ask(json!({"do": "break", "path": "take.py", "line": LINE}))?;
    phone.until(|view| view.state.breakpoints.len() == 1)?;
    let whole = root.join("take.py").display().to_string();
    assert_eq!(phone.view.state.breakpoints[0].path, whole);
    phone.ask(json!({"do": "watch", "expression": "now"}))?;
    mac.ask(json!({"do": "launch", "program": "take.py", "args": ["--é"]}))?;
    for app in [&mut mac, &mut phone] {
        app.paused(LINE)?;
        assert_eq!(app.view.state.watches[0].value, "0");
        assert_eq!(app.view.state.breakpoints[0].hits, 1);
    }
    mac.ask(json!({"do": "expand", "id": "bucket"}))?;
    phone.until(|view| holds(view, "bucket.'é'"))?;
    for id in ["bucket.'big'", "bucket.'big'", "bucket.'big'.more"] {
        phone.ask(json!({"do": "expand", "id": id}))?;
        phone.until(|view| !view.state.loading && holds(view, id))?;
    }
    mac.until(|view| holds(view, "bucket.'big'.more.100"))?;
    mac.ask(json!({"do": "fold", "id": "bucket.'big'"}))?;
    phone.until(|view| !holds(view, "bucket.'big'.000"))?;
    phone.ask(json!({"do": "over"}))?;
    mac.paused(LINE + 1)?;
    phone.paused(LINE + 1)?;
    assert_eq!(mac.view.state, phone.view.state);
    assert_eq!(mac.view, phone.view, "their consoles too");

    // One that joins late reads the whole of it, the output before it came included.
    let mut late = App::join(&socket, &root, Some(&session))?;
    late.ask(json!({"do": "look"}))?;
    assert_eq!(late.view, mac.view);
    late.ask(json!({"do": "stop"}))?;
    for app in [&mut mac, &mut phone] {
        app.until(|view| view.state.status == DebugStatus::Stopped)?;
        assert!(app.view.state.frames.is_empty());
    }
    Ok(())
}

fn wait(what: &str, done: impl Fn() -> bool) -> TestResult {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        if Instant::now() > deadline {
            return Err(format!("never saw {what}").into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// Dies with a program nobody can see or stop: a launch still waiting its turn when its chat was
/// closed made that chat a debugger after the close had ended every one there was.
#[test]
fn a_launch_that_crosses_the_close_of_its_chat_leaves_nothing_running() -> TestResult {
    let dir = Scratch::new("yi-debug-crossed")?;
    dir.home()?;
    let (pids, adapter) = (dir.join("pids"), fixture("adapter.py"));
    let act = format!(
        "echo $$ >> '{}'\nexec python3 '{adapter}' act",
        pids.display()
    );
    let root = project(&dir, &act)?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = Reaped(daemon);
    let mut mac = App::join(&socket, &root, None)?;
    let chat = json!({"sessionId": mac.session});
    let mut launch = json!({"do": "launch", "program": "take.py"});
    launch["sessionId"] = chat["sessionId"].clone();
    mac.client.send("launch", "_yi/debug", launch)?;
    mac.client.send("close", "session/close", chat)?;
    while mac.heard()?["id"] != "close" {}

    // Another chat's program, asked for later, has started: the closed one's would have too.
    let mut other = App::join(&socket, &root, None)?;
    other.ask(json!({"do": "launch", "program": "take.py"}))?;
    other.until(|view| view.state.status == DebugStatus::Paused)?;
    wait("one debugger, the open chat's", || {
        let started = std::fs::read_to_string(&pids).unwrap_or_default();
        let left = started
            .lines()
            .filter(|pid| !matches!(alive(pid), Ok(false)));
        left.count() == 1
    })
}

/// Dies with a program left running when the server is killed outright, with no chance to say so:
/// `js-debug`'s server reads no stdin, so nothing would tell it.
#[test]
fn a_killed_server_leaves_no_debugger_and_no_program() -> TestResult {
    let dir = Scratch::new("yi-debug-killed")?;
    let home = dir.home()?;
    let root = project(&dir, "exit 1")?;
    let server = home.join(".yi/debug/js-debug/src");
    std::fs::create_dir_all(&server)?;
    std::fs::write(server.join("dapDebugServer.js"), "")?;
    std::fs::copy(fixture("take.js"), root.join("take.js"))?;
    // The one people started, then the worker under it that holds the debugger.
    for worker in [false, true] {
        // A server that says it listens, starts a program, and reads nothing.
        let pids = dir.join(if worker { "pids-worker" } else { "pids" });
        let node = root.join("node");
        let own = format!(
            "#!/bin/sh\nsleep 600 &\necho $! $$ $(ps -o ppid= -p $PPID) > '{0}.new'\n\
             mv '{0}.new' '{0}'\nwait\n",
            pids.display()
        );
        std::fs::write(&node, own)?;
        std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755))?;
        let (daemon, socket) = spawn_daemon(&dir)?;
        let mut daemon = Reaped(daemon);
        let mut mac = App::join(&socket, &root, None)?;
        mac.ask(json!({"do": "launch", "program": "./node", "args": ["take.js"]}))?;
        wait("the program", || pids.is_file())?;
        let pids = std::fs::read_to_string(&pids)?;
        let [program, debugger, yi] = pids.split_whitespace().collect::<Vec<_>>()[..] else {
            return Err(format!("not three processes: {pids}").into());
        };
        assert!(alive(program)? && alive(debugger)? && alive(yi)?);
        if worker {
            assert_ne!(
                yi,
                daemon.0.id().to_string(),
                "no worker holds the debugger"
            );
            let kill = yi_tools::keyless_command("kill")
                .args(["-9", yi])
                .status()?;
            assert!(kill.success());
        } else {
            daemon.0.kill()?;
            daemon.0.wait()?;
        }
        wait("both gone", || {
            [program, debugger]
                .iter()
                .all(|pid| matches!(alive(pid), Ok(false)))
        })?;
    }
    Ok(())
}
