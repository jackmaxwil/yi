use std::error::Error;
use std::io::{BufRead, BufReader, Lines, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_types::schedule::ScheduleState;

use crate::scratch::Scratch;

use crate::config_option::current_value;
use crate::daemon::{spawn_daemon, spawn_daemon_in, spawn_daemon_with};

type TestResult = Result<(), Box<dyn Error>>;

const WORKERS: usize = 2;
const SESSIONS_PER_WORKER: usize = 2;

pub(crate) struct DaemonClient {
    stream: UnixStream,
    lines: Lines<BufReader<UnixStream>>,
}

impl DaemonClient {
    pub(crate) fn connect(socket: &Path) -> Result<Self, Box<dyn Error>> {
        let stream = UnixStream::connect(socket)?;
        let reader = stream.try_clone()?;
        // A frame that never arrives must fail the test, not hang the suite
        // until CI's own timeout kills it with no evidence.
        reader.set_read_timeout(Some(Duration::from_secs(30)))?;
        Ok(Self {
            stream,
            lines: BufReader::new(reader).lines(),
        })
    }

    pub(crate) fn send(
        &mut self,
        id: &str,
        method: &str,
        params: Value,
    ) -> Result<(), Box<dyn Error>> {
        let frame = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        serde_json::to_writer(&mut self.stream, &frame)?;
        self.stream.write_all(b"\n")?;
        Ok(())
    }

    /// Answers a request the daemon sent, such as a permission ask.
    pub(crate) fn respond(&mut self, id: &Value, result: Value) -> Result<(), Box<dyn Error>> {
        let frame = json!({"jsonrpc": "2.0", "id": id, "result": result});
        serde_json::to_writer(&mut self.stream, &frame)?;
        self.stream.write_all(b"\n")?;
        Ok(())
    }

    /// One line as written, for a frame `json!` cannot build: a key named twice.
    pub(crate) fn send_line(&mut self, line: &str) -> Result<(), Box<dyn Error>> {
        self.stream.write_all(line.as_bytes())?;
        self.stream.write_all(b"\n")?;
        Ok(())
    }

    pub(crate) fn read_until(
        &mut self,
        stop: impl Fn(&Value) -> bool,
    ) -> Result<Vec<Value>, Box<dyn Error>> {
        let lines = self.raw_until(stop)?;
        let frames = lines.iter().map(|line| serde_json::from_str(line));
        Ok(frames.collect::<Result<_, _>>()?)
    }

    /// The lines as the daemon wrote them, up to and including the one `stop` matches.
    fn raw_until(&mut self, stop: impl Fn(&Value) -> bool) -> Result<Vec<String>, Box<dyn Error>> {
        let mut seen = Vec::new();
        for line in self.lines.by_ref() {
            let line = line?;
            let done = stop(&serde_json::from_str(&line)?);
            seen.push(line);
            if done {
                return Ok(seen);
            }
        }
        Err(format!("stream ended before the expected frame; saw {seen:?}").into())
    }

    pub(crate) fn request(
        &mut self,
        id: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, Box<dyn Error>> {
        let frame = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        serde_json::to_writer(&mut self.stream, &frame)?;
        self.stream.write_all(b"\n")?;
        for line in self.lines.by_ref() {
            let frame: Value = serde_json::from_str(&line?)?;
            if frame["id"] == id {
                return Ok(frame);
            }
        }
        Err("stream ended before the response".into())
    }

    /// Every frame up to and including a response, so a notification the worker sent before
    /// answering is part of the evidence rather than something the reader skipped.
    fn request_with_notifications(
        &mut self,
        id: &str,
        method: &str,
        params: Value,
    ) -> Result<Vec<Value>, Box<dyn Error>> {
        let frame = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        serde_json::to_writer(&mut self.stream, &frame)?;
        self.stream.write_all(b"\n")?;
        self.read_until(|frame| frame["id"] == id)
    }
}

/// A root session's jobs live in `<sessions>/schedules/<session id>/`, so each
/// armed session has its own ledger that outlives the worker's pid.
fn ledger_dirs(sessions: &Path) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let schedules = sessions.join("schedules");
    let mut dirs = Vec::new();
    if !schedules.is_dir() {
        return Ok(dirs);
    }
    for entry in std::fs::read_dir(schedules)? {
        dirs.push(entry?.path());
    }
    Ok(dirs)
}

fn ledger_path(dir: &Path) -> PathBuf {
    dir.join("scheduled-jobs.json")
}

/// `runCount` is always serialized, so a text match passes on a job that never fired.
fn dispatched(dir: &Path) -> bool {
    std::fs::read_to_string(ledger_path(dir))
        .ok()
        .and_then(|text| serde_json::from_str::<ScheduleState>(&text).ok())
        .is_some_and(|state| {
            !state.dispatches.is_empty() || state.jobs.iter().any(|job| job.run_count >= 1)
        })
}

fn any_heartbeat_dispatched(sessions: &Path) -> Result<bool, Box<dyn Error>> {
    Ok(ledger_dirs(sessions)?.iter().any(|dir| dispatched(dir)))
}

pub(crate) fn wait_until(
    deadline: Instant,
    mut check: impl FnMut() -> Result<bool, Box<dyn Error>>,
) -> TestResult {
    loop {
        if check()? {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err("deadline elapsed before the daemon reached the expected state".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn session_id_from(new: &Value) -> Result<String, Box<dyn Error>> {
    new["result"]["sessionId"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("no sessionId in {new}").into())
}

fn arm_heartbeat(client: &mut DaemonClient, id: &str, session_id: &str) -> TestResult {
    let heartbeat = client.request(
        id,
        "_yi/heartbeat",
        json!({
            "sessionId": session_id,
            "command": "--every 10s check on the build",
        }),
    )?;
    if heartbeat["result"]["text"]
        .as_str()
        .is_some_and(|text| !text.is_empty())
    {
        Ok(())
    } else {
        Err(format!("the heartbeat surface must acknowledge: {heartbeat}").into())
    }
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn reconnect_keeps_heartbeats() -> TestResult {
    let dir = Scratch::new("yi-serve")?;
    let (mut daemon, socket) = spawn_daemon(&dir)?;

    let outcome = (|| -> TestResult {
        let mut client = DaemonClient::connect(&socket)?;
        let init = client.request("1", "initialize", json!({"protocolVersion": 2}))?;
        assert_eq!(init["result"]["protocolVersion"], 2);

        let new = client.request(
            "2",
            "session/new",
            json!({"cwd": dir.display().to_string()}),
        )?;
        let session_id = session_id_from(&new)?;
        arm_heartbeat(&mut client, "3", &session_id)?;
        drop(client);

        wait_until(Instant::now() + Duration::from_secs(20), || {
            any_heartbeat_dispatched(&dir.join("sessions"))
        })?;

        let mut reconnected = DaemonClient::connect(&socket)?;
        reconnected.request("1", "initialize", json!({"protocolVersion": 2}))?;
        let list = reconnected.request("2", "session/list", json!({}))?;
        assert!(
            list["result"]["sessions"]
                .as_array()
                .is_some_and(|sessions| {
                    sessions
                        .iter()
                        .any(|entry| entry["sessionId"] == session_id.as_str())
                }),
            "the supervisor must still know the session after reconnect: {list}"
        );
        let resume = reconnected.request(
            "3",
            "session/resume",
            json!({"sessionId": session_id, "cwd": dir.display().to_string()}),
        )?;
        assert!(
            resume["result"]["configOptions"].is_array()
                && resume["result"].get("sessionId").is_none(),
            "resume must route to the surviving worker and answer in the v2 shape: {resume}"
        );
        Ok(())
    })();

    let _cleanup = daemon.kill();
    let _reaped = daemon.wait();
    outcome
}

pub(crate) fn new_session(
    client: &mut DaemonClient,
    id: &str,
    root: &std::path::Path,
) -> Result<String, Box<dyn Error>> {
    let new = client.request(
        id,
        "session/new",
        json!({"cwd": root.display().to_string()}),
    )?;
    session_id_from(&new)
}
/// A dynamic provider's model list must not hold the worker's request loop: the new session and
/// the session list answer while that lookup is still in flight.
/// Dies with a phone's New chat unable to show the host's folders: it has no session yet, so a
/// session-scoped read cannot list them, and a daemon that routes `_yi/folders` to a worker fails.
#[test]
fn a_client_with_no_session_lists_the_hosts_home_and_any_folder_by_path() -> TestResult {
    let dir = Scratch::new("yi-folders")?;
    let home = dir.home()?;
    for folder in ["src/b", "src/A", "src/.git", "src/Écoles"] {
        std::fs::create_dir_all(home.join(folder))?;
    }
    std::fs::write(home.join("src/notes.txt"), "a file is not a folder")?;
    let (daemon, socket) = spawn_daemon_with(&dir, &home, &[])?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let homed = client.request("h", "_yi/folders", json!({}))?;
    assert_eq!(
        homed["result"]["path"],
        home.display().to_string(),
        "{homed}"
    );
    let names = homed["result"]["folders"].as_array().ok_or("no folders")?;
    assert!(names.contains(&json!("src")), "{homed}");
    let src = home.join("src").display().to_string();
    let listed = client.request("s", "_yi/folders", json!({"path": src}))?;
    assert_eq!(
        listed["result"]["folders"],
        json!(["A", "b", "Écoles"]),
        "{listed}"
    );
    let relative = client.request("r", "_yi/folders", json!({"path": "src"}))?;
    assert_eq!(
        relative["error"]["message"], "src: a folder is named by its absolute path",
        "{relative}"
    );
    Ok(())
}

#[test]
fn a_hanging_model_list_does_not_hold_up_session_new_or_list() -> TestResult {
    let dir = Scratch::new("yi-startup-discovery")?;
    let home = dir.home()?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let (seen_tx, seen_rx) = std::sync::mpsc::channel::<()>();
    let server = crate::threads::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let request = crate::loopback::read_request(&mut reader);
        assert!(request.starts_with("GET /v1/models "), "{request}");
        seen_tx.send(()).unwrap();
        release_rx.recv().unwrap();
        let body = r#"{"data":[{"id":"m1","object":"model","limit":{"context":64000,"output":16000},"reasoning":true,"capabilities":{"image_input":true}}]}"#;
        stream
            .write_all(crate::loopback::reply("200 OK", "application/json", body).as_bytes())
            .unwrap();
    });
    let provider = json!({"baseUrl": format!("http://127.0.0.1:{port}/v1"),
        "apiKey": "slow", "models": []});
    std::fs::write(
        home.join(".yi/config.json"),
        json!({"kernel": {"prewarm": false}, "model": "slow/m1",
            "providers": {"slow": provider}})
        .to_string(),
    )?;
    let (daemon, socket) = spawn_daemon_with(&dir, &home, &[])?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut client = DaemonClient::connect(&socket)?;
    client
        .stream
        .set_read_timeout(Some(Duration::from_secs(5)))?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let new = client.request(
        "n",
        "session/new",
        json!({"cwd": root.display().to_string()}),
    )?;
    let session = session_id_from(&new)?;
    assert!(new["result"].get("configOptions").is_none(), "{new}");
    seen_rx.recv_timeout(Duration::from_secs(5))?;
    let listed = client.request(
        "l",
        "session/list",
        json!({"cwd": root.display().to_string()}),
    )?;
    assert!(
        listed["result"]["sessions"]
            .as_array()
            .is_some_and(|sessions| sessions.iter().any(|row| row["sessionId"] == session)),
        "{listed}"
    );
    release_tx.send(())?;
    let frames = client.read_until(|frame| {
        frame["params"]["sessionId"] == session
            && frame["params"]["update"]["sessionUpdate"] == "_yi/config"
    })?;
    assert!(
        frames
            .last()
            .is_some_and(|frame| frame["params"]["update"]["configOptions"]
                .as_array()
                .is_some_and(|options| options
                    .iter()
                    .any(|option| option["currentValue"] == "slow/m1"))),
        "{frames:?}"
    );
    server.join().unwrap();
    Ok(())
}

/// A user who edits `model` or `permissions.mode` and opens a new root must get the edit, not
/// the values the daemon read at its own start; only a flag on the daemon's own command line wins.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_config_edit_reaches_the_next_roots_worker_without_a_daemon_restart() -> TestResult {
    let dir = Scratch::new("yi-serve-config-edit")?;
    let edited = "openrouter/anthropic/claude-opus-5";
    let settings = |new: &Value| (current_value(new, "model"), current_value(new, "mode"));
    let expect = |model: &str, mode: &str| (Some(model.to_owned()), Some(mode.to_owned()));
    let runs: [(&str, &[&str], [&str; 2]); 2] = [
        ("free", &[], ["auto", "yolo"]),
        ("pinned", &["--confirm"], ["ask", "ask"]),
    ];
    for (name, flags, modes) in runs {
        let run = dir.join(name);
        let (alpha, beta, home) = (run.join("alpha"), run.join("beta"), run.join("home"));
        for path in [&alpha, &beta, &home.join(".yi")] {
            std::fs::create_dir_all(path)?;
        }
        let config = home.join(".yi/config.json");
        std::fs::write(&config, json!({"model": "faux/faux-1"}).to_string())?;
        let (mut daemon, socket) = spawn_daemon_with(&run, &home, flags)?;
        let outcome = (|| -> Result<[Value; 2], Box<dyn Error>> {
            let mut client = DaemonClient::connect(&socket)?;
            client.request("1", "initialize", json!({"protocolVersion": 2}))?;
            let cwd = |root: &Path| json!({"cwd": root.display().to_string()});
            let before = client.request("2", "session/new", cwd(&alpha))?;
            let text = json!({"model": edited, "permissions": {"mode": "yolo"}});
            std::fs::write(&config, text.to_string())?;
            Ok([before, client.request("3", "session/new", cwd(&beta))?])
        })();
        let _cleanup = daemon.kill();
        let _reaped = daemon.wait();
        let [before, after] = outcome?;
        assert_eq!(settings(&before), expect("faux/faux-1", modes[0]), "{name}");
        assert_eq!(
            settings(&after),
            expect(edited, modes[1]),
            "{name}: a new root's worker reads the edited config unless a daemon flag pinned it"
        );
    }
    Ok(())
}

/// Two roots must each end up with a scheduler that keeps firing detached: one
/// worker serving both collapses the two dispatch records into one, which is
/// what a single-worker regression looks like from outside.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn two_roots_run_two_workers_that_keep_their_own_schedules() -> TestResult {
    let dir = Scratch::new("yi-serve-roots")?;
    let alpha = dir.join("alpha");
    let beta = dir.join("beta");
    std::fs::create_dir_all(&alpha)?;
    std::fs::create_dir_all(&beta)?;
    let (mut daemon, socket) = spawn_daemon(&dir)?;

    let outcome = (|| -> TestResult {
        let mut client = DaemonClient::connect(&socket)?;
        client.request("1", "initialize", json!({"protocolVersion": 2}))?;
        let first = new_session(&mut client, "2", &alpha)?;
        let second = new_session(&mut client, "3", &beta)?;
        assert_ne!(first, second, "each root gets its own session");

        for (id, session) in [("4", &first), ("5", &second)] {
            client.send(
                id,
                "session/prompt",
                json!({"sessionId": session, "prompt": [{"type": "text", "text": "sanity"}]}),
            )?;
            let frames = client.read_until(|frame| {
                frame["params"]["sessionId"] == session.as_str()
                    && frame["params"]["update"]["sessionUpdate"] == "state_update"
                    && frame["params"]["update"]["state"] == "idle"
            })?;
            let text: String = frames
                .iter()
                .filter(|frame| frame["params"]["update"]["sessionUpdate"] == "agent_message_chunk")
                .filter_map(|frame| frame["params"]["update"]["content"]["text"].as_str())
                .collect();
            assert!(
                text.contains("faux:"),
                "the turn in root {session} must stream back through the supervisor: {text:?}"
            );
            client.request(
                id,
                "_yi/heartbeat",
                json!({"sessionId": session, "command": "--every 10s check on the build"}),
            )?;
        }
        drop(client);

        // Both schedulers must keep firing with nobody attached, which is the
        // whole point of a worker that outlives its client.
        std::thread::sleep(Duration::from_secs(13));
        let fired = ledger_dirs(&dir.join("sessions"))?
            .iter()
            .filter(|ledger| dispatched(ledger))
            .count();
        assert_eq!(
            fired, 2,
            "both roots must have dispatched while no client was attached"
        );

        let mut reconnected = DaemonClient::connect(&socket)?;
        reconnected.request("1", "initialize", json!({"protocolVersion": 2}))?;
        let list = reconnected.request("2", "session/list", json!({}))?;
        let listed = list["result"]["sessions"]
            .as_array()
            .ok_or("sessions must be an array")?;
        for session in [&first, &second] {
            let entry = listed
                .iter()
                .find(|entry| entry["sessionId"] == session.as_str())
                .ok_or_else(|| format!("the supervisor must still know {session}: {list}"))?;
            assert_eq!(
                entry["title"], "sanity",
                "the ledger names a session from its first prompt: {entry}"
            );
            let resume =
                reconnected.request("3", "session/resume", json!({"sessionId": session}))?;
            assert!(
                resume["result"]["configOptions"].is_array()
                    && resume["result"].get("sessionId").is_none(),
                "resume must route to the surviving worker and answer in the v2 shape: {resume}"
            );
        }
        Ok(())
    })();

    let _cleanup = daemon.kill();
    let _reaped = daemon.wait();
    outcome
}

/// Two roots spawn two workers. Each ACP session keeps its heartbeat in its
/// own `schedules/<session id>/` ledger, which its worker's timer drives.
/// The failure is a sibling worker whose jobs never run, a torn
/// `scheduled-jobs.json`, or the second session cancelling the first.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn workers_do_not_lose_heartbeats_or_tear_the_job_ledger() -> TestResult {
    let dir = Scratch::new("yi-serve-g2")?;
    let (mut daemon, socket) = spawn_daemon(&dir)?;

    let outcome = (|| -> TestResult {
        let mut client = DaemonClient::connect(&socket)?;
        client.request("init", "initialize", json!({"protocolVersion": 2}))?;

        let mut armed = Vec::new();
        let mut req = 0u32;
        for worker in 0..WORKERS {
            let cwd = dir.join(format!("root-{worker}"));
            std::fs::create_dir_all(&cwd)?;
            for _ in 0..SESSIONS_PER_WORKER {
                req = req.saturating_add(1);
                let new = client.request(
                    &format!("new-{req}"),
                    "session/new",
                    json!({"cwd": cwd.display().to_string()}),
                )?;
                let session_id = session_id_from(&new)?;
                req = req.saturating_add(1);
                arm_heartbeat(&mut client, &format!("hb-{req}"), &session_id)?;
                armed.push((session_id, cwd.display().to_string()));
            }
        }
        drop(client);

        let sessions = dir.join("sessions");
        if let Err(error) = wait_until(Instant::now() + Duration::from_secs(25), || {
            ledgers_are_intact(&sessions)
        }) {
            return Err(format!("{error}\n{}", ledger_dump(&sessions)?).into());
        }

        let mut reconnected = DaemonClient::connect(&socket)?;
        reconnected.request("1", "initialize", json!({"protocolVersion": 2}))?;
        let list = reconnected.request("2", "session/list", json!({}))?;
        let listed = list["result"]["sessions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for (session_id, cwd) in &armed {
            assert!(
                listed
                    .iter()
                    .any(|entry| entry["sessionId"] == session_id.as_str()),
                "every armed session must survive reconnect: missing {session_id} in {list}"
            );
            let resume = reconnected.request(
                session_id,
                "session/resume",
                json!({"sessionId": session_id, "cwd": cwd}),
            )?;
            assert!(
                resume["result"]["configOptions"].is_array()
                    && resume["result"].get("sessionId").is_none(),
                "resume must route to the surviving worker and answer in the v2 shape: {resume}"
            );
        }
        Ok(())
    })();

    let _cleanup = daemon.kill();
    let _reaped = daemon.wait();
    outcome
}

fn ledger_dump(sessions: &Path) -> Result<String, Box<dyn Error>> {
    let dirs = ledger_dirs(sessions)?;
    let mut out = format!("ledgers: {}\n", dirs.len());
    for dir in dirs {
        let path = ledger_path(&dir);
        let body = std::fs::read_to_string(&path).unwrap_or_else(|error| format!("read: {error}"));
        out.push_str(&format!("{}:\n{body}\n", path.display()));
    }
    Ok(out)
}

fn ledgers_are_intact(sessions: &Path) -> Result<bool, Box<dyn Error>> {
    let dirs = ledger_dirs(sessions)?;
    if dirs.len() != WORKERS * SESSIONS_PER_WORKER {
        return Ok(false);
    }
    for dir in dirs {
        let text = match std::fs::read_to_string(ledger_path(&dir)) {
            Ok(text) => text,
            Err(_) => return Ok(false),
        };
        let state: ScheduleState = match serde_json::from_str(&text) {
            Ok(state) => state,
            Err(_) => return Ok(false),
        };
        if !state.dispatches.is_empty() {
            return Ok(false);
        }
        let owner = dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        let ran: Vec<_> = state.jobs.iter().filter(|job| job.run_count >= 1).collect();
        if ran.len() != 1
            || ran
                .iter()
                .any(|job| Some(&job.session_id) != owner.as_ref())
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// One session, two attached clients: both must receive the same update
/// stream. A single attached-pointer regression sends the fan-out to only
/// the last resumer.
#[test]
fn two_clients_both_stream_one_session() -> TestResult {
    let dir = Scratch::new("yi-fanout")?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let (mut daemon, socket) = spawn_daemon(&dir)?;

    let outcome = (|| -> TestResult {
        let full = std::fs::File::create(socket.with_extension("worker.log"))?;
        full.set_len(16 * 1024 * 1024 + 1)?;
        let mut first = DaemonClient::connect(&socket)?;
        first.request("i1", "initialize", json!({"protocolVersion": 2}))?;
        let session_id = new_session(&mut first, "n1", &root)?;

        let mut second = DaemonClient::connect(&socket)?;
        second.request("i2", "initialize", json!({"protocolVersion": 2}))?;
        second.request(
            "r2",
            "session/resume",
            json!({"sessionId": session_id, "cwd": root.display().to_string(), "replayFrom": 0}),
        )?;

        first.send(
            "p1",
            "session/prompt",
            json!({"sessionId": session_id,
                "prompt": [{"type": "text", "text": "fan this out"}]}),
        )?;

        let is_chunk = |frame: &Value| {
            frame["method"] == "session/update"
                && frame["params"]["update"]["sessionUpdate"] == "agent_message_chunk"
        };
        first.read_until(is_chunk)?;
        second.read_until(is_chunk)?;
        use std::os::unix::fs::PermissionsExt;
        let log = std::fs::metadata(socket.with_extension("worker.log"))?;
        assert!(log.len() < 1024 * 1024, "a full log is still appended to");
        assert!(socket.with_extension("worker.log.1").is_file());
        assert_eq!(
            log.permissions().mode() & 0o777,
            0o600,
            "worker stderr, which carries kernel and tool output, is owner-only"
        );
        Ok(())
    })();

    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome
}

fn mode_of(new: &Value) -> Option<&str> {
    new["result"]["configOptions"]
        .as_array()?
        .iter()
        .find(|option| option["configId"] == "mode")?["currentValue"]
        .as_str()
}

/// A default the settings page saves reaches the worker's next session with no restart (the
/// worker read the file once at its own start), and a refused one leaves the file as it was.
#[test]
fn a_saved_default_reaches_the_next_session_and_a_refused_one_writes_nothing() -> TestResult {
    let dir = Scratch::new("yi-settings-save")?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let (mut daemon, socket) = spawn_daemon(&dir)?;
    let config = dir.join("home/.yi/config.json");
    let outcome = (|| -> TestResult {
        let mut client = DaemonClient::connect(&socket)?;
        client.request("i1", "initialize", json!({"protocolVersion": 2}))?;
        let cwd = json!({"cwd": root.display().to_string()});
        let first = client.request("n1", "session/new", cwd.clone())?;
        assert_eq!(mode_of(&first), Some("auto"), "{first}");
        let saved = client.request(
            "s1",
            "_yi/set_default",
            json!({"id": "permissions.mode", "value": "ask"}),
        )?;
        let row = saved["result"]["rows"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["id"] == "permissions.mode"));
        assert_eq!(row.map(|row| &row["value"]), Some(&json!("ask")), "{saved}");
        let second = client.request("n2", "session/new", cwd)?;
        let built = session_id_from(&second)?;
        // The new-session reply reads the defaults; the session that was built reports its own
        // options in a `_yi/config` update once it exists.
        let frames = client.read_until(|frame| {
            frame["params"]["sessionId"] == built.as_str()
                && frame["params"]["update"]["sessionUpdate"] == "_yi/config"
        })?;
        let echoed = frames.last().ok_or("no config update")?;
        let mode = echoed["params"]["update"]["configOptions"]
            .as_array()
            .and_then(|options| options.iter().find(|option| option["configId"] == "mode"))
            .and_then(|option| option["currentValue"].as_str());
        assert_eq!(mode, Some("ask"), "{echoed}");
        let before = std::fs::read(&config)?;
        let refused = client.request(
            "s2",
            "_yi/set_default",
            json!({"id": "rlm.maxDepth", "value": 9}),
        )?;
        assert_eq!(
            refused["error"]["message"], "rlm.maxDepth takes at most 3",
            "{refused}"
        );
        assert_eq!(
            std::fs::read(&config)?,
            before,
            "a refused save touched the file"
        );
        Ok(())
    })();
    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome
}

/// Dies with `request timed out: Settings(..)`: a settings read that asks a provider which
/// accepts and never answers holds its reply past the console's 10 s deadline.
#[test]
fn a_settings_read_never_waits_on_a_provider() -> TestResult {
    let dir = Scratch::new("yi-settings-silent")?;
    let silent = std::net::TcpListener::bind("127.0.0.1:0")?;
    let base = format!("http://{}/v1", silent.local_addr()?);
    let home = dir.join("home");
    std::fs::create_dir_all(home.join(".yi"))?;
    let config = json!({"providers": {"slowpoke": {"baseUrl": base, "apiKey": "test"}}});
    std::fs::write(home.join(".yi/config.json"), config.to_string())?;
    let (daemon, socket) = spawn_daemon_with(&dir, &home, &[])?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i1", "initialize", json!({"protocolVersion": 2}))?;
    let asked = std::time::Instant::now();
    let read = client.request("s1", "_yi/settings", json!({}))?;
    let took = asked.elapsed();
    assert!(took < std::time::Duration::from_secs(5), "took {took:?}");
    assert_eq!(read["result"]["asking"], json!(["slowpoke"]), "{read}");
    Ok(())
}

#[test]
fn daemon_login_paste_writes_store() -> TestResult {
    let dir = Scratch::new("yi-login-socket")?;
    let home = dir.home()?;
    let (daemon, socket) = spawn_daemon_in(&dir, &home)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i1", "initialize", json!({"protocolVersion": 2}))?;

    let key = "exa-socket-paste-key";
    let answer = client.request("l1", "_yi/login", json!({"id": "exa", "key": key}))?;
    let rows = answer["result"]["rows"]
        .as_array()
        .ok_or("login returned no rows")?;
    let row = rows
        .iter()
        .find(|row| row["kind"] == "provider" && row["id"] == "exa")
        .ok_or("no exa row")?;
    assert_eq!(row["source"], "login store");
    assert!(
        !answer.to_string().contains(key),
        "login answer exposed the key"
    );
    let path = home.join(".yi/providers/tokens/exa.json");
    let saved: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    assert_eq!(saved["kind"], "key");
    assert_eq!(saved["access"], key);

    for (id, params, why) in [
        ("l2", json!({"key": key}), "a login names id"),
        ("l3", json!({"id": "exa"}), "a login names key"),
    ] {
        let refused = client.request(id, "_yi/login", params)?;
        assert_eq!(refused["error"]["code"], -32602, "{refused}");
        assert_eq!(refused["error"]["message"], why, "{refused}");
    }
    let unchanged: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    assert_eq!(unchanged["access"], key);
    Ok(())
}

/// Saves sent in a burst land in the order they were sent, so the file holds the newest press.
#[test]
fn saved_defaults_land_in_the_order_they_were_sent() -> TestResult {
    let dir = Scratch::new("yi-settings-order")?;
    let (mut daemon, socket) = spawn_daemon(&dir)?;
    let config = dir.join("home/.yi/config.json");
    let outcome = (|| -> TestResult {
        let mut client = DaemonClient::connect(&socket)?;
        client.request("i1", "initialize", json!({"protocolVersion": 2}))?;
        let value = |round: u32| {
            if round.is_multiple_of(2) {
                "hidden"
            } else {
                "full"
            }
        };
        for round in 0..40 {
            let params = json!({"id": "console.sidebar", "value": value(round)});
            client.send(&format!("s{round}"), "_yi/set_default", params)?;
        }
        let mut last = client.read_until(|frame| frame["id"] == "s39")?;
        for (round, answer) in
            (0..40).zip(last.drain(..).filter(|f| f["result"]["rows"].is_array()))
        {
            let rows = answer["result"]["rows"].as_array().ok_or("no rows")?;
            let row = rows.iter().find(|row| row["id"] == "console.sidebar");
            assert_eq!(
                (&answer["id"], row.map(|row| &row["value"])),
                (&json!(format!("s{round}")), Some(&json!(value(round)))),
                "an answer read another save's state"
            );
        }
        let saved: Value = std::fs::read_to_string(&config)?.parse()?;
        assert_eq!(saved["console"]["sidebar"], "full", "{saved}");
        Ok(())
    })();
    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome
}

/// The project order the console saves reaches config.json as a list, in the order sent, and a
/// later save replaces it whole rather than appending.
#[test]
fn a_saved_project_order_lands_in_config_json_as_a_list() -> TestResult {
    let dir = Scratch::new("yi-project-order")?;
    let (mut daemon, socket) = spawn_daemon(&dir)?;
    let config = dir.join("home/.yi/config.json");
    let outcome = (|| -> TestResult {
        let mut client = DaemonClient::connect(&socket)?;
        client.request("i1", "initialize", json!({"protocolVersion": 2}))?;
        for (id, order) in [
            ("p1", json!(["/work/a", "/work/b"])),
            ("p2", json!(["/work/b", "/work/a"])),
        ] {
            client.send(
                id,
                "_yi/set_default",
                json!({"id": "console.projectOrder", "value": order}),
            )?;
            client.read_until(|frame| frame["id"] == id)?;
        }
        let saved: Value = std::fs::read_to_string(&config)?.parse()?;
        assert_eq!(
            saved["console"]["projectOrder"],
            json!(["/work/b", "/work/a"]),
            "{saved}"
        );
        Ok(())
    })();
    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome
}

/// A client that leaves mid-turn is owed one unseen mark for the idle it missed, not one
/// per streamed event, and the client that comes back gets the branch verbatim.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_returning_client_sees_one_unseen_and_the_branch_verbatim() -> TestResult {
    let dir = Scratch::new("yi-serve-replay")?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);

    (|| -> TestResult {
        let mut first = DaemonClient::connect(&socket)?;
        first.request("1", "initialize", json!({"protocolVersion": 2}))?;
        let session_id = new_session(&mut first, "2", &dir)?;
        first.send(
            "3",
            "session/prompt",
            json!({"sessionId": session_id, "prompt": [{"type": "text", "text": "fan this out"}]}),
        )?;
        drop(first);

        let mut second = DaemonClient::connect(&socket)?;
        second.request("1", "initialize", json!({"protocolVersion": 2}))?;
        let entry = wait_until(Instant::now() + Duration::from_secs(20), || {
            let list = second.request("2", "session/list", json!({}))?;
            Ok(list["result"]["sessions"]
                .as_array()
                .and_then(|rows| {
                    rows.iter()
                        .find(|row| row["sessionId"] == session_id.as_str())
                        .filter(|row| row["_meta"]["yi"]["lastState"] == "idle")
                        .cloned()
                })
                .is_some())
        })
        .and_then(|()| second.request("2", "session/list", json!({})))?;
        let row = entry["result"]["sessions"]
            .as_array()
            .and_then(|rows| {
                rows.iter()
                    .find(|row| row["sessionId"] == session_id.as_str())
                    .cloned()
            })
            .ok_or("the session row")?;
        // Running then idle both happened unattended; the event stream between them is
        // dozens of frames and must not count.
        assert!(
            row["_meta"]["yi"]["unseen"]
                .as_u64()
                .is_some_and(|n| (1..=2).contains(&n)),
            "the missed transitions, not the event stream: {row}"
        );
        assert_eq!(
            row["title"], "fan this out",
            "the ledger names the session: {row}"
        );

        second.send(
            "3",
            "session/resume",
            json!({"sessionId": session_id, "cwd": dir.display().to_string(), "replayFrom": 0}),
        )?;
        let frames = second.read_until(|frame| frame["id"] == "3")?;
        let replays: Vec<&Value> = frames
            .iter()
            .filter(|frame| frame["params"]["update"]["sessionUpdate"] == "_yi/replay")
            .collect();
        assert_eq!(
            replays.len(),
            1,
            "one replay chunk before the response: {frames:?}"
        );
        let entries: Vec<yi_types::entry::Entry> =
            serde_json::from_value(replays[0]["params"]["update"]["entries"].clone())?;
        assert!(
            entries.len() >= 2,
            "user and assistant entries: {entries:?}"
        );
        let response = frames.last().ok_or("no response")?;
        assert_eq!(response["result"]["_meta"]["yi"]["name"], "fan this out");
        Ok(())
    })()
}

