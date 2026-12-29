//! `_yi/tests` against a real folder: stand-ins print what the real runners printed, and the
//! apps' own [`Bench`] reads what the host sends.
use std::error::Error;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use yi_runtime::debug::{Debug, Place, TOOLS};
use yi_runtime::testing::{Bench as Host, Launch, live, of};
use yi_tools::jobs::JobOwner;
use yi_types::debug::{DebugStatus, DebugView};
use yi_types::draft::DraftAsk;
use yi_types::testing::{
    AcpTestsChanged, Bench, Row, RunState, TEST_DETAILS, TEST_LOG, TEST_MESSAGE, TEST_OUTPUT,
    TEST_PROBLEMS, TESTS_LISTED, Test, TestState, TestsAsk, TestsOf,
};

use crate::play::{Play, alive, write};
use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

/// A host's tests of one folder and one app reading them.
struct Desk {
    host: Arc<Host>,
    owner: JobOwner,
    news: Receiver<AcpTestsChanged>,
    /// What the debugger was handed; it refuses a test named `test_refused`.
    debugged: Receiver<Launch>,
    app: Bench,
    home: PathBuf,
    play: Play,
    _dir: Scratch,
}

impl Desk {
    fn new(kept: &[&str]) -> Result<Self, Box<dyn Error>> {
        let dir = Scratch::new("yi-desk")?;
        let play = Play::new(&dir, kept)?;
        let (tells, news) = channel();
        let tells = Mutex::new(tells);
        let tell = Arc::new(move |changed| {
            if let Ok(tells) = tells.lock() {
                let _the_test_is_over = tells.send(changed);
            }
        });
        let (starts, debugged) = channel();
        let starts = Mutex::new(starts);
        let start = Arc::new(move |launch: Launch| {
            let refused = (launch.argv.iter()).any(|word| word.ends_with("::test_refused"));
            let starts = starts.lock().map_err(|error| error.to_string())?;
            starts.send(launch).map_err(|error| error.to_string())?;
            match refused {
                true => Err("the debugger has ended".to_owned()),
                false => Ok(()),
            }
        });
        let (owner, home) = (JobOwner::mint(), dir.join("home"));
        std::fs::create_dir_all(&home)?;
        let host = of(owner, &home, tell, start);
        Ok(Self {
            host,
            owner,
            news,
            debugged,
            app: Bench::default(),
            home,
            play,
            _dir: dir,
        })
    }

    /// Sends what the app owes and gives it the answer.
    fn send(&mut self) {
        while let Some((id, params)) = self.app.ask("s") {
            let answer = self.host.ask(&self.play.root, &params.ask);
            self.app.answered(id, answer);
        }
    }

    fn press(&mut self, ask: TestsAsk) {
        self.app.press(ask);
        self.send();
    }

    fn until(&mut self, wanted: impl Fn(&Bench) -> bool) -> TestResult {
        let begun = Instant::now();
        while !wanted(&self.app) {
            if begun.elapsed() > Duration::from_secs(60) {
                return Err(format!("never came: {:#?}", self.app).into());
            }
            if let Ok(news) = self.news.recv_timeout(Duration::from_millis(50)) {
                self.app.changed(news);
            }
            self.send();
        }
        Ok(())
    }

    /// Opens the list and runs `of` to its end.
    fn run(&mut self, of: TestsOf) -> TestResult {
        self.app.want();
        self.send();
        let last = self.app.run().map(|run| run.id);
        self.press(TestsAsk::Run(of));
        assert_eq!(self.app.said(), None);
        self.until(|app| app.run().is_some_and(|run| Some(run.id) != last) && !app.going())
    }

    /// Debugs a test: the words the debugger was handed, and the line it is to stop at.
    fn debug(&mut self, path: &str, name: &str) -> Result<(Vec<String>, String), Box<dyn Error>> {
        self.press(debug(path, name));
        let said = self.app.said().unwrap_or("nothing was started").to_owned();
        let launch = self.debugged.try_recv().map_err(|_| said)?;
        let file = self.play.root.join(path);
        assert_eq!(launch.stop.0, file.display().to_string());
        let folder = path.split_once('/').map_or("", |(folder, _)| folder);
        let folder = self.play.root.join(folder).display().to_string();
        assert_eq!(launch.cwd, folder);
        let at = usize::try_from(launch.stop.1)?.saturating_sub(1);
        let text = std::fs::read_to_string(file)?;
        let line = text.lines().nth(at).unwrap_or_default();
        Ok((launch.argv, line.trim().to_owned()))
    }

    /// A row that went away is told by a gap, over which the app asks for the whole list.
    fn listed(&mut self) -> TestResult {
        self.until(|app| {
            let mut tests = app.files().iter().flat_map(|file| &file.tests);
            !tests.any(|test| test.state.waits())
        })
    }

    fn test(&self, path: &str, name: &str) -> Result<&Test, String> {
        let mut files = self.app.files().iter().filter(|file| file.path == path);
        let test = files.find_map(|file| file.tests.iter().find(|test| test.name == name));
        test.ok_or_else(|| format!("no {name} in {path}: {:#?}", self.app.files()))
    }

    fn states(&self, path: &str) -> Vec<(String, TestState)> {
        let files = self.app.files().iter().filter(|file| file.path == path);
        let tests = files.flat_map(|file| &file.tests);
        tests
            .map(|test| (test.name.clone(), test.state.clone()))
            .collect()
    }
}

fn debug(path: &str, name: &str) -> TestsAsk {
    TestsAsk::Debug {
        path: path.to_owned(),
        name: name.to_owned(),
    }
}

fn stated(rows: &[(&str, TestState)]) -> Vec<(String, TestState)> {
    let rows = rows.iter();
    rows.map(|(name, state)| ((*name).to_owned(), state.clone()))
        .collect()
}

use TestState::{Failed, Idle, Passed, Skipped};

/// Dies with a program of the project's started by opening the list, or a test whose line, class
/// or folder is not the file's.
#[test]
fn opening_the_list_reads_the_files_and_starts_nothing() -> TestResult {
    let mut desk = Desk::new(&["py", "js", "jest", "rs", "go"])?;
    write(
        &desk.play.root.join("py/tests/test_été.py"),
        "def test_日本():\n    pass\n",
    )?;
    write(
        &desk.play.root.join("py/.venv/lib/test_theirs.py"),
        "def test_theirs(): pass\n",
    )?;
    desk.app.want();
    desk.send();
    assert!(!live(desk.owner), "opening the list began a run");
    assert_eq!(desk.play.ran(), "", "a runner was started");
    assert_eq!(
        desk.test("py/tests/test_calc.py", "TestGroup::test_inside")?
            .line,
        30
    );
    assert_eq!(
        desk.test("js/src/calc.test.ts", "sums (all) > inner > takes %i")?
            .line,
        16
    );
    assert_eq!(desk.test("rs/crates/a/src/lib.rs", "tests::adds")?.line, 14);
    assert_eq!(desk.test("go/calc/calc_test.go", "TestTable")?.line, 23);
    assert_eq!(desk.test("py/tests/test_été.py", "test_日本")?.line, 1);
    let files: Vec<&str> = desk
        .app
        .files()
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    assert_eq!(
        files.iter().filter(|path| path.contains("theirs")).count(),
        0
    );
    let runners: Vec<(&str, &str)> = (desk.app.runners().iter())
        .map(|runner| (runner.name.as_str(), runner.dir.as_str()))
        .filter(|(name, _)| !name.starts_with("cargo") && *name != "go test")
        .collect();
    assert_eq!(
        runners,
        [("jest", "jest"), ("vitest", "js"), ("pytest", "py")]
    );
    Ok(())
}

/// Dies with a result dropped, put on another test, or its reason, place or cases lost.
#[test]
fn a_python_run_puts_each_result_on_its_test() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    desk.run(TestsOf::All)?;
    let calc = "py/tests/test_calc.py";
    let wanted = [
        ("test_adds", Passed),
        ("test_adds_wrong", Failed),
        ("test_skipped", Skipped),
        ("test_each", Failed),
        ("test_each[1]", Passed),
        ("test_each[2]", Failed),
        ("TestGroup::test_inside", Passed),
        ("Old::test_old", Passed),
        ("test_uses_broken", Failed),
    ];
    assert_eq!(desk.states(calc), stated(&wanted));
    let wrong = desk.test(calc, "test_adds_wrong")?;
    let message = wrong.message.as_deref().unwrap_or_default();
    assert!(message.contains("the sum is off by one"), "{message}");
    let at = wrong.at.as_ref().ok_or("no place")?;
    assert_eq!((at.path.as_str(), at.line), (calc, 16));
    let output = wrong.output.as_deref().unwrap_or_default();
    assert!(output.contains("printed before: 日本語"), "{output}");
    assert_eq!(
        desk.test(calc, "test_each[2]")?.of.as_deref(),
        Some("test_each")
    );

    let run = desk.app.run().ok_or("no run")?;
    let [problem] = run.problems.as_slice() else {
        return Err(format!("{:#?}", run.problems).into());
    };
    assert!(problem.text.contains("No module named 'nowhere'"));
    let at = problem.at.as_ref().ok_or("no place")?;
    assert_eq!((at.path.as_str(), at.line), ("py/tests/test_bad.py", 1));
    assert!(
        run.log.contains("configfile: pyproject.toml"),
        "{}",
        run.log
    );
    assert_eq!(
        desk.states("py/tests/test_bad.py"),
        stated(&[("test_never_runs", Idle)])
    );
    assert_eq!(desk.app.counts().words(), "3 failed · 4 passed · 1 skipped");
    assert_eq!(desk.app.rows().first(), Some(&Row::Problem(0)));
    Ok(())
}

/// Dies with a run on several workers, whose lines put the result before the test, saying nothing
/// until its end.
#[test]
fn a_parallel_python_run_tells_results_as_they_come() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    let said = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/testing/pytest-xdist.txt"
    );
    let python = desk.play.root.join("py/.venv/bin/python");
    desk.play
        .stand_in(&python, &format!("cat '{said}'; exit 1"))?;
    desk.run(TestsOf::All)?;
    let calc = "py/tests/test_calc.py";
    for (name, state) in [
        ("test_adds", Passed),
        ("test_adds_wrong", Failed),
        ("test_skipped", Skipped),
        ("test_each[2]", Failed),
        ("Old::test_old", Passed),
    ] {
        assert_eq!(desk.test(calc, name)?.state, state, "{name}");
    }
    Ok(())
}

/// Dies with vitest's titles, times, failures or broken file read wrong.
#[test]
fn a_vitest_run_puts_each_result_on_its_test() -> TestResult {
    let mut desk = Desk::new(&["js"])?;
    desk.run(TestsOf::All)?;
    let calc = "js/src/calc.test.ts";
    let wanted = [
        ("adds", Passed),
        ("sums (all) > is off by one", Failed),
        ("sums (all) > needs a network", Skipped),
        ("sums (all) > inner > takes %i", Passed),
        ("sums (all) > inner > takes 1", Passed),
        ("sums (all) > inner > takes 2", Passed),
        ("sums (all) > later", Skipped),
    ];
    assert_eq!(desk.states(calc), stated(&wanted));
    let wrong = desk.test(calc, "sums (all) > is off by one")?;
    let message = wrong.message.as_deref().unwrap_or_default();
    assert!(
        message.starts_with("AssertionError: expected 3 to be 4"),
        "{message}"
    );
    assert_eq!(wrong.at.as_ref().map(|at| at.line), Some(12));
    let run = desk.app.run().ok_or("no run")?;
    let places: Vec<&str> = (run.problems.iter().flat_map(|problem| &problem.at))
        .map(|at| at.path.as_str())
        .collect();
    assert_eq!(places, ["js/src/broken.test.ts"], "{:#?}", run.problems);
    Ok(())
}

/// Dies with a file that ran beside the one pressed said nowhere: vitest takes every file whose
/// path holds the words it is given.
#[test]
fn what_ran_beside_the_press_is_said() -> TestResult {
    let mut desk = Desk::new(&["js"])?;
    let other = "js/src/broken.test.ts";
    desk.run(file(other))?;
    let said = problems(&desk);
    let beside = said.iter().filter(|text| text.contains("not asked for"));
    let beside: Vec<_> = beside.collect();
    assert_eq!(beside.len(), 1, "{said:?}");
    let named = "sums (all) > is off by one in js/src/calc.test.ts (failed)";
    assert!(beside[0].contains(named), "{said:?}");
    assert!(
        desk.states("js/src/calc.test.ts")
            .iter()
            .all(|(_, state)| *state == Idle)
    );
    Ok(())
}

