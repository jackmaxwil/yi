//! A project's tests: the `_yi/tests` verb, its notice, and [`Bench`], the one client side every
//! app lists, runs and reads them through.

mod outline;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub use outline::{Found, may_test, outline};

pub const TESTS_METHOD: &str = "_yi/tests";
/// The session update sent when a list, a run or a result of its tests moved.
pub const TESTS_CHANGED: &str = "_yi/tests_changed";

/// Bytes of the end of a run's own output that its row carries.
pub const TEST_LOG: usize = 8_000;
/// Bytes of the end of one failure's output that its row carries.
pub const TEST_OUTPUT: usize = 4_000;
/// Characters of a failure's message.
pub const TEST_MESSAGE: usize = 600;
/// Failures of one run that carry their output.
pub const TEST_DETAILS: usize = 200;
/// Problems a run lists.
pub const TEST_PROBLEMS: usize = 200;
/// Tests a project's list holds.
pub const TESTS_LISTED: usize = 20_000;

/// `_yi/tests` params. Only `list`, `run` and `debug` start anything of the project's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestsParams {
    pub session_id: String,
    #[serde(flatten)]
    pub ask: TestsAsk,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
pub enum TestsAsk {
    /// The tests found by reading the files, and the last run; starts nothing.
    Open,
    /// Asks each runner for its own names, which builds the project.
    List,
    Run(TestsOf),
    /// Ends run `run` and every process it started; a run already over is left as it is.
    Stop {
        run: u64,
    },
    /// Builds the one test and starts the session's debugger on it, held at its first line. Not
    /// answered until the debugger has it, or with why it does not.
    Debug {
        path: String,
        name: String,
    },
}

/// Which tests a run is of. `name` is the one the test has in its file: `tests::adds`,
/// `TestSum::test_adds`, `sums > adds`, `TestAdds/small`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "what", rename_all = "camelCase")]
pub enum TestsOf {
    All,
    File { path: String },
    One { path: String, name: String },
    Failed,
}

/// The answer to `_yi/tests` and the body of its notice. An `open` answer is `full`; any other
/// carries what moved, and one whose `rev` is not the next is a gap to `open` again over.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpTestsChanged {
    pub rev: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub full: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runners: Vec<TestRunner>,
    /// Whole files when `full`, else the rows that moved.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<TestFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<TestRun>,
    /// What the list leaves out, a `[…]` row each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cut: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A program that runs tests of this project, and the folder it is started in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestRunner {
    pub name: String,
    /// Under the session's folder; empty is the folder itself.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dir: String,
    /// The runner is not there: the command that installs it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestFile {
    pub path: String,
    /// `path` names a program or a package: its runner did not say which file, and reading the
    /// files did not either.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub loose: bool,
    pub tests: Vec<Test>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Test {
    pub name: String,
    /// Counted from 1; 0 is not known.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub line: usize,
    /// The test in the file this is one case of; that one's state is the worst of its cases.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<String>,
    #[serde(default, skip_serializing_if = "TestState::is_idle")]
    pub state: TestState,
    /// The run the state is of. A finished result stays; running again gives a new one.
    #[serde(default, skip_serializing_if = "is_zero_run")]
    pub run: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The end of what it printed, with a `[…]` row over what is left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// Where it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<TestPlace>,
    /// The result is of an earlier text, or of an earlier run where it is `missed` too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub old: bool,
    /// A run since was of this test and came to no result of it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missed: bool,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "the signature serde calls"
)]
fn is_zero(count: &usize) -> bool {
    *count == 0
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "the signature serde calls"
)]
fn is_zero_run(run: &u64) -> bool {
    *run == 0
}

/// In the order a file is summed up by: its worst test speaks for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TestState {
    /// Not run, or its run was stopped first.
    #[default]
    Idle,
    Skipped,
    Passed,
    Queued,
    Running,
    Failed,
    #[serde(untagged)]
    Other(String),
}

impl TestState {
    #[must_use]
    pub fn is_idle(&self) -> bool {
        *self == Self::Idle
    }

