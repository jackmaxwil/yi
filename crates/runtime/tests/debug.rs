//! The debugger, end to end over recorded adapters: each exchange under `fixtures/dap` is what the
//! real `lldb-dap`, `debugpy` or `js-debug` said, written down by the ignored tests at the end.
use std::error::Error;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use yi_runtime::debug::{Debug, Native, Place, TOOLS, Tools, held, of};
use yi_runtime::draft::answer;
use yi_tools::jobs::JobOwner;
use yi_types::debug::{
    Breakpoint, DebugAsk, DebugLaunch, DebugRole, DebugStatus, DebugVariable, DebugView, MAX_LINES,
    PAGE, StoredBreakpoints, breakpoints_file,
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
    leaked(&[
        "python3",
        &fixture("adapter.py"),
        "replay",
        &fixture(&format!("{name}.jsonl")),
    ])
}

fn leaked(argv: &[&str]) -> Tools {
    let argv: Vec<&'static str> = argv.iter().map(|arg| &*(*arg).to_owned().leak()).collect();
    let natives = Box::leak(Box::new([Native {
        name: "LLDB",
        id: "lldb-dap",
        argv: argv.leak(),
    }]));
    Tools { natives, ..TOOLS }
}

/// No debugger of built programs is installed.
const BARE: Tools = Tools {
    natives: &[],
    ..TOOLS
};

/// Linux runs no text without its first line, where macOS hands it to the shell.
fn script(at: &Path, text: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(at.parent().unwrap_or(at))?;
    let first = if text.starts_with("#!") {
        ""
    } else {
        "#!/bin/sh\n"
    };
    std::fs::write(at, format!("{first}{text}"))?;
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
    rig.until("the answer", |view| said(view, sum) && !view.state.loading)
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
    let tools = leaked(&["python3", &fixture("adapter.py"), "replay", &at]);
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
    let own = format!("[ \"$1\" = -m ] && exec python3 '{adapter}' replay '{log}'\nexit 0\n");
    Ok(script(&rig.place.root.join(".venv/bin/python"), &own)?)
}

/// A `node` in the project's folder that is the recording of `js-debug`'s server, and an empty
/// file where the real server would be.
fn fake_node(rig: &Rig, name: &str) -> TestResult {
    let (adapter, log) = (fixture("adapter.py"), fixture(name));
    let own = format!("exec python3 '{adapter}' serve '{log}' \"$2\"\n");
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
    fake_node(&rig, "js-debug-take.jsonl")?;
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
    let env = rig.place.root.join(".venv");
    script(&env.join("bin/python"), "exit 1")?;
    let python = rig.file(".venv/bin/python");
    assert_eq!(
        missing("take.py")?,
        format!("debugpy is not in {python}. To install it, run: {python} -m pip install debugpy")
    );
    std::fs::write(env.join("pyvenv.cfg"), "home = /usr/bin\nuv = 0.9.1\n")?;
    assert_eq!(
        missing("take.py")?,
        format!(
            "debugpy is not in {python}. To install it, run: uv pip install --python {python} debugpy"
        )
    );
    script(&rig.place.root.join("node"), "")?;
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
    // LLDB puts its reason in the answer's body and sends no `message`.
    refused(&Rig::new(fake("lldb-refuses"))?)?;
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
    answer(
        &rig.place.home,
        &rig.place.root,
        "probe.c",
        edit(&text, put, 0),
    )?;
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
    answer(&rig.place.home, &rig.place.root, "probe.c", gone)?;
    rig.until("the mark back", |view| {
        view.state.breakpoints[0].line == C_LINE
    })?;
    Ok(())
}

/// Dies with the unsaved text's line sent for the saved file's, which is what runs.
#[test]
fn a_run_under_unsaved_edits_stops_at_the_saved_files_line_and_says_so() -> TestResult {
    let rig = Rig::new(fake("lldb-probe"))?;
    type_above(&rig)?;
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

/// Puts a line over the first of `probe.c` and does not save it.
fn type_above(rig: &Rig) -> TestResult {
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
    answer(&rig.place.home, &rig.place.root, "probe.c", edit)?;
    Ok(())
}

/// The tests stage's way in: the stop is this run's alone, and is on a line of the saved file,
/// which runs, wherever the words not saved have put that line.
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
    type_above(&rig)?;
    let stop = ("probe.c".to_owned(), C_LINE);
    rig.debug.command(&["probe".to_owned()], None, stop)?;
    rig.stop(C_LINE + 1)?;
    Ok(())
}

/// Dies with the stop of one run left among the person's own once its program came to its end, or
/// one that the person takes away there still set.
#[test]
fn the_stop_of_one_run_goes_with_it_and_a_persons_own_stays() -> TestResult {
    let rig = Rig::new(BARE)?;
    let act = format!("exec python3 '{}' act", fixture("adapter.py"));
    own_python(&rig, "exit 0", &act)?;
    let run = || {
        let words = [".venv/bin/python", "take.py"].map(str::to_owned);
        rig.debug.command(&words, None, ("take.py".to_owned(), 4))?;
        rig.until("a whole stop", stands)
    };
    let marks = |view: &DebugView| -> Vec<u64> {
        let marks = view.state.breakpoints.iter();
        marks.map(|mark| mark.line).collect()
    };
    let leaves = |wanted: &[u64]| -> TestResult {
        rig.ask(DebugAsk::Eval {
            text: "exit".to_owned(),
        })?;
        rig.until("the end", |view| {
            view.state.status == DebugStatus::Exited && marks(view) == wanted
        })?;
        Ok(())
    };
    rig.mark("take.py", 6)?;
    assert_eq!(marks(&run()?), [6, 4]);
    leaves(&[6])?;
    run()?;
    let path = "take.py".to_owned();
    rig.ask(DebugAsk::Unbreak { path, line: 4 })?;
    rig.until("the stop taken away", |view| marks(view) == [6])?;
    leaves(&[6])?;
    rig.mark("take.py", 4)?;
    assert_eq!(marks(&run()?), [6, 4]);
    leaves(&[6, 4])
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
        "left = 0 (unsigned int)",
        "now = 0",
    ] {
        assert!(page.lines().any(|line| line == row), "no {row} in {page}");
    }
    rig.ask(expand("self"))?;
    rig.until("self's fields", |view| {
        value(view, "self.tokens") == Some("3")
    })?;
    let held = rig.debug.page("self")?;
    assert!(held.contains("self.tokens = 3 (unsigned int)"), "{held}");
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
    let page = rig.debug.page("")?;
    assert!(!page.contains("[…"), "nothing is over a limit: {page}");
    let rig = full(1)?;
    let page = rig.debug.page("")?;
    let more = "(100 at a time); the user can bring more in the debugger of their app]";
    for row in [
        &format!("[… 100 of 101 frames {more}"),
        &format!("[… 100 of 101 variables {more}"),
        "[… newest 500 of 501 lines (MAX_LINES 500); older ones are not kept]",
    ] {
        assert!(page.lines().any(|line| line == row), "no {row} in {page}");
    }
    assert!(page.contains(
        "日 [… 2000 of 2001 characters (MAX_CELL 2000); evaluate a part of it to read on]"
    ));
    // The remedy the row names, run: the last variable comes and the row goes.
    rig.ask(expand(""))?;
    let page = rig.debug.page("")?;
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