/// Dies with the environment the person is in passed over for a pytest of the machine, or put before
/// the project's own; or with the project's own not found where it lies above the chat's folder.
#[test]
fn pytest_is_of_the_projects_environment_then_of_the_active_one() -> TestResult {
    // The environment is the whole process's.
    let own = "testing::pytest_is_of_the_projects_environment_then_of_the_active_one";
    if crate::commit::alone(own)? {
        return Ok(());
    }
    let mut desk = Desk::new(&["py"])?;
    let (tests, active) = ("py/tests/test_ok.py", desk.home.join("active"));
    let ran_by = |desk: &Desk, python: &std::path::Path| {
        let mark = desk.home.join("by");
        let script = format!("echo '{}' > '{}'", python.display(), mark.display());
        desk.play.stand_in(python, &script)
    };
    let by = |desk: &Desk| std::fs::read_to_string(desk.home.join("by"));
    write(
        &desk.play.root.join(tests),
        "def test_adds(): ...
",
    )?;
    write(&active.join("bin/pytest"), "")?;
    ran_by(&desk, &active.join("bin/python"))?;
    // SAFETY: `alone` left this test the only one of its process, and nothing has read it yet.
    unsafe { std::env::set_var("VIRTUAL_ENV", &active) };
    let own = desk.play.root.join("py/.venv/bin/python");
    ran_by(&desk, &own)?;
    desk.run(file(tests))?;
    assert_eq!(by(&desk)?.trim(), own.display().to_string());
    // The chat's folder is now under the environment's.
    let whole = desk.play.root.clone();
    desk.play.root = whole.join("py/tests");
    desk.app = Bench::default();
    std::fs::remove_file(desk.home.join("by"))?;
    desk.run(file("test_ok.py"))?;
    assert_eq!(by(&desk)?.trim(), own.display().to_string());
    std::fs::remove_dir_all(whole.join("py/.venv"))?;
    desk.run(file("test_ok.py"))?;
    let python = active.join("bin/python").display().to_string();
    assert_eq!(by(&desk)?.trim(), python);
    // One with no pytest in it, over the folder of the chat, is not the project's.
    write(&whole.join(".venv/bin/python"), "")?;
    std::fs::remove_file(desk.home.join("by"))?;
    desk.run(file("test_ok.py"))?;
    assert_eq!(by(&desk)?.trim(), python);
    Ok(())
}

/// Dies with jest, which prints no line a result, giving none.
#[test]
fn a_jest_run_reads_its_report() -> TestResult {
    let mut desk = Desk::new(&["jest"])?;
    desk.run(TestsOf::All)?;
    let calc = "jest/src/calc.test.js";
    assert_eq!(desk.test(calc, "adds")?.state, Passed);
    let wrong = desk.test(calc, "sums (all) > is off by one")?;
    assert_eq!(
        (&wrong.state, wrong.at.as_ref().map(|at| at.line)),
        (&Failed, Some(12))
    );
    assert_eq!(desk.test(calc, "sums (all) > later")?.state, Skipped);
    assert_eq!(desk.app.run().map(|run| run.problems.len()), Some(1));
    Ok(())
}

/// Dies with a pick running more than was picked, or a name a shell or a pattern reads as its own.
#[test]
fn a_pick_names_only_its_tests() -> TestResult {
    let mut desk = Desk::new(&["py", "js"])?;
    let one = |path: &str, name: &str| TestsOf::One {
        path: path.to_owned(),
        name: name.to_owned(),
    };
    desk.run(one("py/tests/test_calc.py", "Old::test_old"))?;
    let ran = desk.play.ran();
    assert!(
        ran.ends_with(" tests/test_calc.py::Old::test_old\n"),
        "{ran}"
    );
    desk.run(one("js/src/calc.test.ts", "sums (all) > inner > takes %i"))?;
    let ran = desk.play.ran();
    let pattern = r" -t ^(sums \(all\)( >)? inner( >)? takes .*)$ src/calc.test.ts";
    assert!(ran.trim_end().ends_with(pattern), "{ran}");
    desk.run(TestsOf::All)?;
    desk.run(TestsOf::Failed)?;
    let ran = desk.play.ran();
    assert!(ran.contains("tests/test_calc.py::test_each[2]"), "{ran}");
    assert!(!ran.contains("tests/test_calc.py::test_each "), "{ran}");
    desk.press(TestsAsk::Run(one("py/tests/test_calc.py", "test_gone")));
    let said = desk.app.said().unwrap_or_default();
    assert!(said.contains("Save the file first"), "{said}");
    Ok(())
}

/// Dies with a file named `pytest` in the tests' folder debugged in place of the pytest on PATH.
#[test]
fn a_test_to_debug_is_held_in_the_pytest_on_path() -> TestResult {
    // PATH is the whole process's.
    let own = "testing::a_test_to_debug_is_held_in_the_pytest_on_path";
    if crate::commit::alone(own)? {
        return Ok(());
    }
    let mut desk = Desk::new(&["py"])?;
    std::fs::remove_dir_all(desk.play.root.join("py/.venv"))?;
    write(&desk.play.root.join("py/pytest"), "notes\n")?;
    let pytest = desk.play.bin.join("pytest");
    desk.play.stand_in(&pytest, "exit 0")?;
    let path = std::env::var("PATH")?;
    // SAFETY: `alone` left this test the only one of its process, and nothing has read it yet.
    unsafe { std::env::set_var("PATH", format!("{}:{path}", desk.play.bin.display())) };
    let (words, _) = desk.debug("py/tests/test_calc.py", "TestGroup::test_inside")?;
    assert_eq!(words.first(), Some(&pytest.display().to_string()));
    Ok(())
}

/// Dies with a test debugged beside others, through a wrapper no debugger follows, ended by its
/// runner's clock while a person looks at it, or held as its file is read and not in the test.
#[test]
fn a_test_to_debug_is_started_alone_and_held_inside_it() -> TestResult {
    let mut desk = Desk::new(&["py", "js", "jest"])?;
    desk.app.want();
    desk.send();
    let at = |path: &str| desk.play.root.join(path).display().to_string();
    let (python, vitest, jest) = (
        at("py/.venv/bin/python"),
        at("js/node_modules/vitest/vitest.mjs"),
        at("jest/node_modules/jest/bin/jest.js"),
    );
    let held = "86400000";
    let (words, line) = desk.debug("py/tests/test_calc.py", "TestGroup::test_inside")?;
    let id = "tests/test_calc.py::TestGroup::test_inside";
    assert_eq!(words, [&*python, "-m", "pytest", "-s", id]);
    assert_eq!(line, "pass");
    let (words, line) = desk.debug("js/src/calc.test.ts", "sums (all) > inner > takes %i")?;
    let title = r"^sums \(all\)( >)? inner( >)? takes .*$";
    let (own, hooks) = (["--testTimeout", held], ["--hookTimeout", held]);
    let wanted = [&["node", &*vitest, "run"][..], &own, &hooks].concat();
    assert_eq!(
        words,
        [&wanted[..], &["-t", title, "src/calc.test.ts"]].concat()
    );
    assert_eq!(line, "expect(n).toBeGreaterThan(0)");
    let (words, line) = desk.debug("jest/src/calc.test.js", "adds")?;
    let wanted = [&["node", &*jest, "--runInBand"][..], &own].concat();
    let last = ["-t", "^adds$", "--runTestsByPath", "src/calc.test.js"];
    assert_eq!(words, [&wanted[..], &last].concat());
    assert_eq!(line, "expect(add(1, 2)).toBe(3)");
    assert_eq!(desk.play.ran(), "", "a runner ran outside the debugger");
    assert_eq!(desk.app.debugs(), 3);
    desk.until(|app| {
        app.run()
            .is_some_and(|run| run.why.is_some() && run.id == 3)
    })?;
    assert_eq!(desk.app.headline(), "The debugger has it");
    assert_eq!(desk.test("jest/src/calc.test.js", "adds")?.state, Idle);
    Ok(())
}

/// Dies with a breakpoint on a line the file runs as it is read, on words that are never run, or
/// in the next test.
#[test]
fn a_test_is_held_at_its_first_line_however_it_is_written() -> TestResult {
    let mut desk = Desk::new(&["py", "js"])?;
    let (py, js) = ("py/tests/test_été.py", "js/src/é.test.ts");
    let written = r#"def test_日本(
    tmp_path,
):
    """What it is for:

    in words.
    """
    # why

    held = '日本'
def test_short(): one = 1
def helper():
    three = 3
def test_said():
    '''One row.'''
    two = 2
def test_bare():
    '''Nothing but words.'''
"#;
    write(&desk.play.root.join(py), written)?;
    let written = r"test('on one line', () => expect(1).toBe(1))
test('with options', { timeout: 5 },
  async () => {
  // why
  /* and
   * more */

  expect(2).toBe(2)
})
const helper = () => {
  help()
}
it('old', function () {
  old()
})
";
    write(&desk.play.root.join(js), written)?;
    desk.app.want();
    desk.send();
    for (path, name, wanted) in [
        (py, "test_日本", "held = '日本'"),
        (py, "test_short", "def test_short(): one = 1"),
        (py, "test_said", "two = 2"),
        (py, "test_bare", "def test_bare():"),
        (
            js,
            "on one line",
            "test('on one line', () => expect(1).toBe(1))",
        ),
        (js, "with options", "expect(2).toBe(2)"),
        (js, "old", "old()"),
    ] {
        assert_eq!(desk.debug(path, name)?.1, wanted, "{name}");
    }
    Ok(())
}

/// Dies with a press that starts nothing and says nothing, or that leaves the host busy.
#[test]
fn a_test_no_debugger_takes_says_why() -> TestResult {
    let mut desk = Desk::new(&["py", "js", "go"])?;
    std::fs::remove_file(desk.play.root.join("js/node_modules/.bin/vitest"))?;
    let refused = "py/tests/test_no.py";
    write(&desk.play.root.join(refused), "def test_refused(): pass\n")?;
    desk.app.want();
    desk.send();
    let calc = "py/tests/test_calc.py";
    for (path, name, why) in [
        (
            "go/calc/calc_test.go",
            "TestTable",
            "Go tests cannot be debugged",
        ),
        ("js/src/calc.test.ts", "adds", "To install it: npm install"),
        (calc, "test_gone", "Save the file first"),
        (refused, "test_refused", "the debugger has ended"),
    ] {
        desk.press(debug(path, name));
        let said = desk.app.said().unwrap_or_default().to_owned();
        assert!(said.contains(why), "{name}: {said}");
        assert!(!live(desk.owner), "{name} left the host busy");
    }
    desk.until(|app| app.run().is_some_and(|run| run.why.is_some()))?;
    assert_eq!(desk.app.headline(), "the debugger has ended");
    assert_eq!((desk.app.debugs(), desk.play.ran().as_str()), (0, ""));
    Ok(())
}

/// Dies with the names only a runner knows, a parameter's cases, left out of the list.
#[test]
fn asking_the_runner_adds_the_names_it_alone_knows() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    desk.press(TestsAsk::List);
    desk.until(|app| app.run().is_some() && !app.going())?;
    assert_eq!(
        desk.test("py/tests/test_calc.py", "test_each[2]")?.state,
        Idle
    );
    Ok(())
}

/// Dies with a test failed by a list, which ran none, or with a test made up of half a name, where
/// a name has a result's word in it; or with no names at all where the project's own settings ask
/// pytest for few words.
#[test]
fn a_list_takes_names_and_no_results() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    let words = "py/tests/test_words.py";
    let text = "import pytest\n\n\n@pytest.mark.parametrize(\"said\", [\"a FAILED b\", \"a - b\", \"b PASSED c\"])\n\
                def test_says(said):\n    assert \"c\" not in said\n\n\n\
                @pytest.mark.skip(reason=\"FAILED before\")\ndef test_skipped(): ...\n";
    write(&desk.play.root.join(words), text)?;
    let states = |desk: &Desk| {
        let mut states = desk.states(words);
        states.sort();
        states
    };
    desk.play.replay("python", "pytest-words-list.txt", "", 0)?;
    desk.press(TestsAsk::List);
    desk.until(|app| app.run().is_some() && !app.going())?;
    let ran = desk.play.ran();
    assert!(ran.contains(" --collect-only --verbosity=-1 "), "{ran}");
    let mut wanted = [
        ("test_says", Idle),
        ("test_says[a - b]", Idle),
        ("test_says[a FAILED b]", Idle),
        ("test_says[b PASSED c]", Idle),
        ("test_skipped", Idle),
    ];
    assert_eq!(states(&desk), stated(&wanted));
    desk.play
        .replay("python", "pytest-quiet.txt", "pytest-quiet.xml", 1)?;
    desk.run(file(words))?;
    let ran = desk.play.ran();
    assert!(ran.contains(" --verbosity=1 "), "{ran}");
    for (row, state) in wanted
        .iter_mut()
        .zip([Failed, Passed, Passed, Failed, Skipped])
    {
        row.1 = state;
    }
    assert_eq!(states(&desk), stated(&wanted));
    // The report alone would say as much: the lines are read as they come.
    desk.play.replay("python", "pytest-quiet.txt", "", 1)?;
    desk.run(file(words))?;
    assert_eq!(states(&desk), stated(&wanted));
    Ok(())
}

/// Dies with a process of the run left after Stop, one that ignores the first signal or left the
/// shell's group included, or with a test the run never came to still waiting.
#[test]
fn stop_ends_every_process_of_the_run() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    let pids = desk.play.root.with_file_name("pids");
    // The shell that leaves the group is bash: dash refuses `set -m` without a terminal, mid-line.
    // What it starts ends within a second of this test, should that be killed.
    // Its words are dropped: now and then it says `child setpgid`, which ends the half line.
    let script = format!(
        r#"export PIDS='{}' HOST={} DEEP='trap "" TERM; echo $$ >> "$PIDS"
for n in $(seq 60); do kill -0 $HOST 2>/dev/null || exit; sleep 1; done'
echo $$ >> "$PIDS"
echo "tests/test_calc.py::test_adds PASSED [ 12%]"
printf 'tests/test_calc.py::test_adds_wrong '
sh -c "$DEEP" &
bash -c 'set -m; sh -c "$DEEP" & wait' 2>/dev/null &
wait"#,
        pids.display(),
        std::process::id()
    );
    desk.play
        .stand_in(&desk.play.root.join("py/.venv/bin/python"), &script)?;
    desk.app.want();
    desk.send();
    desk.press(TestsAsk::Run(TestsOf::All));
    let started = || {
        let text = std::fs::read_to_string(&pids).unwrap_or_default();
        text.lines().map(str::to_owned).collect::<Vec<_>>()
    };
    let calc = "py/tests/test_calc.py";
    let state = |app: &Bench, name: &str| {
        let mut tests = app.files().iter().flat_map(|file| &file.tests);
        tests
            .find(|test| test.name == name)
            .map(|test| test.state.clone())
    };
    desk.until(|app| {
        state(app, "test_adds_wrong") == Some(TestState::Running) && started().len() == 3
    })?;
    assert_eq!(desk.test(calc, "test_adds")?.state, Passed);
    assert!(live(desk.owner), "a run is going and nothing says so");
    let run = desk.app.run().ok_or("no run")?.id;
    desk.press(TestsAsk::Stop { run });
    desk.until(|app| !app.going())?;
    // Killed by now, though the system may take a moment to be done with one.
    desk.until(|_| !started().iter().any(|pid| alive(pid)))
        .map_err(|_| "still running after Stop")?;
    assert_eq!(
        desk.app.run().map(|run| &run.state),
        Some(&RunState::Stopped)
    );
    assert_eq!(desk.test(calc, "test_adds")?.state, Passed);
    assert_eq!(desk.test(calc, "test_adds_wrong")?.state, Idle);
    assert!(!live(desk.owner));
    Ok(())
}