    #[must_use]
    pub fn finished(&self) -> bool {
        matches!(self, Self::Passed | Self::Failed | Self::Skipped)
    }

    #[must_use]
    pub fn waits(&self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }

    /// The state as a word, for a reader that sees no colour.
    #[must_use]
    pub fn word(&self) -> &str {
        match self {
            Self::Idle => "not run",
            Self::Skipped => "skipped",
            Self::Passed => "passed",
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Failed => "failed",
            Self::Other(word) => word,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestPlace {
    pub path: String,
    pub line: usize,
}

/// Something that kept tests from running at all: a compile error, a file that does not load.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestProblem {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<TestPlace>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestRun {
    pub id: u64,
    /// What was asked: `all tests`, a file, a test.
    pub what: String,
    #[serde(default)]
    pub state: RunState,
    /// The command out now, or the last one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    #[serde(default)]
    pub ms: u64,
    /// Why it ended with no result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<TestProblem>,
    /// Tests of a run that went well which its runners left out, by their own settings.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub left_out: usize,
    /// Files with unsaved words as it began: it ran what was saved.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsaved: Vec<String>,
    /// The end of what its runners printed and no result came of, as they printed it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub log: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunState {
    Listing,
    #[default]
    Running,
    Done,
    Stopped,
    #[serde(untagged)]
    Other(String),
}

impl TestRun {
    #[must_use]
    pub fn going(&self) -> bool {
        matches!(self.state, RunState::Listing | RunState::Running)
    }
}

/// One line of the list: a problem by its place in the run, a file, or a test in its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Problem(usize),
    File(usize),
    Test(usize, usize),
}

/// What the person picked, by name, so a row that moves takes the pick with it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Picked {
    Problem(TestProblem),
    File(String),
    Test(String, String),
}

/// The tests of a run by how they stand; one with cases is counted by its cases.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
    pub left: usize,
}

impl Counts {
    fn add(&mut self, state: &TestState) {
        let count = match state {
            TestState::Passed => &mut self.passed,
            TestState::Failed => &mut self.failed,
            TestState::Skipped => &mut self.skipped,
            TestState::Queued | TestState::Running => &mut self.left,
            TestState::Idle | TestState::Other(_) => return,
        };
        *count = count.saturating_add(1);
    }

    /// `2 failed · 10 passed · 1 skipped`, or nothing for none.
    #[must_use]
    pub fn words(&self) -> String {
        let parts = [
            (self.failed, "failed"),
            (self.passed, "passed"),
            (self.skipped, "skipped"),
            (self.left, "to go"),
        ];
        let said = parts.iter().filter(|(count, _)| *count > 0);
        let said: Vec<String> = said
            .map(|(count, word)| format!("{count} {word}"))
            .collect();
        said.join(" · ")
    }
}

/// Files start folded in a project with more tests than this.
const UNFOLDED: usize = 200;

/// An app's side of a session's tests. Invariant: rows are taken from the host as it sends them,
/// and one missed notice brings the whole list again.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bench {
    rev: u64,
    /// The newest `rev` a notice named, which a list older than it does not hold.
    heard: u64,
    /// The person is looking at the tests here, so the list is kept up.
    wanted: bool,
    synced: bool,
    due: bool,
    asks: u64,
    /// Tests this app asked for that a debugger has taken.
    debugs: u64,
    out: BTreeMap<u64, TestsAsk>,
    pressed: VecDeque<TestsAsk>,
    runners: Vec<TestRunner>,
    files: Vec<TestFile>,
    run: Option<TestRun>,
    cut: Vec<String>,
    said: Option<String>,
    failed_only: bool,
    /// Files whose fold the person turned the other way.
    turned: BTreeSet<String>,
    picked: Option<Picked>,
    rows: Vec<Row>,
    at: Option<usize>,
    counts: Counts,
    total: usize,
    failed: bool,
    stamp: u64,
}

impl Bench {
    /// The tests are on screen: their list is asked for, once.
    pub fn want(&mut self) {
        if !self.wanted {
            (self.wanted, self.due) = (true, true);
        }
    }

