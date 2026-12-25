//! The debugger, end to end over recorded adapters: each exchange under `fixtures/dap` is what the
//! real `lldb-dap`, `debugpy` or `js-debug` said, written down by the ignored tests at the end.
use std::error::Error;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use yi_runtime::debug::{Debug, Locate, Native, Place, TOOLS, Tools};
use yi_runtime::draft::answer_in;
use yi_types::debug::{
    Breakpoint, DebugAsk, DebugLaunch, DebugRole, DebugStatus, DebugVariable, DebugView, MAX_LINES,
    PAGE,
};
use yi_types::draft::{DraftAsk, hash};

use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

/// The line each program under `fixtures/dap` works out what is left on, inside `take`.
const SELF: (&str, &str) = ("self", "self.tokens");
/// The bucket's count as each names it, then what opening the list again and again brings into
/// view: `js-debug` pages it, and `debugpy` hangs the rest under a row of its own.
type Opens = (&'static str, &'static [(&'static str, &'static str)]);
const PY: Opens = (
    "bucket.'tokens'",
    &[
        ("bucket.'big'", "bucket.'big'.000"),
        ("bucket.'big'", "bucket.'big'.more"),
        ("bucket.'big'.more", "bucket.'big'.more.100"),
    ],
);
const JS: Opens = (
    "bucket.tokens",
    &[
        ("bucket.big", "bucket.big.99"),
        ("bucket.big", "bucket.big.199"),
        ("bucket.big", "bucket.big.249"),
    ],
);
const C_LINE: u64 = 10;
const PY_LINE: u64 = 6;
const JS_LINE: u64 = 3;

fn fixture(name: &str) -> String {
    let at = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/dap");
    at.join(name).display().to_string()
}

/// The scripted adapter replaying `fixtures/dap/<name>.jsonl` where LLDB would run.
fn fake(name: &str) -> Tools {
    let args = [
        fixture("adapter.py"),
        "replay".to_owned(),
        fixture(&format!("{name}.jsonl")),
    ];
    let args = args.map(|arg| &*arg.leak());
    leaked(Locate::Path("python3"), Box::leak(Box::new(args)))
}

fn leaked(locate: Locate, args: &'static [&'static str]) -> Tools {
    let natives = Box::leak(Box::new([Native {
        name: "LLDB",
        id: "lldb-dap",
        locate,
        args,
    }]));
    Tools { natives, ..TOOLS }
}

/// No debugger of built programs is installed.
const BARE: Tools = Tools {
    natives: &[],
    ..TOOLS
};

fn script(at: &Path, text: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(at.parent().unwrap_or(at))?;
    std::fs::write(at, text)?;
    std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755))
}

#[derive(Default)]
struct Heard {
    view: Mutex<DebugView>,
    moved: Condvar,
}

/// A project folder with one session's debugger, and one app that hears its notices.
struct Rig {
    debug: Debug,
    app: Arc<Heard>,
    place: Place,
    _dir: Arc<Scratch>,
}

impl Rig {
    fn new(tools: Tools) -> Result<Self, Box<dyn Error>> {
        let dir = Arc::new(Scratch::new("yi-debug")?);
        let home = dir.join("home");
        let root = dir.join("repo");
        for folder in [&home, &root] {
            std::fs::create_dir_all(folder)?;
        }
        for file in ["take.py", "take.js", "probe.c"] {
            std::fs::copy(fixture(file), root.join(file))?;
        }
        let root = root.canonicalize()?;
        script(&root.join("probe"), "")?;
        let place = Place {
            home,
            project: root.clone(),
            root,
        };
        Ok(Self::at(place, dir, tools))
    }

    /// A debugger over a folder that is there already, as after Yi starts again.
    fn at(place: Place, dir: Arc<Scratch>, tools: Tools) -> Self {
        let app = Arc::new(Heard::default());
        let hears = Arc::clone(&app);
        let tell = Arc::new(move |changed| {
            let mut view = hears.view.lock().unwrap_or_else(PoisonError::into_inner);
            view.take(changed);
            hears.moved.notify_all();
        });
        Self {
            debug: Debug::new(place.clone(), tools, tell),
            app,
            place,
            _dir: dir,
        }
    }

    fn file(&self, name: &str) -> String {
        self.place.root.join(name).display().to_string()
    }

    fn ask(&self, ask: DebugAsk) -> TestResult {
        self.debug.ask(ask)?;
        Ok(())
    }

    fn launch(&self, program: &str, args: &[&str]) -> TestResult {
        self.ask(DebugAsk::Launch(DebugLaunch {
            program: program.to_owned(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            ..DebugLaunch::default()
        }))
    }

    fn mark(&self, name: &str, line: u64) -> TestResult {
        self.ask(DebugAsk::Break(at(name, line)))
    }

    fn until(
        &self,
        what: &str,
        done: impl Fn(&DebugView) -> bool,
    ) -> Result<DebugView, Box<dyn Error>> {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut view = self.app.view.lock().unwrap_or_else(PoisonError::into_inner);
        while !done(&view) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(format!("never saw {what}: {view:#?}").into());
            }
            let waited = self.app.moved.wait_timeout(view, left);
            view = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
        Ok(view.clone())
    }