/// Dies with a second run begun over the first, or a finished result going back to running.
#[test]
fn one_run_at_a_time_and_a_result_stays() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    let root = desk.play.root.clone();
    desk.app.want();
    desk.send();
    let (host, ask) = (Arc::clone(&desk.host), TestsAsk::Run(TestsOf::All));
    let runs: Vec<Result<_, String>> = std::thread::scope(|scope| {
        let press = || host.ask(&root, &ask);
        let presses: Vec<_> = (0..8).map(|_| scope.spawn(press)).collect();
        presses
            .into_iter()
            .flat_map(std::thread::ScopedJoinHandle::join)
            .collect()
    });
    assert_eq!(runs.iter().filter(|run| run.is_ok()).count(), 1, "{runs:?}");
    let refused = runs
        .into_iter()
        .find_map(Result::err)
        .ok_or("none refused")?;
    assert_eq!(refused, "Tests are running. Stop them first.");
    let mut done: Vec<(String, String)> = Vec::new();
    loop {
        let news = desk.news.recv_timeout(Duration::from_secs(60))?;
        for (path, test) in news
            .files
            .iter()
            .flat_map(|file| file.tests.iter().map(|test| (&file.path, test)))
        {
            let key = (path.clone(), test.name.clone());
            assert!(
                test.state.finished() || !done.contains(&key),
                "{key:?} went back to {:?}",
                test.state
            );
            if test.state.finished() {
                done.push(key);
            }
        }
        if news.run.is_some_and(|run| !run.going()) {
            break;
        }
    }
    assert!(done.len() >= 9, "{done:?}");
    assert_eq!(desk.play.ran().lines().count(), 1);
    Ok(())
}

/// Dies with a run that says nothing of the words the person has not saved.
#[test]
fn a_run_names_the_files_with_unsaved_words() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    let (path, root) = ("py/tests/test_calc.py", desk.play.root.clone());
    let text = std::fs::read_to_string(root.join(path))?;
    let hash = |text: &str| yi_types::draft::hash(text.as_bytes());
    let edit = DraftAsk::Edit {
        at: 0,
        cut: 0,
        put: "# 日本\n".to_owned(),
        over: hash(&text),
        hash: hash(&format!("# 日本\n{text}")),
        was: None,
        base: None,
    };
    yi_runtime::draft::answer(&desk.home, &root, path, edit)?;
    desk.run(TestsOf::File {
        path: path.to_owned(),
    })?;
    let said = desk.app.unsaved().unwrap_or_default();
    assert_eq!(
        said,
        format!("{path} has unsaved words. The run uses the saved file.")
    );
    Ok(())
}

/// Dies with a runner that is not there said as a failed run, or its install command left out.
#[test]
fn a_runner_that_is_not_there_is_named_with_its_command() -> TestResult {
    let mut desk = Desk::new(&["js", "py"])?;
    std::fs::remove_file(desk.play.root.join("js/node_modules/.bin/vitest"))?;
    write(&desk.play.root.join("js/pnpm-lock.yaml"), "")?;
    desk.app.want();
    desk.send();
    let missing = desk
        .app
        .runners()
        .iter()
        .find_map(|runner| runner.missing.as_deref());
    assert_eq!(missing, Some("pnpm install"));
    let file = TestsOf::File {
        path: "js/src/calc.test.ts".to_owned(),
    };
    desk.press(TestsAsk::Run(file));
    let wanted = "vitest is not installed for js. To install it: pnpm install";
    assert_eq!(desk.app.said(), Some(wanted));
    // The others still run, and the pane says which did not.
    desk.run(TestsOf::All)?;
    let run = desk.app.run().ok_or("no run")?;
    assert!(
        run.problems.iter().any(|problem| problem.text == wanted),
        "{:#?}",
        run.problems
    );
    assert_eq!(
        desk.test("py/tests/test_calc.py", "test_adds")?.state,
        Passed
    );
    Ok(())
}

/// Dies with a runner that breaks before any result leaving the person with nothing.
#[test]
fn a_runner_that_ends_with_no_result_is_said_with_its_words() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    let python = desk.play.root.join("py/.venv/bin/python");
    desk.play
        .stand_in(&python, "echo 'No module named café' >&2; exit 3")?;
    desk.run(TestsOf::All)?;
    let run = desk.app.run().ok_or("no run")?;
    let said = run.problems.first().map(|problem| problem.text.as_str());
    assert_eq!(
        said,
        Some("pytest ended with exit code 3 and no result. What it printed is below.")
    );
    assert_eq!(
        (run.log.as_str(), run.why.as_deref()),
        ("No module named café\n", Some("No test ran"))
    );
    Ok(())
}

/// Each cut at its limit and one past it: dies with a cut nothing names, or a row over a whole.
#[test]
fn every_cut_is_said_where_it_is_made() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    let python = desk.play.root.join("py/.venv/bin/python");
    let mut log = |bytes: usize| -> Result<String, Box<dyn Error>> {
        let said = desk.play.root.with_file_name("long");
        let rows = format!("{}\n", "é".repeat(49)).repeat(bytes.div_ceil(99).saturating_add(1));
        // Whole rows, then one row to the byte.
        let whole = bytes / 99 * 99;
        let rest = bytes - whole;
        let mut text = rows.get(..whole).unwrap_or_default().to_owned();
        text.push_str(&"x".repeat(rest.saturating_sub(1)));
        text.push('\n');
        write(&said, &text)?;
        desk.play
            .stand_in(&python, &format!("cat '{}'", said.display()))?;
        desk.run(TestsOf::All)?;
        Ok(desk
            .app
            .run()
            .map(|run| run.log.clone())
            .unwrap_or_default())
    };
    let whole = log(TEST_LOG)?;
    assert_eq!((whole.len(), whole.starts_with("[…")), (TEST_LOG, false));
    let cut = log(TEST_LOG + 1)?;
    assert!(cut.starts_with("[… the last "), "{cut}");
    assert!(cut.contains(&format!(
        " of {} bytes (TEST_LOG {TEST_LOG}); the whole is in ",
        TEST_LOG + 1
    )));
    let path = cut
        .split(" is in ")
        .nth(1)
        .and_then(|rest| rest.split(" on the machine").next());
    assert_eq!(
        std::fs::metadata(path.ok_or("no path")?)?.len(),
        u64::try_from(TEST_LOG)? + 1
    );

    let failures = |count: usize, message: usize, output: usize| {
        let case = format!(
            "<failure message=\"{}\">{}</failure></testcase>",
            "é".repeat(message),
            "y".repeat(output)
        );
        let head = |n| {
            format!(
                "<testcase classname=\"tests.test_calc\" name=\"test_each[{n}]\" file=\"tests/test_calc.py\" line=\"1\" time=\"0.1\">{case}"
            )
        };
        let cases: String = (0..count).map(head).collect();
        format!("<testsuites><testsuite>{cases}</testsuite></testsuites>")
    };
    let mut fail = |count, message, output| -> Result<Vec<Test>, Box<dyn Error>> {
        let report = desk.play.root.with_file_name("report");
        write(&report, &failures(count, message, output))?;
        let script = format!(
            "for a in \"$@\"; do case \"$a\" in --junitxml=*) cp '{}' \"${{a#*=}}\";; esac; done; exit 1",
            report.display()
        );
        desk.play.stand_in(&python, &script)?;
        desk.run(TestsOf::All)?;
        let tests = desk.app.files().iter().flat_map(|file| &file.tests);
        Ok(tests
            .filter(|test| test.state == Failed && test.of.is_some())
            .cloned()
            .collect())
    };
    let said = |test: &[Test]| -> (String, String) {
        let test = test.first().cloned().unwrap_or_default();
        (
            test.message.unwrap_or_default(),
            test.output.unwrap_or_default(),
        )
    };
    let (message, output) = said(&fail(1, TEST_MESSAGE, TEST_OUTPUT)?);
    assert!(
        !message.contains("[…") && !output.contains("[…"),
        "{message} {output}"
    );
    let (message, output) = said(&fail(1, TEST_MESSAGE + 1, TEST_OUTPUT + 1)?);
    let wanted = format!(
        "[… {TEST_MESSAGE} of {} characters (TEST_MESSAGE {TEST_MESSAGE})",
        TEST_MESSAGE + 1
    );
    assert!(message.contains(&wanted), "{message}");
    let wanted = format!("bytes (TEST_OUTPUT {TEST_OUTPUT})");
    assert!(
        output.starts_with("[… the last ") && output.contains(&wanted),
        "{output}"
    );
    for (count, cut) in [(TEST_DETAILS, 0), (TEST_DETAILS + 1, 1)] {
        let tests = fail(count, 1, 1)?;
        let quiet = tests.iter().filter(|test| {
            test.output
                .as_deref()
                .is_some_and(|text| text.contains("(TEST_DETAILS"))
        });
        assert_eq!((tests.len(), quiet.count()), (count, cut));
    }
    Ok(())
}

/// Dies with a list past its limit cut with no row, or one at the limit called cut.
#[test]
fn a_list_past_its_limit_says_what_it_left_out() -> TestResult {
    let desk = Desk::new(&["py"])?;
    std::fs::remove_dir_all(desk.play.root.join("py/tests"))?;
    for (count, cut) in [(TESTS_LISTED, 0), (TESTS_LISTED + 1, 1)] {
        let text: String = (0..count)
            .map(|n| format!("def test_{n}(): pass\n"))
            .collect();
        write(&desk.play.root.join("py/test_many.py"), &text)?;
        let list = desk.host.ask(&desk.play.root, &TestsAsk::Open)?;
        assert_eq!(
            (
                list.files
                    .iter()
                    .map(|file| file.tests.len())
                    .sum::<usize>(),
                list.cut.len()
            ),
            (TESTS_LISTED, cut)
        );
        let named =
            format!("[… {TESTS_LISTED} of {count} tests listed (TESTS_LISTED {TESTS_LISTED})");
        assert!(
            list.cut.iter().all(|row| row.starts_with(&named)),
            "{:?}",
            list.cut
        );
    }
    Ok(())
}

/// Dies with a failure past the limit gone at the next look, its place taken by a file that had
/// none, or with the list another one each time it is opened.
#[test]
fn a_list_at_its_limit_keeps_its_files_and_their_failures() -> TestResult {
    const FILES: usize = 5;
    const EACH: usize = TESTS_LISTED / (FILES - 1);
    let mut desk = Desk::new(&["py"])?;
    std::fs::remove_dir_all(desk.play.root.join("py/tests"))?;
    let text = |count: usize| -> String {
        let tests = (0..count).map(|n| format!("def test_{n}(): ...\n"));
        tests.collect()
    };
    for n in 0..FILES {
        write(&desk.play.root.join(format!("py/test_{n}.py")), &text(EACH))?;
    }
    let last = EACH - 1;
    let python = desk.play.root.join("py/.venv/bin/python");
    let said = format!("echo 'test_3.py::test_{last} FAILED [100%]'\nexit 1");
    desk.play.stand_in(&python, &said)?;
    let failed = format!("test_{last}");
    desk.run(one("py/test_3.py", &failed))?;
    let listed = |desk: &Desk| -> Vec<(String, usize)> {
        let files = desk.app.files().iter();
        files
            .map(|file| (file.path.clone(), file.tests.len()))
            .collect()
    };
    let first = listed(&desk);
    assert_eq!(first.len(), FILES - 1);
    for _ in 0..2 {
        desk.app.lost();
        desk.send();
        assert_eq!(listed(&desk), first);
        assert_eq!(desk.test("py/test_3.py", &failed)?.state, Failed);
    }
    // One before it grows: a row with no result makes the room.
    write(&desk.play.root.join("py/test_0.py"), &text(EACH + 1))?;
    desk.app.lost();
    desk.send();
    assert_eq!(desk.test("py/test_3.py", &failed)?.state, Failed);
    Ok(())
}