    /// A press of Run, List or Stop. False while one just pressed has no answer yet.
    pub fn press(&mut self, ask: TestsAsk) -> bool {
        self.want();
        let stops = matches!(ask, TestsAsk::Stop { .. });
        if !stops && (self.busy() || self.going()) {
            self.say(Some("Tests are running. Stop them first.".to_owned()));
            return false;
        }
        self.say(None);
        self.pressed.push_back(ask);
        true
    }

    fn say(&mut self, words: Option<String>) {
        if self.said != words {
            self.said = words;
            self.stamp = self.stamp.wrapping_add(1);
        }
    }

    fn busy(&self) -> bool {
        let pressed = |ask: &TestsAsk| !matches!(ask, TestsAsk::Open);
        !self.pressed.is_empty() || self.out.values().any(pressed)
    }

    #[must_use]
    pub fn owes(&self) -> bool {
        let opening = || self.out.values().any(|ask| *ask == TestsAsk::Open);
        !self.pressed.is_empty() || (self.due && !opening())
    }

    /// The next ask to send, if any, under the number its answer is read by.
    pub fn ask(&mut self, session_id: &str) -> Option<(u64, TestsParams)> {
        if !self.owes() {
            return None;
        }
        let ask = self.pressed.pop_front().unwrap_or_else(|| {
            self.due = false;
            TestsAsk::Open
        });
        self.asks = self.asks.saturating_add(1);
        self.out.insert(self.asks, ask.clone());
        let session_id = session_id.to_owned();
        Some((self.asks, TestsParams { session_id, ask }))
    }

    pub fn answered(&mut self, ask: u64, answer: Result<AcpTestsChanged, String>) {
        let Some(asked) = self.out.remove(&ask) else {
            return;
        };
        match answer {
            Ok(list) if list.full && list.rev >= self.rev => {
                self.due |= list.rev < self.heard;
                (self.rev, self.synced) = (list.rev, true);
                (self.runners, self.files) = (list.runners, list.files);
                (self.run, self.cut) = (list.run, list.cut);
                self.said = None;
                self.rebuild();
            }
            Ok(_) => {
                self.debugs += u64::from(matches!(asked, TestsAsk::Debug { .. }));
                // A host that began again knows no run to stop, and its list says so.
                self.due |= matches!(asked, TestsAsk::Stop { .. }) && self.going();
            }
            Err(why) => {
                // A list the host cannot give is asked for by the next press, not in a loop.
                self.wanted &= asked != TestsAsk::Open;
                self.say(Some(why));
            }
        }
    }

    /// A busy host carried nothing out: the list is asked for again, a press is not.
    pub fn unanswered(&mut self, ask: u64) {
        match self.out.remove(&ask) {
            Some(TestsAsk::Open) => self.due = true,
            Some(_) => self.say(Some(
                "Yi was restarting, so nothing was started. Try again.".to_owned(),
            )),
            None => {}
        }
    }

    pub fn changed(&mut self, notice: AcpTestsChanged) {
        self.heard = self.heard.max(notice.rev);
        if !self.synced || notice.rev != self.rev.saturating_add(1) {
            self.due |= self.wanted && notice.rev > self.rev;
            return;
        }
        self.rev = notice.rev;
        for moved in notice.files {
            let place = |file: &TestFile| file.path.as_str().cmp(&moved.path);
            match self.files.binary_search_by(place) {
                Ok(at) => {
                    if let Some(file) = self.files.get_mut(at) {
                        file.merge(moved.tests);
                    }
                }
                Err(at) => self.files.insert(at, moved),
            }
        }
        if notice.run.is_some() {
            self.run = notice.run;
        }
        self.rebuild();
    }

    /// The connection dropped: what was pressed may or may not have begun, and the list says.
    pub fn lost(&mut self) {
        self.out.clear();
        self.pressed.clear();
        (self.synced, self.due) = (false, self.wanted);
        (self.rev, self.heard) = (0, 0);
    }

    #[must_use]
    pub fn synced(&self) -> bool {
        self.synced
    }

    #[must_use]
    pub fn going(&self) -> bool {
        self.run.as_ref().is_some_and(TestRun::going)
    }