pub(crate) fn listed_row(
    client: &mut DaemonClient,
    session_id: &str,
) -> Result<Option<Value>, Box<dyn Error>> {
    let list = client.request("2", "session/list", json!({}))?;
    Ok(list["result"]["sessions"].as_array().and_then(|rows| {
        rows.iter()
            .find(|row| row["sessionId"] == session_id)
            .cloned()
    }))
}

/// The ledger outlives the daemon: a session prompted before a shutdown is listed by the
/// next daemon on the same socket with its name, root and unseen count, and idle.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn the_ledger_survives_a_daemon_restart() -> TestResult {
    let dir = Scratch::new("yi-serve-ledger")?;
    let (mut daemon, socket) = spawn_daemon(&dir)?;
    let outcome = (|| -> TestResult {
        let mut first = DaemonClient::connect(&socket)?;
        first.request("1", "initialize", json!({"protocolVersion": 2}))?;
        let session_id = new_session(&mut first, "2", &dir)?;
        first.send(
            "3",
            "session/prompt",
            json!({"sessionId": session_id, "prompt": [{"type": "text", "text": "keep me"}]}),
        )?;
        drop(first);
        let mut second = DaemonClient::connect(&socket)?;
        second.request("1", "initialize", json!({"protocolVersion": 2}))?;
        wait_until(Instant::now() + Duration::from_secs(20), || {
            Ok(listed_row(&mut second, &session_id)?
                .is_some_and(|row| row["_meta"]["yi"]["lastState"] == "idle"))
        })?;
        second.request("s", "_yi/shutdown", json!({}))?;
        wait_until(Instant::now() + Duration::from_secs(5), || {
            Ok(!socket.exists())
        })?;
        let _ = daemon.wait();

        let (restarted, socket) = spawn_daemon(&dir)?;
        daemon = restarted;
        let mut third = DaemonClient::connect(&socket)?;
        third.request("1", "initialize", json!({"protocolVersion": 2}))?;
        let row = listed_row(&mut third, &session_id)?
            .ok_or("the restarted daemon must list the session")?;
        assert_eq!(row["title"], "keep me", "the name survives: {row}");
        assert_eq!(
            row["cwd"],
            dir.display().to_string(),
            "the root survives: {row}"
        );
        assert_eq!(
            row["_meta"]["yi"]["lastState"], "idle",
            "no worker outlived the daemon: {row}"
        );
        assert!(
            row["_meta"]["yi"]["unseen"]
                .as_u64()
                .is_some_and(|n| n >= 1),
            "the unseen turn survives: {row}"
        );
        Ok(())
    })();
    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome
}

