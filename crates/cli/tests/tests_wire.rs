//! `_yi/tests` through the built binary: apps over the server's socket and the terminal's own
//! pane, on a folder whose runners print what the real ones printed.
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_types::debug::DebugLaunch;
use yi_types::testing::{AcpTestsChanged, Bench, RunState, TestState, TestsAsk, TestsOf};

use crate::daemon::spawn_daemon_from;
use crate::play::{Play, alive, write};
use crate::reaped::Reaped;
use crate::scratch::Scratch;
use crate::serve_daemon::DaemonClient;

type TestResult = Result<(), Box<dyn Error>>;

/// The session the exchange was recorded in.
const RECORDED: &str = "01a2a40c-14c4-794b-9873-1f6b523be3ab";
const GO: &str = "go/calc/calc_test.go";

/// A server that finds the stand-ins and no runner of this machine's own.
fn serve(dir: &Scratch, play: &Play) -> Result<(Reaped, PathBuf), Box<dyn Error>> {
    dir.home()?;
    let home = dir.join("home");
    let mut command = crate::yi_bin::yi_command(&home);
    command.env("PATH", format!("{}:/usr/bin:/bin", play.bin.display()));
    let (daemon, socket) = spawn_daemon_from(command, dir, &home, &["--model", "faux/faux-1"])?;
    Ok((Reaped(daemon), socket))
}

/// One app on a session, reading the tests as every app does.
struct App {
    client: DaemonClient,
    session: String,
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
/// them in a group of its own, and never ends.
fn stuck(play: &Play) -> Result<PathBuf, Box<dyn Error>> {
    let pids = play.root.with_file_name("pids");
    let said = |action: &str, test: &str| {
        json!({"Action": action, "Package": "example.com/shop/calc", "Test": test}).to_string()
    };
    let deep = r#"sh -c "trap '' TERM; echo \$\$ >> '$PIDS'; while :; do sleep 1; done" &"#;
    let script = format!(
        "export PIDS='{}'\necho $$ >> \"$PIDS\"\necho '{}'\necho '{}'\necho '{}'\n{deep}\nset -m\n{deep}\nwait",
        pids.display(),
        said("run", "TestAdd"),
        said("pass", "TestAdd"),
        said("run", "TestAddWrong"),
    );
    play.stand_in(&play.bin.join("go"), &script)?;
    Ok(pids)
}

fn started(pids: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(pids).unwrap_or_default();
    text.lines().map(str::to_owned).collect()
}

fn ended(pids: &Path) -> TestResult {
    let begun = Instant::now();
    loop {
        let left: Vec<String> = started(pids).into_iter().filter(|pid| alive(pid)).collect();
        if left.is_empty() {
            return Ok(());
        }
        if begun.elapsed() > Duration::from_secs(20) {
            return Err(format!("still running: {left:?}").into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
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
    let begun = Instant::now();
    while started(&pids).len() < 3 && begun.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(started(&pids).len(), 3);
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
    ended(&pids)?;
    assert_eq!(play.ran().lines().count(), 1, "{}", play.ran());
    Ok(())
}

/// Dies with a run left behind by the server that started it.
#[test]
fn a_run_ends_with_the_server_that_started_it() -> TestResult {
    let dir = Scratch::new("yi-tests-end")?;
    let play = Play::new(&dir, &["go"])?;
    let pids = stuck(&play)?;
    let (daemon, socket) = serve(&dir, &play)?;
    let mut mac = App::new(&socket, &play.root)?;
    mac.press(TestsAsk::Run(TestsOf::All))?;
    let begun = Instant::now();
    while started(&pids).len() < 3 && begun.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(started(&pids).len(), 3);
    let term = yi_tools::keyless_command("kill")
        .args(["-TERM", &daemon.0.id().to_string()])
        .status()?;
    assert!(term.success());
    ended(&pids)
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
    Ok(())
}

fn exchange() -> std::io::Result<Vec<String>> {
    let methods = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../types/tests/fixtures/acp/methods/tests-v1.jsonl");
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
/// picked, a failure without its reason, or a chat without the test added to it.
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
         key r\n\
         wait-frame 30000 s  TestAddWrong\n\
         quit\n";
    let frames = dir.join("frames").display().to_string();
    let extra = ["--frames", &frames, "--size", "150x46"];
    crate::console_drive::run_console(&dir, &socket, &play.root, script, &extra)?;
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