    #[must_use]
    pub fn run(&self) -> Option<&TestRun> {
        self.run.as_ref()
    }

    #[must_use]
    pub fn runners(&self) -> &[TestRunner] {
        &self.runners
    }

    #[must_use]
    pub fn files(&self) -> &[TestFile] {
        &self.files
    }

    #[must_use]
    pub fn cut(&self) -> &[String] {
        &self.cut
    }

    /// Moves as the debugger takes a test this app asked for: what shows it may come to the front.
    #[must_use]
    pub fn debugs(&self) -> u64 {
        self.debugs
    }

    /// Why the last press or the list came to nothing.
    #[must_use]
    pub fn said(&self) -> Option<&str> {
        self.said.as_deref()
    }

    #[must_use]
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Moves whenever what is drawn does, so an app works a list out once and not each frame.
    #[must_use]
    pub fn stamp(&self) -> u64 {
        self.stamp
    }

    #[must_use]
    pub fn failed_only(&self) -> bool {
        self.failed_only
    }

    pub fn show_failed_only(&mut self, on: bool) {
        self.failed_only = on;
        self.rebuild();
    }

    #[must_use]
    pub fn any_failed(&self) -> bool {
        self.failed
    }

    /// Whether a file shows its tests; the one with the picked test in it always does.
    #[must_use]
    pub fn open(&self, file: &TestFile) -> bool {
        let small = self.total <= UNFOLDED;
        let loud = file.worst() >= TestState::Running;
        let picked = matches!(&self.picked, Some(Picked::Test(path, _)) if *path == file.path);
        picked || (self.failed_only || small || loud) != self.turned.contains(&file.path)
    }

    /// Folds a file, or unfolds it. The pick inside a fold is the file's.
    pub fn turn(&mut self, path: &str) {
        let held = self.files.iter().find(|file| file.path == path).cloned();
        let Some(file) = held else {
            return;
        };
        let was = self.open(&file);
        if matches!(&self.picked, Some(Picked::Test(of, _)) if of == path) {
            self.picked = Some(Picked::File(path.to_owned()));
        }
        if self.open(&file) == was && !self.turned.remove(path) {
            self.turned.insert(path.to_owned());
        }
        self.rebuild();
    }

    /// Picks a test by name; one the list does not hold yet is picked as it comes.
    pub fn go(&mut self, path: &str, name: &str) {
        self.failed_only = false;
        self.picked = Some(Picked::Test(path.to_owned(), name.to_owned()));
        self.rebuild();
    }

    /// Where a press of the row goes: the line that failed, else the test's own.
    #[must_use]
    pub fn place(&self, row: Row) -> Option<TestPlace> {
        let top = |file: &TestFile, line: usize| {
            let path = file.path.clone();
            (!file.loose).then_some(TestPlace {
                path,
                line: line.max(1),
            })
        };
        if let Some(problem) = self.problem(row) {
            return problem.at.clone();
        }
        if let Some(file) = self.file(row) {
            return top(file, 1);
        }
        let (file, test) = self.test(row)?;
        test.at.clone().or_else(|| top(file, test.line))
    }

    #[must_use]
    pub fn test(&self, row: Row) -> Option<(&TestFile, &Test)> {
        match row {
            Row::Test(file, test) => {
                let file = self.files.get(file)?;
                Some((file, file.tests.get(test)?))
            }
            _ => None,
        }
    }

    /// The ask that debugs the test of a row; none for one of Go's, or one in no known file, which
    /// no debugger of Yi's takes.
    #[must_use]
    pub fn debug(&self, row: Row) -> Option<TestsAsk> {
        let (file, test) = self.test(row)?;
        let taken = !file.loose && !file.path.ends_with(".go");
        taken.then(|| TestsAsk::Debug {
            path: file.path.clone(),
            name: test.name.clone(),
        })
    }

    #[must_use]
    pub fn file(&self, row: Row) -> Option<&TestFile> {
        match row {
            Row::File(file) => self.files.get(file),
            _ => None,
        }
    }