/// A pin answers its time, is listed, survives a daemon restart, and an unpin clears it.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_pin_survives_a_daemon_restart() -> TestResult {
    let dir = Scratch::new("yi-serve-pin")?;
    let (mut daemon, socket) = spawn_daemon(&dir)?;
    let outcome = (|| -> TestResult {
        let mut first = DaemonClient::connect(&socket)?;
        first.request("1", "initialize", json!({"protocolVersion": 2}))?;
        let session_id = new_session(&mut first, "2", &dir)?;
        let pin = |client: &mut DaemonClient, pinned: bool| {
            let params = json!({"sessionId": session_id, "pinned": pinned});
            client.request("p", "_yi/pin", params)
        };
        let pinned = pin(&mut first, true)?;
        let at = pinned["result"]["pinnedMs"].clone();
        assert!(at.is_u64(), "the pin answers its time: {pinned}");
        let listed = listed_row(&mut first, &session_id)?.ok_or("the session is listed")?;
        assert_eq!(listed["_meta"]["yi"]["pinnedMs"], at, "{listed}");
        first.request("s", "_yi/shutdown", json!({}))?;
        wait_until(Instant::now() + Duration::from_secs(5), || {
            Ok(!socket.exists())
        })?;
        let _ = daemon.wait();

        let (restarted, socket) = spawn_daemon(&dir)?;
        daemon = restarted;
        let mut second = DaemonClient::connect(&socket)?;
        second.request("1", "initialize", json!({"protocolVersion": 2}))?;
        let row = listed_row(&mut second, &session_id)?
            .ok_or("the restarted daemon must list the session")?;
        assert_eq!(
            row["_meta"]["yi"]["pinnedMs"], at,
            "the pin survives: {row}"
        );
        pin(&mut second, false)?;
        let row = listed_row(&mut second, &session_id)?.ok_or("still listed")?;
        assert!(row["_meta"]["yi"]["pinnedMs"].is_null(), "unpinned: {row}");
        Ok(())
    })();
    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome
}