    /// The next whole stop at `line`, once the debugger has answered everything about it.
    fn stop(&self, line: u64) -> Result<DebugView, Box<dyn Error>> {
        self.until(&format!("a stop at line {line}"), |view| {
            let state = &view.state;
            state.status == DebugStatus::Paused
                && !state.loading
                && state.frames.first().is_some_and(|frame| frame.line == line)
        })
    }
}

fn at(path: &str, line: u64) -> Breakpoint {
    Breakpoint {
        path: path.to_owned(),
        line,
        ..Breakpoint::default()
    }
}

fn watch(expression: &str) -> DebugAsk {
    DebugAsk::Watch {
        expression: expression.to_owned(),
        n: None,
    }
}

fn expand(id: &str) -> DebugAsk {
    DebugAsk::Expand { id: id.to_owned() }
}

fn variable<'a>(view: &'a DebugView, id: &str) -> Option<&'a DebugVariable> {
    view.state.variables.iter().find(|held| held.id == id)
}

fn value<'a>(view: &'a DebugView, id: &str) -> Option<&'a str> {
    variable(view, id).map(|held| held.value.as_str())
}

fn said(view: &DebugView, text: &str) -> bool {
    view.lines().any(|line| line.text.contains(text))
}

/// The probe stopped at its breakpoint for the first time, `now` watched.
fn first_stop(rig: &Rig) -> Result<DebugView, Box<dyn Error>> {
    rig.mark("probe.c", C_LINE)?;
    rig.ask(watch("now"))?;
    rig.launch("probe", &[])?;
    rig.stop(C_LINE)
}

/// What each recording does past its first stop at `line`: open `held`, step, run on, ask.
fn to_the_answer(
    rig: &Rig,
    (held, tokens): (&str, &str),
    line: u64,
    sum: &str,
) -> Result<DebugView, Box<dyn Error>> {
    rig.ask(expand(held))?;
    rig.until("the opened fields", |view| value(view, tokens) == Some("3"))?;
    rig.ask(DebugAsk::Over)?;
    rig.stop(line + 1)?;
    rig.ask(DebugAsk::Continue)?;
    rig.stop(line)?;
    rig.ask(DebugAsk::Eval {
        text: "left + 40".to_owned(),
    })?;
    rig.until("the answer", |view| said(view, sum))
}

fn to_the_exit(rig: &Rig, name: &str, line: u64) -> Result<DebugView, Box<dyn Error>> {
    rig.ask(DebugAsk::Unbreak {
        path: name.to_owned(),
        line,
    })?;
    rig.ask(DebugAsk::Continue)?;
    rig.until("the exit", |view| view.state.status == DebugStatus::Exited)?;
    rig.until("nothing left running", |_| !rig.debug.live())
}

/// The whole journey through the C program.
fn probe(rig: &Rig) -> Result<DebugView, Box<dyn Error>> {
    first_stop(rig)?;
    to_the_answer(rig, SELF, C_LINE, "= 40")?;
    to_the_exit(rig, "probe.c", C_LINE)
}

/// The whole journey through `take.py` or `take.js`, their 250 numbers opened a page at a time.
fn take(
    rig: &Rig,
    (name, line): (&str, u64),
    argv: &[&str],
    (tokens, opens): Opens,
) -> Result<DebugView, Box<dyn Error>> {
    rig.mark(name, line)?;
    rig.ask(watch("now"))?;
    rig.launch(argv[0], &argv[1..])?;
    rig.stop(line)?;
    rig.ask(expand("bucket"))?;
    rig.until(tokens, |view| variable(view, tokens).is_some())?;
    for (id, brings) in opens {
        rig.ask(expand(id))?;
        rig.until(brings, |view| variable(view, brings).is_some())?;
    }
    rig.ask(DebugAsk::Fold {
        id: opens[0].0.to_owned(),
    })?;
    to_the_answer(rig, ("bucket", tokens), line, "43")?;
    to_the_exit(rig, name, line)
}

#[test]
fn a_launch_stops_at_the_breakpoint_with_stack_variables_and_watch() -> TestResult {
    let rig = Rig::new(fake("lldb-probe"))?;
    let view = first_stop(&rig)?;
    let state = &view.state;
    assert_eq!(
        (state.adapter.as_str(), state.reason.as_str()),
        ("LLDB", "breakpoint")
    );
    assert_eq!(state.frames[0].name, "take");
    assert_eq!(state.frames[0].path, Some(rig.file("probe.c")));
    assert!(state.frames[1].name.contains("main"));
    assert_eq!(
        (value(&view, "left"), value(&view, "now")),
        (Some("0"), Some("0"))
    );
    assert!(
        variable(&view, "self").is_some_and(|held| held.kind.contains("bucket") && held.expandable)
    );
    assert_eq!(
        (
            state.watches[0].expression.as_str(),
            state.watches[0].value.as_str()
        ),
        ("now", "0")
    );
    assert_eq!(
        (state.breakpoints[0].line, state.breakpoints[0].hits),
        (C_LINE, 1)
    );
    assert_eq!(state.threads.len(), 1);
    assert_eq!(state.thread.as_ref(), Some(&state.threads[0].id));
    Ok(())
}