    #[must_use]
    pub fn problem(&self, row: Row) -> Option<&TestProblem> {
        match row {
            Row::Problem(at) => self.run.as_ref()?.problems.get(at),
            _ => None,
        }
    }

    pub fn pick(&mut self, at: usize) {
        self.picked = self.rows.get(at).and_then(|row| self.named(*row));
        self.at = self.picked.as_ref().map(|_| at);
        self.stamp = self.stamp.wrapping_add(1);
    }

    /// Moves the pick `by` rows, from the first when nothing is picked.
    pub fn walk(&mut self, by: isize) {
        let last = self.rows.len().saturating_sub(1);
        let at = self.at.map_or(0, |at| at.saturating_add_signed(by));
        self.pick(at.min(last));
    }

    /// The row picked and where it is.
    #[must_use]
    pub fn picked(&self) -> Option<(usize, Row)> {
        let at = self.at?;
        Some((at, *self.rows.get(at)?))
    }

    fn named(&self, row: Row) -> Option<Picked> {
        match row {
            Row::Problem(_) => self.problem(row).cloned().map(Picked::Problem),
            Row::File(_) => self.file(row).map(|file| Picked::File(file.path.clone())),
            Row::Test(..) => {
                let (file, test) = self.test(row)?;
                Some(Picked::Test(file.path.clone(), test.name.clone()))
            }
        }
    }

    fn rebuild(&mut self) {
        let problems = self.run.iter().flat_map(|run| &run.problems).enumerate();
        let mut rows: Vec<Row> = problems.map(|(at, _)| Row::Problem(at)).collect();
        self.total = self.files.iter().map(|file| file.tests.len()).sum();
        self.failed = (self.files.iter()).any(|file| file.worst() == TestState::Failed);
        self.counts = Counts::default();
        let id = self.run.as_ref().map_or(0, |run| run.id);
        for (at, file) in self.files.iter().enumerate() {
            let cased = file.cased();
            let of_run = (file.tests.iter()).filter(|test| id > 0 && test.run == id);
            for test in of_run.filter(|test| !cased.contains(test.name.as_str())) {
                self.counts.add(&test.state);
            }
            if self.failed_only && file.worst() != TestState::Failed {
                continue;
            }
            rows.push(Row::File(at));
            if self.open(file) {
                let shown = |test: &Test| !self.failed_only || test.state == TestState::Failed;
                let tests = file.tests.iter().enumerate();
                rows.extend(
                    tests
                        .filter(|(_, test)| shown(test))
                        .map(|(test, _)| Row::Test(at, test)),
                );
            }
        }
        self.rows = rows;
        let same = |row: &Row| self.named(*row) == self.picked;
        self.at = (self.picked.is_some())
            .then(|| self.rows.iter().position(same))
            .flatten();
        self.stamp = self.stamp.wrapping_add(1);
    }

    /// Tests listed, a case and the test it is of both counted.
    #[must_use]
    pub fn total(&self) -> usize {
        self.total
    }

    #[must_use]
    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// How the last run stands, or what there is to run, in the words every app shows.
    #[must_use]
    pub fn headline(&self) -> String {
        let counts = self.counts.words();
        let Some(run) = &self.run else {
            let plural = |count: usize, one: &str| match count {
                1 => format!("1 {one}"),
                _ => format!("{count} {one}s"),
            };
            return match (self.synced, self.total) {
                (false, _) => "Looking for tests…".to_owned(),
                (true, 0) if self.runners.is_empty() => "No tests found in this folder".to_owned(),
                (true, total) => {
                    [plural(total, "test"), plural(self.files.len(), "file")].join(" in ")
                }
            };
        };
        let took = took(run.ms);
        let quiet = self.counts.passed == 0 && self.counts.failed == 0;
        match &run.state {
            // Before the first result a runner is building, and its own last line says what.
            RunState::Running if !quiet => counts,
            RunState::Running | RunState::Listing => {
                let mut rows = run.log.lines().rev().map(str::trim);
                let last = rows.find(|row| !row.is_empty());
                last.unwrap_or("Starting…").to_owned()
            }
            RunState::Stopped if counts.is_empty() => "Stopped".to_owned(),
            RunState::Stopped => format!("Stopped · {counts}"),
            RunState::Done | RunState::Other(_) => {
                let said = match (&run.why, counts.is_empty()) {
                    (Some(why), true) => why.clone(),
                    (Some(why), false) => format!("{counts} · {why}"),
                    (None, true) => format!("Done in {took}"),
                    (None, false) => format!("{counts} in {took}"),
                };
                match run.left_out {
                    0 => said,
                    left => format!("{said} · {left} not part of this run"),
                }
            }
        }
    }