/// `/pin` as a slash line flips the pin the daemon lists, and with a `cwd` pins a session the
/// daemon never served, which is how the solo terminal pins.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn slash_pin_flips_a_pin_even_for_a_session_the_daemon_never_served() -> TestResult {
    let dir = Scratch::new("yi-serve-slash-pin")?;
    let (mut daemon, socket) = spawn_daemon(&dir)?;
    let outcome = (|| -> TestResult {
        let mut client = DaemonClient::connect(&socket)?;
        client.request("1", "initialize", json!({"protocolVersion": 2}))?;
        let solo = "01a25c8d-ca02-7465-a860-1df04253cef9";
        let cwd = dir.display().to_string();
        let mut seen = Vec::new();
        for id in ["p1", "p2"] {
            let params = json!({"sessionId": solo, "cwd": cwd, "line": "pin"});
            let said = client.request(id, "_yi/slash", params)?;
            let text = said["result"]["text"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let row = listed_row(&mut client, solo)?.ok_or("the pinned session is listed")?;
            seen.push((text, row["_meta"]["yi"]["pinnedMs"].is_u64()));
        }
        let texts: Vec<(&str, bool)> = seen.iter().map(|(t, p)| (t.as_str(), *p)).collect();
        assert_eq!(
            texts,
            [
                ("pinned: this session heads every session list", true),
                ("unpinned", false)
            ]
        );
        Ok(())
    })();
    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome
}