/// A killed program is still there for the moment the system takes to end it.
fn ends(pid: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !gone(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    gone(pid)
}

/// Dies with a program left behind: this one, and the adapter that started it, read nothing and
/// so never learn that Yi went.
#[test]
fn the_adapter_and_its_program_end_with_the_session() -> TestResult {
    let dir = Scratch::new("yi-debug-deaf")?;
    let (deaf, pid) = (dir.join("deaf"), dir.join("pid"));
    let own = "sleep 600 &\necho $! > \"$1.new\"\nmv \"$1.new\" \"$1\"\nwait\n";
    script(&deaf, own)?;
    let argv = [&deaf, &pid].map(|path| path.display().to_string());
    let rig = Rig::new(leaked(&argv.each_ref().map(String::as_str)))?;
    rig.launch("probe", &[])?;
    let deadline = Instant::now() + Duration::from_secs(30);
    while !pid.is_file() {
        assert!(Instant::now() < deadline, "the adapter never started");
        std::thread::sleep(Duration::from_millis(10));
    }
    let program = std::fs::read_to_string(&pid)?.trim().to_owned();
    assert!(!gone(&program));
    drop(rig);
    assert!(ends(&program), "{program} outlived its session");
    Ok(())
}

/// The small debugger of `adapter.py`, holding a program at `line` of `probe.c`.
fn acting(line: u64) -> Result<(Rig, DebugView), Box<dyn Error>> {
    let rig = Rig::new(leaked(&["python3", &fixture("adapter.py"), "act"]))?;
    rig.mark("probe.c", line)?;
    rig.launch("probe", &[])?;
    let view = rig.until("a whole stop", stands)?;
    Ok((rig, view))
}

fn stands(view: &DebugView) -> bool {
    view.state.status == DebugStatus::Paused && !view.state.loading && !view.state.frames.is_empty()
}

/// What the console answers to `text`, once everything it may have changed is read again.
fn eval(rig: &Rig, text: &str) -> Result<(String, DebugView), Box<dyn Error>> {
    let last = |view: &DebugView| view.lines().next_back().map_or(0, |line| line.n);
    let from = last(&rig.until("a whole stop", stands)?);
    rig.ask(DebugAsk::Eval {
        text: text.to_owned(),
    })?;
    let answer = |view: &DebugView| {
        let mut said = view.lines().filter(|line| line.n > from);
        let said = said.find(|line| line.role != DebugRole::Input)?;
        Some(said.text.clone())
    };
    let view = rig.until(text, |view| answer(view).is_some() && stands(view))?;
    Ok((answer(&view).ok_or("no answer")?, view))
}

/// Puts `put` above everything in `name`'s unsaved text.
fn above(place: &Place, name: &str, put: &str) -> TestResult {
    let disk = std::fs::read_to_string(place.root.join(name))?;
    let edit = DraftAsk::Edit {
        at: 0,
        cut: 0,
        put: put.to_owned(),
        over: hash(disk.as_bytes()),
        hash: hash(format!("{put}{disk}").as_bytes()),
        was: None,
        base: None,
    };
    answer(&place.home, &place.root, name, edit)?;
    Ok(())
}

/// Dies with a program that leads its own group left running, its adapter killed before it was
/// asked to end it, or a person's own program ended with the debugger they attached.
#[test]
fn a_launched_program_ends_with_its_run_and_an_attached_one_does_not() -> TestResult {
    let (rig, view) = acting(C_LINE)?;
    let first = view.state.pid.ok_or("no pid")?;
    let child = value(&view, "child").ok_or("no child")?.to_owned();
    rig.ask(DebugAsk::Restart)?;
    let view = rig.until("the next run", |view| {
        view.state.pid.is_some_and(|pid| pid != first)
    })?;
    for pid in [first.to_string(), child] {
        assert!(ends(&pid), "{pid} outlived a restart");
    }
    let asked = std::fs::read_to_string(rig.place.root.join("left"))?;
    assert_eq!(asked, r#"{"terminateDebuggee": true}"#);
    let second = view.state.pid.ok_or("no pid")?.to_string();
    let last = rig.until("a whole stop", stands)?;
    let child = value(&last, "child").ok_or("no child")?.to_owned();
    // A person's own program leads a group too, as one a shell started does.
    let mut theirs = yi_tools::command("sh");
    theirs.args(["-c", "sleep 600 & echo $!; wait"]);
    let mut theirs = theirs.process_group(0).stdout(Stdio::piped()).spawn()?;
    let mut kept = String::new();
    BufReader::new(theirs.stdout.take().ok_or("no output")?).read_line(&mut kept)?;
    let (pid, kept) = (theirs.id(), kept.trim().to_owned());
    rig.ask(DebugAsk::Attach { pid })?;
    rig.until("their program", |view| {
        view.state.pid == Some(u64::from(pid)) && stands(view)
    })?;
    drop(rig);
    let left = !gone(&pid.to_string()) && !gone(&kept);
    yi_tools::command("kill").arg(&kept).status()?;
    theirs.kill()?;
    theirs.wait()?;
    for pid in [second, child] {
        assert!(ends(&pid), "{pid} outlived its session");
    }
    assert!(
        left,
        "a program somebody attached to, or its child, ended with its debugger"
    );
    Ok(())
}

/// Dies with each press of Stop starting the wait again.
#[test]
fn stop_pressed_again_and_again_still_ends_an_adapter_that_does_not_leave() -> TestResult {
    let (rig, _) = acting(C_LINE)?;
    eval(&rig, "deaf = 1")?;
    let limit = Instant::now() + Duration::from_secs(30);
    while rig.debug.live() {
        assert!(Instant::now() < limit, "still there");
        rig.ask(DebugAsk::Stop)?;
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// Dies with a thread nobody chose shown when the one a person picked has ended.
#[test]
fn a_picked_thread_that_ended_gives_way_to_the_one_that_stopped() -> TestResult {
    let (rig, view) = acting(C_LINE)?;
    let stopped = view.state.thread.clone();
    let picked = view.state.threads.iter().find(|held| held.name == "ended");
    let id = picked.ok_or("no such thread")?.id.clone();
    rig.ask(DebugAsk::Thread { id })?;
    let view = rig.until("the refusal", |view| {
        said(view, "no such thread") && stands(view)
    })?;
    assert_eq!(view.state.thread, stopped);
    assert_eq!(view.state.threads.len(), 2, "{:?}", view.state.threads);
    Ok(())
}

#[test]
fn a_step_the_debugger_refuses_leaves_the_program_paused() -> TestResult {
    let (rig, _) = acting(C_LINE)?;
    rig.ask(DebugAsk::Over)?;
    let view = rig.until("the refusal", |view| {
        said(view, "cannot step here") && stands(view)
    })?;
    assert_eq!(view.state.reason, "breakpoint");
    rig.ask(DebugAsk::Into)?;
    rig.until("a step", |view| view.state.reason == "step" && stands(view))?;
    Ok(())
}

/// Dies with children shown twice, or shown under a variable that was closed again before the
/// debugger answered.
#[test]
fn a_variable_closed_before_its_answer_takes_none_of_it() -> TestResult {
    let (rig, _) = acting(C_LINE)?;
    eval(&rig, "hold = 1")?;
    let fold = || DebugAsk::Fold {
        id: "box".to_owned(),
    };
    let boxed = |view: &DebugView| -> Vec<String> {
        let ids = view.state.variables.iter().map(|held| held.id.clone());
        ids.filter(|id| id.starts_with("box")).collect()
    };
    // The debugger holds its answers back until a breakpoint is set, and then has no code for it.
    for (asks, line, want) in [
        (vec![expand("box"), fold(), expand("box")], 30, 3),
        (vec![fold(), expand("box"), fold()], 31, 1),
    ] {
        for ask in asks {
            rig.ask(ask)?;
        }
        rig.mark("probe.c", line)?;
        let view = rig.until("every answer", |view| {
            let mut marks = view.state.breakpoints.iter();
            marks.any(|mark| mark.line == line && mark.unbound.is_some())
        })?;
        assert_eq!(boxed(&view).len(), want, "{:?}", boxed(&view));
    }
    Ok(())
}

/// Dies with a read by the model running the program's own code, showing a secret, or changing
/// what a person has open.
#[test]
fn the_model_reads_only_what_a_person_opened() -> TestResult {
    let (rig, _) = acting(C_LINE)?;
    let page = rig.debug.page("box")?;
    assert_eq!(
        page,
        "box = {…} (kind) …\n[… 1 of 1 variables end in … and are closed; the user can open one in the debugger of their app]"
    );
    let (_, view) = eval(&rig, "runs")?;
    assert!(variable(&view, "box.a").is_none(), "the read opened it");
    rig.ask(expand("box"))?;
    rig.until("its children", |view| value(view, "box.a") == Some("1"))?;
    rig.ask(expand("box.spend"))?;
    rig.until("the getter's value", |view| {
        value(view, "box.spend.got") == Some("7")
    })?;
    assert!(
        rig.debug
            .page("box.spend")?
            .contains("box.spend.got = 7 (kind)")
    );
    // A stop reads again what was open, and runs no getter for it.
    rig.ask(DebugAsk::Into)?;
    rig.until("a step", |view| {
        view.state.reason == "step" && stands(view) && variable(view, "box.a").is_some()
    })?;
    assert_eq!(eval(&rig, "runs")?.0, "1");
    let token = format!("ghp_{}", "a1B2".repeat(9));
    let (_, view) = eval(&rig, &format!("left = {token}"))?;
    assert_eq!(value(&view, "left"), Some(token.as_str()));
    let secret = "zY9".repeat(8);
    rig.ask(DebugAsk::Eval {
        text: format!("api_key = {secret}"),
    })?;
    rig.until("the frame read again", |view| {
        value(view, "api_key") == Some(secret.as_str())
    })?;
    let page = rig.debug.page("")?;
    // The values are gone from the console's answers too, where no name stands before them.
    assert!(!page.contains(&token) && !page.contains(&secret), "{page}");
    assert!(page.contains("box.a = 1 (kind)"), "{page}");
    Ok(())
}

const TOKEN: &str = "tok1tok1tok1tok1tok1tok";
const KEY_C: &str = r#"#include <stdio.h>
struct token { int kind; };
int main(void) {
    struct token t = {4}, *token = &t;
    const char *api_token = "tok1tok1tok1tok1tok1tok";
    printf("using %s\n", api_token);
    return token->kind - 4;
}
"#;
const KEY_JS: &str = "const api_token = 'tok1tok1tok1tok1tok1tok';
const token = 12345678901234567;
console.log('using', api_token);
const last = 1;
";

/// What the model reads where the program of `file` stands on `line`.
fn page_of(rig: &Rig, file: &str, argv: &[&str], line: u64) -> Result<String, Box<dyn Error>> {
    rig.mark(file, line)?;
    rig.launch(argv[0], &argv[1..])?;
    rig.stop(line)?;
    rig.until("its output", |view| said(view, "using"))?;
    let page = rig.debug.page("")?;
    assert!(!page.contains(TOKEN), "{page}");
    assert!(page.contains("using [redacted]"), "{page}");
    Ok(page)
}

fn key_c(rig: &Rig) -> TestResult {
    let page = page_of(rig, "key.c", &["probe"], 7)?;
    let row = page.lines().find(|row| row.starts_with("token = "));
    let row = row.ok_or("no token")?;
    assert!(
        row.starts_with("token = 0x") && row.ends_with("(token *) …"),
        "{row}"
    );
    Ok(())
}

fn key_js(rig: &Rig, node: &str) -> TestResult {
    std::fs::write(rig.file("key.js"), KEY_JS)?;
    let page = page_of(rig, "key.js", &[node, "key.js"], 4)?;
    let mut rows = page.lines();
    assert!(
        rows.any(|row| row.starts_with("token = 12345678901234568")),
        "{page}"
    );
    Ok(())
}

/// Dies with a secret hidden beside its name and printed in the output, as when the search for it
/// took a C string's pointer or its quotes along, or with a pointer hidden for its name's sake.
#[test]
fn the_model_reads_a_pointer_named_token_and_no_token() -> TestResult {
    let rig = Rig::new(fake("lldb-key"))?;
    std::fs::write(rig.file("key.c"), KEY_C)?;
    script(&rig.place.root.join("probe"), "")?;
    key_c(&rig)?;
    let rig = Rig::new(BARE)?;
    fake_node(&rig, "js-debug-key.jsonl")?;
    key_js(&rig, "./node")
}

/// Dies with a password shown because it is short or has no digit, a short one hidden wherever its
/// letters stand, or a parser's token hidden for its name.
#[test]
fn a_string_named_a_password_is_hidden_however_short() -> TestResult {
    let (rig, _) = acting(C_LINE)?;
    for (name, value) in [
        ("password", "'hunter2'"),
        ("db_passwd", "0x1f00 \"sieben\""),
        ("my_secret", "b'fünf5'"),
        ("API_KEY", "'it\\'s'"),
        ("config", "{password: 'hunter2', secret: 'abc'}"),
        ("token", "'if'"),
        ("secret_count", "12"),
    ] {
        eval(&rig, &format!("{name} = {value}"))?;
    }
    let page = rig.debug.page("")?;
    for row in [
        "password = '[redacted]' (kind)",
        "db_passwd = 0x1f00 \"[redacted]\" (kind)",
        "my_secret = b'[redacted]' (kind)",
        "API_KEY = '[redacted]' (kind)",
        "config = {password: '[redacted]', secret: '[redacted]'} (kind)",
        "token = 'if' (kind)",
        "secret_count = 12 (kind)",
    ] {
        assert!(page.lines().any(|line| line == row), "no {row} in {page}");
    }
    // The console answered with each: six letters are hidden there, five are not.
    assert!(
        !page.contains("hunter2") && !page.contains("sieben"),
        "{page}"
    );
    assert!(page.contains("b'fünf5'"), "{page}");
    Ok(())
}

/// Dies with a console's assignment not shown, a value told as changed from another frame's, or a
/// list's item watched by a name that means nothing to the debugger.
#[test]
fn variables_and_watches_say_what_is_true_in_the_shown_frame() -> TestResult {
    let (rig, _) = acting(C_LINE)?;
    rig.ask(watch("left"))?;
    let (_, view) = eval(&rig, "left = 77")?;
    assert_eq!(value(&view, "left"), Some("77"));
    assert_eq!(view.state.watches[0].value, "77");
    rig.ask(DebugAsk::Frame { n: 1 })?;
    rig.until("main's own", |view| {
        value(view, "left") == Some("1000") && stands(view)
    })?;
    rig.ask(DebugAsk::Into)?;
    let view = rig.until("a step", |view| view.state.reason == "step" && stands(view))?;
    let left = variable(&view, "left").ok_or("no left")?;
    assert_eq!((left.value.as_str(), left.was.as_deref()), ("77", None));
    rig.ask(expand("xs"))?;
    rig.until("the numbers", |view| variable(view, "xs.99").is_some())?;
    rig.ask(watch("xs.5"))?;
    let view = rig.until("the watch", |view| {
        let item = view.state.watches.get(1);
        item.is_some_and(|item| !item.value.is_empty())
    })?;
    let item = &view.state.watches[1];
    assert_eq!(
        (item.expression.as_str(), item.value.as_str()),
        ("xs[5]", "5")
    );
    Ok(())
}

/// Dies with a long list's own fields never shown and not counted.
#[test]
fn a_long_list_shows_its_named_children_beside_its_numbers() -> TestResult {
    let (rig, _) = acting(C_LINE)?;
    rig.ask(expand("xs"))?;
    let view = rig.until("the first page", |view| variable(view, "xs.99").is_some())?;
    assert_eq!(value(&view, "xs.label"), Some("'mine'"));
    assert_eq!(variable(&view, "xs").and_then(|xs| xs.total), Some(201));
    rig.ask(expand("xs"))?;
    let view = rig.until("the last page", |view| variable(view, "xs.199").is_some())?;
    assert_eq!(variable(&view, "xs").and_then(|xs| xs.total), None);
    Ok(())
}

/// Dies with a breakpoint or a stop shown by the number it had in the text the program was built
/// from, after any program changed the file, or with the new text's number sent to the old build.
#[test]
fn lines_are_found_in_the_file_as_it_is_and_sent_as_it_was_launched() -> TestResult {
    // Line 1 is a comment: the debugger moves its breakpoint to line 2.
    let (rig, view) = acting(1)?;
    let lines = |view: &DebugView| {
        let mark = view.state.breakpoints.first().map(|mark| mark.line);
        (view.state.frames.first().map(|frame| frame.line), mark)
    };
    assert_eq!(lines(&view), (Some(2), Some(2)));
    let text = std::fs::read_to_string(rig.file("probe.c"))?;
    std::fs::write(rig.file("probe.c"), format!("// 日本\n\n{text}"))?;
    rig.until("both two lines down", |view| {
        lines(view) == (Some(4), Some(4))
    })?;
    rig.ask(DebugAsk::Unbreak {
        path: "probe.c".to_owned(),
        line: 4,
    })?;
    rig.mark("probe.c", 5)?;
    assert_eq!(eval(&rig, "lines")?.0, "[3]");
    rig.ask(DebugAsk::Continue)?;
    let view = rig.stop(5)?;
    assert_eq!(view.state.breakpoints[0].line, 5);
    Ok(())
}

/// Dies with what a file said at the start of the run forgotten because nothing stopped in it yet.
#[test]
fn a_breakpoint_turned_on_later_is_sent_on_the_line_the_run_began_with() -> TestResult {
    let rig = Rig::new(leaked(&["python3", &fixture("adapter.py"), "act"]))?;
    rig.ask(DebugAsk::Break(Breakpoint {
        off: true,
        ..at("take.py", PY_LINE)
    }))?;
    rig.launch("probe", &[])?;
    rig.until("a whole stop", stands)?;
    let text = std::fs::read_to_string(rig.file("take.py"))?;
    std::fs::write(rig.file("take.py"), format!("# é\n\n{text}"))?;
    rig.until("it two lines down", |view| {
        view.state.breakpoints[0].line == PY_LINE + 2
    })?;
    rig.mark("take.py", PY_LINE + 2)?;
    assert_eq!(eval(&rig, "lines")?.0, format!("[{PY_LINE}]"));
    Ok(())
}

/// A breakpoint's line, and why it is not set.
type Stand = (u64, Option<String>);

/// The breakpoints as they stand now.
fn marks(rig: &Rig) -> Result<Vec<Stand>, Box<dyn Error>> {
    let state = rig.debug.ask(DebugAsk::Look)?.state.ok_or("no state")?;
    let marks = state.breakpoints.into_iter();
    Ok(marks.map(|mark| (mark.line, mark.unbound)).collect())
}

const GONE: &str = "its line is not found in this file as it is now";
const NEWER: &str = "its file may be newer than the program; build or start it again";

/// Dies with a breakpoint moved to another line and no word of it: in a file too long to compare
/// whole, on a branch that does not have its line, and in one saved since the run began.
#[test]
fn a_breakpoint_that_cannot_be_set_says_why_and_is_not_sent() -> TestResult {
    let (rig, _) = acting(C_LINE)?;
    let long: String = (0..2_500).map(|n| format!("é{n} = {n}\n")).collect();
    std::fs::write(rig.file("long.py"), &long)?;
    // The debugger has nothing for a line of this file, whatever is asked of it.
    rig.mark("long.py", 1_200)?;
    let newer = NEWER.to_owned();
    assert_eq!(marks(&rig)?[1], (1_200, Some(newer.clone())));
    assert_eq!(eval(&rig, "lines")?.0, "[]", "it was sent all the same");
    rig.ask(DebugAsk::Stop)?;
    rig.until("the end", |_| !rig.debug.live())?;
    assert_eq!(marks(&rig)?[1], (1_200, None));
    let edited = format!("a\nb\nc\n{}", long.replace("é2499 = 2499", "é = 0"));
    std::fs::write(rig.file("long.py"), edited)?;
    let line = |to: Stand| {
        move |view: &DebugView| {
            let held = view.state.breakpoints.get(1);
            held.is_some_and(|mark| (mark.line, &mark.unbound) == (to.0, &to.1))
        }
    };
    rig.until("three lines down", line((1_203, None)))?;
    // Another branch: this line and those beside it are not in it.
    std::fs::write(rig.file("long.py"), "é0 = 0\né2498 = 2498\n")?;
    rig.until("no line", line((2, Some(GONE.to_owned()))))?;
    rig.launch("probe", &[])?;
    let view = rig.until("a whole stop", stands)?;
    assert_eq!(view.state.breakpoints[1].unbound.as_deref(), Some(GONE));
    std::fs::write(rig.file("long.py"), &long)?;
    rig.until("its line again", line((1_200, Some(newer))))?;
    Ok(())
}

/// What the shown frame and the first breakpoint say of their lines, and the lines sent.
type Claims = ((u64, Option<String>), Stand, String);

fn claims(rig: &Rig) -> Result<Claims, Box<dyn Error>> {
    let (sent, view) = eval(rig, "lines")?;
    let frame = view.state.frames.first().ok_or("no frame")?;
    let mark = marks(rig)?.first().cloned().ok_or("no breakpoint")?;
    Ok(((frame.line, frame.unbound.clone()), mark, sent))
}

/// Dies with a line named in a file that was saved after the program was built, or while it was
/// being started: by its breakpoint, by the stop's arrow, or to the model.
#[test]
fn no_line_is_claimed_in_a_file_newer_than_the_program() -> TestResult {
    let newer = Some(NEWER.to_owned());
    let nothing = |line: u64| ((0, newer.clone()), (line, newer.clone()), "[]".to_owned());
    let rig = Rig::new(leaked(&["python3", &fixture("adapter.py"), "act"]))?;
    let text = std::fs::read_to_string(rig.file("probe.c"))?;
    let built = std::fs::metadata(rig.file("probe"))?.modified()?;
    // Times are compared in milliseconds, and some disks tell fewer apart.
    while std::fs::metadata(rig.file("probe.c"))?.modified()? < built + Duration::from_millis(1) {
        std::fs::write(rig.file("probe.c"), format!("// 日本\n\n{text}"))?;
    }
    rig.mark("probe.c", C_LINE + 2)?;
    rig.launch("probe", &[])?;
    assert_eq!(claims(&rig)?, nothing(C_LINE + 2), "built before");
    let page = rig.debug.page("")?;
    let path = rig.file("probe.c");
    assert!(
        page.contains(&format!(
            "#0 take {path} ({NEWER}) (shown)\n#1 main {path}\n"
        )),
        "{page}"
    );

    // Built again, it is known, until the line it stands on is taken out.
    rig.ask(DebugAsk::Stop)?;
    rig.until("the end", |_| !rig.debug.live())?;
    script(&rig.place.root.join("probe"), "")?;
    rig.launch("probe", &[])?;
    let known = (C_LINE + 2, None);
    assert_eq!(
        claims(&rig)?,
        (known.clone(), known, format!("[{}]", C_LINE + 2))
    );
    std::fs::write(rig.file("probe.c"), "// é\n")?;
    rig.until("a frame with no line", |view| {
        let frame = view.state.frames.first();
        frame.is_some_and(|frame| (frame.line, frame.unbound.as_deref()) == (0, Some(GONE)))
    })?;

    let rig = Rig::new(BARE)?;
    let (take, adapter) = (rig.file("take.py"), fixture("adapter.py"));
    let saves = format!("echo '# é' >> '{take}'; exec python3 '{adapter}' act");
    own_python(&rig, "exit 0", &saves)?;
    rig.mark("take.py", PY_LINE)?;
    rig.launch("take.py", &[])?;
    assert_eq!(claims(&rig)?, nothing(PY_LINE), "saved while it started");
    Ok(())
}

/// Dies with the signal that Stop sent told as the program's own end: "exited, exit code 9".
#[test]
fn a_program_a_person_stopped_was_stopped() -> TestResult {
    let (rig, _) = acting(C_LINE)?;
    rig.ask(DebugAsk::Stop)?;
    let view = rig.until("its end", |view| !view.state.status.live())?;
    let state = (view.state.status, view.state.reason.as_str());
    assert_eq!(state, (DebugStatus::Stopped, ""));
    Ok(())
}

/// Dies with the end cut off a name that another debugger gives as its source spells it.
#[test]
fn only_lldbs_frames_are_named_anew() -> TestResult {
    let whole = "main::h0123456789abcdef";
    for (id, says) in [("lldb-dap", "main"), ("gdb", whole)] {
        let tools = leaked(&["python3", &fixture("adapter.py"), "act"]);
        let natives = tools.natives.iter().map(|native| Native { id, ..*native });
        let natives = natives.collect::<Vec<_>>().leak();
        let rig = Rig::new(Tools { natives, ..tools })?;
        rig.mark("probe.c", C_LINE)?;
        rig.launch("probe", &[])?;
        let view = rig.until("a whole stop", stands)?;
        assert_eq!(view.state.frames[1].name, says, "{id}");
    }
    Ok(())
}

/// Dies with a process ended that the debugger only named: the number told for the program may be
/// anyone's, and its group with it.
#[test]
fn a_process_the_debugger_did_not_start_is_left_running_and_said() -> TestResult {
    left_running_and_said()
}

/// Dies with a program nobody ends and nobody hears of, since `ps` could not say whose it is. The
/// `ps` that fails is on the `PATH` of a process of its own, so no other test meets it.
#[test]
fn a_process_ps_says_nothing_of_is_left_running_and_said() -> TestResult {
    if std::env::var_os("FAILING_PS_TEST").is_some() {
        assert!(!yi_tools::command("ps").status()?.success());
        return left_running_and_said();
    }
    let dir = Scratch::new("yi-debug-ps")?;
    script(&dir.join("ps"), "exit 1")?;
    let path = std::env::var_os("PATH").ok_or("no PATH")?;
    let first = std::iter::once(dir.to_path_buf());
    let path = std::env::join_paths(first.chain(std::env::split_paths(&path)))?;
    let name = "debug::a_process_ps_says_nothing_of_is_left_running_and_said";
    let again = yi_tools::command(std::env::current_exe()?)
        .args(["--exact", name, "--nocapture"])
        .env("PATH", path)
        .env("FAILING_PS_TEST", "1")
        .output()?;
    let said = [again.stdout, again.stderr].map(|out| String::from_utf8_lossy(&out).into_owned());
    assert!(
        again.status.success() && said[0].contains("1 passed"),
        "{said:?}"
    );
    Ok(())
}

fn left_running_and_said() -> TestResult {
    let mut theirs = yi_tools::command("sleep");
    let mut theirs = theirs.arg("600").process_group(0).spawn()?;
    let pid = theirs.id().to_string();
    let run = || -> Result<DebugView, Box<dyn Error>> {
        let rig = Rig::new(leaked(&["python3", &fixture("adapter.py"), "act", &pid]))?;
        rig.launch("probe", &[])?;
        let view = rig.until("a whole stop", stands)?;
        assert_eq!(view.state.pid, Some(u64::from(theirs.id())));
        rig.ask(DebugAsk::Stop)?;
        rig.until("its end", |_| !rig.debug.live())
    };
    let view = run();
    let left = theirs.try_wait()?.is_none();
    theirs.kill()?;
    theirs.wait()?;
    assert!(left, "somebody else's process was ended");
    let words = format!(
        "the debugger named process {pid}, which it is not known to have started: it was left running"
    );
    let view = view?;
    assert!(said(&view, &words), "{view:?}");
    Ok(())
}

/// Builds `name`, which only waits, starts it and attaches to it.
fn waiting(rig: &Rig, name: &str) -> Result<(Child, Claims), Box<dyn Error>> {
    if !rig.place.root.join(name).is_file() {
        std::fs::write(rig.file("wait.c"), WAITS)?;
        let mut cc = yi_tools::command("cc");
        cc.args(["-o", name, "wait.c"]).current_dir(&rig.place.root);
        assert!(cc.status()?.success());
    }
    let theirs = yi_tools::command(rig.file(name)).spawn()?;
    rig.ask(DebugAsk::Attach { pid: theirs.id() })?;
    let pid = Some(u64::from(theirs.id()));
    rig.until("their program", |view| {
        view.state.pid == pid && stands(view)
    })?;
    Ok((theirs, claims(rig)?))
}

const WAITS: &str = "#include <unistd.h>\nint main(void) { return sleep(60); }\n";

/// `name` attached to, started late enough that its line in the file is known. `ps` counts in
/// seconds, so one started right after the file was saved is not known to be the later.
fn waiting_known(rig: &Rig, name: &str, line: u64) -> Result<Child, Box<dyn Error>> {
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        let (mut theirs, (frame, ..)) = waiting(rig, name)?;
        if frame == (line, None) {
            return Ok(theirs);
        }
        theirs.kill()?;
        theirs.wait()?;
        assert!(Instant::now() < until, "{frame:?} is not line {line}");
    }
}

/// Dies with an attached program that ran before the file was saved, or was built before it and
/// started after, taken for one made of it; or with no line known however new the program is.
#[test]
fn a_file_saved_since_an_attached_program_was_made_claims_no_line() -> TestResult {
    let rig = Rig::new(leaked(&["python3", &fixture("adapter.py"), "act"]))?;
    rig.mark("probe.c", C_LINE)?;
    let mut theirs = waiting_known(&rig, "old", C_LINE)?;
    let text = std::fs::read_to_string(rig.file("probe.c"))?;
    let newer = Some(NEWER.to_owned());
    let nothing = ((0, newer.clone()), (C_LINE + 1, newer), "[]".to_owned());
    let seen = (|| {
        rig.ask(DebugAsk::Stop)?;
        rig.until("the end", |_| !rig.debug.live())?;
        std::fs::write(rig.file("probe.c"), format!("//\n{text}"))?;
        rig.ask(DebugAsk::Attach { pid: theirs.id() })?;
        rig.until("their program", stands)?;
        claims(&rig)
    })();
    theirs.kill()?;
    theirs.wait()?;
    assert_eq!(seen?, nothing, "it ran before");

    let mut new = waiting_known(&rig, "new", C_LINE + 1)?;
    new.kill()?;
    new.wait()?;
    let (mut old, seen) = waiting(&rig, "old")?;
    old.kill()?;
    old.wait()?;
    assert_eq!(seen, nothing, "it was built before and started after");
    Ok(())
}

/// Dies with a copy of the file kept for each breakpoint, or with what a breakpoint was hit
/// forgotten when the next one is set.
#[test]
fn a_file_keeps_one_text_for_its_breakpoints_and_one_more_for_a_line_that_left() -> TestResult {
    let (rig, _) = acting(C_LINE)?;
    let text = std::fs::read_to_string(rig.file("probe.c"))?;
    let store = breakpoints_file(&rig.place.home, &rig.place.project);
    let kept = || -> Result<StoredBreakpoints, Box<dyn Error>> {
        Ok(serde_json::from_slice(&std::fs::read(&store)?)?)
    };
    for n in 1..=5 {
        std::fs::write(rig.file("probe.c"), format!("{}{text}", "//\n".repeat(n)))?;
        rig.until("the lines moved", |view| {
            view.state.breakpoints[0].line == C_LINE + n as u64
        })?;
        rig.mark("probe.c", 20)?;
    }
    let held = kept()?;
    assert_eq!((held.texts.len(), held.breakpoints.len()), (1, 6));
    assert_eq!(held.breakpoints[0].line, C_LINE + 5);
    let view = rig.until("a whole stop", stands)?;
    let hit = view.state.breakpoints.iter().find(|mark| mark.hits == 1);
    assert_eq!(hit.map(|mark| mark.line), Some(C_LINE + 5));
    std::fs::write(rig.file("probe.c"), "// 日本\n// é\n")?;
    // Not while it is half written: a press takes off what is shown on its line.
    rig.until("all on the last line", |view| {
        let shown = view.state.breakpoints.iter().map(|mark| mark.line);
        shown.eq([2])
    })?;
    rig.mark("probe.c", 1)?;
    assert_eq!((kept()?.texts.len(), kept()?.breakpoints.len()), (2, 7));
    Ok(())
}

/// Dies with what a newer Yi keeps on a breakpoint dropped by this one, when it sets another or
/// changes that very one.
#[test]
fn a_newer_yis_fields_on_a_breakpoint_outlive_a_change_by_this_one() -> TestResult {
    let rig = Rig::new(BARE)?;
    rig.mark("probe.c", C_LINE)?;
    let store = breakpoints_file(&rig.place.home, &rig.place.project);
    let kept = || -> Result<serde_json::Value, Box<dyn Error>> {
        Ok(serde_json::from_slice(&std::fs::read(&store)?)?)
    };
    let mut newer = kept()?;
    newer["breakpoints"][0]["group"] = "é".into();
    newer["color"] = "red".into();
    std::fs::write(&store, newer.to_string())?;
    rig.mark("probe.c", C_LINE + 1)?;
    let look = rig.debug.ask(DebugAsk::Look)?.state.ok_or("no state")?;
    let mark = look.breakpoints.iter().find(|mark| mark.line == C_LINE);
    rig.ask(DebugAsk::Break(Breakpoint {
        condition: Some("now > 3".to_owned()),
        ..mark.ok_or("no breakpoint")?.clone()
    }))?;
    let held = kept()?;
    let mark = &held["breakpoints"][0];
    assert_eq!(mark["condition"], "now > 3", "{held}");
    assert_eq!(
        (&mark["group"], &held["color"]),
        (&"é".into(), &"red".into())
    );
    Ok(())
}

/// Dies with one checkout's typing moving the breakpoints of the project's others.
#[test]
fn a_draft_moves_only_its_own_checkouts_breakpoints() -> TestResult {
    let rig = Rig::new(BARE)?;
    rig.mark("probe.c", C_LINE)?;
    let lane = rig._dir.join("lane");
    std::fs::create_dir_all(&lane)?;
    std::fs::copy(rig.file("probe.c"), lane.join("probe.c"))?;
    let place = Place {
        root: lane.canonicalize()?,
        ..rig.place.clone()
    };
    above(&place, "probe.c", "//\n//\n//\n")?;
    let there = Rig::at(place, Arc::clone(&rig._dir), BARE);
    let here = Rig::at(rig.place.clone(), Arc::clone(&rig._dir), BARE);
    let line = |rig: &Rig| -> Result<u64, Box<dyn Error>> {
        let look = rig.debug.ask(DebugAsk::Look)?.state.ok_or("no state")?;
        Ok(look.breakpoints[0].line)
    };
    assert_eq!((line(&there)?, line(&here)?), (C_LINE + 3, C_LINE));
    Ok(())
}

/// Dies with the saved text run and the unsaved one shown, and no word of it, because the file
/// started has no breakpoint in it.
#[test]
fn a_program_started_with_unsaved_edits_says_so() -> TestResult {
    let rig = Rig::new(leaked(&["python3", &fixture("adapter.py"), "act"]))?;
    above(&rig.place, "probe.c", "//\n")?;
    rig.launch("probe.c", &[])?;
    let view = rig.until("a stop", stands)?;
    let words = "probe.c has unsaved edits: the saved file is what runs";
    assert!(said(&view, words), "{view:#?}");
    Ok(())
}

/// Puts a Python in the project's environment: `asked` answers whether `debugpy` is in it, and
/// `adapter` is what it runs as `debugpy`.
fn own_python(rig: &Rig, asked: &str, adapter: &str) -> TestResult {
    let own = format!("[ \"$1\" = -m ] || {{ {asked}; }}\n{adapter}\n");
    Ok(script(&rig.place.root.join(".venv/bin/python"), &own)?)
}

/// Dies with a project's own `token.py` read for the library's, a flag's value run as the program,
/// or a Python that gave no answer, slow or killed, told as one with no debugger.
#[test]
fn python_starts_beside_any_file_with_any_flag_and_however_slow() -> TestResult {
    let tools = Tools {
        answer: Duration::from_millis(500),
        ..BARE
    };
    let act = format!("exec python3 '{}' act", fixture("adapter.py"));
    for asked in ["[ ! -e token.py ]; exit", "sleep 600", "kill -9 $$"] {
        let rig = Rig::new(tools)?;
        std::fs::write(rig.place.root.join("token.py"), "KEY = 1\n")?;
        own_python(&rig, asked, &act)?;
        rig.launch(".venv/bin/python", &["-W", "ignore", "take.py"])?;
        let ends = |view: &DebugView| stands(view) || view.state.status == DebugStatus::Missing;
        let view = rig.until("a stop", ends)?;
        assert_eq!(view.state.status, DebugStatus::Paused, "{asked}");
        let ran: serde_json::Value = serde_json::from_str(&eval(&rig, "ran")?.0)?;
        assert_eq!(ran["program"], rig.file("take.py"));
        assert_eq!(ran["python"][2], "ignore");
    }
    Ok(())
}

/// Dies with a Mac's slow `xcrun` told as no LLDB, or a slow poetry leaving the project to the
/// system's Python, which lacks what it installed.
#[test]
fn a_helper_that_gave_no_answer_is_never_a_missing_debugger() -> TestResult {
    let act = format!("exec python3 '{}' act", fixture("adapter.py"));
    let run = |file: &str, xcrun: &str, poetry: &str| -> Result<DebugView, Box<dyn Error>> {
        let rig = Rig::new(BARE)?;
        let path = |name: &str| -> &'static str { rig.file(name).leak() };
        let (xcrun_at, poetry_at) = (path("bin/xcrun"), path("bin/poetry"));
        script(Path::new(xcrun_at), &format!("{xcrun}\n{act}\n"))?;
        script(Path::new(poetry_at), &format!("{poetry}\n"))?;
        let own = format!("[ \"$1\" = -m ] || exit 0\n{act}\n");
        script(&rig.place.root.join("bin/own"), &own)?;
        std::fs::write(rig.place.root.join("poetry.lock"), "")?;
        let tools = Tools {
            xcrun: xcrun_at,
            poetry: poetry_at,
            answer: match [xcrun, poetry].iter().any(|says| says.contains("sleep")) {
                true => Duration::from_millis(500),
                false => TOOLS.answer,
            },
            ..leaked(&["no-such-dap"])
        };
        let rig = Rig::at(rig.place.clone(), Arc::clone(&rig._dir), tools);
        rig.launch(file, &[])?;
        rig.until("an end to the start", |view| {
            stands(view)
                || matches!(
                    view.state.status,
                    DebugStatus::Missing | DebugStatus::Failed
                )
        })
    };
    let view = run("probe", "[ \"$1\" = -f ] && sleep 600", "")?;
    assert_eq!(
        view.state.status,
        DebugStatus::Paused,
        "{}",
        view.state.reason
    );
    let view = run("probe", "exit 1", "")?;
    assert_eq!(view.state.status, DebugStatus::Missing);

    let view = run("take.py", "", "echo \"$2/bin/own\"")?;
    assert_eq!(
        view.state.status,
        DebugStatus::Paused,
        "{}",
        view.state.reason
    );
    let view = run("take.py", "", "sleep 600")?;
    assert_eq!(view.state.status, DebugStatus::Failed);
    let why = "poetry did not say within 0.5 s which Python this project runs with; start it again";
    assert_eq!(view.state.reason, why);
    Ok(())
}

#[test]
fn an_adapter_that_dies_at_once_shows_what_it_wrote() -> TestResult {
    let rig = Rig::new(BARE)?;
    own_python(&rig, "exit 0", "echo 'no module é' >&2; exit 1")?;
    rig.launch("take.py", &[])?;
    let view = rig.until("its last words", |view| said(view, "no module é"))?;
    assert!(!view.lines().any(|line| line.text.is_empty()));
    Ok(())
}

/// Dies with "this package has several programs": cargo names the package's own beside the test.
#[test]
fn a_test_file_runs_in_a_package_that_has_a_program_too() -> TestResult {
    let rig = Rig::new(BARE)?;
    let manifest = "[package]\nname = \"probe\"\nedition = \"2024\"\n[workspace]\n";
    for (name, text) in [
        ("Cargo.toml", manifest),
        ("src/main.rs", "fn main() {}\n"),
        ("tests/probe.rs", "#[test]\nfn one() {}\n"),
    ] {
        let file = rig.place.root.join(name);
        std::fs::create_dir_all(file.parent().ok_or("no folder")?)?;
        std::fs::write(file, text)?;
    }
    rig.launch("tests/probe.rs", &[])?;
    let view = rig.until("an end", |view| {
        !view.state.status.live() && !view.state.reason.is_empty()
    })?;
    // It was built and chosen; only a debugger for it is not here.
    assert_eq!(
        view.state.status,
        DebugStatus::Missing,
        "{}",
        view.state.reason
    );
    Ok(())
}

/// Dies with one app's words about an older debugger taken for the newest, two made in one moment
/// being told apart by the clock.
#[test]
fn a_debugger_made_later_is_always_the_newer_one() -> TestResult {
    let rig = Rig::new(BARE)?;
    let mut last = 0;
    for _ in 0..20 {
        let next = Rig::at(rig.place.clone(), Arc::clone(&rig._dir), BARE);
        let began = next
            .debug
            .ask(DebugAsk::Look)?
            .state
            .ok_or("no state")?
            .began;
        assert!(began > last, "{began} after {last}");
        last = began;
    }
    Ok(())
}

/// Dies with every session's debugger held while one waits for its adapter to leave.
#[test]
fn one_debugger_that_is_slow_to_end_holds_up_no_other() -> TestResult {
    let rig = Rig::new(BARE)?;
    let act = format!("exec python3 '{}' act", fixture("adapter.py"));
    own_python(&rig, "exit 0", &act)?;
    let owner = JobOwner::mint();
    let there = Arc::new(());
    let ended = Arc::downgrade(&there);
    let app = Arc::clone(&rig.app);
    let tell = Arc::new(move |changed| {
        let _held = &there;
        app.view
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take(changed);
        app.moved.notify_all();
    });
    let first = of(owner, rig.place.clone(), tell);
    first.ask(DebugAsk::Launch(DebugLaunch::typed("take.py")?))?;
    rig.until("a stop", stands)?;
    for text in ["deaf = 1", "exit"] {
        first.ask(DebugAsk::Eval {
            text: text.to_owned(),
        })?;
    }
    rig.until("the exit", |view| view.state.status == DebugStatus::Exited)?;
    let before = Arc::downgrade(&first);
    drop(first);
    let moved = Place {
        root: rig._dir.join("home"),
        ..rig.place.clone()
    };
    let next = std::thread::spawn(move || of(owner, moved, Arc::new(|_| {})));
    let limit = Instant::now() + Duration::from_secs(30);
    while held(owner).is_none_or(|debug| before.ptr_eq(&Arc::downgrade(&debug))) {
        assert!(Instant::now() < limit, "the next debugger never came");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        ended.upgrade().is_some(),
        "it came once the last one had ended"
    );
    next.join().map_err(|_| "the thread panicked")?;
    Ok(())
}

/// Dies with a program that never stops talking told to every app as fast as it talks.
#[test]
fn a_flood_of_output_is_told_in_notices_further_apart_the_larger_they_are() -> TestResult {
    let (rig, first) = acting(C_LINE)?;
    let told = Arc::new(Mutex::new(Vec::new()));
    let (app, notes) = (Arc::clone(&rig.app), Arc::clone(&told));
    let tell = Arc::new(move |changed: yi_types::debug::AcpDebugChanged| {
        let bytes: usize = changed.lines.iter().map(|line| line.text.len()).sum();
        let mut notes = notes.lock().unwrap_or_else(PoisonError::into_inner);
        notes.push((Instant::now(), changed.state.is_none(), bytes));
        app.view
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take(changed);
        app.moved.notify_all();
    });
    let tools = leaked(&["python3", &fixture("adapter.py"), "act"]);
    let own = Rig {
        debug: Debug::new(rig.place.clone(), tools, tell),
        app: Arc::clone(&rig.app),
        place: rig.place.clone(),
        _dir: Arc::clone(&rig._dir),
    };
    own.launch("probe", &[])?;
    let began = first.state.began;
    own.until("its own stop", |view| {
        view.state.began > began && stands(view)
    })?;
    own.ask(DebugAsk::Eval {
        text: "flood".to_owned(),
    })?;
    own.until("the end of it", |view| said(view, "over") && stands(view))?;
    let told = told.lock().unwrap_or_else(PoisonError::into_inner);
    let mut largest = 0;
    for pair in told.windows(2) {
        let ((at, _, bytes), (next, only_output, _)) = (pair[0], pair[1]);
        largest = largest.max(bytes);
        let rest = Duration::from_millis(u64::try_from(bytes / 100)?.min(1000));
        // This app sees a notice a moment after it was timed.
        assert!(
            !only_output || next.duration_since(at) >= rest * 9 / 10,
            "{bytes} bytes, and more after {:?}",
            next.duration_since(at)
        );
    }
    assert!(largest > 10_000, "no flood was told: {largest}");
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
    for (name, text) in [("lldb-probe", None), ("lldb-key", Some(KEY_C))] {
        let Some(rig) = lldb(name, text)? else {
            return Ok(());
        };
        match text {
            None => probe(&rig).map(drop)?,
            Some(_) => key_c(&rig)?,
        }
    }
    if let Some(rig) = lldb("lldb-refuses", None)? {
        std::fs::write(rig.file("probe"), "")?;
        refused(&rig)?;
    }
    Ok(())
}

/// Launches an empty file, which is no program, and waits for LLDB's own word on it.
fn refused(rig: &Rig) -> TestResult {
    rig.launch("probe", &[])?;
    let view = rig.until("the end", |view| view.state.status == DebugStatus::Failed)?;
    let why = &view.state.reason;
    assert!(why.contains("not a valid executable"), "{why}");
    assert!(said(&view, "not a valid executable"));
    Ok(())
}

/// A rig whose `probe` is `text` built, under the real `lldb-dap` written down as `name`.
fn lldb(name: &str, text: Option<&str>) -> Result<Option<Rig>, Box<dyn Error>> {
    if !has("xcrun", &["-f", "lldb-dap"]) || !has("cc", &["--version"]) {
        return Ok(None);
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
    let log = log(name)?.display().to_string();
    let (adapter, real) = (fixture("adapter.py"), xcrun.stdout.trim());
    let rig = Rig::new(leaked(&["python3", &adapter, "record", &log, real]))?;
    let file = if text.is_some() { "key.c" } else { "probe.c" };
    if let Some(text) = text {
        std::fs::write(rig.file(file), text)?;
    }
    let mut cc = yi_tools::command("cc");
    cc.args(["-g", "-O0", "-o", "probe", file])
        .current_dir(&rig.place.root);
    assert!(cc.status()?.success());
    Ok(Some(rig))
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
        "[ \"$1 $2\" = \"-m debugpy.adapter\" ] && exec python3 '{adapter}' record '{}' python3 \"$@\"\nexec python3 \"$@\"\n",
        log.display()
    );
    script(&rig.place.root.join(".venv/bin/python"), &own)?;
    take(&rig, ("take.py", PY_LINE), &["take.py", "--é"], PY)?;
    Ok(())
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn the_real_js_debug_debugs_a_node_program() -> TestResult {
    if let Some(rig) = js_debug("js-debug-take")? {
        take(&rig, ("take.js", JS_LINE), &["take.js", "--é"], JS)?;
    }
    js_debug("js-debug-key")?.map_or(Ok(()), |rig| key_js(&rig, "node"))
}

/// A rig under the real `js-debug`, written down as `name`.
fn js_debug(name: &str) -> Result<Option<Rig>, Box<dyn Error>> {
    let rig = Rig::new(BARE)?;
    let server = ".yi/debug/js-debug/src/dapDebugServer.js";
    let real = PathBuf::from(std::env::var("HOME")?).join(server);
    if !has("node", &["--version"]) || !has("test", &["-f", &real.display().to_string()]) {
        return Ok(None);
    }
    let argv = [
        fixture("adapter.py"),
        "record-server".to_owned(),
        log(name)?.display().to_string(),
        "node".to_owned(),
        real.display().to_string(),
    ];
    let shim = format!(
        "require('child_process').spawn('python3', [...{argv:?}, process.argv[2]], {{stdio: 'inherit'}});\n"
    );
    script(&rig.place.home.join(server), &shim)?;
    Ok(Some(rig))
}