    /// `src/a.rs has unsaved words. This run used the saved file.`
    #[must_use]
    pub fn unsaved(&self) -> Option<String> {
        match self.run.as_ref()?.unsaved.as_slice() {
            [] => None,
            [one] => Some(format!(
                "{one} has unsaved words. The run uses the saved file."
            )),
            [first, rest @ ..] => Some(format!(
                "{first} and {} more have unsaved words. The run uses the saved files.",
                rest.len()
            )),
        }
    }

    /// The words on the button that asks for the runners' own lists: what that does of the project's.
    #[must_use]
    pub fn asks(&self) -> &'static str {
        let there = self.runners.iter().filter(|one| one.missing.is_none());
        let builds = |one: &TestRunner| matches!(one.name.split(' ').next(), Some("cargo" | "go"));
        let (built, read): (Vec<_>, Vec<_>) = there
            .filter(|one| one.name != "jest")
            .partition(|one| builds(one));
        match (built.is_empty(), read.is_empty()) {
            (true, true) => "List",
            (false, true) => "Build and list",
            (true, false) => "Import and list",
            (false, false) => "Build, import and list",
        }
    }

    /// Each test `found` in the text of `path` on screen with the state the list has for it, that
    /// of an earlier text where this one is `unsaved`.
    #[must_use]
    pub fn marks(&self, path: &str, found: Vec<Found>, unsaved: bool) -> Vec<Mark> {
        let file = (self.files).binary_search_by(|file| file.path.as_str().cmp(path));
        let file = file.ok().and_then(|at| self.files.get(at));
        let held: BTreeMap<&str, &Test> = (file.iter().flat_map(|file| &file.tests))
            .map(|test| (test.name.as_str(), test))
            .collect();
        (found.into_iter())
            .map(|found| {
                let test = held.get(found.name.as_str());
                let state = test.map(|test| test.state.clone()).unwrap_or_default();
                let old = test.is_some_and(|test| test.old) || (unsaved && state.finished());
                Mark { found, state, old }
            })
            .collect()
    }

    /// The picked row as the chat reads it: where, what it said, the end of its output.
    #[must_use]
    pub fn for_chat(&self, row: Row) -> Option<String> {
        let place = |at: &TestPlace| format!("{}#L{}", at.path, at.line);
        let fence = |text: &str| format!("```\n{}\n```\n", text.trim_end());
        if let Some(problem) = self.problem(row) {
            let at = problem.at.as_ref().map(place).unwrap_or_default();
            return Some(
                format!("{at}\n{}", fence(&problem.text))
                    .trim_start()
                    .to_owned(),
            );
        }
        let (file, test) = self.test(row)?;
        let at = match test.line {
            0 => file.path.clone(),
            line => format!("{}#L{line}", file.path),
        };
        let mut text = format!("{at} test {} {}\n", test.name, test.stood());
        if let Some(failed) = &test.at {
            text.push_str(&format!("failed at {}\n", place(failed)));
        }
        let output = test.output.as_deref();
        let repeats = |message: &&str| output.is_some_and(|output| output.contains(message));
        let message = test.message.as_deref().filter(|said| !repeats(said));
        let said = [message, output].into_iter().flatten().map(fence);
        said.for_each(|part| text.push_str(&part));
        Some(text)
    }
}

/// A test in the open file: what a press of its sign runs, and how it stood last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub found: Found,
    pub state: TestState,
    pub old: bool,
}