/// Dies with problems past their limit dropped without a row, or a run of more failures than one
/// command names that runs other tests and does not say so.
#[test]
fn a_run_with_too_many_to_name_or_list_says_so() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    let python = desk.play.root.join("py/.venv/bin/python");
    let mut run = |cases: String, of: TestsOf| -> Result<Vec<String>, Box<dyn Error>> {
        let report = desk.play.root.with_file_name("report");
        write(
            &report,
            &format!("<testsuites><testsuite>{cases}</testsuite></testsuites>"),
        )?;
        let script = format!(
            "for a in \"$@\"; do case \"$a\" in --junitxml=*) cp '{}' \"${{a#*=}}\";; esac; done; exit 1",
            report.display()
        );
        desk.play.stand_in(&python, &script)?;
        desk.run(of)?;
        let problems = desk.app.run().map(|run| run.problems.clone());
        let problems = problems.unwrap_or_default().into_iter();
        Ok(problems.map(|problem| problem.text).collect())
    };
    let broken = |count: usize| -> String {
        let case = |n| {
            format!(
                "<testcase classname=\"\" name=\"tests.test_{n}\" file=\"tests/test_{n}.py\" time=\"0.0\"><error message=\"collection failure\">no module nº {n}</error></testcase>"
            )
        };
        (0..count).map(case).collect()
    };
    let whole = run(broken(TEST_PROBLEMS), TestsOf::All)?;
    assert_eq!(whole.len(), TEST_PROBLEMS);
    assert!(!whole.iter().any(|text| text.starts_with("[…")));
    let cut = run(broken(TEST_PROBLEMS + 1), TestsOf::All)?;
    assert_eq!(cut.len(), TEST_PROBLEMS + 1);
    let last = cut.last().ok_or("no row")?;
    assert!(
        last.starts_with("[… ") && last.contains("(TEST_PROBLEMS 200)"),
        "{last}"
    );

    let failed = |count: usize| -> String {
        let case = |n| {
            format!(
                "<testcase classname=\"tests.test_calc\" name=\"test_each[{n}]\" file=\"tests/test_calc.py\" line=\"25\" time=\"0.0\"><failure message=\"no\">no</failure></testcase>"
            )
        };
        (0..count).map(case).collect()
    };
    for (count, said) in [(400, 0), (401, 1)] {
        run(failed(count), TestsOf::All)?;
        let rows = run(failed(1), TestsOf::Failed)?;
        let named = format!("[… 400 names fit one command (NAMED 400), so the {count} picked");
        let rows = rows.iter().filter(|text| text.starts_with(&named));
        assert_eq!(rows.count(), said, "{count}");
    }
    Ok(())
}

fn one(path: &str, name: &str) -> TestsOf {
    TestsOf::One {
        path: path.to_owned(),
        name: name.to_owned(),
    }
}

fn file(path: &str) -> TestsOf {
    TestsOf::File {
        path: path.to_owned(),
    }
}

fn problems(desk: &Desk) -> Vec<&str> {
    let run = desk.app.run().into_iter();
    run.flat_map(|run| &run.problems)
        .map(|problem| problem.text.as_str())
        .collect()
}

/// Dies with a runner a test ended half way, with an exit code of 0 even, read as a run that went
/// well, or with the test it was in left without a word.
#[test]
fn a_run_that_ends_half_way_says_which_tests_have_no_result() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    let py = "py/tests/test_half.py";
    let text = "import os\ndef test_one(): pass\ndef test_two(): os._exit(0)\ndef test_three(): assert 0\n";
    write(&desk.play.root.join(py), text)?;
    desk.play.replay("python", "pytest-half.txt", "", 0)?;
    desk.run(file(py))?;
    let wanted = [
        ("test_one", Passed),
        ("test_two", Failed),
        ("test_three", Idle),
    ];
    assert_eq!(desk.states(py), stated(&wanted));
    let ended = "pytest ended with exit code 0";
    assert_eq!(
        problems(&desk),
        [format!("2 tests gave no result: {ended}")]
    );
    let two = desk.test(py, "test_two")?.message.as_deref();
    assert_eq!(two, Some(&*format!("{ended} while this test was running.")));
    Ok(())
}

/// Dies with one test pressed marking the others of its file skipped, their failures gone.
#[test]
fn one_test_pressed_leaves_the_others_as_they_stood() -> TestResult {
    let mut desk = Desk::new(&["js", "jest"])?;
    desk.run(TestsOf::All)?;
    desk.play
        .replay("vitest", "vitest-one.txt", "vitest-one.json", 0)?;
    desk.play.replay("jest", "", "jest-one.json", 0)?;
    for path in ["js/src/calc.test.ts", "jest/src/calc.test.js"] {
        let stood = desk.states(path);
        assert!(stood.contains(&("sums (all) > is off by one".to_owned(), Failed)));
        desk.run(one(path, "adds"))?;
        assert_eq!(desk.app.counts().words(), "1 passed");
        assert_eq!(desk.states(path), stood, "{path}");
        let wrong = desk.test(path, "sums (all) > is off by one")?;
        assert!(wrong.message.is_some() && wrong.at.is_some(), "{wrong:?}");
    }
    Ok(())
}

/// Dies with a failure wiped, or shown as one of this run, by a run that never came to its test:
/// vitest 5.1 names a test in a
/// `describe` otherwise than the versions before it, and says "skipped" of all a pattern missed.
#[test]
fn a_test_its_runner_missed_stands_as_it_stood() -> TestResult {
    const MISSED: &str = "was not run and stands as it did: vitest skipped it or did not find it.";
    let mut desk = Desk::new(&["py", "js"])?;
    let (deep, calc) = ("js/src/deep.test.ts", "py/tests/test_calc.py");
    let text = "test('adds', () => {})\ndescribe('sums', () => {\n  test('adds', () => {})\n})\n";
    write(&desk.play.root.join(deep), text)?;
    let play = |desk: &Desk, said: &str, code| {
        let (text, report) = (format!("{said}.txt"), format!("{said}.json"));
        desk.play.replay("vitest", &text, &report, code)
    };
    play(&desk, "vitest-deep", 1)?;
    desk.run(file(deep))?;
    let stood = desk.test(deep, "sums > adds")?.clone();
    assert!(stood.state == Failed && stood.message.is_some() && stood.at.is_some());
    play(&desk, "vitest-missed", 0)?;
    for of in [one(deep, "sums > adds"), TestsOf::Failed] {
        desk.run(of)?;
        let ran = desk.play.ran();
        assert!(ran.contains(" -t ^(sums( >)? adds)$ "), "{ran}");
        assert_eq!(desk.test(deep, "sums > adds")?, &earlier(&stood));
        assert_eq!(desk.app.counts().words(), "");
        assert_eq!(problems(&desk), [format!("1 test asked for {MISSED}")]);
        assert_eq!(desk.app.headline(), "No test ran");
    }
    // A test the text has and pytest does not find.
    desk.run(file(calc))?;
    let stood = desk.test(calc, "test_adds_wrong")?.clone();
    assert_eq!(stood.state, Failed);
    let python = desk.play.root.join("py/.venv/bin/python");
    desk.play.stand_in(
        &python,
        "echo \"ERROR: not found: $PWD/tests/test_calc.py::test_adds_wrong\"\nexit 4",
    )?;
    desk.run(one(calc, "test_adds_wrong"))?;
    assert_eq!(desk.test(calc, "test_adds_wrong")?, &earlier(&stood));
    let unknown = "1 test asked for was not run: pytest does not know it.";
    assert_eq!(problems(&desk), [unknown]);
    // A result of its own is of this run again.
    desk.play.replay("python", "pytest.txt", "pytest.xml", 1)?;
    desk.run(file(calc))?;
    let test = desk.test(calc, "test_adds_wrong")?;
    assert!(
        !test.old && !test.missed && test.state == Failed,
        "{test:?}"
    );
    Ok(())
}

/// `test` as a run shows it that was to cover it and has no result of it.
fn earlier(test: &Test) -> Test {
    Test {
        old: true,
        missed: true,
        ..test.clone()
    }
}

/// Dies with no failure run again because one test was renamed since: pytest runs none of those it
/// is asked for once it does not find one, and says a case by the name of its test.
#[test]
fn a_test_that_is_there_no_more_lets_the_others_run() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    let gone = "py/tests/test_gone.py";
    let text = "import pytest\n\n\n@pytest.mark.parametrize(\"n\", [\"é\", \"b c\"])\ndef test_n(n): ...\n\n\n\
                def test_bad(): ...\n";
    write(&desk.play.root.join(gone), text)?;
    let python = desk.play.root.join("py/.venv/bin/python");
    let failed = ["test_bad", "test_old", "test_n[old]"];
    let said = failed.map(|name| format!("echo 'tests/test_gone.py::{name} FAILED [100%]'\n"));
    desk.play.stand_in(&python, &said.concat())?;
    desk.run(file(gone))?;
    for name in failed {
        assert_eq!(desk.test(gone, name)?.state, Failed);
    }
    let mut kept = Vec::new();
    for (name, report, code) in [
        ("pytest-gone", "", 4),
        ("pytest-rest", "pytest-rest.xml", 1),
    ] {
        desk.play
            .replay("python", &format!("{name}.txt"), report, code)?;
        let at = desk.play.root.join(name);
        std::fs::rename(&python, &at)?;
        kept.push(at.display().to_string());
    }
    let script = format!(
        "case \"$*\" in *::test_old*) exec '{}' \"$@\";; esac\nexec '{}' \"$@\"",
        kept[0], kept[1]
    );
    desk.play.stand_in(&python, &script)?;
    desk.run(TestsOf::Failed)?;
    desk.listed()?;
    let ran = desk.play.ran();
    let last = ran.lines().last().unwrap_or_default();
    assert!(
        last.ends_with(" tests/test_gone.py::test_bad tests/test_gone.py::test_n"),
        "{ran}"
    );
    let wanted = [
        ("test_n", Failed),
        ("test_n[b c]", Passed),
        ("test_n[\\xe9]", Failed),
        ("test_bad", Failed),
    ];
    let mut states = desk.states(gone);
    states.sort_by_key(|(name, _)| wanted.iter().position(|(of, _)| of == name));
    assert_eq!(states, stated(&wanted));
    assert_eq!(
        problems(&desk),
        ["1 test asked for was not run: pytest does not know it."]
    );
    assert!(desk.app.headline().starts_with("2 failed · 1 passed in "));
    Ok(())
}

/// Dies with a test that was renamed or taken away green for good, where only its runner ever
/// named it: here one a class has from another file.
#[test]
fn a_whole_run_drops_what_neither_it_nor_the_text_names() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    let kin = "py/tests/test_kin.py";
    let text = "from kin import Kin\n\n\nclass TestOwn(Kin):\n    def test_own(self): ...\n";
    for (said, name) in [
        ("pytest-kin", "TestOwn::test_old"),
        ("pytest-kin-after", "TestOwn::test_new"),
    ] {
        write(&desk.play.root.join(kin), &format!("{text}# {said}\n"))?;
        desk.play
            .replay("python", &format!("{said}.txt"), &format!("{said}.xml"), 0)?;
        desk.run(file(kin))?;
        desk.listed()?;
        let mut states = desk.states(kin);
        states.sort();
        let mut wanted = stated(&[
            (name, Passed),
            ("TestOwn::test_own", Passed),
            ("TestOwn::test_same", Passed),
        ]);
        wanted.sort();
        assert_eq!(states, wanted);
        assert_eq!(problems(&desk), Vec::<&str>::new());
    }
    Ok(())
}

/// Dies with a failure gone from the list because its folder's `conftest.py` skipped all of the folder:
/// pytest then names the folder and none of its files.
#[test]
fn a_folder_that_skips_itself_keeps_its_rows() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    std::fs::remove_dir_all(desk.play.root.join("py/tests"))?;
    let inside = "py/tests/sub/test_in.py";
    let text = "from shared import Base\n\n\nclass TestA(Base): ...\n\n\ndef test_own(): ...\n";
    write(
        &desk.play.root.join("py/test_top.py"),
        "def test_top(): ...\n",
    )?;
    for (said, code, edited) in [
        ("pytest-folder", 1, ""),
        ("pytest-folder-skipped", 0, "# edited\n"),
    ] {
        write(&desk.play.root.join(inside), &[text, edited].concat())?;
        desk.play.replay(
            "python",
            &format!("{said}.txt"),
            &format!("{said}.xml"),
            code,
        )?;
        desk.run(TestsOf::All)?;
        desk.listed()?;
        assert_eq!(
            desk.test(inside, "TestA::test_total")?.state,
            Failed,
            "{said}"
        );
        assert_eq!(desk.test("py/test_top.py", "test_top")?.state, Passed);
        assert_eq!(problems(&desk), Vec::<&str>::new());
    }
    Ok(())
}

/// A project with tests no reading of their files finds: in a file by a name of its own, in one past
/// the size that is read, and in a class that has them from another file.
fn shared(desk: &Desk) -> TestResult {
    let py = desk.play.root.join("py");
    for (path, text) in [
        (
            "pytest.ini",
            "[pytest]\npython_files = tests.py test_*.py\n",
        ),
        ("shop/tests.py", "def test_total():\n    assert 1 == 2\n"),
        ("tests/test_ok.py", "def test_adds(): pass\n"),
        (
            "tests/test_base.py",
            "class Shop:\n    def test_sells(self):\n        assert self.n, \"nothing sold\"\n",
        ),
        (
            "tests/test_sub.py",
            "from test_base import Shop\n\n\nclass TestSub(Shop):\n    n = 0\n",
        ),
    ] {
        write(&py.join(path), text)?;
    }
    let row = "# a table that was written by a program\n";
    let large = ["def test_large():\n    assert 0\n", &row.repeat(60_000)].concat();
    write(&py.join("tests/test_large.py"), &large)?;
    for theirs in ["tests/test_calc.py", "tests/test_bad.py"] {
        std::fs::remove_file(py.join(theirs))?;
    }
    Ok(())
}

/// Every test [`shared`] has that only pytest names, each of which fails.
const SHARED: [(&str, &str); 3] = [
    ("py/shop/tests.py", "test_total"),
    ("py/tests/test_large.py", "test_large"),
    ("py/tests/test_sub.py", "TestSub::test_sells"),
];