/// Dies with an opened variable closing at every step, or a step not saying what it changed.
#[test]
fn an_opened_variable_stays_open_and_a_step_says_what_it_changed() -> TestResult {
    let rig = Rig::new(fake("lldb-probe"))?;
    first_stop(&rig)?;
    rig.ask(expand("self"))?;
    let view = rig.until("self's fields", |view| {
        value(view, "self.tokens") == Some("3")
    })?;
    let names: Vec<&str> = view
        .state
        .variables
        .iter()
        .map(|held| held.id.as_str())
        .collect();
    let own = names
        .iter()
        .position(|name| *name == "self")
        .ok_or("no self")?;
    assert_eq!(
        names.get(own + 1),
        Some(&"self.tokens"),
        "a child follows its parent"
    );
    rig.ask(DebugAsk::Over)?;
    let view = rig.stop(C_LINE + 1)?;
    let left = variable(&view, "left").ok_or("no left")?;
    assert_eq!((left.value.as_str(), left.was.as_deref()), ("3", Some("0")));
    assert_eq!(variable(&view, "now").ok_or("no now")?.was, None);
    assert_eq!(
        value(&view, "self.tokens"),
        Some("3"),
        "still open after a step"
    );
    Ok(())
}

#[test]
fn a_watch_is_read_again_at_every_stop_and_the_console_answers() -> TestResult {
    let rig = Rig::new(fake("lldb-probe"))?;
    first_stop(&rig)?;
    let view = to_the_answer(&rig, SELF, C_LINE, "= 40")?;
    let watch = &view.state.watches[0];
    assert_eq!(
        (watch.value.as_str(), watch.was.as_deref()),
        ("1", Some("0"))
    );
    assert_eq!(view.state.breakpoints[0].hits, 2);
    let typed = view.lines().find(|line| line.text == "left + 40");
    assert_eq!(typed.map(|line| &line.role), Some(&DebugRole::Input));
    Ok(())
}

#[test]
fn a_breakpoint_taken_off_lets_the_program_run_to_its_exit() -> TestResult {
    let rig = Rig::new(fake("lldb-probe"))?;
    let view = probe(&rig)?;
    assert_eq!(view.state.reason, "exit code 0");
    assert!(said(&view, "left 2"));
    assert!(view.state.frames.is_empty() && view.state.variables.is_empty());
    Ok(())
}

/// The recorded stop on a thread the answer to `threads` does not list, as `lldb-dap` tells of one
/// just started; with `ended`, the debugger has no stack of it either.
fn unlisted(ended: bool) -> Result<(DebugView, u64), Box<dyn Error>> {
    let tape = std::fs::read_to_string(fixture("lldb-probe.jsonl"))?;
    let mut steps = Vec::new();
    for line in tape.lines() {
        steps.push(serde_json::from_str::<serde_json::Value>(line)?);
    }
    let of = |command: &str| {
        let mut steps = steps.iter();
        steps.position(|step| step["dir"] == "recv" && step["msg"]["command"] == command)
    };
    let (listed, stack) = (
        of("threads").ok_or("no threads")?,
        of("stackTrace").ok_or("no stack")?,
    );
    steps.truncate(stack + 1);
    let threads = &mut steps[listed]["msg"]["body"]["threads"][0];
    let stopped = threads["id"].as_u64().ok_or("no thread")?;
    (threads["id"], threads["name"]) = (1.into(), "main".into());
    if ended {
        let (mut ask, mut answer) = (steps[stack - 1].clone(), steps[stack].clone());
        steps[stack]["msg"]["success"] = false.into();
        steps[stack]["msg"]["message"] = "no such thread".into();
        ask["msg"]["arguments"]["threadId"] = 1.into();
        let seq = ask["msg"]["seq"].as_u64().ok_or("no seq")? + 1;
        ask["msg"]["seq"] = seq.into();
        answer["msg"]["request_seq"] = seq.into();
        steps.extend([ask, answer]);
    }
    let dir = Scratch::new("yi-debug-tape")?;
    let at = dir.join("tape.jsonl").display().to_string();
    let steps: Vec<String> = steps.iter().map(ToString::to_string).collect();
    std::fs::write(&at, steps.join("\n"))?;
    let tools = {
        let args = [fixture("adapter.py"), "replay".to_owned(), at.clone()];
        let args = args.map(|arg| &*arg.leak());
        leaked(Locate::Path("python3"), Box::leak(Box::new(args)))
    };
    let rig = Rig::new(tools)?;
    rig.mark("probe.c", C_LINE)?;
    rig.launch("probe", &[])?;
    let view = rig.until("the stack", |view| !view.state.frames.is_empty())?;
    Ok((view, stopped))
}