impl TestFile {
    /// The state of the worst of its tests.
    #[must_use]
    pub fn worst(&self) -> TestState {
        let states = self.tests.iter().map(|test| &test.state);
        states.max().cloned().unwrap_or_default()
    }

    /// Whether a result here is of an earlier text or run.
    #[must_use]
    pub fn old(&self) -> bool {
        self.tests.iter().any(|test| test.old)
    }

    /// The worst of its tests in words, and what makes one of them old.
    #[must_use]
    pub fn stood(&self) -> String {
        stood(&self.worst(), self.tests.iter().find_map(Test::since))
    }

    /// The names of the tests that have cases here.
    #[must_use]
    pub fn cased(&self) -> BTreeSet<&str> {
        self.tests
            .iter()
            .filter_map(|test| test.of.as_deref())
            .collect()
    }

    #[must_use]
    pub fn counts(&self) -> Counts {
        let (cased, mut counts) = (self.cased(), Counts::default());
        let own = |test: &&Test| !cased.contains(test.name.as_str());
        for test in self.tests.iter().filter(own).filter(|test| !test.missed) {
            counts.add(&test.state);
        }
        counts
    }

    /// Puts each of `moved` in its place, in one walk: a run begins with every test of the file.
    pub fn merge(&mut self, moved: Vec<Test>) {
        let named = moved.into_iter().map(|test| (test.name.clone(), test));
        let mut moved: BTreeMap<String, Test> = named.collect();
        for held in &mut self.tests {
            if let Some(test) = moved.remove(&held.name) {
                *held = test;
            }
        }
        if !moved.is_empty() {
            self.tests.extend(moved.into_values());
            self.tests.sort_by_key(Test::place);
        }
    }

    /// Puts `test` in the place of the one so named, or where its line says.
    pub fn put(&mut self, test: Test) {
        if let Some(held) = self.tests.iter_mut().find(|held| held.name == test.name) {
            *held = test;
            return;
        }
        let own = test.place();
        let at = self.tests.partition_point(|held| held.place() <= own);
        self.tests.insert(at, test);
    }
}

impl Test {
    /// Why its result is an old one.
    fn since(&self) -> Option<&'static str> {
        match (self.missed, self.old) {
            (true, _) => Some("from an earlier run"),
            (false, true) => Some("edited since"),
            (false, false) => None,
        }
    }

    /// What stands at the end of its row: how long it took, or why the result is an old one.
    #[must_use]
    pub fn aside(&self) -> String {
        let took = || self.ms.map(took).unwrap_or_default();
        self.since().map_or_else(took, str::to_owned)
    }

    /// `passed`, or `passed, edited since` for an old result.
    #[must_use]
    pub fn stood(&self) -> String {
        stood(&self.state, self.since())
    }

    /// Its line, which a case shares with its test; one with no line goes last.
    fn place(&self) -> usize {
        match self.line {
            0 => usize::MAX,
            line => line,
        }
    }
}

fn stood(state: &TestState, since: Option<&str>) -> String {
    let parts = [Some(state.word()), since];
    parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

/// `0.4 s`, `12 s`, `3 m 20 s`.
#[must_use]
pub fn took(ms: u64) -> String {
    let (secs, tenths) = (ms / 1_000, ms % 1_000 / 100);
    match secs {
        0 if ms < 100 => format!("{ms} ms"),
        0..=9 => format!("{secs}.{tenths} s"),
        10..=59 => format!("{secs} s"),
        _ => format!("{} m {} s", secs / 60, secs % 60),
    }
}

/// The code of a host whose worker is being swapped: what was asked was not carried out.
pub const BUSY: i64 = -32000;

/// Why a host refused, in the words every app shows; a host older than the verb has no such method.
#[must_use]
pub fn refusal(error: &Value) -> String {
    const METHOD_NOT_FOUND: i64 = -32601;
    match error.get("code").and_then(Value::as_i64) {
        Some(METHOD_NOT_FOUND) => {
            "This Yi is too old to run tests. Update Yi there, then try again.".to_owned()
        }
        _ => (error.get("message").and_then(Value::as_str))
            .unwrap_or("Yi gave no reason.")
            .to_owned(),
    }
}
