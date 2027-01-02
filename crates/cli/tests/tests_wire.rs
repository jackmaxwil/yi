//! `_yi/tests` through the built binary: apps over the server's socket and the terminal's own
//! pane, on a folder whose runners print what the real ones printed.
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_types::debug::DebugLaunch;
use yi_types::draft::hash;
use yi_types::settle::{SettleResult, id_of};
use yi_types::testing::{
    AcpTestsChanged, Bench, Found, RunState, TestRun, TestState, TestsAsk, TestsOf,
};

use crate::daemon::spawn_daemon_from;
use crate::play::{Play, alive, write};
use crate::reaped::Reaped;
use crate::scratch::Scratch;
use crate::serve_daemon::{DaemonClient, worker_pids};

type TestResult = Result<(), Box<dyn Error>>;

/// The session the exchange was recorded in.
const RECORDED: &str = "01a2a40c-14c4-794b-9873-1f6b523be3ab";
const GO: &str = "go/calc/calc_test.go";
/// The longest any wait here lasts; each ends as its state comes, on a slow machine too.
const LONGEST: Duration = Duration::from_secs(50);

fn wait(what: &str, mut there: impl FnMut() -> bool) -> TestResult {
    let begun = Instant::now();
    while !there() {
        if begun.elapsed() > LONGEST {
            return Err(what.to_owned().into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// A server that finds the stand-ins and no runner of this machine's own.
fn serve(dir: &Scratch, play: &Play) -> Result<(Reaped, PathBuf), Box<dyn Error>> {
    dir.home()?;
    let home = dir.join("home");
    let mut command = crate::yi_bin::yi_command(&home);
    command.env("PATH", format!("{}:/usr/bin:/bin", play.bin.display()));
    std::fs::create_dir_all(dir.join("tmp"))?;
    command.env("TMPDIR", dir.join("tmp"));
    let (daemon, socket) = spawn_daemon_from(command, dir, &home, &["--model", "faux/faux-1"])?;
    Ok((Reaped(daemon), socket))
}

/// One app on a session, reading the tests as every app does.
struct App {
    client: DaemonClient,
    session: String,
    root: PathBuf,
    bench: Bench,
    /// The last command line its debugger was told of.
    launch: Option<DebugLaunch>,
    sent: u64,
}

impl App {
    fn connect(socket: &Path) -> Result<DaemonClient, Box<dyn Error>> {
        let mut client = DaemonClient::connect(socket)?;
        let hello = json!({"protocolVersion": 1, "clientCapabilities": {}});
        client.request("hello", "initialize", hello)?;
        Ok(client)
    }

    fn new(socket: &Path, root: &Path) -> Result<Self, Box<dyn Error>> {
        let mut client = Self::connect(socket)?;
        let new = json!({"cwd": root, "mcpServers": []});
        let new = client.request("new", "session/new", new)?;
        let session = new["result"]["sessionId"].as_str();
        let session = session.ok_or_else(|| new.to_string())?;
        Ok(Self {
            session: session.to_owned(),
            client,
            root: root.to_path_buf(),
            bench: Bench::default(),
            launch: None,
            sent: 0,
        })
    }

    /// Another app on the session `on` is in.
    fn beside(on: &App, socket: &Path, root: &Path) -> Result<Self, Box<dyn Error>> {
        let mut client = Self::connect(socket)?;
        let resume = json!({"sessionId": on.session, "cwd": root, "mcpServers": []});
        let resumed = client.request("resume", "session/resume", resume)?;
        assert!(resumed.get("error").is_none(), "{resumed}");
        Ok(Self {
            session: on.session.clone(),
            client,
            root: root.to_path_buf(),
            bench: Bench::default(),
            launch: None,
            sent: 0,
        })
    }

    fn press(&mut self, ask: TestsAsk) -> TestResult {
        self.bench.press(ask);
        self.until(|bench| !bench.owes())
    }

    /// Sends what the app owes and reads what the server says until `wanted` holds.
    fn until(&mut self, wanted: impl Fn(&Bench) -> bool) -> TestResult {
        self.bench.want();
        let mut out = Vec::new();
        loop {
            while let Some((ask, params)) = self.bench.ask(&self.session) {
                self.sent += 1;
                let id = format!("t{}", self.sent);
                self.client
                    .send(&id, "_yi/tests", serde_json::to_value(params)?)?;
                out.push((id, ask));
            }
            if out.is_empty() && wanted(&self.bench) {
                return Ok(());
            }
            let frames = self.client.read_until(|_| true)?;
            for frame in frames {
                let update = &frame["params"]["update"];
                if update["sessionUpdate"] == "_yi/worker_replaced" {
                    let resume =
                        json!({"sessionId": self.session, "cwd": self.root, "mcpServers": []});
                    self.client.request("again", "session/resume", resume)?;
                    self.bench.lost();
                    out.clear();
                    continue;
                }
                if update["sessionUpdate"] == "_yi/tests_changed" {
                    let mut body = update.clone();
                    body.as_object_mut()
                        .and_then(|body| body.remove("sessionUpdate"));
                    self.bench.changed(serde_json::from_value(body)?);
                }
                let launch = &update["state"]["launch"];
                if launch.is_object() {
                    self.launch = Some(serde_json::from_value(launch.clone())?);
                }
                if let Some(at) = out.iter().position(|(id, _)| frame["id"] == id.as_str()) {
                    let (_, ask) = out.remove(at);
                    let answer: Result<AcpTestsChanged, String> = match frame.get("error") {
                        Some(error) => Err(yi_types::testing::refusal(error)),
                        None => Ok(serde_json::from_value(frame["result"].clone())?),
                    };
                    self.bench.answered(ask, answer);
                }
            }
        }
    }

    /// The command line its debugger was given, once that was told.
    fn launched(&mut self) -> Result<DebugLaunch, Box<dyn Error>> {
        let told = |frame: &Value| {
            let launch = frame.pointer("/params/update/state/launch");
            launch.filter(|launch| launch.is_object()).cloned()
        };
        if let Some(launch) = self.launch.take() {
            return Ok(launch);
        }
        let mut frames = self.client.read_until(|frame| told(frame).is_some())?;
        let launch = frames.pop().as_ref().and_then(told).ok_or("no launch")?;
        Ok(serde_json::from_value(launch)?)
    }

    fn state(&self, name: &str) -> Option<TestState> {
        let mut tests = self.bench.files().iter().flat_map(|file| &file.tests);
        let test = tests.find(|test| test.name == name)?;
        Some(test.state.clone())
    }
}

/// `go` that says one test passed, then starts two processes that ignore the first signal, one of
/// them in a group of its own by way of bash, as dash gives none without a terminal.
fn stuck(play: &Play) -> Result<PathBuf, Box<dyn Error>> {
    let pids = play.root.with_file_name("pids");
    let said = |action: &str, test: &str| {
        json!({"Action": action, "Package": "example.com/shop/calc", "Test": test}).to_string()
    };
    let deep = r#"trap "" TERM; echo $$ >> "$PIDS"; exec sleep 60"#;
    let script = format!(
        "export PIDS='{}' DEEP='{deep}'\necho $$ >> \"$PIDS\"\necho '{}'\necho '{}'\necho '{}'\n\
         sh -c \"$DEEP\" &\nbash -c 'set -m; sh -c \"$DEEP\" & wait' 2>/dev/null &\nwait",
        pids.display(),
        said("run", "TestAdd"),
        said("pass", "TestAdd"),
        said("run", "TestAddWrong"),
    );
    play.stand_in(&play.bin.join("go"), &script)?;
    Ok(pids)
}

/// Two processes, each of which says its number in `pids` and ends by itself.
fn two(pids: &Path) -> String {
    format!(
        "sleep 60 & printf '%s\\n' $! $$ >> '{}'; wait",
        pids.display()
    )
}

fn started(pids: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(pids).unwrap_or_default();
    text.lines().map(str::to_owned).collect()
}

/// The three processes [`stuck`] starts are there.
fn begun(pids: &Path) -> TestResult {
    wait("the run never began", || started(pids).len() == 3)
}

/// None of them is left, nor the folder of the run they were of.
fn ended(dir: &Scratch, pids: &Path) -> TestResult {
    let left = || started(pids).into_iter().any(|pid| alive(&pid));
    wait("a process of the run is still there", || !left())?;
    wait("the run's folder is still there", || {
        let rows = std::fs::read_dir(dir.join("home/.yi/runs"));
        rows.is_ok_and(|rows| (rows.flatten()).all(|row| row.path().extension().is_none()))
    })
}

fn signal(pid: &str, name: &str) -> TestResult {
    let sent = yi_tools::keyless_command("kill")
        .args([name, pid])
        .status()?;
    sent.success()
        .then_some(())
        .ok_or_else(|| format!("no {pid} to end").into())
}

/// Dies with a run one app cannot see or stop in another's, a second begun over it, or a process
/// of it alive after Stop.
#[test]
fn two_apps_on_one_session_see_one_run_and_either_stops_it() -> TestResult {
    let dir = Scratch::new("yi-tests-wire")?;
    let play = Play::new(&dir, &["go"])?;
    let pids = stuck(&play)?;
    let (_daemon, socket) = serve(&dir, &play)?;
    let mut mac = App::new(&socket, &play.root)?;
    let mut phone = App::beside(&mac, &socket, &play.root)?;
    for app in [&mut mac, &mut phone] {
        app.until(Bench::synced)?;
        assert_eq!(app.state("TestAdd"), Some(TestState::Idle));
    }
    assert_eq!(play.ran(), "", "a runner was started before any press");
    mac.press(TestsAsk::Run(TestsOf::All))?;
    let at_work = |bench: &Bench| {
        let mut tests = bench.files().iter().flat_map(|file| &file.tests);
        tests.any(|test| test.name == "TestAddWrong" && test.state == TestState::Running)
    };
    for app in [&mut mac, &mut phone] {
        app.until(at_work)?;
        assert_eq!(app.state("TestAdd"), Some(TestState::Passed));
    }
    begun(&pids)?;
    // A newer Yi that would take over is told once that tests run, not of their shell too.
    let binary = crate::yi_bin::yi_command(&dir.home()?);
    let swap = json!({"cwd": play.root, "binary": Path::new(binary.get_program())});
    let kept = mac.client.request("w", "_yi/worker_replace", swap)?;
    let why = kept["error"]["message"].as_str().unwrap_or_default();
    let told = format!("session {} is running tests", mac.session);
    assert!(why.contains(&told) && !why.contains("a job is"), "{kept}");
    // Both apps press at once in the field: the one that comes second is told, whatever it holds.
    let second = json!({"sessionId": phone.session, "do": "run", "what": "all"});
    let refused = phone.client.request("second", "_yi/tests", second)?;
    let why = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(
        why.contains("Tests are running. Stop them first."),
        "{refused}"
    );
    let run = phone.bench.run().ok_or("no run")?.id;
    phone.press(TestsAsk::Stop { run })?;
    for app in [&mut mac, &mut phone] {
        app.until(|bench| !bench.going())?;
        let state = app.bench.run().map(|run| run.state.clone());
        assert_eq!(state, Some(RunState::Stopped));
        assert_eq!(app.state("TestAdd"), Some(TestState::Passed));
        assert_eq!(app.state("TestAddWrong"), Some(TestState::Idle));
    }
    wait("still running after Stop", || {
        !started(&pids).iter().any(|pid| alive(pid))
    })?;
    assert_eq!(play.ran().lines().count(), 1, "{}", play.ran());
    Ok(())
}

/// Dies with a result shown as of the text on screen after a replace, its undo, a version put
/// back, a clash answered, a second look or main brought in, or as edited once the text is back.
#[test]
fn whatever_changes_a_tested_file_marks_its_results_until_its_text_is_back() -> TestResult {
    let dir = Scratch::new("yi-tests-old")?;
    let play = Play::new(&dir, &["go"])?;
    let who = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
    let commit = |at: &Path| -> TestResult {
        crate::acp_protocol::git_in(at, &["add", "."])?;
        crate::acp_protocol::git_in(at, &[&who[..], &["commit", "-qm", "Work"]].concat())?;
        Ok(())
    };
    crate::acp_protocol::git_in(&play.root, &["init", "-q", "-b", "main"])?;
    commit(&play.root)?;
    let (_daemon, socket) = serve(&dir, &play)?;
    let mut app = App::new(&socket, &play.root)?;
    let mut hand = App::beside(&app, &socket, &play.root)?;
    let session = app.session.clone();
    let mut hand = |method: &str, mut ask: Value| -> Result<Value, Box<dyn Error>> {
        ask["sessionId"] = json!(session);
        if method == "_yi/draft" || method == "_yi/settle" {
            ask["path"] = json!(GO);
        }
        let said = hand.client.request(method, method, ask)?;
        let result = said.get("result").cloned();
        result.ok_or_else(|| said.to_string().into())
    };
    app.until(Bench::synced)?;
    hand("_yi/draft", json!({"do": "open"}))?;
    let lane = crate::settle_wire::lane(&play.root)?;
    let file = lane.join(GO);
    let was = std::fs::read_to_string(&file)?;
    let run = |app: &mut App| -> TestResult {
        app.press(TestsAsk::Run(TestsOf::All))?;
        app.until(|bench| !bench.going())
    };
    let is = |app: &mut App, wanted: bool| {
        app.until(|bench| {
            let mut tests = bench.files().iter().flat_map(|file| &file.tests);
            tests.all(|test| test.old == (wanted && test.state.finished()))
        })
    };
    run(&mut app)?;
    is(&mut app, false)?;

    let edit = json!({"id": "one", "at": 0, "cut": 7, "put": "package  "});
    let edits = json!([{"path": GO, "hash": hash(was.as_bytes()), "edits": [edit]}]);
    let made = hand("_yi/edits", json!({"do": "apply", "files": edits}))?;
    assert_ne!(std::fs::read_to_string(&file)?, was, "{made}");
    is(&mut app, true)?;
    hand("_yi/edits", json!({"do": "apply", "files": made["undo"]}))?;
    assert_eq!(std::fs::read_to_string(&file)?, was);
    is(&mut app, false)?;

    // Not saved, as a version put back is, and then as it was again.
    let mine = was.replacen("package", "// mine\npackage", 1);
    let theirs = was.replacen("package", "// theirs\npackage", 1);
    let whole = |over: &str, put: &str| {
        json!({"do": "edit", "at": 0, "cut": over.len(), "put": put,
            "over": hash(over.as_bytes()), "hash": hash(put.as_bytes())})
    };
    hand("_yi/draft", whole(&was, &mine))?;
    is(&mut app, true)?;
    // Another app's first look at the tests, with the words still not saved.
    let looked = serde_json::from_value(hand("_yi/tests", json!({"do": "open"}))?)?;
    let AcpTestsChanged { files, .. } = looked;
    let mut tests = files.iter().flat_map(|file| &file.tests);
    assert!(
        tests.all(|test| test.old == test.state.finished()),
        "{files:?}"
    );
    is(&mut app, true)?;
    hand("_yi/draft", whole(&mine, &was))?;
    is(&mut app, false)?;

    // One clash answered with what the run had there, then the next with what it did not.
    for (side, text, old) in [("own", "", false), ("theirs", "", true)] {
        hand("_yi/draft", whole(&was, &mine))?;
        write(&file, &theirs)?;
        is(&mut app, true)?;
        let begun = hand("_yi/settle", json!({"do": "start"}))?;
        let asked: SettleResult = serde_json::from_value(begun)?;
        let mut ids = (asked.pieces.iter()).filter_map(|piece| id_of(&asked.pieces, piece));
        let id = ids.next().ok_or("no clash")?;
        let pick = json!({"do": "pick", "id": id, "side": side, "text": text});
        let now = hand("_yi/settle", pick)?;
        is(&mut app, old).map_err(|error| format!("{side}: {error}: {now}"))?;
        hand("_yi/draft", json!({"do": "drop", "hash": now["hash"]}))?;
        write(&file, &was)?;
        is(&mut app, false)?;
    }

    if crate::settle_wire::too_old(&play.root)?.is_some() {
        return Ok(());
    }
    // Main brought in, without a clash and then with one.
    for n in 1..=2 {
        let main = std::fs::read_to_string(play.root.join(GO))?;
        write(&play.root.join(GO), &format!("// main {n}\n{main}"))?;
        commit(&play.root)?;
        if n == 2 {
            let ours = std::fs::read_to_string(&file)?;
            write(&file, &format!("// ours\n{ours}"))?;
            commit(&lane)?;
            run(&mut app)?;
        }
        is(&mut app, false)?;
        let brought = hand("_yi/bring", json!({"do": "start"}))?;
        let files = brought["files"].as_array().map_or(0, Vec::len);
        assert_eq!(files, n - 1, "{brought}");
        if n == 2 {
            let begun = hand("_yi/settle", json!({"do": "start"}))?;
            let asked: SettleResult = serde_json::from_value(begun)?;
            for id in asked
                .pieces
                .iter()
                .filter_map(|it| id_of(&asked.pieces, it))
            {
                hand(
                    "_yi/settle",
                    json!({"do": "pick", "id": id, "side": "theirs"}),
                )?;
            }
        }
        let brought = hand("_yi/bring", json!({"do": "finish"}))?;
        let text = std::fs::read_to_string(&file)?;
        assert!(text.starts_with(&format!("// main {n}\n")), "{brought}");
        is(&mut app, true)?;
    }
    Ok(())
}

/// Dies with a commit that waits for the tests that run or changes how any of them stands, or with
/// a piece put back in Changes that leaves the results of the text it took away as they were.
#[test]
fn a_commit_leaves_a_run_alone_and_a_piece_put_back_marks_its_results() -> TestResult {
    let dir = Scratch::new("yi-tests-commit")?;
    let play = Play::new(&dir, &["go"])?;
    crate::commit_wire::set_up(&play.root)?;
    let (go, real) = (play.bin.join("go"), play.bin.join("real"));
    std::fs::rename(&go, &real)?;
    let (began, end) = (dir.join("began"), dir.join("end"));
    let holds = format!(
        "touch '{}'; n=0; until [ -e '{}' ] || [ $n -gt 50 ]; do sleep 1; n=$((n+1)); done\nexec '{}' \"$@\"",
        began.display(),
        end.display(),
        real.display()
    );
    play.stand_in(&go, &holds)?;
    let (_daemon, socket) = serve(&dir, &play)?;
    let mut app = App::new(&socket, &play.root)?;
    let mut other = App::beside(&app, &socket, &play.root)?;
    let session = app.session.clone();
    let mut hand = |method: &str, mut ask: Value| -> Result<Value, Box<dyn Error>> {
        ask["sessionId"] = json!(session);
        let said = other.client.request(method, method, ask)?;
        let result = said.get("result").cloned();
        result.ok_or_else(|| said.to_string().into())
    };
    app.until(Bench::synced)?;
    let file = crate::settle_wire::lane(&play.root)?.join(GO);
    let was = std::fs::read_to_string(&file)?;
    write(&file, &format!("// 日本\n{was}"))?;

    app.press(TestsAsk::Run(TestsOf::All))?;
    wait("the run never began", || began.exists())?;
    let seen = hand("_yi/changes", json!({}))?;
    let piece = json!({"path": GO, "id": seen["files"][0]["id"]});
    let made = hand(
        "_yi/commit",
        json!({"message": "Say 日本", "pieces": [piece]}),
    )?;
    assert!(made["sha"].is_string(), "{made}");
    let now = hand("_yi/tests", json!({"do": "open"}))?;
    assert_eq!(now["run"]["state"], "running", "it waited for the run");
    write(&end, "")?;
    let old = |app: &App| -> Vec<bool> {
        let tests = app.bench.files().iter().flat_map(|file| &file.tests);
        let ran = tests.filter(|test| test.state.finished());
        ran.map(|test| test.old).collect()
    };
    app.until(|bench| !bench.going())?;
    let fresh = old(&app);
    assert!(!fresh.is_empty() && !fresh.contains(&true), "{fresh:?}");

    write(&file, &format!("// 日本\n{was}// été\n"))?;
    app.until(|bench| {
        bench
            .files()
            .iter()
            .any(|file| file.tests.iter().any(|t| t.old))
    })?;
    app.press(TestsAsk::Run(TestsOf::All))?;
    app.until(|bench| !bench.going())?;
    assert!(!old(&app).contains(&true), "the run read this text");
    let seen = hand("_yi/changes", json!({}))?;
    let hunk = &seen["files"][0]["hunks"][0];
    hand("_yi/revert_hunk", json!({"path": GO, "id": hunk}))?;
    assert_eq!(std::fs::read_to_string(&file)?, format!("// 日本\n{was}"));
    app.until(|bench| {
        let mut tests = bench.files().iter().flat_map(|file| &file.tests);
        tests.all(|test| test.old == test.state.finished())
    })
}

/// Dies with a run shown as going for good in every app, or its processes and its folder left,
/// once the worker that had it was killed; or with a command it had started left.
#[test]
fn a_worker_that_is_killed_leaves_no_run_behind() -> TestResult {
    let dir = Scratch::new("yi-tests-dead")?;
    let play = Play::new(&dir, &["go"])?;
    let pids = stuck(&play)?;
    let others = play.root.with_file_name("others");
    let feed = play.root.with_file_name("feed");
    play.stand_in(&feed, &two(&others))?;
    let yolo = json!({"permissions": {"mode": "yolo"}});
    write(&dir.join("home/.yi/config.json"), &yolo.to_string())?;
    let (_daemon, socket) = serve(&dir, &play)?;
    let mut mac = App::new(&socket, &play.root)?;
    let mut phone = App::beside(&mac, &socket, &play.root)?;
    phone.until(Bench::synced)?;
    let feed = json!({"address": format!("exec://{}?every=1h", feed.display()), "prompt": "p", "label": "l"});
    let feed = json!({"sessionId": mac.session, "verb": "rlm_heartbeat.create", "payload": feed});
    let fed = phone.client.request("feed", "_yi/host", feed)?;
    assert!(fed.get("error").is_none(), "{fed}");
    wait("no command", || started(&others).len() == 2)?;
    mac.press(TestsAsk::Run(TestsOf::All))?;
    begun(&pids)?;
    phone.until(Bench::going)?;
    let workers = worker_pids(&play.root)?;
    let [worker] = workers.as_slice() else {
        return Err(format!("not one worker: {workers:?}").into());
    };
    signal(worker, "-KILL")?;
    for app in [&mut mac, &mut phone] {
        app.until(|bench| bench.synced() && !bench.going())?;
        assert_eq!(app.state("TestAddWrong"), Some(TestState::Idle));
    }
    wait("the command or what it ran is still there", || {
        !started(&others).iter().any(|pid| alive(pid))
    })?;
    ended(&dir, &pids)
}

/// Dies with a command or an adapter that a killed Yi ran going on once another has started.
#[test]
fn the_next_yi_ends_what_a_killed_one_had() -> TestResult {
    let dir = Scratch::new("yi-runs-dead")?;
    let pids = dir.join("pids");
    let adapters = dir.join("home/.yi/adapters");
    std::fs::create_dir_all(&adapters)?;
    let adapter = adapters.join("yi-adapter-beat");
    std::fs::write(&adapter, format!("#!/bin/sh\n{}\n", two(&pids)))?;
    let all = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&adapter, all)?;
    let todo = |args| json!({"tool": "todo", "args": args});
    let calls = [
        todo(json!({"op": "set", "todos": ["wait for the beat"]})),
        todo(json!({"op": "block", "id": "t1", "on": "beat://x", "note": "a beat"})),
        json!({"tool": "bash", "args": {"command": two(&pids)}}),
    ];
    let script = crate::acp_protocol::faux_script(&dir, &calls)?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    dir.home()?;
    let yi = || {
        let command = crate::yi_bin::yi_command(&dir.join("home"));
        crate::acp_protocol::AcpClient::spawn_in(command, &dir, &flags)
    };
    let mut first = yi()?;
    let session = crate::acp_protocol::new_faux_session(&mut first, &dir)?;
    let prompt = json!({"sessionId": session, "prompt": [{"type": "text", "text": "go"}]});
    first.send(
        &json!({"jsonrpc": "2.0", "id": "p", "method": "session/prompt", "params": prompt}),
    )?;
    wait("no command or no adapter", || started(&pids).len() == 4)?;
    // Ended by a signal that it cannot catch.
    drop(first);
    let left = |pids: &Path| started(pids).iter().any(|pid| alive(pid));
    assert!(
        left(&pids),
        "all of it ended with its host, so this shows nothing"
    );
    let mut next = yi()?;
    crate::acp_protocol::new_faux_session(&mut next, &dir)?;
    wait("some of it outlived its host and the next", || !left(&pids))
}

/// Dies with the terminal showing a run, and a Stop that does nothing, of a worker that was killed.
#[test]
fn the_terminal_lets_go_of_a_run_whose_worker_was_killed() -> TestResult {
    let dir = Scratch::new("yi-tests-pane-dead")?;
    let play = Play::new(&dir, &["go"])?;
    let pids = stuck(&play)?;
    let (_daemon, socket) = serve(&dir, &play)?;
    let script = "wait-frame 30000 no sessions for this root\n\
         key alt-n\n\
         wait-frame 30000 ask below, or start with\n\
         key alt-shift-t\n\
         wait-frame 30000 4 tests in 1 file\n\
         key a\n\
         wait-frame 30000 ■ Stop\n\
         wait-frame 30000 4 tests in 1 file\n\
         snap free\n\
         quit\n";
    let frames = dir.join("frames").display().to_string();
    let extra = ["--frames", &frames, "--size", "150x46"];
    std::thread::scope(|scope| -> TestResult {
        let killed = scope.spawn(|| -> Result<(), String> {
            let kill = || -> TestResult {
                begun(&pids)?;
                let workers = worker_pids(&play.root)?;
                signal(workers.first().ok_or("no worker")?, "-KILL")
            };
            kill().map_err(|error| error.to_string())
        });
        crate::console_drive::run_console(&dir, &socket, &play.root, script, &extra)?;
        Ok(killed.join().map_err(|_| "the killer died")??)
    })?;
    ended(&dir, &pids)
}

/// Dies with a run going on after the chat it was started in is closed, or with what a run printed
/// kept on the disk after its chat.
#[test]
fn a_run_ends_with_the_chat_it_was_started_in() -> TestResult {
    let dir = Scratch::new("yi-tests-chat")?;
    let play = Play::new(&dir, &["go"])?;
    let (_daemon, socket) = serve(&dir, &play)?;
    for (method, at_work) in [
        ("session/close", false),
        ("session/delete", false),
        ("session/close", true),
    ] {
        let mut mac = App::new(&socket, &play.root)?;
        let pids = if at_work {
            stuck(&play)?
        } else {
            PathBuf::new()
        };
        mac.press(TestsAsk::Run(TestsOf::All))?;
        if at_work {
            begun(&pids)?;
        } else {
            mac.until(|bench| bench.run().is_some() && !bench.going())?;
        }
        let gone = json!({"sessionId": mac.session});
        let gone = mac.client.request("gone", method, gone)?;
        assert!(gone.get("error").is_none(), "{gone}");
        ended(&dir, &pids).map_err(|why| format!("{method}: {why}"))?;
    }
    Ok(())
}

/// Dies with a run, or its folder, left behind by the server that started it.
#[test]
fn a_run_ends_with_the_server_that_started_it() -> TestResult {
    let dir = Scratch::new("yi-tests-end")?;
    let play = Play::new(&dir, &["go"])?;
    let pids = stuck(&play)?;
    let (daemon, socket) = serve(&dir, &play)?;
    let mut mac = App::new(&socket, &play.root)?;
    mac.press(TestsAsk::Run(TestsOf::All))?;
    begun(&pids)?;
    signal(&daemon.0.id().to_string(), "-TERM")?;
    ended(&dir, &pids)
}

/// The state of every test of `path`, in the order the list has them.
fn states(app: &App, path: &str) -> Vec<(String, TestState)> {
    let files = app.bench.files().iter().filter(|file| file.path == path);
    let tests = files.flat_map(|file| &file.tests);
    tests
        .map(|test| (test.name.clone(), test.state.clone()))
        .collect()
}

fn ran_all(play: &Play, dir: &Scratch) -> Result<App, Box<dyn Error>> {
    let (_daemon, socket) = serve(dir, play)?;
    let mut app = App::new(&socket, &play.root)?;
    app.press(TestsAsk::Run(TestsOf::All))?;
    app.until(|bench| bench.run().is_some() && !bench.going())?;
    Ok(app)
}

/// Dies with a result of either Rust runner, or of Go's, dropped, put on a test of the same name
/// in another module or package, or shown without its reason and line.
#[test]
fn rust_and_go_results_land_on_their_own_tests() -> TestResult {
    use TestState::{Failed, Passed, Skipped};
    let row = |name: &str, state| (name.to_owned(), state);
    for nextest in [true, false] {
        let dir = Scratch::new("yi-tests-rust")?;
        let play = Play::new(&dir, &["rs", "go"])?;
        if !nextest {
            std::fs::remove_file(play.bin.join("cargo-nextest"))?;
        }
        // Another package's test program of the same name, which `cargo test` does not tell apart.
        let theirs = "rs/crates/b/tests/whole.rs";
        write(&play.root.join(theirs), "#[test]\nfn from_outside() {}\n")?;
        let notes = "rs/target/debug/deps/whole-3373056633c9fdf2.d";
        let source = format!("/built/{notes}: crates/a/tests/whole.rs crates/a/tests/more.rs\n");
        write(&play.root.join(notes), &source)?;
        let app = ran_all(&play, &dir)?;
        let lib = "rs/crates/a/src/lib.rs";
        let wanted = [
            row("tests::adds", Passed),
            row("tests::adds_wrong", Failed),
            row("tests::waits", Skipped),
            row("tests::returns_an_error", Failed),
        ];
        assert_eq!(states(&app, lib), wanted, "nextest {nextest}");
        let deep = [row("tests::adds", Passed), row("tests::panics", Passed)];
        assert_eq!(states(&app, "rs/crates/a/src/deep/mod.rs"), deep);
        let whole = [row("from_outside", Passed)];
        assert_eq!(states(&app, "rs/crates/a/tests/whole.rs"), whole);
        let idle = [row("from_outside", TestState::Idle)];
        assert_eq!(states(&app, theirs), idle, "nextest {nextest}");
        let beta = [row("tests::adds", Passed)];
        assert_eq!(states(&app, "rs/crates/b/src/lib.rs"), beta);
        let go = [
            row("TestAdd", Passed),
            row("TestAddWrong", Failed),
            row("TestSkipped", Skipped),
            row("TestTable", Failed),
            row("TestTable/one", Passed),
            row("TestTable/two_words", Failed),
        ];
        assert_eq!(states(&app, GO), go);
        for (name, line, said) in [
            ("tests::adds_wrong", 21, "the sum is off by one"),
            ("TestAddWrong", 17, "Add(1, 2) = 3, want 4"),
        ] {
            let mut tests = app.bench.files().iter().flat_map(|file| &file.tests);
            let test = tests.find(|test| test.name == name).ok_or("no test")?;
            assert_eq!(test.at.as_ref().map(|at| at.line), Some(line), "{test:?}");
            let message = test.message.as_deref().unwrap_or_default();
            assert!(message.contains(said), "{message}");
            let output = test.output.as_deref().unwrap_or_default();
            assert!(output.contains("日本語"), "{output}");
        }
        assert_eq!(play.ran().contains("cargo-nextest"), nextest);
    }
    Ok(())
}

/// Dies with the press of one Rust test run beside those whose names hold its own: cargo takes a
/// part of a name for all that have it, and nextest one name in every package.
#[test]
fn one_rust_test_pressed_is_the_only_one_that_runs() -> TestResult {
    let ids = ["rs/crates/a/tests/whole.rs", "rs/crates/a/src/deep/mod.rs"];
    for (nextest, wanted) in [
        (
            true,
            [
                "'(package(=alpha-one) & binary(=whole) & test(/^(whole::)?from_outside(::.*)?$/))'",
                "'(package(=alpha-one) & test(=deep::tests::adds))'",
            ],
        ),
        (
            false,
            [
                " -p alpha-one --test whole -- --exact from_outside",
                " -p alpha-one --bins --lib -- --exact deep::tests::adds",
            ],
        ),
    ] {
        let dir = Scratch::new("yi-tests-only")?;
        let play = Play::new(&dir, &["rs"])?;
        if !nextest {
            std::fs::remove_file(play.bin.join("cargo-nextest"))?;
        }
        let (_daemon, socket) = serve(&dir, &play)?;
        let mut app = App::new(&socket, &play.root)?;
        for (path, wanted) in ids.into_iter().zip(wanted) {
            let last = app.bench.run().map(|run| run.id);
            let name = match path.ends_with("whole.rs") {
                true => "from_outside",
                false => "tests::adds",
            };
            app.press(TestsAsk::Run(TestsOf::One {
                path: path.to_owned(),
                name: name.to_owned(),
            }))?;
            app.until(|bench| {
                let over = |run: &TestRun| Some(run.id) != last && !run.going();
                bench.run().is_some_and(over)
            })?;
            let ran = play.ran();
            let pressed = ran.lines().last().unwrap_or_default();
            assert!(pressed.ends_with(&wanted.replace('\'', "")), "{pressed}");
        }
    }
    Ok(())
}

/// Dies with Run all in a package of a workspace going to the packages beside it, which are not in
/// the chat's folder, or with the examples in comments left out without a word: nextest runs none.
#[test]
fn run_all_is_of_the_chats_folder_and_of_the_doc_tests_too() -> TestResult {
    for (at, every) in [("rs/crates/a", ""), ("rs", " --workspace")] {
        for nextest in [true, false] {
            let dir = Scratch::new("yi-tests-docs")?;
            let play = Play::new(&dir, &["rs"])?;
            if !nextest {
                std::fs::remove_file(play.bin.join("cargo-nextest"))?;
            }
            let (_daemon, socket) = serve(&dir, &play)?;
            let mut app = App::new(&socket, &play.root.join(at))?;
            app.press(TestsAsk::Run(TestsOf::All))?;
            app.until(|bench| bench.run().is_some() && !bench.going())?;
            let ran = play.ran();
            assert_eq!(ran.contains("--workspace"), !every.is_empty(), "{ran}");
            let docs = format!("cargo test --doc --no-fail-fast --color never{every}\n");
            assert_eq!(ran.contains(&docs), nextest, "{ran}");
            let files = app.bench.files().iter();
            let files = files.filter(|file| file.path == "alpha-one doc tests");
            let mut tests = files.flat_map(|file| &file.tests);
            let state = tests.next().map(|test| test.state.clone());
            assert_eq!(state, Some(TestState::Passed), "{at} nextest {nextest}");
        }
    }
    Ok(())
}

/// Dies with a cargo or a go of the project's own passed over where the person has its folder first
/// on PATH.
#[test]
fn a_runner_of_the_projects_own_first_on_path_is_started() -> TestResult {
    let dir = Scratch::new("yi-tests-own")?;
    let mut play = Play::new(&dir, &["rs", "go"])?;
    let machine = play.bin.clone();
    play.bin = play.root.join("bin");
    let mark = |name: &str| dir.join(format!("own-{name}"));
    for name in ["cargo", "cargo-nextest", "go"] {
        let own = format!("touch '{}'", mark(name).display());
        play.stand_in(&play.bin.join(name), &own)?;
    }
    play.bin = PathBuf::from(format!("{}:{}", play.bin.display(), machine.display()));
    ran_all(&play, &dir)?;
    assert!(mark("cargo").exists() && mark("go").exists());
    Ok(())
}

/// Dies with a test debugged beside others or from the folder cargo does not run it in, or with
/// only the app that pressed told of its debugger.
#[test]
fn a_test_is_handed_to_the_debugger_and_every_app_hears_it() -> TestResult {
    let dir = Scratch::new("yi-tests-debug")?;
    let play = Play::new(&dir, &["rs"])?;
    let built = "rs/target/debug/deps/alpha_one-52c6abafa4f7dde8";
    write(&play.root.join(built), "")?;
    let (_daemon, socket) = serve(&dir, &play)?;
    let mut mac = App::new(&socket, &play.root)?;
    let mut phone = App::beside(&mac, &socket, &play.root)?;
    phone.until(Bench::synced)?;
    mac.press(TestsAsk::Debug {
        path: "rs/crates/a/src/deep/mod.rs".to_owned(),
        name: "tests::adds".to_owned(),
    })?;
    mac.until(|bench| bench.debugs() == 1 || bench.said().is_some())?;
    assert_eq!((mac.bench.said(), mac.bench.debugs()), (None, 1));
    phone.until(|bench| bench.run().is_some_and(|run| run.why.is_some()))?;
    assert_eq!(phone.bench.headline(), "The debugger has it");
    assert_eq!(phone.bench.debugs(), 0, "a press of another app's");
    let ran = play.ran();
    let list = "cargo test --color never --tests -p alpha-one -- --list --format terse\n";
    assert_eq!(ran, list);
    for app in [&mut mac, &mut phone] {
        let launch = app.launched()?;
        let at = |path: &str| play.root.join(path).display().to_string();
        assert_eq!(launch.program, at(built));
        let alone = ["--exact", "--nocapture", "--test-threads=1"];
        assert_eq!(launch.args, [&["deep::tests::adds"][..], &alone].concat());
        assert_eq!(launch.cwd, Some(at("rs/crates/a")));
    }
    Ok(())
}

/// Dies with a build that failed said as tests that failed, or its errors without their lines.
#[test]
fn a_build_that_fails_is_the_result_with_its_lines() -> TestResult {
    let dir = Scratch::new("yi-tests-broken")?;
    let play = Play::new(&dir, &["rs", "go"])?;
    let kept = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../runtime/tests/fixtures/testing");
    for (runner, said) in [
        ("cargo-nextest", "nextest-broken.txt"),
        ("go", "go-broken.txt"),
    ] {
        let said = kept.join(said).display().to_string();
        play.stand_in(&play.bin.join(runner), &format!("cat '{said}'; exit 101"))?;
    }
    let app = ran_all(&play, &dir)?;
    let run = app.bench.run().ok_or("no run")?;
    assert_eq!(run.why.as_deref(), Some("The tests did not build"));
    let mut at: Vec<(&str, usize, &str)> = (run.problems.iter())
        .filter_map(|problem| {
            let at = problem.at.as_ref()?;
            Some((at.path.as_str(), at.line, problem.text.lines().next()?))
        })
        .collect();
    at.sort_unstable();
    let whole = "rs/crates/a/tests/whole.rs";
    let wanted = [
        (GO, 33, "undefined: nowhere"),
        (whole, 8, "error[E0308]: mismatched types"),
        (
            whole,
            9,
            "error[E0425]: cannot find function `nowhere` in this scope",
        ),
    ];
    assert_eq!(at, wanted, "{:#?}", run.problems);

    // One test pressed beside its line: the sign there says what came of it.
    let (_daemon, socket) = serve(&dir, &play)?;
    let mut app = App::new(&socket, &play.root)?;
    app.until(Bench::synced)?;
    let (path, name) = ("rs/crates/a/src/lib.rs", "tests::adds");
    let sign = |bench: &Bench| {
        let found = Found {
            name: name.to_owned(),
            line: 1,
        };
        let mut marks = bench.marks(path, vec![found], false).into_iter();
        marks.next().map(|mark| mark.state)
    };
    assert_eq!(sign(&app.bench), Some(TestState::Idle));
    app.press(TestsAsk::Run(TestsOf::One {
        path: path.to_owned(),
        name: name.to_owned(),
    }))?;
    app.until(|bench| bench.run().is_some() && !bench.going())?;
    assert_eq!(sign(&app.bench), Some(TestState::Failed));
    Ok(())
}

fn exchange() -> std::io::Result<Vec<String>> {
    let methods = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../types/tests/fixtures/acp/tests/tests-v1.jsonl");
    let text = std::fs::read_to_string(methods)?;
    Ok(text.lines().map(str::to_owned).collect())
}

/// Dies with any key of an answer moved: every app draws from these recorded bytes.
#[test]
fn a_list_and_a_run_are_answered_as_recorded() -> TestResult {
    let dir = Scratch::new("yi-tests-kept")?;
    let play = Play::new(&dir, &["go"])?;
    let (_daemon, socket) = serve(&dir, &play)?;
    let mut app = App::new(&socket, &play.root)?;
    let lines = exchange()?;
    for pair in lines.chunks(2) {
        let [request, reply] = pair else {
            return Err("a request without its reply".into());
        };
        let request: Value = serde_json::from_str(&request.replace(RECORDED, &app.session))?;
        let id = request["id"].as_str().ok_or("an id")?;
        app.client
            .send(id, "_yi/tests", request["params"].clone())?;
        let mut frames = app.client.read_until(|frame| frame["id"] == id)?;
        let answered = frames.pop().ok_or("no answer")?;
        assert_eq!(serde_json::to_string(&timeless(answered))?, *reply, "{id}");
        let done = |frame: &Value| frame["params"]["update"]["run"]["state"] == "done";
        let runs = matches!(request["params"]["do"].as_str(), Some("run" | "list"));
        if runs && reply.contains("result") && !frames.iter().any(done) {
            app.client.read_until(done)?;
        }
    }
    assert!(play.ran().contains("go test -json"), "{}", play.ran());
    Ok(())
}

fn problems(app: &App) -> Vec<&str> {
    let run = app.bench.run().into_iter();
    run.flat_map(|run| &run.problems)
        .map(|problem| problem.text.as_str())
        .collect()
}

/// Dies with a Go test that ends its program read as a run that went well, or with words a Rust
/// test printed read as the results of others.
#[test]
fn a_go_run_cut_short_and_a_rust_test_that_prints_results_are_told_right() -> TestResult {
    use TestState::{Failed, Idle, Passed};
    let row = |name: &str, state| (name.to_owned(), state);
    let dir = Scratch::new("yi-tests-half")?;
    let play = Play::new(&dir, &["rs", "go"])?;
    std::fs::remove_file(play.bin.join("cargo-nextest"))?;
    let (half, beta) = ("go/half/half_test.go", "rs/crates/b/src/lib.rs");
    let text = "package half\nfunc TestOne(t *testing.T) {}\nfunc TestTwo(t *testing.T) { os.Exit(0) }\n\
                func TestThree(t *testing.T) {}\n";
    write(&play.root.join(half), text)?;
    let text = "mod tests {\n    #[test]\n    fn prints() {}\n    #[test]\n    fn adds() {}\n}\n";
    write(&play.root.join(beta), text)?;
    play.replay("go", "go-half.txt", "", 1)?;
    play.replay("cargo", "cargo-prints.txt", "", 101)?;
    let (_daemon, socket) = serve(&dir, &play)?;
    let mut app = App::new(&socket, &play.root)?;
    let mut run = |path: &str| -> TestResult {
        let path = path.to_owned();
        let last = app.bench.run().map(|run| run.id);
        app.press(TestsAsk::Run(TestsOf::File { path }))?;
        app.until(|bench| {
            bench
                .run()
                .is_some_and(|run| Some(run.id) != last && !run.going())
        })
    };
    run(half)?;
    run(beta)?;
    let wanted = [
        row("TestOne", Passed),
        row("TestTwo", Failed),
        row("TestThree", Idle),
    ];
    assert_eq!(states(&app, half), wanted);
    let wanted = [row("tests::prints", Failed), row("tests::adds", Passed)];
    assert_eq!(states(&app, beta), wanted);
    app.press(TestsAsk::Run(TestsOf::File {
        path: half.to_owned(),
    }))?;
    app.until(|bench| bench.run().is_some_and(|run| run.id == 3 && !run.going()))?;
    let said = "1 test gave no result: go test ended with exit code 1";
    assert_eq!(problems(&app), [said]);
    Ok(())
}

/// Dies with a failed example of a comment that cannot be run again, its failure wiped by the try,
/// or with the tests of another system told as a run that went wrong.
#[test]
fn a_doc_test_runs_again_and_a_build_tag_is_no_failure() -> TestResult {
    use TestState::{Failed, Idle, Passed};
    const DOC: &str = "crates/b/src/lib.rs - held (line 1)";
    let dir = Scratch::new("yi-tests-doc")?;
    let play = Play::new(&dir, &["rs", "go"])?;
    std::fs::remove_file(play.bin.join("cargo-nextest"))?;
    let (beta, linux) = ("rs/crates/b/src/lib.rs", "go/linux/linux_test.go");
    let text = "mod tests {\n    #[test]\n    fn adds() {}\n    #[cfg(target_os = \"none\")]\n    #[test]\n    fn elsewhere() {}\n}\n";
    write(&play.root.join(beta), text)?;
    write(
        &play.root.join(linux),
        "package linux\nfunc TestLinux(t *testing.T) {}\n",
    )?;
    play.replay("go", "go-linux.txt", "", 1)?;
    play.replay("cargo", "cargo-doc.txt", "", 101)?;
    let (_daemon, socket) = serve(&dir, &play)?;
    let mut app = App::new(&socket, &play.root)?;
    let mut run = |of: TestsOf| -> Result<Bench, Box<dyn Error>> {
        let last = app.bench.run().map(|run| run.id);
        app.press(TestsAsk::Run(of))?;
        app.until(|bench| {
            let over = |run: &TestRun| Some(run.id) != last && !run.going();
            bench.synced() && bench.run().is_some_and(over)
        })?;
        Ok(app.bench.clone())
    };
    let state = |bench: &Bench, name: &str| {
        let files = bench.files().iter();
        let files = files.filter(|file| !file.path.starts_with("rs/crates/a/"));
        let mut tests = files.flat_map(|file| &file.tests);
        let test = tests.find(|test| test.name == name);
        test.map(|test| test.state.clone())
    };
    let rows = |bench: &Bench| -> Vec<String> {
        let run = bench.run().into_iter();
        let problems = run.flat_map(|run| &run.problems);
        problems.map(|problem| problem.text.clone()).collect()
    };
    let none = Vec::<String>::new();
    let whole = |path: &str| TestsOf::File {
        path: path.to_owned(),
    };
    let bench = run(TestsOf::All)?;
    assert_eq!(state(&bench, "TestLinux"), Some(Idle));
    assert_eq!(state(&bench, "tests::elsewhere"), Some(Idle));
    let said = bench.headline();
    assert!(said.contains(" not part of this run"), "{said}");
    assert_eq!(rows(&bench), none);
    let bench = run(whole(beta))?;
    assert_eq!(state(&bench, "tests::adds"), Some(Passed));
    assert_eq!(state(&bench, DOC), Some(Failed));
    assert!(bench.headline().ends_with(" · 1 not part of this run"));
    let alone = "cargo test --doc --no-fail-fast --color never -p beta\n";
    play.replay("cargo", "cargo-doc-alone.txt", "", 101)?;
    let doc = TestsOf::One {
        path: "beta doc tests".to_owned(),
        name: DOC.to_owned(),
    };
    for of in [doc.clone(), whole("beta doc tests")] {
        let bench = run(of)?;
        assert!(play.ran().ends_with(alone), "{}", play.ran());
        assert_eq!(state(&bench, DOC), Some(Failed));
        assert_eq!(rows(&bench), none);
    }
    // With the package not building, no example of it runs.
    let cargo = play.bin.join("cargo");
    play.stand_in(&cargo, "echo 'error: could not compile'\nexit 101")?;
    let bench = run(TestsOf::Failed)?;
    assert_eq!(state(&bench, DOC), Some(Failed));
    let broke = |row: &&String| row.starts_with("cargo test ended ");
    let said = rows(&bench);
    assert_eq!(said.iter().filter(broke).count(), 1, "{said:?}");
    // Its line is in its name: moved, it is another, and the one of before is no more.
    let gone = "echo '   Doc-tests beta'; echo 'running 0 tests'; echo 'test result: ok. 0 passed'";
    play.stand_in(&cargo, gone)?;
    run(doc)?;
    app.until(|bench| state(bench, DOC).is_none())
}

/// Dies with the tests of a program that could not start said to be left out of the run, or with
/// their results of an earlier one shown as this one's; and with a doc test judged by the other
/// tests' command, which says it ran none, or what kept it from being built said nowhere.
#[test]
fn a_cargo_run_that_breaks_off_leaves_no_result_that_looks_new() -> TestResult {
    use TestState::{Failed, Passed};
    let dir = Scratch::new("yi-tests-dies")?;
    let play = Play::new(&dir, &["rs"])?;
    std::fs::remove_file(play.bin.join("cargo-nextest"))?;
    let gamma = play.root.join("rs/crates/c");
    write(&gamma.join("Cargo.toml"), "[package]\nname = \"gamma\"\n")?;
    let lib = "/// ```\n/// gamma::f();\n/// ```\npub fn f() {}\n#[test]\nfn t() {}\n";
    write(&gamma.join("src/lib.rs"), lib)?;
    let tests = "#[test]\nfn d1() {}\n#[test]\nfn d2() {}\n";
    write(&gamma.join("tests/dies.rs"), tests)?;
    let program = |of: &str, tests: &str| {
        let all = tests.replace(',', "\n");
        format!("     Running {of}\nrunning 2 tests\n{all}\ntest result: ok.\n")
    };
    let (dies, unit) = (
        "tests/dies.rs (target/debug/deps/dies-fb952b2cd4393c6c)",
        "unittests src/lib.rs (target/debug/deps/gamma-f6b1650f5074c352)",
    );
    let said = |rows: &[String]| format!("cat <<'END'\n{}END", rows.concat());
    let doc = "crates/c/src/lib.rs - f (line 1)";
    let docs = format!("   Doc-tests gamma\nrunning 1 test\ntest {doc} ... FAILED\n");
    let cargo = play.bin.join("cargo");
    let whole = said(&[
        program(dies, "test d1 ... ok,test d2 ... ok"),
        program(unit, "test t ... FAILED"),
        docs,
    ]);
    play.stand_in(&cargo, &format!("{whole}\nexit 101"))?;
    let (_daemon, socket) = serve(&dir, &play)?;
    let mut app = App::new(&socket, &play.root)?;
    let mut run = |of: TestsOf| -> Result<Bench, Box<dyn Error>> {
        let last = app.bench.run().map(|run| run.id);
        app.press(TestsAsk::Run(of))?;
        app.until(|bench| {
            let over = |run: &TestRun| Some(run.id) != last && !run.going();
            bench.synced() && bench.run().is_some_and(over)
        })?;
        Ok(app.bench.clone())
    };
    let test = |bench: &Bench, name: &str| {
        let mut tests = bench.files().iter().flat_map(|file| &file.tests);
        let test = tests.find(|test| test.name == name);
        test.map(|test| (test.state.clone(), test.aside()))
    };
    let rows = |bench: &Bench| -> Vec<String> {
        let problems = bench.run().into_iter().flat_map(|run| &run.problems);
        problems.map(|problem| problem.text.clone()).collect()
    };
    let earlier = |state| Some((state, "from an earlier run".to_owned()));
    let bench = run(TestsOf::All)?;
    for (name, state) in [("d1", Passed), ("t", Failed), (doc, Failed)] {
        let (stood, aside) = test(&bench, name).ok_or(name)?;
        assert!(stood == state && !aside.contains("earlier"), "{name}");
    }
    // The other tests' command says of the doc tests that it ran none.
    let other = said(&[
        program(unit, "test t ... ok"),
        "   Doc-tests gamma\nrunning 0 tests\ntest result: ok.\n".to_owned(),
    ]);
    play.replay("cargo", "cargo-doc-broken.txt", "", 101)?;
    let docs = dir.join("docs");
    std::fs::rename(&cargo, &docs)?;
    let docs = format!("case \"$*\" in *--doc*) exec '{}';; esac", docs.display());
    play.stand_in(&cargo, &format!("{docs}\n{other}"))?;
    let bench = run(TestsOf::Failed)?;
    assert_eq!(test(&bench, "t").map(|(state, _)| state), Some(Passed));
    assert_eq!(test(&bench, doc), earlier(Failed));
    let said = rows(&bench);
    assert!(
        said.len() == 1 && said[0].contains("mismatched types"),
        "{said:?}"
    );
    play.replay("cargo", "cargo-dies.txt", "", 101)?;
    let bench = run(TestsOf::All)?;
    assert_eq!(test(&bench, "d1"), earlier(Passed));
    assert_eq!(test(&bench, "d2"), earlier(Passed));
    let said = rows(&bench);
    let own = said.iter().find(|text| text.contains("dies"));
    let own = own.ok_or_else(|| format!("{said:?}"))?;
    assert!(own.starts_with("The test program dies ended before its first test.\n"));
    assert!(
        own.contains("no libnope.dylib: é") && own.contains("SIGABRT"),
        "{own}"
    );
    Ok(())
}

/// Dies with Run all of a workspace whose root is a package too leaving out every other package.
#[test]
fn a_workspace_whose_root_is_a_package_is_run_whole() -> TestResult {
    let dir = Scratch::new("yi-tests-top")?;
    let play = Play::new(&dir, &["rs"])?;
    let root = play.root.join("rs");
    let manifest = std::fs::read_to_string(root.join("Cargo.toml"))?;
    let package = "[package]\nname = \"top\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
    write(&root.join("Cargo.toml"), &format!("{manifest}{package}"))?;
    let text = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn at_the_top() {}\n}\n";
    write(&root.join("src/lib.rs"), text)?;
    let nextest = play.bin.join("cargo-nextest");
    for (said, code, to) in [
        ("nextest-top.txt", 0, "top"),
        ("nextest-workspace.txt", 100, "whole"),
    ] {
        play.replay("cargo-nextest", said, "", code)?;
        std::fs::rename(&nextest, play.bin.join(to))?;
    }
    let bin = play.bin.display().to_string();
    let script =
        format!("case \" $* \" in *' --workspace '*) exec '{bin}/whole';; esac\nexec '{bin}/top'");
    play.stand_in(&nextest, &script)?;
    let app = ran_all(&play, &dir)?;
    assert_eq!(app.state("tests::at_the_top"), Some(TestState::Passed));
    assert_eq!(app.state("tests::adds_wrong"), Some(TestState::Failed));
    assert_eq!(problems(&app), Vec::<&str>::new());
    std::fs::remove_file(&nextest)?;
    let _app = ran_all(&play, &dir)?;
    let ran = play.ran();
    assert!(ran.ends_with(" --workspace\n"), "{ran}");
    Ok(())
}

/// Dies with the result of a test that printed more than a line may hold lost with what it printed.
#[test]
fn a_failure_that_printed_megabytes_keeps_its_result() -> TestResult {
    let dir = Scratch::new("yi-tests-loud")?;
    let play = Play::new(&dir, &["rs"])?;
    let said = dir.join("said/nextest.txt");
    let text = std::fs::read_to_string(&said)?;
    let printed = "\"stdout\":\"printed";
    let loud = format!("\"stdout\":\"{}printed", "été \\\"\\n".repeat(2_000_000));
    write(&said, &text.replace(printed, &loud))?;
    let app = ran_all(&play, &dir)?;
    let mut tests = app.bench.files().iter().flat_map(|file| &file.tests);
    let wrong = tests.find(|test| test.name == "tests::adds_wrong");
    let wrong = wrong.ok_or("no test")?;
    let at = wrong.at.as_ref().map(|at| at.line);
    assert_eq!((&wrong.state, at), (&TestState::Failed, Some(21)));
    let output = wrong.output.as_deref().unwrap_or_default();
    let all = output.strip_prefix("[… the last ").ok_or(output)?;
    let all = all
        .split(" of ")
        .nth(1)
        .and_then(|rest| rest.split(' ').next());
    let all: usize = all.unwrap_or_default().parse()?;
    assert!(all >= 16_000_000, "{all} bytes are not all it printed");
    assert_eq!(app.state("from_outside"), Some(TestState::Passed));
    Ok(())
}

/// How long a run took and the count its host is at are the parts no two share.
fn timeless(mut frame: Value) -> Value {
    for (part, fixed) in [("/result/run/ms", 0), ("/result/rev", 1)] {
        if let Some(own) = frame.pointer_mut(part) {
            *own = json!(fixed);
        }
    }
    frame
}

/// Dies with the terminal's pane running on its own, its keys running another test than the one
/// picked, a failure without its reason, a chat without the test added to it, or a result that
/// stands as before once its file was edited.
#[test]
fn the_terminal_lists_runs_shows_and_adds_to_the_chat() -> TestResult {
    let dir = Scratch::new("yi-tests-pane")?;
    let play = Play::new(&dir, &["go", "py"])?;
    let (_daemon, socket) = serve(&dir, &play)?;
    let script = "wait-frame 30000 no sessions for this root\n\
         key alt-n\n\
         wait-frame 30000 ask below, or start with\n\
         key alt-shift-t\n\
         wait-frame 30000 12 tests in 3 files\n\
         wait-frame 30000 ≡ Build, import and list\n\
         snap listed\n\
         key a\n\
         wait-frame 30000 TestTable/two_words\n\
         wait-frame 30000 5 failed\n\
         wait-frame 30000 ModuleNotFoundError: No module\n\
         key v\n\
         key down\n\
         key down\n\
         key down\n\
         wait-frame 30000 Add(1, 2) = 3, want 4\n\
         snap failed\n\
         key @\n\
         wait-frame 30000 test TestAddWrong failed\n\
         snap added\n\
         wait-frame 30000 edited since\n\
         snap edited\n\
         key r\n\
         wait-frame 30000 s  TestAddWrong\n\
         wait-frame 30000 go test -json -run\n\
         quit\n";
    let frames = dir.join("frames").display().to_string();
    let extra = ["--frames", &frames, "--size", "150x46"];
    let shown = dir.join("frames/snap-added.txt");
    std::thread::scope(|scope| -> TestResult {
        let edited = scope.spawn(|| -> Result<(), String> {
            wait("no test came to the message box", || shown.exists())
                .map_err(|e| e.to_string())?;
            let file = play.root.join(GO);
            let text = std::fs::read_to_string(&file).map_err(|e| e.to_string())?;
            std::fs::write(&file, format!("{text}// été\n")).map_err(|e| e.to_string())
        });
        crate::console_drive::run_console(&dir, &socket, &play.root, script, &extra)?;
        Ok(edited.join().map_err(|_| "the editor died")??)
    })?;
    let ran = play.ran();
    let last = ran.lines().last().unwrap_or_default();
    assert!(last.contains("^(TestAddWrong)$"), "{ran}");
    Ok(())
}

/// Dies with the terminal's key debugging nothing or another test, or with its debugger left for
/// the person to find.
#[test]
fn the_terminal_hands_the_picked_test_to_its_debugger() -> TestResult {
    let dir = Scratch::new("yi-tests-pane-debug")?;
    let play = Play::new(&dir, &["py"])?;
    let (_daemon, socket) = serve(&dir, &play)?;
    let script = "wait-frame 30000 no sessions for this root\n\
         key alt-n\n\
         wait-frame 30000 ask below, or start with\n\
         key alt-shift-t\n\
         wait-frame 30000 tests in 2 files\n\
         key down\n\
         key down\n\
         wait-frame 30000 debug this\n\
         snap offered\n\
         key d\n\
         wait-frame 30000 debugpy is not in\n\
         snap debugged\n\
         quit\n";
    let frames = dir.join("frames").display().to_string();
    let extra = ["--frames", &frames, "--size", "150x46"];
    crate::console_drive::run_console(&dir, &socket, &play.root, script, &extra)?;
    let ran = play.ran();
    assert!(ran.contains("import debugpy.adapter"), "{ran}");
    assert!(
        !ran.contains("pytest"),
        "it ran outside the debugger: {ran}"
    );
    Ok(())
}