/// A worker that dies takes its unpinned rows with it and leaves the pinned one listed, so a
/// later `_yi/seen` persists the ledger with the pin still in it.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_pin_survives_its_worker_dying() -> TestResult {
    let dir = Scratch::new("yi-serve-pin-kill")?;
    let (mut daemon, socket) = spawn_daemon(&dir)?;
    let outcome = (|| -> TestResult {
        let mut client = DaemonClient::connect(&socket)?;
        client.request("1", "initialize", json!({"protocolVersion": 2}))?;
        let pinned_id = new_session(&mut client, "2", &dir)?;
        let loose_id = new_session(&mut client, "3", &dir)?;
        let params = json!({"sessionId": pinned_id, "pinned": true});
        let at = client.request("p", "_yi/pin", params)?["result"]["pinnedMs"].clone();
        assert!(at.is_u64(), "the pin answers its time");
        for pid in worker_pids(&dir)? {
            kill(&["-9", &pid])?;
        }
        wait_until(Instant::now() + Duration::from_secs(10), || {
            Ok(listed_row(&mut client, &loose_id)?.is_none())
        })?;
        client.request("s", "_yi/seen", json!({"sessionId": pinned_id}))?;
        let row = listed_row(&mut client, &pinned_id)?.ok_or("the pinned row must stay listed")?;
        assert_eq!(
            row["_meta"]["yi"]["pinnedMs"], at,
            "the pin survives: {row}"
        );
        Ok(())
    })();
    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome
}

/// `_yi/shutdown` answers, then the daemon exits, its socket goes, and its worker dies
/// with it — the console's double ctrl+c must leave no orphan behind.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn shutdown_stops_the_daemon_and_its_worker() -> TestResult {
    let dir = Scratch::new("yi-serve-shutdown")?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let (mut daemon, socket) = spawn_daemon(&dir)?;
    let outcome = (|| -> TestResult {
        let mut client = DaemonClient::connect(&socket)?;
        let init = client.request(
            "i",
            "initialize",
            json!({"protocolVersion": 2, "clientInfo": {"name": "t"}}),
        )?;
        // A strict client reads a missing `session` object as an agent with no sessions.
        if !init["result"]["capabilities"]["session"]["delete"].is_object() {
            return Err(format!("the daemon must advertise sessions: {init}").into());
        }
        new_session(&mut client, "n", &root)?;
        let reply = client.request("s", "_yi/shutdown", json!({}))?;
        if reply.get("result").is_none() {
            return Err(format!("shutdown must answer: {reply}").into());
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(_status) = daemon.try_wait()? {
                break;
            }
            if Instant::now() > deadline {
                return Err("the daemon must exit after _yi/shutdown".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if socket.exists() {
            return Err("the socket must be removed on shutdown".into());
        }
        if !worker_pids(&root)?.is_empty() {
            return Err("the worker must die with the daemon".into());
        }
        Ok(())
    })();
    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome
}

/// A stopped session under `sessions` with a request waiting in its mailbox, sent ten minutes ago,
/// which a daemon serving `sessions` starts with no client attached.
pub(crate) fn mailed_session(sessions: &Path, repo: &Path) -> Result<String, Box<dyn Error>> {
    use yi_runtime::session_store::{JsonlRepo, SessionRepo, lock_session};
    use yi_types::mail::{Envelope, Hops, Kind, MailId};
    let id = {
        let mut store = JsonlRepo::new(sessions.to_path_buf(), repo.display().to_string());
        let store = store.create(Default::default())?;
        lock_session(&store).set_name(Some("sleeper".to_owned()))?;
        lock_session(&store).metadata().id.clone()
    };
    let channels = sessions.join("channels");
    let long_ago = yi_runtime::session_store::now_ms().saturating_sub(10 * 60_000);
    let request = Envelope {
        id: MailId("asker-1".to_owned()),
        from: "history://asker".to_owned(),
        from_incarnation: None,
        to: format!("history://{id}"),
        to_incarnation: None,
        kind: Kind::Request,
        conversation: MailId("asker-1".to_owned()),
        in_reply_to: None,
        seq: long_ago,
        sent_at: long_ago,
        deadline_ms: None,
        body: "is the gate green?".to_owned(),
        reference: None,
        answered_by: None,
        origin: None,
        intent: Vec::new(),
        hops: Hops(1),
    };
    std::fs::create_dir_all(&channels)?;
    let address = yi_runtime::post::mailbox(&id);
    let channel = yi_runtime::schedule::channel::Channel::named(&channels, &address)?;
    channel.open(&address, None)?;
    channel.append(&request.id.0, long_ago, serde_json::to_value(&request)?)?;
    Ok(id)
}

/// A request waiting in the mailbox of a session no process holds starts it: the daemon resumes
/// it through the worker for its repository, with no client and no model turn asked for, and
/// the session reads the letter.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_request_in_a_stopped_sessions_mailbox_starts_it_and_is_read() -> TestResult {
    let dir = Scratch::new("yi-serve-mail-start")?;
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo)?;
    let sessions = dir.join("sessions");
    let id = mailed_session(&sessions, &repo)?;
    let channels = sessions.join("channels");
    let (mut daemon, socket) = spawn_daemon(&dir)?;
    let outcome = (|| -> TestResult {
        let meta = channels.join(format!("mail-{id}.json"));
        wait_until(Instant::now() + Duration::from_secs(60), || {
            let acked = std::fs::read_to_string(&meta)
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .and_then(|meta| {
                    meta["acks"]
                        .as_object()?
                        .values()
                        .filter_map(Value::as_u64)
                        .max()
                });
            Ok(acked.is_some_and(|offset| offset > 0))
        })?;
        let mut client = DaemonClient::connect(&socket)?;
        client.request("1", "initialize", json!({"protocolVersion": 2}))?;
        let row =
            listed_row(&mut client, &id)?.ok_or("the daemon must list the session it started")?;
        assert_eq!(row["cwd"], repo.display().to_string(), "{row}");
        Ok(())
    })();
    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome
}