/// Dies with a failed test gone from the list, or out of reach of Run failed and of a press of its
/// own, once the files are read again and the reading finds no test in its file; or with a run of
/// others read as passed while it fails still.
#[test]
fn a_failure_only_its_runner_names_stays_until_it_passes() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    shared(&desk)?;
    let again = |desk: &mut Desk| {
        desk.app.lost();
        desk.send();
    };
    let replay = |desk: &Desk, name: &str, code| {
        let (said, wrote) = (format!("{name}.txt"), format!("{name}.xml"));
        desk.play.replay("python", &said, &wrote, code)
    };
    // Listed only, and read again by another app before the press.
    desk.play
        .replay("python", "pytest-shared-list.txt", "", 0)?;
    desk.press(TestsAsk::List);
    desk.until(|app| app.run().is_some() && !app.going())?;
    again(&mut desk);
    for (path, name) in SHARED {
        assert_eq!(desk.test(path, name)?.state, Idle);
    }
    replay(&desk, "pytest-shared", 1)?;
    desk.run(TestsOf::All)?;
    assert_eq!(problems(&desk), Vec::<&str>::new());
    again(&mut desk);
    for (path, name) in SHARED {
        assert_eq!(desk.test(path, name)?.state, Failed, "{path}");
    }
    replay(&desk, "pytest-shared-ok", 0)?;
    desk.run(one("py/tests/test_ok.py", "test_adds"))?;
    let said = desk.app.headline();
    assert!(said.contains(" failed earlier · 1 passed in "), "{said}");
    assert!(!desk.app.passed(), "{said}");
    replay(&desk, "pytest-shared-failed", 1)?;
    for of in [
        TestsOf::Failed,
        one(SHARED[2].0, SHARED[2].1),
        file(SHARED[2].0),
    ] {
        desk.run(of)?;
    }
    let ran = desk.play.ran();
    let ran: Vec<&str> = ran.lines().rev().take(3).collect();
    for (path, name) in SHARED {
        let id = [path.trim_start_matches("py/"), "::", name].concat();
        assert!(ran[2].contains(&id), "{ran:?}");
    }
    assert!(
        ran[1].ends_with(" tests/test_sub.py::TestSub::test_sells"),
        "{ran:?}"
    );
    assert!(ran[0].ends_with(" tests/test_sub.py"), "{ran:?}");
    // Its file is gone, and its failure with it.
    std::fs::remove_file(desk.play.root.join(SHARED[0].0))?;
    again(&mut desk);
    assert!(desk.test(SHARED[0].0, SHARED[0].1).is_err());
    Ok(())
}

/// Dies with the failures of tests taken out of their files, which stay, shown through every run of
/// all there is, and keep each from being green.
#[test]
fn a_run_of_everything_drops_the_failures_it_no_longer_finds() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    shared(&desk)?;
    desk.play
        .replay("python", "pytest-shared.txt", "pytest-shared.xml", 1)?;
    desk.run(TestsOf::All)?;
    desk.app.lost();
    desk.send();
    for (path, name) in SHARED {
        assert_eq!(desk.test(path, name)?.state, Failed, "{path}");
        write(&desk.play.root.join(path), "# moved\n")?;
    }
    desk.play
        .replay("python", "pytest-shared-ok.txt", "pytest-shared-ok.xml", 0)?;
    desk.run(TestsOf::All)?;
    desk.listed()?;
    for (path, _) in SHARED {
        assert_eq!(desk.states(path), []);
    }
    assert!(desk.app.passed(), "{}", desk.app.headline());
    Ok(())
}

/// Dies with a failure dropped that stands: `-x` in the project's settings ends a run in the middle
/// of a file or of a test's cases, and `-m` leaves tests out. Recorded from runs with both.
#[test]
fn a_run_that_leaves_tests_out_drops_none_of_their_failures() -> TestResult {
    const BIG: &str = "py/tests/test_big.py";
    const CASE: &str = "test_each[2]";
    let mut desk = Desk::new(&["py"])?;
    let tests = desk.play.root.join("py/tests");
    std::fs::remove_dir_all(&tests)?;
    let big = "import pytest\nfrom test_base import Shop\n\n\n@pytest.mark.slow\nclass TestBig(Shop):\n    \
               n = 0\n\n\n@pytest.mark.slow\n@pytest.mark.parametrize(\"n\", [1, 2])\ndef test_each(n):\n    \
               assert n == 0\n";
    write(&tests.join("test_big.py"), big)?;
    write(&tests.join("test_ok.py"), "def test_adds(): pass\n")?;
    let all = [
        "TestBig::test_opens",
        "TestBig::test_sells",
        "test_each[1]",
        CASE,
    ];
    let mut run = |of: &str, code, kept: &[&str]| -> TestResult {
        let (said, wrote) = (format!("{of}.txt"), format!("{of}.xml"));
        desk.play.replay("python", &said, &wrote, code)?;
        desk.run(TestsOf::All)?;
        desk.app.lost();
        desk.send();
        for name in kept {
            let test = desk.test(BIG, name)?;
            assert_eq!((&test.state, test.missed), (&Failed, true), "{of} {name}");
        }
        Ok(())
    };
    run("pytest-big", 1, &[])?;
    run("pytest-big-marked", 0, &all)?;
    run("pytest-big-stopped", 1, &all[1..])?;
    run("pytest-big-case", 1, &all[3..])?;
    desk.run(TestsOf::Failed)?;
    let ran = desk.play.ran();
    // One of an earlier run is asked for by the name of its test.
    assert!(
        ran.trim_end()
            .ends_with("test_big.py::test_each tests/test_big.py::test_each[1]"),
        "{ran}"
    );
    // Nor where the file was edited, until a run leaves none out.
    for (said, code) in [("pytest-big-marked", 0), ("pytest-big-stopped", 1)] {
        write(&tests.join("test_big.py"), &format!("{big}# {said}\n"))?;
        let (words, wrote) = (format!("{said}.txt"), format!("{said}.xml"));
        desk.play.replay("python", &words, &wrote, code)?;
        desk.run(TestsOf::All)?;
        desk.listed()?;
        for name in all {
            desk.test(BIG, name)?;
        }
        assert_eq!(desk.test(BIG, CASE)?.state, Failed, "{said}");
    }
    write(&tests.join("test_big.py"), "# moved\n")?;
    desk.play
        .replay("python", "pytest-shared-ok.txt", "pytest-shared-ok.xml", 0)?;
    desk.run(TestsOf::All)?;
    desk.listed()?;
    assert_eq!(desk.states(BIG), []);
    assert!(desk.app.passed(), "{}", desk.app.headline());
    Ok(())
}

/// How a recorded run ended: its name, its exit code, whether it says of each test there is that it
/// ran, so that one it does not name may go, and whether it is told of as one that went well.
type End = (&'static str, u8, bool, bool);

/// What names a test that has no result of the last run.
#[derive(Clone, Copy, PartialEq)]
enum Named {
    /// The text of its file, after the edit too.
    Read,
    /// That text before the edit and not after it: the test goes with it.
    Unread,
    /// An earlier run alone.
    Told,
}

/// A file with rows to lose: its path, its text before an edit and after one, the files beside it,
/// and its tests that failed before.
struct Rows<'a> {
    path: &'a str,
    texts: [&'a str; 2],
    beside: &'a [(&'a str, &'a str)],
    failed: &'a [(&'a str, Named)],
}