/// Dies with the first thread shown for the one that stopped, or with a thread that has ended
/// left on screen with nothing under it.
#[test]
fn a_stop_shows_its_own_thread_even_when_the_debugger_does_not_list_it_yet() -> TestResult {
    let ids = |view: &DebugView| -> Vec<String> {
        let threads = view.state.threads.iter();
        threads.map(|thread| thread.id.clone()).collect()
    };
    let (view, stopped) = unlisted(false)?;
    let shown = view.state.thread.clone().ok_or("no thread")?;
    assert!(shown.ends_with(&format!(".{stopped}")), "{shown}");
    assert_eq!(ids(&view).len(), 2, "{:?}", ids(&view));
    assert!(ids(&view).contains(&shown), "{:?}", ids(&view));
    let (view, _) = unlisted(true)?;
    let main = view.state.thread.clone().ok_or("no thread")?;
    assert!(main.ends_with(".1"), "{main}");
    assert_eq!(ids(&view), [main]);
    assert!(said(&view, "no such thread"));
    Ok(())
}

/// Puts a Python in the project's environment whose `debugpy` is the recording of the real one.
fn fake_python(rig: &Rig) -> TestResult {
    let (adapter, log) = (fixture("adapter.py"), fixture("debugpy-take.jsonl"));
    let own =
        format!("#!/bin/sh\n[ \"$1\" = -m ] && exec python3 '{adapter}' replay '{log}'\nexit 0\n");
    Ok(script(&rig.place.root.join(".venv/bin/python"), &own)?)
}

/// A `node` in the project's folder that is the recording of `js-debug`'s server, and an empty
/// file where the real server would be.
fn fake_node(rig: &Rig) -> TestResult {
    let (adapter, log) = (fixture("adapter.py"), fixture("js-debug-take.jsonl"));
    let own = format!("#!/bin/sh\nexec python3 '{adapter}' serve '{log}' \"$2\"\n");
    script(&rig.place.root.join("node"), &own)?;
    let server = ".yi/debug/js-debug/src/dapDebugServer.js";
    Ok(script(&rig.place.home.join(server), "")?)
}

#[test]
fn python_runs_under_debugpy_from_the_projects_own_environment() -> TestResult {
    let rig = Rig::new(BARE)?;
    fake_python(&rig)?;
    let view = take(&rig, ("take.py", PY_LINE), &["take.py", "--é"], PY)?;
    assert_eq!(
        (view.state.adapter.as_str(), view.state.reason.as_str()),
        ("debugpy", "exit code 0")
    );
    assert!(
        said(&view, "left 3 ['--é']"),
        "the arguments reach the program: {view:#?}"
    );
    Ok(())
}

/// Dies with the program's own session refused, as every ask of an adapter was before: `js-debug`
/// opens one connection for itself and asks the client for another for each process.
#[test]
fn javascript_runs_in_the_session_js_debug_asks_for() -> TestResult {
    let rig = Rig::new(BARE)?;
    fake_node(&rig)?;
    let view = take(
        &rig,
        ("take.js", JS_LINE),
        &["./node", "take.js", "--é"],
        JS,
    )?;
    assert_eq!(view.state.adapter, "js-debug");
    assert!(said(&view, "left 3"), "{view:#?}");
    assert_eq!(view.state.breakpoints.len(), 0);
    Ok(())
}

#[test]
fn a_debugger_that_is_not_installed_shows_the_command_that_installs_it() -> TestResult {
    let rig = Rig::new(BARE)?;
    let missing = |program: &str| -> Result<String, Box<dyn Error>> {
        let launch = DebugLaunch::typed(program)?;
        let asked = rig
            .debug
            .ask(DebugAsk::Launch(launch))?
            .state
            .ok_or("no state")?;
        let view = rig.until("a refusal", |view| {
            view.state.status == DebugStatus::Missing && view.state.rev > asked.rev
        })?;
        assert!(said(&view, &view.state.reason));
        Ok(view.state.reason)
    };
    let install = if cfg!(target_os = "macos") {
        "xcode-select --install"
    } else {
        "sudo apt install gdb"
    };
    assert!(missing("probe")?.ends_with(&format!("run: {install}")));
    // A Python with no debugpy in it, in the environment each tool makes.
    let env = rig.place.root.join(".venv");
    script(&env.join("bin/python"), "#!/bin/sh\nexit 1\n")?;
    let python = rig.file(".venv/bin/python");
    assert_eq!(
        missing("take.py")?,
        format!("debugpy is not in {python}. To install it, run: {python} -m pip install debugpy")
    );
    std::fs::write(env.join("pyvenv.cfg"), "home = /x\nuv = 0.9.2\n")?;
    assert!(
        missing("./take.py")?.ends_with(&format!("run: uv pip install --python {python} debugpy"))
    );
    std::fs::write(rig.place.root.join("uv.lock"), "")?;
    let root = rig.place.root.display();
    assert!(missing("take.py")?.ends_with(&format!("run: cd {root} && uv add --dev debugpy")));
    script(&rig.place.root.join("node"), "#!/bin/sh\n")?;
    let why = missing("node")?;
    assert!(
        why.contains(
            "run: mkdir -p ~/.yi/debug && curl -fsSL https://github.com/microsoft/vscode-js-debug/"
        ),
        "{why}"
    );
    Ok(())
}