/// The pids of the workers serving `root`, read from the process table.
pub(crate) fn worker_pids(root: &Path) -> Result<Vec<String>, Box<dyn Error>> {
    #[expect(
        clippy::disallowed_methods,
        reason = "the worker is a grandchild the test can only see through the process table"
    )]
    let workers = Command::new("pgrep")
        .args(["-f", &format!("acp --cwd {}", root.display())])
        .output()?;
    let pids = String::from_utf8_lossy(&workers.stdout);
    Ok(pids.split_whitespace().map(str::to_owned).collect())
}

fn git_in(dir: &Path, args: &[&str]) -> Result<String, Box<dyn Error>> {
    #[expect(
        clippy::disallowed_methods,
        reason = "the fixture repository is built with the real git the worker will claim a lane from"
    )]
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()?;
    if !output.status.success() {
        return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&output.stderr)).into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// D208: a worker speaks the moment it attaches, which is before its `session/new` response
/// creates the daemon's entry — so the first thing it says, where the session runs, was
/// dropped and the console painted the launch root for the whole session.
#[test]
fn the_daemon_delivers_the_workdir_the_worker_named_at_attach() -> TestResult {
    let dir = Scratch::new("yi-serve-workdir")?;
    let home = dir.home()?;
    let root = dir.join("project");
    std::fs::create_dir_all(&root)?;
    git_in(&root, &["init", "-q", "-b", "main"])?;
    git_in(
        &root,
        &[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "base",
        ],
    )?;
    let (mut daemon, socket) = spawn_daemon_in(&dir, &home)?;
    let mut client = DaemonClient::connect(&socket)?;
    client.request("1", "initialize", json!({"protocolVersion": 2}))?;
    client.request_with_notifications(
        "2",
        "session/new",
        json!({"cwd": root.display().to_string()}),
    )?;
    // The lane is claimed after `session/new` answers, so the update follows the response.
    let frames =
        client.read_until(|frame| frame["params"]["update"]["sessionUpdate"] == "_yi/workdir")?;
    let workdir = frames
        .iter()
        .filter(|frame| frame["method"] == "session/update")
        .map(|frame| &frame["params"]["update"])
        .find(|update| update["sessionUpdate"] == "_yi/workdir")
        .ok_or_else(|| format!("no _yi/workdir reached the client: {frames:#?}"))?;
    assert!(
        workdir["cwd"]
            .as_str()
            .is_some_and(|cwd| cwd.contains(".yi/lanes/")),
        "the client is told the lane, not the launch root: {workdir}"
    );
    let named = |frames: &[Value]| {
        let told = frames.iter().map(|frame| &frame["params"]["update"]);
        let mut told = told.filter(|update| update["sessionUpdate"] == "_yi/workdir");
        told.next().map(|update| update["cwd"].clone())
    };
    let session = frames
        .iter()
        .find_map(|frame| frame["params"]["sessionId"].as_str())
        .ok_or("no session")?;
    let mut phone = DaemonClient::connect(&socket)?;
    phone.request("1", "initialize", json!({"protocolVersion": 2}))?;
    let frames = phone.request_with_notifications(
        "2",
        "session/resume",
        json!({"sessionId": session, "cwd": root.display().to_string(), "replayFrom": {"type": "start"}}),
    )?;
    assert_eq!(
        named(&frames),
        Some(workdir["cwd"].clone()),
        "a second app is told the same"
    );
    let _ = daemon.kill();
    Ok(())
}

#[expect(
    clippy::disallowed_methods,
    reason = "a worker is a grandchild the test can only see through its pid"
)]
pub(crate) fn kill(args: &[&str]) -> Result<bool, Box<dyn Error>> {
    Ok(Command::new("sh")
        .args(["-c", r#"kill "$@""#, "kill"])
        .args(args)
        .stderr(Stdio::null())
        .status()?
        .success())
}

/// Open in runs the command the person's config names on the message saved as markdown; the
/// command here copies that file beside the test, so the copy is the proof the app got it.
#[test]
fn open_in_runs_the_configured_app_on_the_saved_message() -> TestResult {
    let dir = Scratch::new("yi-open-in")?;
    let home = dir.join("home");
    std::fs::create_dir_all(home.join(".yi"))?;
    let landed = dir.join("landed.md");
    let copy = format!("cp \"$0\" {}", landed.display());
    let config =
        json!({"open": [{"name": "copier", "command": ["/bin/sh", "-c", copy, "{path}"]}]});
    std::fs::write(home.join(".yi/config.json"), config.to_string())?;
    let (mut daemon, socket) = spawn_daemon_in(&dir, &home)?;
    let outcome = (|| -> TestResult {
        let mut client = DaemonClient::connect(&socket)?;
        client.request("i1", "initialize", json!({"protocolVersion": 2}))?;
        let text = "Naïve café — an answer\n";
        let opened = client.request("o1", "_yi/open", json!({"name": "copier", "text": text}))?;
        assert!(opened["result"]["argv"].is_array(), "{opened}");
        // `cp` creates the file before it writes it, so the wait is for the whole text.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut copied = String::new();
        while copied != text && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
            copied = std::fs::read_to_string(&landed).unwrap_or_default();
        }
        assert_eq!(copied, text);
        let unknown = client.request("o2", "_yi/open", json!({"name": "nope", "text": text}))?;
        assert_eq!(
            unknown["error"]["message"], "no app named nope under `open` in config.json",
            "{unknown}"
        );
        Ok(())
    })();
    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome
}

/// The owner's dev loop: a root's worker is swapped for a freshly built binary while the
/// supervisor and the attached client stay up, and the same session resumes from the ledger.
#[test]
fn replacing_a_worker_keeps_the_session_and_the_daemon_serving_it() -> TestResult {
    let dir = Scratch::new("yi-worker-replace")?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);

    (|| -> TestResult {
        let mut client = DaemonClient::connect(&socket)?;
        client.request("i1", "initialize", json!({"protocolVersion": 2}))?;
        let session_id = new_session(&mut client, "n1", &root)?;
        let turn = client.request_with_notifications(
            "p1",
            "session/prompt",
            json!({"sessionId": session_id,
                "prompt": [{"type": "text", "text": "before the swap"}]}),
        )?;
        let idle = |frame: &Value| frame["params"]["update"]["state"] == "idle";
        if !turn.iter().any(idle) {
            client.read_until(idle)?;
        }

        let binary = crate::yi_bin::yi_command(&dir.home()?);
        let replaced = client.request(
            "w1",
            "_yi/worker_replace",
            json!({"cwd": root.display().to_string(), "binary": Path::new(binary.get_program())}),
        )?;
        assert!(
            replaced.get("error").is_none(),
            "the replacement was refused: {replaced}"
        );
        assert_eq!(replaced["result"]["from"], 1, "{replaced}");
        assert_eq!(
            replaced["result"]["to"], 2,
            "a new generation serves: {replaced}"
        );
        assert!(
            replaced["result"]["sessions"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row == &json!(session_id))),
            "the session is not in what the new generation holds: {replaced}"
        );

        let resumed = client.request_with_notifications(
            "r2",
            "session/resume",
            json!({"sessionId": session_id, "cwd": root.display().to_string(), "replayFrom": 0}),
        )?;
        let answer = resumed.last().ok_or("no resume answer")?;
        assert!(
            answer.get("error").is_none(),
            "the new worker does not hold the session: {answer}"
        );
        assert!(
            resumed
                .iter()
                .any(|frame| frame.to_string().contains("before the swap")),
            "the session did not resume from the ledger: {resumed:?}"
        );

        let answered = client.request_with_notifications(
            "p2",
            "session/prompt",
            json!({"sessionId": session_id,
                "prompt": [{"type": "text", "text": "after the swap"}]}),
        )?;
        let chunk = |frame: &Value| {
            frame["method"] == "session/update"
                && frame["params"]["update"]["sessionUpdate"] == "agent_message_chunk"
        };
        let spoke = answered.iter().any(chunk);
        if !spoke {
            client.read_until(chunk)?;
        }
        Ok(())
    })()
}