/// Holds each way `runner` can end against each kind of row: a failure goes only with the text that
/// named it, or where a run of all there is does not name it, and a run in which one failed or was
/// lost is never green.
fn ends(folder: &str, runner: &str, report: &str, rows: &Rows, table: &[End]) -> TestResult {
    let (mut wrong, dirs) = (Vec::new(), ["py/tests", "rs/crates", "js/src", "go/calc"]);
    let play = |desk: &Desk, end: &str, code| {
        let stopped = end == "stopped";
        let end = if stopped { "clean" } else { end };
        let wrote = match report {
            "" => String::new(),
            report => format!("{runner}-ends-{end}.{report}"),
        };
        let there = std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/testing"
        ));
        let wrote = if there.join(&wrote).exists() {
            &*wrote
        } else {
            ""
        };
        let program = if runner == "pytest" { "python" } else { runner };
        let text = format!("{runner}-ends-{end}.txt");
        desk.play.replay(program, &text, wrote, code)?;
        let own = desk.play.place(program).0;
        if stopped {
            // Five seconds and fifty programs at most, should the test end before it.
            let script = std::fs::read_to_string(&own)?;
            let waits = "i=0; while [ $i -lt 50 ]; do i=$((i+1)); sleep 0.1; done";
            write(&own, &script.replace("\nexit 0", &format!("\n{waits}")))?;
        }
        if own.starts_with(&desk.play.bin) {
            let path = std::env::var_os("PATH").ok_or("no PATH")?;
            let first = std::env::split_paths(&path).next().ok_or("no PATH")?;
            std::fs::copy(own, first.join(program))?;
        }
        TestResult::Ok(())
    };
    // Those that failed before and still stand so.
    let standing = |desk: &Desk| {
        let failed = rows.failed.iter().map(|(name, _)| *name);
        let tests = || desk.app.files().iter().flat_map(|file| &file.tests);
        let stands = |name: &&str| tests().any(|test| test.name == *name && test.state == Failed);
        failed.filter(stands).collect::<Vec<_>>()
    };
    for &(end, code, whole, green) in table {
        for (earlier, edited) in [(true, true), (true, false), (false, false)] {
            let mut desk = Desk::new(&[folder])?;
            for old in dirs {
                let _of_another_runner = std::fs::remove_dir_all(desk.play.root.join(old));
            }
            write(&desk.play.root.join(rows.path), rows.texts[0])?;
            for (path, text) in rows.beside {
                write(&desk.play.root.join(path), text)?;
            }
            if earlier {
                play(&desk, "before", 1)?;
                desk.run(TestsOf::All)?;
                assert_eq!(
                    standing(&desk).len(),
                    rows.failed.len(),
                    "{:#?}",
                    desk.app.files()
                );
            }
            if edited {
                write(&desk.play.root.join(rows.path), rows.texts[1])?;
            }
            play(&desk, end, code)?;
            if end == "stopped" {
                desk.app.want();
                desk.press(TestsAsk::Run(TestsOf::All));
                desk.until(|app| app.going() && app.counts().passed > 0)?;
                let run = desk.app.run().ok_or("no run")?.id;
                desk.press(TestsAsk::Stop { run });
                desk.until(|app| !app.going())?;
            } else {
                desk.run(TestsOf::All)?;
            }
            desk.listed()?;
            let of = format!("{runner} {end}, edited {edited}");
            let stands = |named| match named {
                Named::Read => true,
                Named::Unread => !edited,
                Named::Told => !(edited && whole),
            };
            let wanted = rows.failed.iter().filter(|(_, named)| stands(*named));
            let wanted = wanted.map(|(name, _)| *name).filter(|_| earlier);
            let (wanted, stood) = (wanted.collect::<Vec<_>>(), standing(&desk));
            if stood != wanted {
                wrong.push(format!("{of}: {stood:?} stand and not {wanted:?}"));
            }
            let mut tests = desk.app.files().iter().flat_map(|file| &file.tests);
            let failed = tests.any(|test| test.state == Failed);
            let said = desk.app.headline();
            if desk.app.passed() != (green && !failed) {
                wrong.push(format!("{of}: told of as {said}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}

/// Dies with a failure that stands gone from the list, or a run told of as passed, because of the
/// way pytest ended.
#[test]
fn each_way_pytest_ends_leaves_the_rows_it_should() -> TestResult {
    const EACH: &str = "import pytest\nfrom shop import Kin\n\n\n@pytest.mark.parametrize(\"n\", [1])\ndef test_each(n): ...\n";
    let before = format!("{EACH}def test_read(): ...\nclass TestKin(Kin): ...\n");
    let rows = Rows {
        path: "py/tests/test_rows.py",
        texts: [&before, EACH],
        beside: &[
            ("py/tests/test_aa.py", "def test_other(): ...\n"),
            (
                "py/tests/test_optional.py",
                "import pytest\n\npytest.importorskip(\"nowhere\")\n",
            ),
            (
                "py/tests/shop.py",
                "class Kin:\n    def test_kin(self): ...\n",
            ),
        ],
        failed: &[
            ("test_each[2]", Named::Told),
            ("test_read", Named::Unread),
            ("TestKin::test_kin", Named::Told),
        ],
    };
    let table = [
        ("clean", 0, true, true),
        ("failed", 1, true, false),
        ("exit", 1, false, false),
        ("cut", 1, false, false),
        ("left", 0, false, true),
        ("again", 0, false, true),
        ("skipped", 0, false, true),
        // Another file that skips itself says nothing of the tests of this one.
        ("optional", 0, true, true),
        // The same with a plug-in that failed the run, which the skipped file does not hide.
        ("skipped", 1, false, false),
        ("broken", 1, false, false),
        ("crashed", 3, false, false),
        ("worker", 1, false, false),
        ("stopped", 0, false, false),
    ];
    ends("py", "pytest", "xml", &rows, &table)
}

/// Puts a new folder before the system's own on PATH, where `test` is alone in its process; none in
/// the process that started that one, whose test is over with it.
fn own_path(test: &str) -> Result<Option<Scratch>, Box<dyn Error>> {
    if crate::commit::alone(&format!("testing::{test}"))? {
        return Ok(None);
    }
    let bin = Scratch::new("yi-bin")?;
    let path = std::env::join_paths([&*bin, "/usr/bin".as_ref(), "/bin".as_ref()])?;
    // SAFETY: `alone` left this test the only one of its process, and nothing has read it yet.
    unsafe { std::env::set_var("PATH", path) };
    Ok(Some(bin))
}

/// Dies with the same after `cargo test`, where one program can die beside another that failed.
#[test]
fn each_way_cargo_ends_leaves_the_rows_it_should() -> TestResult {
    let Some(_bin) = own_path("each_way_cargo_ends_leaves_the_rows_it_should")? else {
        return Ok(());
    };
    let text = "#[test]\n#[cfg(any())]\nfn adds() {}\n#[test]\n#[cfg(any())]\nfn read() {}\n";
    let rows = Rows {
        path: "rs/tests/b_rows.rs",
        texts: [text, &format!("{text}// edited\n")],
        beside: &[
            (
                "rs/Cargo.toml",
                "[package]\nname = \"ends\"\nversion = \"0.1.0\"\n",
            ),
            ("rs/src/lib.rs", ""),
            ("rs/tests/a_first.rs", "#[test]\nfn first() {}\n"),
        ],
        failed: &[
            ("adds::case_2", Named::Told),
            // No text names it, and `cargo test` not its package: it is of no file, and stays.
            ("made", Named::Read),
            ("read", Named::Read),
        ],
    };
    let table = [
        ("clean", 0, true, true),
        ("failed", 101, true, false),
        ("died", 101, false, false),
        ("crashed", 101, false, false),
        ("broken", 101, false, false),
        ("stopped", 0, false, false),
    ];
    ends("rs", "cargo", "", &rows, &table)
}

/// Dies with a result on another program's test of the same name, or with a failure hidden by a pass
/// of it: a package's programs and its library each have a `tests::parses`. Of nextest's results no
/// word says whether the library's or that of the program named as it is, so both rows have the worst.
#[test]
fn a_result_is_of_the_program_that_ran_it() -> TestResult {
    let Some(bin) = own_path("a_result_is_of_the_program_that_ran_it")? else {
        return Ok(());
    };
    let all = [
        ("rs/src/lib.rs", " --lib ", "not kind(=bin)"),
        (
            "rs/src/main.rs",
            " --bin twins ",
            "binary(=twins) & kind(=bin)",
        ),
        ("rs/src/bin/aa.rs", " --bin aa ", "binary(=aa) & kind(=bin)"),
        ("rs/src/bin/bb.rs", " --bin bb ", "binary(=bb) & kind(=bin)"),
    ];
    // The last is of the library and one program, whose test passed when nextest tried it again.
    let runs: [(_, _, _, &[TestState]); 3] = [
        (
            "cargo",
            "cargo-twins",
            101,
            &[Failed, Passed, Failed, Passed],
        ),
        (
            "cargo-nextest",
            "nextest-twins",
            100,
            &[Failed, Failed, Failed, Passed],
        ),
        ("cargo-nextest", "nextest-retried", 100, &[Failed, Failed]),
    ];
    for (runner, said, code, states) in runs {
        let all = all.get(..states.len()).unwrap_or_default();
        let mut desk = Desk::new(&["rs"])?;
        std::fs::remove_dir_all(desk.play.root.join("rs/crates"))?;
        let manifest = "[package]\nname = \"twins\"\nversion = \"0.1.0\"\n";
        write(&desk.play.root.join("rs/Cargo.toml"), manifest)?;
        for &(path, ..) in all {
            let text = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn parses() {}\n}\n";
            write(&desk.play.root.join(path), text)?;
        }
        desk.play.replay(runner, &format!("{said}.txt"), "", code)?;
        for program in ["cargo", runner] {
            std::fs::copy(desk.play.bin.join(program), bin.join(program))?;
        }
        desk.run(TestsOf::All)?;
        for ((path, ..), state) in all.iter().zip(states) {
            let test = desk.test(path, "tests::parses")?;
            assert_eq!(test.state, *state, "{said} {path}");
            assert_eq!(test.message.is_some(), *state == Failed, "{said} {path}");
        }
        if said == "nextest-retried" {
            continue;
        }
        for &(path, option, pattern) in all {
            desk.run(one(path, "tests::parses"))?;
            let ran = desk.play.ran();
            let ran = ran.lines().last().unwrap_or_default();
            let wanted = if runner == "cargo" { option } else { pattern };
            assert!(ran.contains(wanted), "{path}: {ran}");
            assert!(!ran.contains("--bins"), "{path}: {ran}");
            // What ran beside it: a result that may be its own is not one of these.
            let beside = match (runner, path) {
                ("cargo-nextest", "rs/src/lib.rs" | "rs/src/main.rs") => "2 tests ran",
                _ => "3 tests ran",
            };
            let rows = problems(&desk);
            assert!(rows.iter().any(|row| row.starts_with(beside)), "{rows:?}");
        }
    }
    Ok(())
}

/// Dies with a test of a module that a library and a program both have shown as passed because the
/// one passed at its second try, though it failed in the other; or with a test failed for its first try.
#[test]
fn a_second_try_hides_no_failure_of_another_program() -> TestResult {
    let Some(bin) = own_path("a_second_try_hides_no_failure_of_another_program")? else {
        return Ok(());
    };
    let mut desk = Desk::new(&["rs"])?;
    std::fs::remove_dir_all(desk.play.root.join("rs/crates"))?;
    let text = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn parses() {}\n    #[test]\n    fn retried() {}\n}\n";
    for (path, text) in [
        (
            "Cargo.toml",
            "[package]\nname = \"twins\"\nversion = \"0.1.0\"\n",
        ),
        ("src/lib.rs", "pub mod util;\n"),
        ("src/main.rs", "mod util;\nfn main() {}\n"),
        ("src/util.rs", text),
    ] {
        write(&desk.play.root.join("rs").join(path), text)?;
    }
    desk.play
        .replay("cargo-nextest", "nextest-module.txt", "", 100)?;
    for program in ["cargo", "cargo-nextest"] {
        std::fs::copy(desk.play.bin.join(program), bin.join(program))?;
    }
    let wanted = stated(&[("tests::parses", Failed), ("tests::retried", Passed)]);
    for of in [TestsOf::All, file("rs/src/util.rs")] {
        desk.run(of)?;
        assert_eq!(desk.states("rs/src/util.rs"), wanted);
    }
    Ok(())
}

/// Dies with the same after `go test`, where a panic ends the package's other tests, and a test that
/// failed may have left the rest of its cases out.
#[test]
fn each_way_go_ends_leaves_the_rows_it_should() -> TestResult {
    let Some(_bin) = own_path("each_way_go_ends_leaves_the_rows_it_should")? else {
        return Ok(());
    };
    const EACH: &str = "package calc\n\nimport \"testing\"\n\nfunc TestFirst(t *testing.T) {}\n\n\
                        func TestEach(t *testing.T) {}\n";
    let before = format!("{EACH}\nfunc TestRead(t *testing.T) {{}}\n");
    let rows = Rows {
        path: "go/calc/rows_test.go",
        texts: [&before, EACH],
        beside: &[
            ("go/go.mod", "module example.com/ends\n\ngo 1.24\n"),
            (
                "go/b/b_test.go",
                "package b\n\nfunc TestOther(t *testing.T) {}\n",
            ),
        ],
        failed: &[("TestEach/two", Named::Told), ("TestRead", Named::Unread)],
    };
    let table = [
        ("clean", 0, true, true),
        ("failed", 1, true, false),
        // One case passed, and its test failed before it came to the other.
        ("stuck", 1, false, false),
        ("died", 1, false, false),
        ("exited", 1, false, false),
        ("stopped", 0, false, false),
        ("broken", 1, false, false),
        ("cut", 1, false, false),
    ];
    ends("go", "go", "", &rows, &table)
}

/// Dies with the same after vitest, whose `bail` ends a run at a failure.
#[test]
fn each_way_vitest_ends_leaves_the_rows_it_should() -> TestResult {
    let before = "import { test } from 'vitest'\ntest.each([1, 2])('takes %i', () => {})\n\
                  test('read', () => {})\nfor (const n of [1]) test('made ' + n, () => {})\n";
    let rows = Rows {
        path: "js/b.test.js",
        texts: [
            before,
            "import { test } from 'vitest'\ntest.each([1])('takes %i', () => {})\n",
        ],
        beside: &[("js/a.test.js", "test('other', () => {})\n")],
        failed: &[
            ("takes 2", Named::Told),
            ("read", Named::Unread),
            ("made 1", Named::Told),
        ],
    };
    let table = [
        ("clean", 0, true, true),
        ("cut", 1, false, false),
        ("stopped", 0, false, false),
    ];
    ends("js", "vitest", "json", &rows, &table)
}

/// Dies with what a test said lost to a row of another file, whose class it has it from: that row
/// is of no test, and the failure counts twice.
#[test]
fn a_test_from_another_files_class_has_its_own_message() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    shared(&desk)?;
    desk.play
        .replay("python", "pytest-shared.txt", "pytest-shared.xml", 1)?;
    desk.run(TestsOf::All)?;
    let test = desk.test(SHARED[2].0, SHARED[2].1)?;
    let said = test.message.as_deref().unwrap_or_default();
    assert!(said.starts_with("AssertionError: nothing sold"), "{said}");
    let at = test.at.as_ref().ok_or("no place")?;
    assert_eq!((at.path.as_str(), at.line), ("py/tests/test_base.py", 3));
    assert_eq!(desk.states("py/tests/test_base.py"), []);
    assert_eq!(desk.app.counts().words(), "3 failed · 1 passed");
    // Its exit code of 1 is of these.
    assert_eq!(problems(&desk), Vec::<&str>::new());
    Ok(())
}

/// Dies with an ignored test failed on a run that went well: nextest says that it began, and says
/// no more of it. The other package's test ends its program, which is a failure still.
#[test]
fn a_test_nextest_only_began_was_ignored() -> TestResult {
    if crate::commit::alone("testing::a_test_nextest_only_began_was_ignored")? {
        return Ok(());
    }
    let mut desk = Desk::new(&["rs"])?;
    for (at, name, body) in [
        ("c", "gamma", "fn runs() {}"),
        ("d", "delta", "fn dies() { std::process::abort() }"),
    ] {
        let to = desk.play.root.join("rs/crates").join(at);
        let of = format!("[package]\nname = \"{name}\"\n");
        write(&to.join("Cargo.toml"), &of)?;
        let ignore = "ignore";
        let text = format!(
            "#[cfg(test)]\nmod tests {{\n    #[test]\n    {body}\n    #[test]\n    #[{ignore}]\n    fn waits() {{}}\n}}\n"
        );
        write(&to.join("src/lib.rs"), &text)?;
    }
    desk.play
        .replay("cargo-nextest", "nextest-ignored.txt", "", 100)?;
    // Incident: the machine's own nextest ran here in place of the recording, on the profile of the
    // run around it.
    let bin = desk.play.bin.display();
    // SAFETY: `alone` left this test the only one of its process, and nothing has read it yet.
    unsafe { std::env::set_var("PATH", format!("{bin}:/usr/bin:/bin")) };
    for path in ["rs/crates/c/src/lib.rs", "rs/crates/d/src/lib.rs"] {
        desk.run(file(path))?;
        let of = match path.contains("/c/") {
            true => ("tests::runs", Passed),
            false => ("tests::dies", Failed),
        };
        assert_eq!(desk.states(path), stated(&[of, ("tests::waits", Skipped)]));
    }
    let ran = desk.play.ran();
    assert_eq!(ran.matches("cargo-nextest run").count(), 2, "{ran}");
    Ok(())
}

/// The Rust project, its cargo answering `docs` to all but nextest, and no other runner on PATH.
fn beside_nextest(docs: &str) -> Result<Desk, Box<dyn Error>> {
    let desk = Desk::new(&["rs"])?;
    let script = format!(
        "[ \"$1\" = nextest ] && {{ shift; exec \"${{0%/*}}/cargo-nextest\" \"$@\"; }}\n{docs}"
    );
    desk.play.stand_in(&desk.play.bin.join("cargo"), &script)?;
    let bin = desk.play.bin.display();
    // SAFETY: `alone` left this test the only one of its process, and nothing has read it yet.
    unsafe { std::env::set_var("PATH", format!("{bin}:/usr/bin:/bin")) };
    Ok(desk)
}

/// Dies with a failed doc test out of reach where nextest runs the others: refused when it is
/// pressed, or left out by Run failed with no word of it.
#[test]
fn a_failed_doc_test_runs_again_beside_nextest() -> TestResult {
    if crate::commit::alone("testing::a_failed_doc_test_runs_again_beside_nextest")? {
        return Ok(());
    }
    const DOC: &str = "crates/b/src/lib.rs - held (line 1)";
    let said = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/testing/cargo-doc-alone.txt"
    );
    let mut desk = beside_nextest(&format!("cat '{said}'\nexit 101"))?;
    desk.run(TestsOf::All)?;
    assert_eq!(desk.test("beta doc tests", DOC)?.state, Failed);
    let alone = "cargo test --doc --no-fail-fast --color never -p beta";
    for (of, starts) in [(TestsOf::Failed, 2), (one("beta doc tests", DOC), 1)] {
        let before = desk.play.ran().lines().count();
        desk.run(of)?;
        let test = desk.test("beta doc tests", DOC)?;
        assert_eq!((&test.state, test.missed), (&Failed, false));
        let ran = desk.play.ran();
        // Nextest is a program of cargo's, so each start of it is two.
        let ran: Vec<&str> = ran.lines().skip(before).collect();
        let nextest = ran.iter().filter(|line| line.starts_with("cargo-nextest"));
        assert_eq!(nextest.count(), starts - 1, "{ran:?}");
        assert_eq!(ran.last(), Some(&alone), "{ran:?}");
        let docs = problems(&desk);
        assert!(
            !docs.iter().any(|row| row.starts_with("cargo test")),
            "{docs:?}"
        );
    }
    // Nextest gave it no result, which says nothing of it.
    let cargo = desk.play.bin.join("cargo");
    let script = std::fs::read_to_string(&cargo)?.replace("cat '", "false '");
    write(&cargo, &script)?;
    desk.run(TestsOf::All)?;
    let test = desk.test("beta doc tests", DOC)?;
    assert_eq!((&test.state, test.missed), (&Failed, true));
    // With its library gone it is no test any more.
    let none = "echo 'error: no library targets found in package `beta`'; : '";
    write(&cargo, &script.replace("false '", none))?;
    desk.run(TestsOf::All)?;
    desk.listed()?;
    assert_eq!(desk.states("beta doc tests"), []);
    Ok(())
}

/// Dies with a good run of a project with no library told of as a fault, or with one build script
/// that failed told of twice and the doc tests of another project left out with it.
#[test]
fn doc_tests_are_looked_for_where_there_can_be_some() -> TestResult {
    if crate::commit::alone("testing::doc_tests_are_looked_for_where_there_can_be_some")? {
        return Ok(());
    }
    let library = "echo 'error: no library targets found in package `alpha-one`' >&2\nexit 101";
    let mut desk = beside_nextest(library)?;
    desk.play
        .replay("cargo-nextest", "nextest-ignored.txt", "", 100)?;
    let docs = |desk: &Desk| desk.play.ran().matches("cargo test --doc").count();
    desk.run(TestsOf::All)?;
    let run = desk.app.run().ok_or("no run")?;
    assert_eq!((docs(&desk), run.problems.len()), (1, 0), "{run:?}");
    assert!(!run.log.contains("no library"), "{}", run.log);

    let other = desk.play.root.join("zeta");
    write(&other.join("Cargo.toml"), "[package]\nname = \"zeta\"\n")?;
    write(&other.join("src/lib.rs"), "#[test]\nfn holds() {}\n")?;
    let broken = "case \"$PWD\" in */zeta) exit 0;; esac\n\
                  echo 'error: failed to run custom build command for `alpha-one v0.1.0`'\nexit 101";
    let nextest = desk.play.bin.join("cargo-nextest");
    desk.play.stand_in(&nextest, broken)?;
    desk.run(TestsOf::All)?;
    assert_eq!(docs(&desk), 2, "{}", desk.play.ran());
    let rows = problems(&desk);
    let broke = rows.iter().filter(|row| row.contains("exit code 101"));
    assert_eq!(broke.count(), 1, "{rows:?}");
    let said = desk.app.headline();
    assert!(said.contains("The tests did not build"), "{said}");
    Ok(())
}

/// Dies with a green file whose own clean-up threw or whose process was killed: no test of it
/// failed, and only the file is said to have.
#[test]
fn a_file_that_failed_with_no_failed_test_says_why() -> TestResult {
    let mut desk = Desk::new(&["js", "jest"])?;
    for (runner, folder) in [("vitest", "js"), ("jest", "jest")] {
        for of in ["after", "before", "both", "killed"] {
            let name = if of == "killed" { "k" } else { "a1" };
            let at = desk.play.root.join(format!("{folder}/src/{of}.test.js"));
            write(&at, &format!("test('{name}', () => {{}})\n"))?;
        }
        let said = |to: &str| format!("{runner}-hooks.{to}");
        desk.play.replay(runner, &said("txt"), &said("json"), 1)?;
        let mut told = Vec::new();
        for of in ["after", "before", "both", "killed"] {
            let path = format!("{folder}/src/{of}.test.js");
            desk.run(file(&path))?;
            let run = desk.app.run().ok_or("no run")?;
            let own = |at: &yi_types::testing::TestPlace| at.path == path;
            let mut own = (run.problems.iter())
                .filter(|problem| problem.at.as_ref().is_some_and(own))
                .map(|problem| problem.text.clone());
            told.push(own.next().unwrap_or_default());
        }
        assert!(told[0].contains("aa"), "{told:?}");
        // jest fails each test of a file whose `beforeAll` threw, with its message on the test.
        assert_eq!(told[1].contains("ba"), runner == "vitest", "{told:?}");
        assert_eq!(told[2], "", "{told:?}");
        let killed = ["No test of this file ended.", "signal=SIGKILL"];
        assert!(killed.iter().any(|said| told[3].contains(said)), "{told:?}");
        let test = desk.test(&format!("{folder}/src/killed.test.js"), "k")?;
        assert_eq!(test.state, Idle, "{runner}");
        let why = desk.app.run().and_then(|run| run.why.as_deref());
        assert_eq!(why, Some("No test ran"), "{runner}");
    }
    Ok(())
}

/// Dies with a runner that begins just as its host ends, and is then nobody's to stop.
#[test]
fn nothing_starts_once_the_host_ends() -> TestResult {
    // The end is the whole process's, and no other test's run starts after it.
    if crate::commit::alone("testing::nothing_starts_once_the_host_ends")? {
        return Ok(());
    }
    let mut desk = Desk::new(&["py"])?;
    yi_runtime::kill_running_jobs();
    desk.run(TestsOf::All)?;
    assert_eq!(desk.play.ran(), "");
    let run = desk.app.run().ok_or("no run")?;
    assert_eq!(run.state, RunState::Stopped);
    Ok(())
}

/// Dies with a run that went well marked as broken for the tests its own settings leave out, or
/// with their results gone.
#[test]
fn what_a_run_leaves_out_by_its_settings_is_no_failure() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    let slow = "py/tests/test_slow.py";
    let text = "def test_quick(): ...\ndef test_bad(): ...\ndef test_slow(): ...\n";
    write(&desk.play.root.join(slow), text)?;
    let python = desk.play.root.join("py/.venv/bin/python");
    let passes = "echo 'tests/test_slow.py::test_slow PASSED [100%]'";
    desk.play.stand_in(&python, passes)?;
    desk.run(one(slow, "test_slow"))?;
    // `-m 'not slow'` in the project's settings.
    desk.play
        .replay("python", "pytest-slow.txt", "pytest-slow.xml", 1)?;
    desk.run(file(slow))?;
    let wanted = [
        ("test_quick", Passed),
        ("test_bad", Failed),
        ("test_slow", Passed),
    ];
    assert_eq!(desk.states(slow), stated(&wanted));
    assert_eq!(problems(&desk), Vec::<&str>::new());
    let said = desk.app.headline();
    assert!(said.starts_with("1 failed · 1 passed in "), "{said}");
    assert!(said.ends_with(" · 1 not part of this run"), "{said}");
    // One that was asked for by its name is no such thing.
    desk.play
        .replay("python", "pytest-slow.txt", "pytest-slow.xml", 5)?;
    desk.run(one(slow, "test_slow"))?;
    assert_eq!(desk.test(slow, "test_slow")?.state, Passed);
    let said = problems(&desk);
    assert!(
        said.iter()
            .any(|text| text.starts_with("1 test asked for was not run")),
        "{said:?}"
    );
    Ok(())
}

/// Dies with pytest let write without end the file it keeps a test's words in, or stopped with
/// no word of the limit.
#[test]
fn a_test_that_fills_pytests_own_file_is_told_of_its_limit() -> TestResult {
    const FILE: u64 = 4 << 30;
    let mut desk = Desk::new(&["py"])?;
    let loud = "py/tests/test_loud.py";
    let text = "def test_before(): ...\ndef test_loud(): ...\ndef test_after(): ...\n";
    write(&desk.play.root.join(loud), text)?;
    desk.play
        .replay("python", "pytest-full.txt", "pytest-full.xml", 1)?;
    desk.run(file(loud))?;
    // A test may say these words of a file of its own.
    assert_eq!(problems(&desk), Vec::<&str>::new());
    // The report ends at the limit too. A hole takes no room on the disk.
    let (python, real) = (
        desk.play.root.join("py/.venv/bin/python"),
        desk.play.root.join("real"),
    );
    std::fs::rename(&python, &real)?;
    let script = format!(
        "for arg in \"$@\"; do case \"$arg\" in --junitxml=*) report=\"${{arg#*=}}\";; esac; done\n\
         '{}' \"$@\"\necho '</testsuites>' >> \"$report\"\ndd if=/dev/zero of=\"$report\" bs=1 count=0 seek={FILE} 2>/dev/null\nexit 1",
        real.display()
    );
    desk.play.stand_in(&python, &script)?;
    desk.run(file(loud))?;
    let wanted = [
        ("test_before", Passed),
        ("test_loud", Failed),
        ("test_after", Passed),
    ];
    assert_eq!(desk.states(loud), stated(&wanted));
    let said = problems(&desk);
    let named = format!("[… no file of a run may pass {FILE} bytes (FILE {FILE}), nor ");
    assert!(said.len() == 1 && said[0].starts_with(&named), "{said:?}");
    // The runner starts with that limit, in 512 or 1,024 bytes, or with a lower one of this machine.
    desk.play.stand_in(&python, "ulimit -f")?;
    desk.run(file(loud))?;
    let log = desk.app.run().ok_or("no run")?.log.clone();
    let units: u64 = log.trim().parse()?;
    assert!(units <= FILE / 512, "{units}");
    Ok(())
}

/// Dies with a second row, `comes back 3ms (retry x1)`, for a test that passed at its second try.
#[test]
fn a_test_that_passed_at_its_second_try_has_one_row() -> TestResult {
    let mut desk = Desk::new(&["js"])?;
    let path = "js/src/again.test.ts";
    let text = "test('comes back', { retry: 1 }, () => {})\n";
    write(&desk.play.root.join(path), text)?;
    desk.play
        .replay("vitest", "vitest-again.txt", "vitest-again.json", 0)?;
    desk.run(file(path))?;
    assert_eq!(desk.states(path), stated(&[("comes back", Passed)]));
    Ok(())
}

/// Dies with a project whose tests have names of its own said to have none, and no word why.
#[test]
fn names_of_the_projects_own_are_said_not_to_be_read() -> TestResult {
    let mut desk = Desk::new(&[])?;
    let settings = "[pytest]\npython_functions = check_*\n";
    write(&desk.play.root.join("pytest.ini"), settings)?;
    // The rule pytest has anyway hides nothing.
    let usual = "[tool.pytest.ini_options]\npython_functions = [\"test_*\"]\n";
    write(&desk.play.root.join("usual/pyproject.toml"), usual)?;
    let text = "def check_sums(): pass\n";
    write(&desk.play.root.join("test_a.py"), text)?;
    desk.app.want();
    desk.send();
    let named = "[… pytest.ini names tests by a rule of its own (python_functions)";
    let cut = desk.app.cut();
    assert!(cut.len() == 1 && cut[0].starts_with(named), "{cut:?}");
    Ok(())
}

/// Dies with a row put on a test by words another test printed.
#[test]
fn what_a_test_prints_is_no_result() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    let prints = "py/tests/test_prints.py";
    let text = "def test_prints(): ...\ndef test_other(): ...\n";
    write(&desk.play.root.join(prints), text)?;
    desk.play
        .replay("python", "pytest-prints.txt", "pytest-prints.xml", 1)?;
    desk.run(file(prints))?;
    let wanted = [("test_prints", Failed), ("test_other", Passed)];
    assert_eq!(desk.states(prints), stated(&wanted));
    assert_eq!(desk.test("py/tests/test_calc.py", "test_adds")?.state, Idle);
    // With no report, what it prints is all there is.
    desk.play.replay("python", "pytest-prints.txt", "", 1)?;
    desk.run(file(prints))?;
    assert_eq!(desk.states(prints), stated(&wanted));
    Ok(())
}