/// Dies with a file that does not build shown as nothing but "could not build it".
#[test]
fn a_file_that_does_not_build_shows_the_compilers_own_errors() -> TestResult {
    let rig = Rig::new(BARE)?;
    let manifest = "[package]\nname = \"probe\"\nedition = \"2024\"\n[workspace]\n";
    std::fs::write(rig.place.root.join("Cargo.toml"), manifest)?;
    std::fs::create_dir_all(rig.place.root.join("src"))?;
    std::fs::write(
        rig.place.root.join("src/main.rs"),
        "fn main() {\n    let é: u8 = \"日本\";\n}\n",
    )?;
    rig.launch("src/main.rs", &[])?;
    let view = rig.until("the build's end", |view| {
        view.state.status == DebugStatus::Failed
    })?;
    assert!(said(&view, "error[E0308]: mismatched types"), "{view:#?}");
    assert!(said(&view, "let é: u8 = \"日本\";"));
    assert_eq!(
        view.state.reason,
        "cargo could not build it; its errors are in the output"
    );
    Ok(())
}

#[test]
fn a_launch_that_cannot_run_says_why_and_the_next_one_works() -> TestResult {
    let rig = Rig::new(fake("lldb-dies"))?;
    rig.launch("probe", &[])?;
    let died = rig.until("the end", |view| view.state.status == DebugStatus::Failed)?;
    assert!(
        died.state.reason.contains("closed its output"),
        "{}",
        died.state.reason
    );
    rig.launch("no/such/program", &[])?;
    let gone = rig.until("a refusal", |view| view.state.reason.contains("no file"))?;
    assert!(said(&gone, "no/such/program"));
    rig.ask(DebugAsk::Continue)?;
    rig.until("a refusal", |view| said(view, "the program is not paused"))?;
    rig.ask(DebugAsk::Stop)?;
    rig.until("a refusal", |view| {
        said(view, "no program is being debugged")
    })?;
    let large = Rig::new(fake("lldb-too-large"))?;
    large.launch("probe", &[])?;
    let large = large.until("the end", |view| view.state.status == DebugStatus::Failed)?;
    assert!(
        large.state.reason.contains("16777217"),
        "{}",
        large.state.reason
    );
    Ok(())
}

/// Only an adapter that never answers at all is given up; nothing else ends on a clock.
#[test]
fn a_debugger_that_never_answers_is_given_up_at_its_limit() -> TestResult {
    let tools = Tools {
        start: Duration::from_millis(300),
        ..fake("lldb-silent")
    };
    let rig = Rig::new(tools)?;
    rig.launch("probe", &[])?;
    let view = rig.until("the end", |view| view.state.status == DebugStatus::Failed)?;
    assert!(
        view.state.reason.contains("has not answered initialize"),
        "{}",
        view.state.reason
    );
    Ok(())
}

/// Dies with a program ended because its debugger was slow: a late answer is said and waited for.
#[test]
fn a_paused_program_is_not_ended_by_a_late_answer() -> TestResult {
    let text = std::fs::read_to_string(fixture("lldb-probe.jsonl"))?;
    // The recording to its first whole stop, after which the adapter reads and says nothing.
    let watched = text
        .lines()
        .position(|line| line.contains("\"command\": \"evaluate\"") && line.contains("\"recv\""));
    let kept: Vec<&str> = text.lines().take(watched.ok_or("no watch")? + 1).collect();
    let dir = Scratch::new("yi-debug-late")?;
    std::fs::write(dir.join("late.jsonl"), kept.join("\n"))?;
    let late = dir.join("late").display().to_string();
    let tools = Tools {
        answer: Duration::from_millis(300),
        ..fake(&late)
    };
    let rig = Rig::new(tools)?;
    first_stop(&rig)?;
    rig.ask(DebugAsk::Eval {
        text: "1".to_owned(),
    })?;
    let words = "it is still waited for, and Stop ends it";
    let view = rig.until("the word of it", |view| said(view, words))?;
    assert_eq!(view.state.status, DebugStatus::Paused);
    assert!(rig.debug.live());
    rig.ask(DebugAsk::Stop)?;
    rig.until("the end", |_| !rig.debug.live())?;
    Ok(())
}