/// Dies with the sidebar listing a window nobody typed into, or dropping one holding a heartbeat.
#[test]
fn a_window_left_blank_is_not_listed_and_one_with_a_heartbeat_is() -> TestResult {
    let dir = Scratch::new("yi-serve-blank")?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut first = DaemonClient::connect(&socket)?;
    first.request("1", "initialize", json!({"protocolVersion": 2}))?;
    let blank = new_session(&mut first, "2", &dir)?;
    let kept = new_session(&mut first, "3", &dir)?;
    let beat = json!({"sessionId": kept, "line": "heartbeat 1h check ci"});
    first.request("4", "_yi/slash", beat)?;
    drop(first);

    let mut next = DaemonClient::connect(&socket)?;
    next.request("5", "initialize", json!({"protocolVersion": 2}))?;
    for attempt in 0..100 {
        let listed = next.request(&format!("l{attempt}"), "session/list", json!({}))?;
        let rows = listed["result"]["sessions"].as_array().ok_or("no list")?;
        let ids: Vec<&str> = rows
            .iter()
            .filter_map(|row| row["sessionId"].as_str())
            .collect();
        assert!(ids.contains(&kept.as_str()), "{listed}");
        if !ids.contains(&blank.as_str()) {
            let resumed = json!({"sessionId": blank, "cwd": dir.display().to_string()});
            let opened = next.request("o", "session/resume", resumed)?;
            assert!(
                opened.get("error").is_none(),
                "it still opens by id: {opened}"
            );
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err("the blank window stayed listed".into())
}

/// Killing the daemon mid-session and starting a new one (or killing its worker) leaves the
/// session on disk without a loaded worker handle; a prompt on that sessionId must still
/// spawn the worker, open the session from disk, and answer instead of refusing with
/// "unknown sessionId" or "unknown session".
#[test]
fn prompting_a_session_after_the_daemon_was_killed_resumes_and_answers() -> TestResult {
    let dir = Scratch::new("yi-serve-kill-resume")?;
    let (mut daemon, socket) = spawn_daemon(&dir)?;
    let outcome = (|| -> TestResult {
        let mut first = DaemonClient::connect(&socket)?;
        first.request("1", "initialize", json!({"protocolVersion": 2}))?;
        let session_id = new_session(&mut first, "2", &dir)?;
        drop(first);

        daemon.kill()?;
        let _ = daemon.wait();
        let _ = std::fs::remove_file(socket.with_extension("ledger.json"));

        let respawner = {
            let dir = dir.to_path_buf();
            std::sync::Arc::new(move || {
                if let Ok((mut child, _)) = spawn_daemon(&dir) {
                    crate::threads::spawn(move || {
                        let _ = child.wait();
                    });
                }
            })
        };
        let (event_tx, events) = yi_console::client::events();
        let (outbound, _threads) = yi_console::client::spawn_restarting(
            yi_console::client::Dial::Socket(socket.clone()),
            event_tx,
            Some(respawner),
        );
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::Ansi16, true);
        let mut app = yi_console::app::App::new(dir.display().to_string(), theme);
        let pane_id = app.state.focused_pane_id().ok_or("no pane")?;
        if let Some(pane) = app.state.panes.get_mut(&pane_id) {
            pane.content = yi_console::model::PaneContent::Session {
                session: Some(yi_console::model::SessionId(session_id.clone())),
                chat: None,
            };
        }
        wait_until(Instant::now() + Duration::from_secs(10), || {
            while let Ok(event) = events.try_recv() {
                app.reduce_client(&outbound, event);
            }
            app.tick(&outbound);
            Ok(app.state.link == yi_console::model::Link::Connected
                && app
                    .state
                    .sessions
                    .get(&yi_console::model::SessionId(session_id.clone()))
                    .is_some_and(|row| row.attached))
        })?;
        outbound.shutdown();

        let mut second = DaemonClient::connect(&socket)?;
        second.request("1", "initialize", json!({"protocolVersion": 2}))?;
        let frames = second.request_with_notifications(
            "3",
            "session/prompt",
            json!({"sessionId": session_id, "prompt": [{"type": "text", "text": "still here"}]}),
        )?;
        let reply = frames.last().ok_or("no prompt response")?;
        assert!(
            reply.get("error").is_none(),
            "prompt after daemon kill failed: {reply}"
        );
        let chunk = |frame: &Value| {
            frame["method"] == "session/update"
                && frame["params"]["update"]["sessionUpdate"] == "agent_message_chunk"
        };
        if !frames.iter().any(chunk) {
            second.read_until(chunk)?;
        }
        second.request("s", "_yi/shutdown", json!({}))?;
        Ok(())
    })();
    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome
}

/// The console's own restart hook, not a test-supplied one: killing `yi serve` under a live
/// `yi console` must bring a daemon back on its socket in its recorded mode, or panes strand
/// on unknown sessionIds and later sessions silently lose the pinned `--confirm`.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_console_restarts_the_daemon_it_was_attached_to_after_a_kill() -> TestResult {
    let dir = Scratch::new("yi-console-respawn")?;
    let home = dir.join("home");
    std::fs::create_dir_all(&home)?;
    let (mut daemon, socket) =
        spawn_daemon_with(&dir, &home, &["--model", "faux/faux-1", "--confirm"])?;
    let ledger = socket.with_extension("ledger.json");
    let invocation = socket.with_extension("invocation");
    let recorded = std::fs::read_to_string(&invocation)?;
    assert!(
        recorded.lines().any(|flag| flag == "--confirm"),
        "the first daemon did not record --confirm: {recorded:?}"
    );
    let before = std::fs::read_to_string(&ledger).unwrap_or_default();
    let mut pty = crate::pty::console_in_pty(&home, &dir, &socket, &[])?;
    let outcome = (|| -> TestResult {
        wait_until(Instant::now() + Duration::from_secs(20), || {
            Ok(std::fs::read_to_string(&ledger).unwrap_or_default() != before)
        })?;
        daemon.kill()?;
        let _ = daemon.wait();
        wait_until(Instant::now() + Duration::from_secs(20), || {
            Ok(UnixStream::connect(&socket).is_ok())
        })?;
        let replaced = std::fs::read_to_string(&invocation)?;
        assert_eq!(
            replaced, recorded,
            "the replacement daemon dropped the dead daemon's recorded invocation"
        );
        let mut client = DaemonClient::connect(&socket)?;
        client.request("s", "_yi/shutdown", json!({}))?;
        Ok(())
    })();
    let _ = pty.kill();
    let _ = pty.wait();
    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome
}

/// A console pinning `--yolo` that loses its `--confirm` daemon to a kill must restart it under
/// its own flags, or it stands down and every pane strands on a dead socket.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_pinned_console_restarts_a_killed_daemon_under_its_own_flags() -> TestResult {
    let dir = Scratch::new("yi-console-pinned-respawn")?;
    let home = dir.join("home");
    std::fs::create_dir_all(&home)?;
    let (mut daemon, socket) =
        spawn_daemon_with(&dir, &home, &["--model", "faux/faux-1", "--confirm"])?;
    let ledger = socket.with_extension("ledger.json");
    let invocation = socket.with_extension("invocation");
    let recorded = std::fs::read_to_string(&invocation)?;
    let before = std::fs::read_to_string(&ledger).unwrap_or_default();
    let mut pty = crate::pty::console_in_pty(&home, &dir, &socket, &["--yolo"])?;
    let outcome = (|| -> TestResult {
        wait_until(Instant::now() + Duration::from_secs(20), || {
            Ok(std::fs::read_to_string(&ledger).unwrap_or_default() != before)
        })?;
        daemon.kill()?;
        let _ = daemon.wait();
        wait_until(Instant::now() + Duration::from_secs(20), || {
            Ok(UnixStream::connect(&socket).is_ok())
        })?;
        let replaced = std::fs::read_to_string(&invocation)?;
        let flags: Vec<&str> = replaced.lines().collect();
        assert!(
            flags.contains(&"--yolo") && !flags.contains(&"--confirm"),
            "the console's restart ignored its pinned --yolo: {replaced:?} (was {recorded:?})"
        );
        let mut client = DaemonClient::connect(&socket)?;
        client.request("s", "_yi/shutdown", json!({}))?;
        Ok(())
    })();
    let _ = pty.kill();
    let _ = pty.wait();
    outcome
}

/// A recorded refusal a later decision made a request: `{cwd}` alone reloads that project on
/// the server's own build (#2715), so it reaches the root lookup, which the fixture's root fails.
const LIFTED: &str = r#"{"jsonrpc":"2.0","id":"r18","method":"_yi/worker_replace","params":{"cwd":"/scratch/run/daemon/repo"}}"#;
const LIFTED_NOW: &str = r#"{"jsonrpc":"2.0","id":"r18","error":{"code":-32602,"message":"no worker serves /scratch/run/daemon/repo; nothing was replaced; served roots: [/scratch/run/daemon/repo]"}}"#;

/// A malformed daemon request gets the refusal the pre-typing daemon wrote, byte for byte.
#[test]
fn a_malformed_daemon_request_is_refused_as_it_was_recorded() -> TestResult {
    let dir = Scratch::new("yi-serve-refusals")?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let (mut daemon, socket) = spawn_daemon(&dir)?;
    let outcome = (|| -> TestResult {
        let mut client = DaemonClient::connect(&socket)?;
        client.request("i", "initialize", json!({"protocolVersion": 2}))?;
        let session_id = new_session(&mut client, "n", &root)?;
        let fixtures =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../types/tests/fixtures/acp/daemon");
        let mut refused = 0_usize;
        for entry in std::fs::read_dir(fixtures)? {
            let text = std::fs::read_to_string(entry?.path())?;
            let lines: Vec<&str> = text.lines().collect();
            for pair in lines.chunks(2) {
                let [request, reply] = pair else {
                    return Err("a request without its reply".into());
                };
                if serde_json::from_str::<Value>(reply)?.get("error").is_none() {
                    continue;
                }
                let reply = if *request == LIFTED {
                    LIFTED_NOW
                } else {
                    reply
                };
                let request = request
                    .replace("01a22be3-7783-70fa-9f66-085e8281de8d", &session_id)
                    .replace(
                        "/scratch/yi-before",
                        &std::env::current_exe()?.display().to_string(),
                    );
                let request: Value = serde_json::from_str(&request)?;
                let id = request["id"].as_str().ok_or("a string id")?;
                let method = request["method"].as_str().ok_or("a method")?;
                let answer = client.request(id, method, request["params"].clone())?;
                let answer = serde_json::to_string(&answer)?
                    .replace(
                        &dir.join("home").display().to_string(),
                        "/scratch/run/daemon/home",
                    )
                    .replace(&root.display().to_string(), "/scratch/run/daemon/repo");
                if answer != *reply {
                    return Err(format!("answered {answer}\nrecorded {reply}").into());
                }
                refused = refused.saturating_add(1);
            }
        }
        match refused {
            9 => Ok(()),
            other => Err(format!("{other} of 9 recorded refusals replayed").into()),
        }
    })();
    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome
}