/// Dies with a failure hidden by a test of the same title that passed after it.
#[test]
fn of_two_tests_with_one_title_the_worst_shows() -> TestResult {
    let mut desk = Desk::new(&["js"])?;
    let path = "js/src/twice.test.ts";
    let text = "test('same', () => expect(1).toBe(2))\ntest('same', () => expect(1).toBe(1))\n";
    write(&desk.play.root.join(path), text)?;
    desk.play
        .replay("vitest", "vitest-twice.txt", "vitest-twice.json", 1)?;
    desk.run(file(path))?;
    let same = desk.test(path, "same")?;
    assert_eq!(same.state, Failed);
    let said = same.message.as_deref().unwrap_or_default();
    assert!(said.contains("expected 1 to be 2"), "{said}");
    Ok(())
}

/// Dies with a test green over a failed case because another of its cases passed, or with a case
/// of a parameter that is gone listed for good.
#[test]
fn a_test_stands_as_the_worst_of_the_cases_it_has() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    let calc = "py/tests/test_calc.py";
    let python = desk.play.root.join("py/.venv/bin/python");
    let passes = |name: &str| {
        format!(
            "echo 'tests/test_calc.py::{name} PASSED [100%]'\n\
             for a in \"$@\"; do case \"$a\" in --junitxml=*) echo '<testsuites></testsuites>' > \"${{a#*=}}\";; esac; done"
        )
    };
    desk.run(TestsOf::All)?;
    desk.play.stand_in(&python, &passes("test_each[1]"))?;
    desk.run(one(calc, "test_each[1]"))?;
    assert_eq!(desk.test(calc, "test_each[1]")?.state, Passed);
    assert_eq!(desk.test(calc, "test_each")?.state, Failed);
    desk.play.stand_in(&python, &passes("test_each[3]"))?;
    let at = desk.play.root.join(calc);
    write(
        &at,
        &[&std::fs::read_to_string(&at)?, "# [1, 3]\n"].concat(),
    )?;
    desk.run(one(calc, "test_each"))?;
    desk.until(|app| {
        let mut tests = app.files().iter().flat_map(|file| &file.tests);
        app.synced() && !tests.any(|test| test.name == "test_each[2]")
    })?;
    let cases: Vec<(String, TestState)> = (desk.states(calc).into_iter())
        .filter(|(name, _)| name.starts_with("test_each"))
        .collect();
    assert_eq!(
        cases,
        stated(&[("test_each", Passed), ("test_each[3]", Passed)])
    );
    Ok(())
}