/// Dies with breakpoints lost when Yi starts again, or kept apart in a second checkout.
#[test]
fn breakpoints_are_the_projects_and_outlive_yi() -> TestResult {
    let rig = Rig::new(BARE)?;
    rig.ask(DebugAsk::Break(Breakpoint {
        condition: Some("name == \"日本\"".to_owned()),
        ..at("take.py", 6)
    }))?;
    rig.ask(DebugAsk::Break(Breakpoint {
        log: Some("left {left}".to_owned()),
        off: true,
        ..at("é.py", 2)
    }))?;
    let (place, dir) = (rig.place.clone(), Arc::clone(&rig._dir));
    drop(rig);
    let lane = dir.join("lane");
    std::fs::create_dir_all(&lane)?;
    let there = Place {
        root: lane.canonicalize()?,
        ..place.clone()
    };
    let (again, other) = (
        Rig::at(place, Arc::clone(&dir), BARE),
        Rig::at(there, dir, BARE),
    );
    let look = |rig: &Rig| -> Result<Vec<Breakpoint>, Box<dyn Error>> {
        let whole = rig.debug.ask(DebugAsk::Look)?;
        Ok(whole.state.ok_or("no state")?.breakpoints)
    };
    for rig in [&again, &other] {
        let marks = look(rig)?;
        assert_eq!(marks[0].path, rig.file("take.py"));
        assert_eq!(marks[0].condition.as_deref(), Some("name == \"日本\""));
        assert_eq!(
            (marks[1].log.as_deref(), marks[1].off),
            (Some("left {left}"), true)
        );
    }
    other.ask(DebugAsk::Unbreak {
        path: other.file("take.py"),
        line: 6,
    })?;
    let view = again.until("the other's change", |view| {
        view.state.breakpoints.len() == 1
    })?;
    assert_eq!(view.state.breakpoints[0].path, again.file("é.py"));
    Ok(())
}

/// Dies with a breakpoint left on the line number while its text moved away under a draft.
#[test]
fn a_breakpoint_follows_its_line_through_a_draft() -> TestResult {
    let rig = Rig::new(fake("lldb-probe"))?;
    first_stop(&rig)?;
    let text = std::fs::read_to_string(rig.file("probe.c"))?;
    let edit = |over: &str, put: &str, cut: usize| DraftAsk::Edit {
        at: 0,
        cut,
        put: put.to_owned(),
        over: hash(over.as_bytes()),
        hash: hash(format!("{put}{}", over.get(cut..).unwrap_or_default()).as_bytes()),
        was: None,
        base: None,
    };
    let put = "// 日本\n\n";
    answer_in(&rig.place, "probe.c", edit(&text, put, 0))?;
    let view = rig.until("the mark two lines down", |view| {
        view.state.breakpoints[0].line == C_LINE + 2
    })?;
    assert_eq!(
        view.state.breakpoints[0].hits, 1,
        "the running program keeps its own stop"
    );
    let typed = format!("{put}{text}");
    let gone = DraftAsk::Drop {
        hash: hash(typed.as_bytes()),
    };
    answer_in(&rig.place, "probe.c", gone)?;
    rig.until("the mark back", |view| {
        view.state.breakpoints[0].line == C_LINE
    })?;
    Ok(())
}

/// Dies with the unsaved text's line sent for the saved file's, which is what runs.
#[test]
fn a_run_under_unsaved_edits_stops_at_the_saved_files_line_and_says_so() -> TestResult {
    let rig = Rig::new(fake("lldb-probe"))?;
    let text = std::fs::read_to_string(rig.file("probe.c"))?;
    let typed = format!("//\n{text}");
    let edit = DraftAsk::Edit {
        at: 0,
        cut: 0,
        put: "//\n".to_owned(),
        over: hash(text.as_bytes()),
        hash: hash(typed.as_bytes()),
        was: None,
        base: None,
    };
    answer_in(&rig.place, "probe.c", edit)?;
    rig.mark("probe.c", C_LINE + 1)?;
    rig.ask(watch("now"))?;
    rig.launch("probe", &[])?;
    let view = rig.stop(C_LINE + 1)?;
    assert_eq!(view.state.breakpoints[0].hits, 1);
    assert!(said(
        &view,
        "probe.c has unsaved edits: the saved file is what runs"
    ));
    Ok(())
}

/// The tests stage's way in: the stop is this run's alone.
#[test]
fn a_command_line_stops_at_a_line_nobody_marked() -> TestResult {
    let rig = Rig::new(fake("lldb-probe"))?;
    rig.ask(watch("now"))?;
    let stop = ("probe.c".to_owned(), C_LINE);
    rig.debug.command(&["probe".to_owned()], None, stop)?;
    let view = rig.stop(C_LINE)?;
    assert_eq!(view.state.breakpoints.len(), 1);
    rig.ask(DebugAsk::Stop)?;
    rig.until("the stop gone", |view| {
        !rig.debug.live() && view.state.breakpoints.is_empty()
    })?;
    Ok(())
}

#[test]
fn what_the_model_reads_moves_nothing() -> TestResult {
    let rig = Rig::new(fake("lldb-probe"))?;
    let idle = rig.debug.page("")?;
    assert!(idle.starts_with("idle"), "{idle}");
    let before = first_stop(&rig)?;
    let page = rig.debug.page("")?;
    assert!(page.starts_with("paused · probe · breakpoint\n"), "{page}");
    let path = rig.file("probe.c");
    for row in [
        &format!("#0 take {path}:{C_LINE} (shown)"),
        "left: unsigned int = 0",
        "now = 0",
    ] {
        assert!(page.lines().any(|line| line == row), "no {row} in {page}");
    }
    let held = rig.debug.page("self")?;
    assert!(held.contains("self.tokens: unsigned int = 3"), "{held}");
    let refused = rig.debug.page("nothing").err().ok_or("found nothing")?;
    assert!(refused.contains("read debug:// for those it has"));
    let after = rig.stop(C_LINE)?;
    assert_eq!(after.state.frames, before.state.frames);
    assert_eq!(after.state.breakpoints, before.state.breakpoints);
    Ok(())
}