/// Dies with a session's turn record lost on the way through the daemon, or reaching a sibling
/// session the daemon's one worker also serves.
#[test]
fn the_daemon_carries_a_sessions_turn_record_to_that_session_alone() -> TestResult {
    let dir = Scratch::new("yi-serve-record")?;
    let (home, root) = (dir.join("home"), dir.join("repo"));
    std::fs::create_dir_all(&root)?;
    let (port, _seen) = crate::gateway::chat_gateway()?;
    crate::gateway::use_gateway(&home, port)?;
    let (daemon, socket) = spawn_daemon_with(&dir, &home, &["--model", "localgw/m1"])?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let cwd = root.display().to_string();
    let meta = json!({"yi": {"turns": true}});
    let a = session_id_from(&client.request(
        "a",
        "session/new",
        json!({"cwd": cwd, "_meta": meta}),
    )?)?;
    let b = session_id_from(&client.request("b", "session/new", json!({"cwd": cwd}))?)?;
    let idle = |frame: &Value| frame["params"]["update"]["state"] == "idle";
    let mut records = Vec::new();
    for (session, word) in [(&a, "alpha"), (&b, "bravo")] {
        let prompt = json!({"sessionId": session, "prompt": [{"type": "text", "text": word}]});
        client.send(word, "session/prompt", prompt)?;
        let frames = client.read_until(idle)?;
        records.push(
            frames
                .last()
                .map(|frame| frame["params"]["update"]["_meta"].clone()),
        );
    }
    let turn = records.first().cloned().flatten().ok_or("no idle for a")?;
    assert_eq!(turn["yi"]["turn"]["kind"], "stop", "{turn}");
    assert_eq!(
        records.get(1).cloned().flatten(),
        Some(Value::Null),
        "b asked for no record"
    );
    Ok(())
}

/// Dies with a daemon client's check run by the worker: it would run on the host with the
/// daemon's authority and outside its permission gate, so the prompt is refused and runs nothing.
#[test]
fn a_daemon_session_refuses_a_checked_prompt_and_runs_nothing() -> TestResult {
    let dir = Scratch::new("yi-serve-check")?;
    let (home, root) = (dir.join("home"), dir.join("repo"));
    std::fs::create_dir_all(&root)?;
    let (port, _seen) = crate::gateway::chat_gateway()?;
    crate::gateway::use_gateway(&home, port)?;
    let (daemon, socket) = spawn_daemon_with(&dir, &home, &["--model", "localgw/m1"])?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "n", &root)?;
    let ran = root.join("ran.txt");
    let check = format!("touch {}", ran.display());
    let prompt = json!({"sessionId": session, "prompt": [{"type": "text", "text": "go"}],
                        "_meta": {"yi": {"check": [check]}}});
    let refused = client.request("p", "session/prompt", prompt)?;
    let said = refused["error"]["message"].to_string();
    assert!(
        said.contains("a daemon session runs no client's check"),
        "{refused}"
    );
    let plain = json!({"sessionId": session, "prompt": [{"type": "text", "text": "go"}]});
    client.send("q", "session/prompt", plain)?;
    client.read_until(|frame| frame["params"]["update"]["state"] == "idle")?;
    assert!(!ran.exists(), "the refused check ran");
    Ok(())
}

/// Dies with a client that never asked for a turn record reading a byte other than what a run
/// nobody asked about writes, or with its plain resume switching the record off for the client
/// that asked: two real clients on one session through one daemon.
#[test]
fn only_the_client_that_asked_reads_a_shared_sessions_turn_record() -> TestResult {
    let dir = Scratch::new("yi-serve-turns")?;
    let (home, root) = (dir.join("home"), dir.join("repo"));
    std::fs::create_dir_all(&root)?;
    let (port, _seen) = crate::gateway::chat_gateway()?;
    crate::gateway::use_gateway(&home, port)?;
    let (daemon, socket) = spawn_daemon_with(&dir, &home, &["--model", "localgw/m1"])?;
    let _daemon = crate::reaped::Reaped(daemon);
    let (mut asks, mut plain) = (
        DaemonClient::connect(&socket)?,
        DaemonClient::connect(&socket)?,
    );
    for client in [&mut asks, &mut plain] {
        client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    }
    let cwd = root.display().to_string();
    let new = json!({"cwd": cwd, "_meta": {"yi": {"turns": true}}});
    let shared = session_id_from(&asks.request("n", "session/new", new)?)?;
    let resume =
        json!({"sessionId": shared, "cwd": cwd, "_meta": {"yi": {"replayUpdates": false}}});
    plain.request("r", "session/resume", resume)?;
    let idle = |frame: &Value| frame["params"]["update"]["state"] == "idle";
    let last = |lines: Vec<String>| lines.last().cloned().ok_or("no idle line");
    let mut seen = Vec::new();
    for (id, meta) in [
        ("p1", json!({})),
        ("p2", json!({"yi": {"schema": {"type": "object"}}})),
    ] {
        let prompt = json!({"sessionId": shared, "prompt": [{"type": "text", "text": id}],
            "_meta": meta});
        asks.send(id, "session/prompt", prompt)?;
        seen.push((last(asks.raw_until(idle)?)?, last(plain.raw_until(idle)?)?));
    }
    let alone = session_id_from(&plain.request("m", "session/new", json!({"cwd": cwd}))?)?;
    let prompt = json!({"sessionId": alone, "prompt": [{"type": "text", "text": "p3"}]});
    plain.send("p3", "session/prompt", prompt)?;
    let untouched = last(plain.raw_until(idle)?)?.replace(&alone, &shared);
    for (asked, other) in seen {
        let record: Value = serde_json::from_str(&asked)?;
        let turn = &record["params"]["update"]["_meta"]["yi"]["turn"];
        assert!(
            turn["messageIds"].is_array(),
            "the client that asked: {asked}"
        );
        assert_eq!(other, untouched, "a client that asked for nothing");
    }
    Ok(())
}

/// Dies with a schema prompt opting its client in past its own run, or a schema the worker
/// refused opting anyone in: its client's later plain prompts, after another client's plain
/// resume of the session, come back without a record.
#[test]
fn a_schema_prompt_opts_its_client_in_for_its_own_run_alone() -> TestResult {
    let dir = Scratch::new("yi-serve-schema-once")?;
    let (home, root) = (dir.join("home"), dir.join("repo"));
    std::fs::create_dir_all(&root)?;
    let (port, _seen) = crate::gateway::chat_gateway()?;
    crate::gateway::use_gateway(&home, port)?;
    let (daemon, socket) = spawn_daemon_with(&dir, &home, &["--model", "localgw/m1"])?;
    let _daemon = crate::reaped::Reaped(daemon);
    let (mut asks, mut other) = (
        DaemonClient::connect(&socket)?,
        DaemonClient::connect(&socket)?,
    );
    for client in [&mut asks, &mut other] {
        client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    }
    let cwd = root.display().to_string();
    let shared = session_id_from(&asks.request("n", "session/new", json!({"cwd": cwd}))?)?;
    let idle = |frame: &Value| frame["params"]["update"]["state"] == "idle";
    let mut prompt = |id: &str, meta: Value| -> Result<Value, Box<dyn Error>> {
        let prompt = json!({"sessionId": shared, "prompt": [{"type": "text", "text": id}],
            "_meta": meta});
        asks.send(id, "session/prompt", prompt)?;
        let frames = asks.read_until(|frame| idle(frame) || frame.get("error").is_some())?;
        let last = frames.last().ok_or("no frame")?;
        Ok(last
            .get("error")
            .cloned()
            .unwrap_or_else(|| last["params"]["update"]["_meta"].clone()))
    };
    let schema = json!({"yi": {"schema": {"type": "object"}}});
    let record = prompt("p1", schema)?;
    assert!(record["yi"]["turn"].is_object(), "its own run: {record}");
    let resume =
        json!({"sessionId": shared, "cwd": cwd, "_meta": {"yi": {"replayUpdates": false}}});
    other.request("r", "session/resume", resume)?;
    assert_eq!(
        prompt("p2", json!({}))?,
        Value::Null,
        "a later plain prompt"
    );
    let refused = prompt("p3", json!({"yi": {"schema": 30}}))?;
    assert_eq!(refused["code"], -32602, "{refused}");
    assert_eq!(
        prompt("p4", json!({}))?,
        Value::Null,
        "after a refused schema"
    );
    Ok(())
}