/// Dies with a file run by the names read off it, of which one that is no test runs none, or with
/// a path a runner reads as an option of its own.
#[test]
fn a_file_is_run_by_its_path_alone() -> TestResult {
    let mut desk = Desk::new(&["py", "js", "jest"])?;
    let odd = "py/-k.d/test_odd.py";
    write(&desk.play.root.join(odd), "def test_x(): pass\n")?;
    for (path, ends) in [
        ("py/tests/test_calc.py", "/report-2 tests/test_calc.py\n"),
        (odd, "/report-2 ./-k.d/test_odd.py\n"),
        ("js/src/calc.test.ts", "/report-1 src/calc.test.ts\n"),
        (
            "jest/src/calc.test.js",
            "/report-0 --runTestsByPath src/calc.test.js\n",
        ),
    ] {
        desk.run(file(path))?;
        let ran = desk.play.ran();
        assert!(ran.ends_with(ends), "{ran}");
        assert!(!ran.contains(" -t "), "{ran}");
    }
    desk.run(one(odd, "test_x"))?;
    let ran = desk.play.ran();
    assert!(ran.ends_with(" ./-k.d/test_odd.py::test_x\n"), "{ran}");
    Ok(())
}

/// Dies with each test listed twice, by the folder of a `pytest.ini` over the project and by the
/// project's own.
#[test]
fn a_pytest_ini_above_the_project_gives_each_test_one_row() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    write(&desk.play.root.join("pytest.ini"), "[pytest]\n")?;
    desk.play
        .replay("python", "pytest-above.txt", "pytest-above.xml", 1)?;
    desk.run(TestsOf::All)?;
    let files = desk.app.files().iter().map(|file| file.path.as_str());
    let files: Vec<&str> = files.collect();
    assert_eq!(files, ["py/tests/test_bad.py", "py/tests/test_calc.py"]);
    let calc = desk.states("py/tests/test_calc.py");
    assert_eq!(calc.len(), 9, "{calc:?}");
    assert!(calc.contains(&("TestGroup::test_inside".to_owned(), Passed)));
    assert!(calc.contains(&("test_adds_wrong".to_owned(), Failed)));
    assert!(!desk.play.ran().contains("rootdir"), "{}", desk.play.ran());
    Ok(())
}

/// Dies with a result still green over a file edited after it, or grey after the test ran again.
#[test]
fn a_result_is_marked_once_its_file_was_edited() -> TestResult {
    let mut desk = Desk::new(&["py"])?;
    let calc = "py/tests/test_calc.py";
    desk.run(TestsOf::All)?;
    let old = |app: &Bench| -> Vec<bool> {
        let files = app.files().iter().filter(|file| file.path == calc);
        files
            .flat_map(|file| &file.tests)
            .map(|test| test.old)
            .collect()
    };
    assert_eq!(old(&desk.app), [false; 9]);
    let at = desk.play.root.join(calc);
    let text = std::fs::read_to_string(&at)?;
    write(&at, &format!("{text}\n# été\n"))?;
    desk.until(|app| old(app) == [true; 9])?;
    // Put back as it was, the result is of this text again.
    write(&at, &text)?;
    desk.until(|app| old(app) == [false; 9])?;
    write(&at, &format!("{text}\n# été\n"))?;
    desk.until(|app| old(app) == [true; 9])?;
    desk.run(TestsOf::All)?;
    assert_eq!(old(&desk.app), [false; 9]);
    Ok(())
}

/// Dies with a run that prints without end filling the disk, or going on after it was stopped to
/// read what it printed, or with a result lost of one that was over before its output was looked at.
#[test]
fn a_run_that_prints_past_the_limit_is_stopped_and_says_so() -> TestResult {
    const PRINTED: u64 = 256 << 20;
    let mut desk = Desk::new(&["py"])?;
    let python = desk.play.root.join("py/.venv/bin/python");
    // Incident: a program without an end of its own filled the disk while this limit was out.
    let bytes = PRINTED + (64 << 20);
    let slow = format!("yes 'a loud line' | head -c {bytes}");
    // Printed whole before it is looked at once.
    let part = desk.play.root.with_file_name("part");
    write(&part, &"a loud line\n".repeat(700_000))?;
    let fast = ["cat", &format!(" '{}'", part.display()).repeat(40)].concat();
    for loud in [slow, fast] {
        let loud = format!("echo 'tests/test_calc.py::test_adds PASSED [ 12%]'\n{loud}");
        desk.play.stand_in(&python, &loud)?;
        desk.run(TestsOf::All)?;
        let run = desk.app.run().ok_or("no run")?;
        assert_eq!(run.state, RunState::Stopped);
        let said = problems(&desk);
        let named = format!(
            "[… the run was stopped at {PRINTED} bytes of output (PRINTED {PRINTED}); run pytest"
        );
        assert!(said.iter().any(|text| text.starts_with(&named)), "{said:?}");
        let adds = desk.test("py/tests/test_calc.py", "test_adds")?;
        assert_eq!((&adds.state, adds.missed), (&Passed, false), "{loud}");
        let kept =
            (run.log.split(" is in ").nth(1)).and_then(|rest| rest.split(" on the machine").next());
        let kept = std::fs::metadata(kept.ok_or("no path")?)?.len();
        assert!(kept <= PRINTED, "{kept} bytes are kept");
    }
    Ok(())
}

/// Dies with the machine's own cargo, or its nextest, saying a result in words the recorded runs
/// do not have.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn the_machines_own_cargo_runs_a_workspace() -> TestResult {
    let mut desk = Desk::new(&["rs"])?;
    // A test binary of the same name in the other package, which only its package tells apart.
    let beta = desk.play.root.join("rs/crates/b/tests/whole.rs");
    std::fs::create_dir_all(beta.parent().ok_or("no folder")?)?;
    std::fs::write(
        &beta,
        "#[test]\nfn from_outside() {\n    panic!(\"beta\");\n}\n",
    )?;
    desk.run(TestsOf::All)?;
    assert_eq!(desk.play.ran(), "", "a stand-in ran");
    let lib = [
        ("tests::adds", Passed),
        ("tests::adds_wrong", Failed),
        ("tests::waits", Skipped),
        ("tests::returns_an_error", Failed),
    ];
    assert_eq!(desk.states("rs/crates/a/src/lib.rs"), stated(&lib));
    let docs = desk.states("alpha-one doc tests");
    let docs: Vec<TestState> = docs.into_iter().map(|(_, state)| state).collect();
    assert_eq!(docs, [Passed]);
    let whole = [("from_outside", Passed)];
    assert_eq!(desk.states("rs/crates/a/tests/whole.rs"), stated(&whole));
    let beta = [("from_outside", Failed)];
    assert_eq!(desk.states("rs/crates/b/tests/whole.rs"), stated(&beta));
    let one = TestsOf::One {
        path: "rs/crates/a/src/deep/mod.rs".to_owned(),
        name: "tests::adds".to_owned(),
    };
    desk.run(one)?;
    assert_eq!(desk.app.counts().words(), "1 passed");
    assert_eq!(problems(&desk), Vec::<&str>::new());
    for (path, name) in [
        ("rs/crates/a/src/deep/mod.rs", "tests::adds"),
        ("rs/crates/a/tests/whole.rs", "from_outside"),
    ] {
        desk.press(debug(path, name));
        let said = desk.app.said().unwrap_or("nothing was started").to_owned();
        let launch = desk.debugged.try_recv().map_err(|_| said)?;
        let folder = desk.play.root.join("rs/crates/a").display().to_string();
        assert_eq!(launch.cwd, folder);
        let (program, args) = launch.argv.split_first().ok_or("no program")?;
        let alone = yi_tools::keyless_command(program).args(args).output()?;
        let said = String::from_utf8_lossy(&alone.stdout).into_owned();
        assert!(said.contains(&format!("{name} ... ok")), "{said}");
        assert!(said.contains("1 passed; 0 failed"), "{said}");
        desk.until(|app| !app.going())?;
    }
    Ok(())
}

/// Dies with the words read above for "there is no library", or the code for a build that failed,
/// not those of the machine's own cargo and nextest.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn the_machines_own_cargo_says_there_is_no_library() -> TestResult {
    let mut desk = Desk::new(&[])?;
    let root = desk.play.root.clone();
    let manifest = "[package]\nname = \"ext\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
                    [lib]\ncrate-type = [\"cdylib\"]\n";
    write(&root.join("Cargo.toml"), manifest)?;
    write(&root.join("src/lib.rs"), "#[test]\nfn holds() {}\n")?;
    desk.run(TestsOf::All)?;
    assert_eq!(desk.test("src/lib.rs", "holds")?.state, Passed);
    assert_eq!(problems(&desk), Vec::<&str>::new());
    write(&root.join("build.rs"), "fn main() { panic!(\"no\") }\n")?;
    desk.run(TestsOf::All)?;
    let rows = problems(&desk);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].contains("exit code 101"), "{rows:?}");
    let said = desk.app.headline();
    assert!(said.contains("The tests did not build"), "{said}");
    Ok(())
}

/// Dies with the machine's own cargo, with no nextest beside it, running more than the test that was
/// pressed, or taking none for it before any run named it.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn the_machines_own_cargo_runs_one_test_alone() -> TestResult {
    if crate::commit::alone("testing::the_machines_own_cargo_runs_one_test_alone")? {
        return Ok(());
    }
    let mut desk = Desk::new(&["rs"])?;
    let path = std::env::var_os("PATH").ok_or("no PATH")?;
    let mut dirs = std::env::split_paths(&path).map(|dir| dir.join("cargo"));
    let cargo = dirs.find(|path| path.is_file()).ok_or("no cargo")?;
    let bin = desk.home.join("bin");
    std::fs::create_dir_all(&bin)?;
    std::os::unix::fs::symlink(cargo, bin.join("cargo"))?;
    // A program of its own, which takes no name of a test and does whatever it does.
    let (alpha, mark) = (desk.play.root.join("rs/crates/a"), desk.home.join("began"));
    let own = format!("fn main() {{ let _ = std::fs::write({mark:?}, \"\"); }}\n");
    write(&alpha.join("tests/own.rs"), &own)?;
    let manifest = std::fs::read_to_string(alpha.join("Cargo.toml"))?;
    let manifest = [&manifest, "\n[[test]]\nname = \"own\"\nharness = false\n"].concat();
    write(&alpha.join("Cargo.toml"), &manifest)?;
    let words = format!("{}:/usr/bin:/bin", bin.display());
    // SAFETY: `alone` left this test the only one of its process, and nothing has read it yet.
    unsafe { std::env::set_var("PATH", words) };
    for (path, name) in [
        ("rs/crates/a/src/lib.rs", "tests::adds"),
        ("rs/crates/a/src/deep/mod.rs", "tests::adds"),
        ("rs/crates/a/tests/whole.rs", "from_outside"),
    ] {
        desk.run(one(path, name))?;
        assert_eq!(desk.test(path, name)?.state, Passed);
        let every = problems(&desk)
            .iter()
            .any(|row| row.starts_with("Every test program of the package is started"));
        assert_eq!((every, mark.exists()), (path.contains("/tests/"), every));
        let ran = desk.app.headline();
        assert!(ran.starts_with("1 passed in "), "{ran}");
    }
    Ok(())
}

/// Dies with the machine's own LLDB held in the test harness, in another test, or nowhere.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn the_machines_own_debugger_holds_a_rust_test_inside_it() -> TestResult {
    let mut desk = Desk::new(&["rs"])?;
    let there = yi_tools::command("xcrun").args(["-f", "lldb-dap"]).output();
    if !there.is_ok_and(|out| out.status.success()) {
        eprintln!("skipped: no lldb-dap here");
        return Ok(());
    }
    let place = Place {
        home: desk.home.clone(),
        root: desk.play.root.clone(),
        project: desk.play.root.clone(),
    };
    let (tells, told) = channel();
    let tells = Mutex::new(tells);
    let tell = Arc::new(move |changed| {
        if let Ok(tells) = tells.lock() {
            let _the_test_is_over = tells.send(changed);
        }
    });
    let debugger = Debug::new(place, TOOLS, tell);
    let (path, name) = ("rs/crates/a/src/lib.rs", "tests::adds");
    desk.press(debug(path, name));
    let said = desk.app.said().unwrap_or("nothing was started").to_owned();
    let Launch { argv, cwd, stop } = desk.debugged.try_recv().map_err(|_| said)?;
    debugger.command(&argv, Some(cwd), stop.clone())?;
    let mut view = DebugView::default();
    while view.state.status != DebugStatus::Paused || view.state.frames.is_empty() {
        let changed = told.recv_timeout(Duration::from_secs(60));
        view.take(changed.map_err(|_| format!("never held: {view:#?}"))?);
        let over = matches!(view.state.status, DebugStatus::Failed | DebugStatus::Exited);
        assert!(!over, "{view:#?}");
    }
    let frame = view.state.frames.first().ok_or("no frame")?;
    assert_eq!(
        (frame.path.as_deref(), frame.line),
        (Some(&*stop.0), stop.1),
        "{view:#?}"
    );
    assert!(frame.name.contains("tests::adds"), "{}", frame.name);
    Ok(())
}