/// A stop under `lldb-dap` whose lists and texts hold what `PAGE`, `MAX_LINES` and a cell's 2,000
/// characters allow, and `over` more of each. Only the counts are made up.
fn full(over: usize) -> Result<Rig, Box<dyn Error>> {
    let text = std::fs::read_to_string(fixture("lldb-probe.jsonl"))?;
    let mut steps = Vec::new();
    for line in text.lines() {
        let mut step: serde_json::Value = serde_json::from_str(line)?;
        let (from, named) = (step["dir"].clone(), step["msg"]["command"].clone());
        let body = &mut step["msg"]["body"];
        if from == "recv" && named == "stackTrace" {
            let frame = body["stackFrames"][0].clone();
            body["stackFrames"] = vec![frame; PAGE].into();
            body["totalFrames"] = (PAGE + over).into();
        }
        if from == "recv" && named == "variables" {
            let held = |n: usize| {
                let value = "日".repeat(if n == 0 { 2000 + over } else { 1 });
                serde_json::json!({"name": format!("v{n}"), "value": value, "variablesReference": 0})
            };
            body["variables"] = (0..PAGE + over).map(held).collect();
        }
        if step["msg"]["event"] == "stopped" {
            let output: String = (0..MAX_LINES + over)
                .map(|n| format!("line {n}\n"))
                .collect();
            let event =
                serde_json::json!({"type": "event", "event": "output", "body": {"output": output}});
            steps.push(serde_json::json!({"dir": "recv", "msg": event}).to_string());
        }
        steps.push(step.to_string());
        if from == "recv" && named == "evaluate" {
            break;
        }
    }
    let dir = Scratch::new("yi-debug-full")?;
    std::fs::write(dir.join("full.jsonl"), steps.join("\n"))?;
    let rig = Rig::new(fake(&dir.join("full").display().to_string()))?;
    first_stop(&rig)?;
    rig.until("the first number", |view| variable(view, "v0").is_some())?;
    Ok(rig)
}

/// Dies with a list or a text cut and nothing said, or a cut said where nothing is missing.
#[test]
fn every_limit_says_what_it_cut_and_nothing_at_the_limit() -> TestResult {
    let rig = full(0)?;
    let page = rig.debug.page("more/output")?;
    assert!(!page.contains("[…"), "nothing is over a limit: {page}");
    let rig = full(1)?;
    let page = rig.debug.page("more/output")?;
    for row in [
        "[… 100 of 101 frames (100 at a time); read debug://more/frames for the next]",
        "[… 100 of 101 variables (100 at a time); read debug://more/variables for the next]",
        "[… newest 500 of 501 lines (MAX_LINES 500); older ones are not kept]",
    ] {
        assert!(page.lines().any(|line| line == row), "no {row} in {page}");
    }
    assert!(page.contains(
        "日 [… 2000 of 2001 characters (MAX_CELL 2000); evaluate a part of it to read on]"
    ));
    let short = rig.debug.page("")?;
    assert!(short.contains(
        "[… newest 50 of 500 lines (TAIL 50); read debug://more/output for every line kept]"
    ));
    // The remedy the row names, run: the last variable comes and the row goes.
    let page = rig.debug.page("more/variables")?;
    assert!(page.contains("v100 = 日"), "{page}");
    assert!(!page.contains("variables (100 at a time)"));
    Ok(())
}

fn gone(pid: &str) -> bool {
    let mut ps = yi_tools::command("ps");
    ps.args(["-o", "stat=", "-p", pid]);
    // A zombie has ended: only its parent has yet to read how.
    ps.output().is_ok_and(|out| {
        let stat = String::from_utf8_lossy(&out.stdout).into_owned();
        stat.trim().is_empty() || stat.trim().starts_with('Z')
    })
}

/// Dies with a program left behind: this one, and the adapter that started it, read nothing and
/// so never learn that Yi went.
#[test]
fn the_adapter_and_its_program_end_with_the_session() -> TestResult {
    let dir = Scratch::new("yi-debug-deaf")?;
    let (deaf, pid) = (dir.join("deaf"), dir.join("pid"));
    let own = "#!/bin/sh\nsleep 600 &\necho $! > \"$1.new\"\nmv \"$1.new\" \"$1\"\nwait\n";
    script(&deaf, own)?;
    let deaf: &'static str = deaf.display().to_string().leak();
    let args = [&*pid.display().to_string().leak()];
    let rig = Rig::new(leaked(Locate::At(deaf), Box::leak(Box::new(args))))?;
    rig.launch("probe", &[])?;
    let deadline = Instant::now() + Duration::from_secs(30);
    while !pid.is_file() {
        assert!(Instant::now() < deadline, "the adapter never started");
        std::thread::sleep(Duration::from_millis(10));
    }
    let program = std::fs::read_to_string(&pid)?.trim().to_owned();
    assert!(!gone(&program));
    drop(rig);
    assert!(gone(&program), "{program} outlived its session");
    Ok(())
}

/// Whether this machine has the real debugger a journey needs; one without it says so and passes.
fn has(program: &str, args: &[&str]) -> bool {
    let mut command = yi_tools::command(program);
    command
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let has = command.status().is_ok_and(|status| status.success());
    if !has {
        eprintln!("skipped: {program} {} fails here", args.join(" "));
    }
    has
}

/// Writes `target/dap/<name>.jsonl` between Yi and a real debugger. Each fixture is that file with
/// the scratch folder's paths scrubbed.
fn log(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/dap");
    std::fs::create_dir_all(&folder)?;
    Ok(folder.canonicalize()?.join(format!("{name}.jsonl")))
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn the_real_lldb_debugs_the_probe() -> TestResult {
    if !has("xcrun", &["-f", "lldb-dap"]) || !has("cc", &["--version"]) {
        return Ok(());
    }
    let xcrun = yi_tools::run_captured_until(
        {
            let mut command = yi_tools::command("xcrun");
            command.args(["-f", "lldb-dap"]);
            command
        },
        None,
        None,
        Duration::from_secs(20),
        4096,
    )?;
    let log = log("lldb-probe")?.display().to_string();
    let args = [
        fixture("adapter.py"),
        "record".to_owned(),
        log,
        xcrun.stdout.trim().to_owned(),
    ];
    let args = args.map(|arg| &*arg.leak());
    let rig = Rig::new(leaked(Locate::Path("python3"), Box::leak(Box::new(args))))?;
    let mut cc = yi_tools::command("cc");
    cc.args(["-g", "-O0", "-o", "probe", "probe.c"])
        .current_dir(&rig.place.root);
    assert!(cc.status()?.success());
    probe(&rig)?;
    Ok(())
}

/// Dies with a person's own running program ended because they stopped looking at it.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn the_real_lldb_attaches_to_a_program_and_leaves_it_running() -> TestResult {
    if !has("xcrun", &["-f", "lldb-dap"]) || !has("cc", &["--version"]) {
        return Ok(());
    }
    let rig = Rig::new(yi_runtime::debug::TOOLS)?;
    let root = &rig.place.root;
    let text = "#include <unistd.h>\nint main(void) { for (;;) usleep(10000); }\n";
    std::fs::write(root.join("wait.c"), text)?;
    let mut cc = yi_tools::command("cc");
    cc.args(["-g", "-o", "wait", "wait.c"]).current_dir(root);
    assert!(cc.status()?.success());
    let mut theirs = yi_tools::command(root.join("wait")).spawn()?;
    let pid = theirs.id();
    let seen = (|| {
        rig.ask(DebugAsk::Attach { pid })?;
        rig.until("it runs or stands", |view| {
            matches!(
                view.state.status,
                DebugStatus::Running | DebugStatus::Paused
            )
        })?;
        rig.ask(DebugAsk::Pause)?;
        rig.until("its frames", |view| {
            view.state.frames.iter().any(|frame| frame.name == "main")
        })?;
        rig.ask(DebugAsk::Stop)?;
        rig.until("the end", |_| !rig.debug.live())
    })();
    let left = !gone(&pid.to_string());
    theirs.kill().ok();
    theirs.wait().ok();
    seen?;
    assert!(left, "the program ended with its debugger");
    Ok(())
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn the_real_debugpy_debugs_a_python_file() -> TestResult {
    if !has("python3", &["-c", "import debugpy"]) {
        return Ok(());
    }
    let rig = Rig::new(BARE)?;
    let (adapter, log) = (fixture("adapter.py"), log("debugpy-take")?);
    let own = format!(
        "#!/bin/sh\n[ \"$1 $2\" = \"-m debugpy.adapter\" ] && exec python3 '{adapter}' record '{}' python3 \"$@\"\nexec python3 \"$@\"\n",
        log.display()
    );
    script(&rig.place.root.join(".venv/bin/python"), &own)?;
    take(&rig, ("take.py", PY_LINE), &["take.py", "--é"], PY)?;
    Ok(())
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn the_real_js_debug_debugs_a_node_program() -> TestResult {
    let rig = Rig::new(BARE)?;
    let server = ".yi/debug/js-debug/src/dapDebugServer.js";
    let real = PathBuf::from(std::env::var("HOME")?).join(server);
    if !has("node", &["--version"]) || !has("test", &["-f", &real.display().to_string()]) {
        return Ok(());
    }
    let argv = [
        fixture("adapter.py"),
        "record-server".to_owned(),
        log("js-debug-take")?.display().to_string(),
        "node".to_owned(),
        real.display().to_string(),
    ];
    let shim = format!(
        "require('child_process').spawn('python3', [...{argv:?}, process.argv[2]], {{stdio: 'inherit'}});\n"
    );
    script(&rig.place.home.join(server), &shim)?;
    take(&rig, ("take.js", JS_LINE), &["take.js", "--é"], JS)?;
    Ok(())
}
