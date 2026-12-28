//! What is known of a session's tests: the rows every app shows, and the run they are of.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use yi_tools::Program;
use yi_types::testing::{
    AcpTestsChanged, RunState, TEST_LOG, TEST_MESSAGE, TEST_PROBLEMS, Test, TestFile, TestPlace,
    TestProblem, TestRun, TestRunner, TestState, TestsOf,
};

use super::read::{self, Done, Suite};
use super::runners::{Kind, Pick, Unit, join};
use super::scan::{Held, Known, Placed, Places, Scan};

pub(super) const OUTPUT: &str = "output.txt";
/// Holds the process id of the job out now, and when it began, while there is one.
pub(super) const JOB: &str = "job";

/// The folders of every host's runs, each named by its host's number and a counter. Invariant: no
/// contained command writes here, as a [`JOB`] in one names a program that a Yi ends.
fn runs(home: &Path) -> PathBuf {
    home.join(".yi/test-runs")
}

/// Removes the folders of the runs whose host `over` is true of. Of another host, which was
/// killed, it ends the runner too; one of this one's number may be of a host that had it before.
fn clear(home: &Path, over: impl Fn(u32) -> bool) {
    for entry in std::fs::read_dir(runs(home))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name();
        let host = (name.to_str().and_then(|name| name.split_once('-')))
            .and_then(|(host, _)| host.parse().ok());
        let Some(host) = host.filter(|host| over(*host)) else {
            continue;
        };
        let dir = Folder(entry.path());
        let job = std::fs::read_to_string(dir.0.join(JOB)).unwrap_or_default();
        if let Some(left) = Program::said(&job)
            && host != std::process::id()
        {
            left.end();
        }
    }
}

/// [`clear`] for the host that had this number.
pub fn orphaned(home: &Path, host: u32) {
    clear(home, |of| of == host);
}

/// A folder of one run's own for its output and its report, gone with the value.
pub(super) struct Folder(pub PathBuf);

impl Folder {
    pub(super) fn new(home: &Path) -> std::io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        yi_tools::private_dir(&runs(home))?;
        // The system empties no folder of ours, as it did its own for a host that a crash ended.
        clear(home, |host| !crate::local::alive(host));
        let dir = runs(home).join(format!("{}-{next}", std::process::id()));
        // A host that was killed leaves its folder, and a container gives the next host its pid.
        let _stale = std::fs::remove_dir_all(&dir);
        yi_tools::private_dir(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _left_for_the_system = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
pub(super) struct Book {
    pub root: PathBuf,
    pub rev: u64,
    pub files: BTreeMap<String, TestFile>,
    pub known: HashMap<(String, String), Known>,
    pub units: Vec<Unit>,
    pub cut: Vec<String>,
    pub run: Option<TestRun>,
    /// Set while a run is going; true ends it.
    pub stop: Option<Arc<AtomicBool>>,
    /// Rows that moved since the apps were told.
    pub moved: Moved,
    /// Failures of this run that carry their output.
    pub detailed: usize,
    pub results: usize,
    /// Everything the run printed that no result came of, its end kept.
    pub log: String,
    pub logged: usize,
    /// Where the last run's whole output is, until the next one.
    pub kept: Option<Folder>,
    /// What the run is of: the tests named, the files run whole, or everything where none is said.
    named: Moved,
    whole: Option<BTreeSet<String>>,
    /// How the tests of the run stood before it, for those it comes to no result of.
    before: HashMap<(String, String), Test>,
    /// Those its runners said they skipped.
    skipped: Moved,
    /// What each file said as each run began.
    texts: BTreeMap<u64, HashMap<String, u64>>,
    /// Tests the runner out now does not know, and rows of a program of it that did not begin.
    pub gone: Moved,
    unbegun: BTreeSet<String>,
    /// The scan's units whose tests do not build.
    pub unbuilt: BTreeSet<usize>,
    /// Files the runner out now named tests in, and the reading does not know.
    pub strange: BTreeSet<String>,
    /// A test the runner out now was not asked for failed, which its exit code tells too.
    pub aside: bool,
    /// The runner out now said that it did not run all there is.
    pub part: bool,
    /// Tests that ran and were not asked for, by their file and name, and whether they failed.
    beside: BTreeMap<(String, String), bool>,
    /// Its session is over, and nothing starts any more.
    pub over: bool,
    /// Rows went away since the apps were told.
    pub dropped: bool,
}

/// The names of the rows of each file that moved.
#[derive(Default, Clone)]
pub(super) struct Moved(BTreeMap<String, HashSet<String>>);

impl Moved {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn has(&self, path: &str, name: &str) -> bool {
        self.0.get(path).is_some_and(|names| names.contains(name))
    }

    /// Whether it has `test`, or the test it is a case of.
    fn holds(&self, path: &str, test: &Test) -> bool {
        let of = test.of.as_deref();
        self.has(path, &test.name) || of.is_some_and(|of| self.has(path, of))
    }

    pub(super) fn add(&mut self, path: String, name: String) {
        self.0.entry(path).or_default().insert(name);
    }
}

impl Book {
    pub(super) fn new() -> Self {
        // A host that began again counts on from the clock, so no app takes its rows for the next
        // of the host before it.
        Self {
            rev: yi_session::now_ms(),
            ..Self::default()
        }
    }

    pub(super) fn going(&self) -> bool {
        self.stop.is_some()
    }

    /// Run `id` is of the tests `named`, and of every test of the files `whole`.
    pub(super) fn ask(
        &mut self,
        id: u64,
        named: Moved,
        whole: Option<BTreeSet<String>>,
        scan: &Scan,
    ) {
        (self.before, self.skipped) = (HashMap::new(), Moved::default());
        (self.gone, self.unbegun) = (Moved::default(), BTreeSet::new());
        (self.strange, self.beside) = (BTreeSet::new(), BTreeMap::new());
        self.unbuilt.clear();
        let mut runs = BTreeSet::from([id]);
        for (path, file) in &mut self.files {
            for test in &mut file.tests {
                runs.insert(test.run);
                if !named.holds(path, test) {
                    continue;
                }
                let queued = Test {
                    name: test.name.clone(),
                    line: test.line,
                    of: test.of.clone(),
                    state: TestState::Queued,
                    run: id,
                    ..Test::default()
                };
                self.moved.add(path.clone(), test.name.clone());
                let held = std::mem::replace(test, queued);
                if held.state.finished() {
                    self.before.insert((path.clone(), held.name.clone()), held);
                }
            }
        }
        (self.named, self.whole) = (named, whole);
        self.texts.retain(|run, _| runs.contains(run));
        self.texts.insert(id, scan.texts.clone());
    }

    /// Whether the run is of the test `at`: a runner names those beside it too, and what a test
    /// printed may read as a result.
    pub(super) fn asked(&self, at: &Placed) -> bool {
        self.runs_whole(&at.path) || self.named.holds(&at.path, &at.test)
    }

    /// Whether every test of the file `path` was asked for, and not some by name.
    fn runs_whole(&self, path: &str) -> bool {
        self.whole.as_ref().is_none_or(|files| files.contains(path))
    }

    /// What is left of `picks` without the tests pytest does not know, none where it knows them
    /// all. It says a case by the name of its test, which is then asked for in its place.
    pub(super) fn left(&mut self, picks: &[Pick]) -> Option<Vec<Pick>> {
        let gone = std::mem::take(&mut self.gone);
        let (mut left, mut unknown) = (Vec::new(), 0_usize);
        for pick in picks {
            let test = pick.name.split('[').next().unwrap_or_default();
            if !gone.has(&pick.path, test) {
                left.push(pick.clone());
            } else if test != pick.name {
                // The runner names the test alone, so of two cases it may mean either.
                let of = |other: &&Pick| {
                    let name = other.name.split('[').next();
                    other.path == pick.path && name == Some(test)
                };
                if picks.iter().filter(of).count() == 1 {
                    self.forget(&pick.path, |test| test.name == pick.name);
                }
                self.named.add(pick.path.clone(), test.to_owned());
                let test = Pick {
                    name: test.to_owned(),
                    ..pick.clone()
                };
                if !left.contains(&test) {
                    left.push(test);
                }
            } else {
                unknown = unknown.saturating_add(1);
                self.forget(&pick.path, |test| {
                    test.of.as_ref().unwrap_or(&test.name) == &pick.name
                });
            }
        }
        let text = match unknown {
            0 => None,
            1 => Some("1 test asked for was not run: pytest does not know it.".to_owned()),
            _ => Some(format!(
                "{unknown} tests asked for were not run: pytest does not know them."
            )),
        };
        if let Some(text) = text {
            self.problem(TestProblem { text, at: None });
        }
        (!gone.is_empty() && left != picks).then_some(left)
    }

    /// Takes out tests of a file that no reading of it named.
    fn forget(&mut self, path: &str, own: impl Fn(&Test) -> bool) {
        let read = |test: &Test| {
            let known = self.known.get(&(path.to_owned(), test.name.clone()));
            known.is_some_and(|known| known.read)
        };
        if let Some(file) = self.files.get_mut(path) {
            let held = file.tests.len();
            file.tests.retain(|test| !own(test) || read(test));
            self.dropped |= file.tests.len() < held;
        }
    }

    /// The program `suite`, whose tests are at `paths`, ended before the first of them; false where
    /// no test of it is known.
    pub(super) fn unbegun(&mut self, paths: BTreeSet<String>, suite: &Suite, said: &str) -> bool {
        let Suite::Binary { binary, .. } = suite else {
            return false;
        };
        let known = |path: &String| self.files.contains_key(path);
        let paths: BTreeSet<String> = paths.into_iter().filter(known).collect();
        if paths.is_empty() {
            return false;
        }
        self.unbegun.extend(paths);
        let text = format!("The test program {binary} ended before its first test.\n{said}");
        self.problem(TestProblem {
            text: text.trim_end().to_owned(),
            at: None,
        })
    }

    /// The files under `root` that have rows, which a new reading is to hold on to.
    pub(super) fn held(&self, root: &Path) -> Held {
        let files = self
            .files
            .values()
            .filter(|file| !file.loose && self.root == root);
        let finished = |file: &TestFile| {
            let tests = file.tests.iter().filter(|test| test.state.finished());
            tests.map(|test| test.name.clone()).collect()
        };
        files
            .map(|file| (file.path.clone(), finished(file)))
            .collect()
    }

    pub(super) fn finished(&self) -> Vec<String> {
        let known =
            |file: &&TestFile| !file.loose && file.tests.iter().any(|test| test.state.finished());
        let files = self.files.values().filter(known);
        files.map(|file| file.path.clone()).collect()
    }

    /// Marks each result by whether its file says now, in `texts`, what it said as its run began.
    pub(super) fn age(&mut self, texts: &HashMap<String, u64>) {
        for ((path, _), known) in &mut self.known {
            known.text = known.text.or_else(|| texts.get(path).copied());
        }
        for (path, now) in texts {
            let tests = self.files.get_mut(path).map(|file| &mut file.tests);
            for test in tests.into_iter().flatten() {
                let then = self.texts.get_mut(&test.run);
                // Of a file only its runner knew, the first look after the run says how it was.
                let then = then.map(|then| then.entry(path.clone()).or_insert(*now));
                let edited = then.is_some_and(|then| then != now);
                let old = test.state.finished() && (test.missed || edited);
                if test.old != old {
                    test.old = old;
                    self.moved.add(path.clone(), test.name.clone());
                }
            }
        }
    }

    /// Takes a new reading of the files, and of what is not saved in them, every result kept that it
    /// has a test for still, or that is of one it never had.
    pub(super) fn take(&mut self, root: &Path, scan: &Scan, drafts: Vec<(String, u64)>) {
        if self.root != root {
            (self.files, self.known) = (BTreeMap::new(), HashMap::new());
            (self.root, self.run) = (root.to_path_buf(), None);
        }
        let mut files = scan.files.clone();
        for (path, held) in &self.files {
            if held.loose {
                files.insert(path.clone(), held.clone());
                continue;
            }
            let Some(file) = files.get_mut(path) else {
                // A runner named it once the reading had begun.
                if root.join(path).is_file() {
                    files.insert(path.clone(), held.clone());
                }
                continue;
            };
            let lines: HashMap<&str, usize> = (file.tests.iter())
                .map(|test| (test.name.as_str(), test.line))
                .collect();
            let kept = held.tests.iter().filter_map(|test| {
                let read = || {
                    self.known
                        .get(&(path.clone(), test.name.clone()))
                        .is_some_and(|known| known.read)
                };
                let line = |name: &str| lines.get(name).copied();
                let line = match &test.of {
                    Some(of) => line(of),
                    None => line(&test.name).or_else(|| (!read()).then_some(test.line)),
                };
                Some(Test {
                    line: line?,
                    ..test.clone()
                })
            });
            let kept = kept.collect();
            file.merge(kept);
        }
        files.retain(|_, file| !file.tests.is_empty());
        for (path, file) in &scan.files {
            for test in &file.tests {
                self.known
                    .entry((path.clone(), test.name.clone()))
                    .or_default()
                    .read = true;
            }
        }
        let held: HashSet<(&str, &str)> = (files.values())
            .flat_map(|file| file.tests.iter().map(|test| (&*file.path, &*test.name)))
            .collect();
        self.known
            .retain(|(path, name), _| held.contains(&(path, name)));
        let aged = std::mem::replace(&mut self.files, files);
        let mut texts = scan.texts.clone();
        texts.extend(drafts);
        self.age(&texts);
        if aged != self.files || scan.units != self.units || scan.cut != self.cut {
            self.rev = self.rev.saturating_add(1);
            self.cut.clone_from(&scan.cut);
            self.units.clone_from(&scan.units);
        }
    }

    pub(super) fn whole(&self) -> AcpTestsChanged {
        AcpTestsChanged {
            rev: self.rev,
            full: true,
            runners: self.units.iter().map(runner).collect(),
            files: self.files.values().cloned().collect(),
            run: self.run.clone(),
            cut: self.cut.clone(),
            ..AcpTestsChanged::default()
        }
    }

    /// Every row that moved since the last time, as the next notice.
    pub(super) fn news(&mut self) -> AcpTestsChanged {
        self.rev = self.rev.saturating_add(1);
        let mut files = Vec::new();
        for (path, names) in std::mem::take(&mut self.moved).0 {
            let Some(held) = self.files.get(&path) else {
                continue;
            };
            let moved = held.tests.iter().filter(|test| names.contains(&test.name));
            files.push(TestFile {
                tests: moved.cloned().collect(),
                path,
                loose: held.loose,
            });
        }
        self.clip();
        if let Some(run) = &mut self.run {
            run.log.clone_from(&self.log);
            if self.logged > self.log.len() {
                let kept = self
                    .kept
                    .as_ref()
                    .map(|dir| dir.0.join(OUTPUT).display().to_string());
                run.log = format!(
                    "[… the last {} of {} bytes (TEST_LOG {TEST_LOG}); the whole is in {} on the machine Yi runs on]\n{}",
                    self.log.len(),
                    self.logged,
                    kept.unwrap_or_default(),
                    self.log
                );
            }
        }
        AcpTestsChanged {
            rev: self.rev,
            files,
            run: self.run.clone(),
            ..AcpTestsChanged::default()
        }
    }

    /// The tests an ask names, and their names as a command takes them.
    pub(super) fn picked(&self, asked: &TestsOf) -> Vec<(String, Pick)> {
        let mut picks = Vec::new();
        for (path, file) in &self.files {
            let cased: HashSet<&str> = (file.tests.iter())
                .filter_map(|test| test.of.as_deref())
                .collect();
            for test in &file.tests {
                let is = match asked {
                    TestsOf::All => true,
                    TestsOf::File { path: file } => file == path,
                    TestsOf::One { path: file, name } => file == path && *name == test.name,
                    TestsOf::Failed => {
                        test.state == TestState::Failed && !cased.contains(&*test.name)
                    }
                };
                if is {
                    // A case of a file edited since may be there no more, and its test is.
                    let of = test.of.as_ref();
                    let of = of.filter(|_| test.old && matches!(asked, TestsOf::Failed));
                    let name = of.unwrap_or(&test.name);
                    let known = self.known.get(&(path.clone(), name.clone()));
                    let known = known.cloned().unwrap_or_default();
                    let at = if file.loose {
                        join(path, "")
                    } else {
                        path.clone()
                    };
                    let pick = Pick {
                        path: at,
                        name: name.clone(),
                        full: known.full,
                        package: known.package,
                    };
                    picks.push((path.clone(), pick));
                }
            }
        }
        picks
    }

    /// `picks` by the whole names their runner has said, a test with cases by each of them.
    pub(super) fn fulls(&self, picks: &[Pick]) -> Vec<Pick> {
        let full = |pick: &Pick| {
            let tests = self.files.get(&pick.path).into_iter();
            let own = tests
                .flat_map(|file| &file.tests)
                .filter(|test| test.name == pick.name || test.of.as_ref() == Some(&pick.name));
            let said = own.filter_map(|test| self.one(&pick.path, &test.name));
            let said: Vec<Pick> = said.filter(|pick| pick.full.is_some()).collect();
            if said.is_empty() {
                vec![pick.clone()]
            } else {
                said
            }
        };
        picks.iter().flat_map(full).collect()
    }

    /// Says which tests ran beside those asked for: vitest takes a file by a part of its name.
    pub(super) fn say_beside(&mut self) {
        const SAID: usize = 5;
        let beside = std::mem::take(&mut self.beside);
        let all = beside.len();
        let said = beside.into_iter().take(SAID).map(|((path, name), failed)| {
            let failed = if failed { " (failed)" } else { "" };
            format!("{name} in {path}{failed}")
        });
        let said = said.collect::<Vec<_>>().join(", ");
        let more = match all.saturating_sub(SAID) {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        let text = match all {
            0 => return,
            1 => format!("1 test ran that was not asked for, and its result is not kept: {said}."),
            _ => format!(
                "{all} tests ran that were not asked for, and their results are not kept: {said}{more}."
            ),
        };
        self.problem(TestProblem { text, at: None });
    }

    /// Takes note of a result of `at`, which the run is not of. One of a test over a case that was
    /// asked for, or under or beside one, comes with it.
    pub(super) fn beside(&mut self, at: &Placed, state: &TestState) {
        self.aside |= *state == TestState::Failed;
        let kin = |a: &str, b: &str| {
            a.strip_prefix(b)
                .is_some_and(|rest| rest.starts_with(['/', '[', ':']))
        };
        let own = &at.test.name;
        let mut named = self.named.0.get(&at.path).into_iter().flatten();
        let of = at.test.of.as_ref().unwrap_or(own);
        let mut kin = |name: &String| name == of || kin(name, of) || kin(own, name);
        if *state == TestState::Skipped || named.any(&mut kin) {
            return;
        }
        let failed = self
            .beside
            .entry((at.path.clone(), own.clone()))
            .or_default();
        *failed |= *state == TestState::Failed;
    }

    /// The one test `path` and `name` are of, as a command takes it.
    pub(super) fn one(&self, path: &str, name: &str) -> Option<Pick> {
        let of = TestsOf::One {
            path: path.to_owned(),
            name: name.to_owned(),
        };
        self.picked(&of).pop().map(|(_, pick)| pick)
    }

    /// The program the test was built into and its name there; its first case's, where it has them.
    pub(super) fn built(&self, path: &str, name: &str) -> Option<(String, String)> {
        let tests = self.files.get(path)?.tests.iter();
        let mut named = tests.filter(|test| test.name == name || test.of.as_deref() == Some(name));
        named.find_map(|test| {
            let known = self.known.get(&(path.to_owned(), test.name.clone()))?;
            Some((known.program.clone()?, known.full.clone()?))
        })
    }

    /// Forgets the programs of an earlier build, which this one may leave a test out of.
    pub(super) fn unbuilt(&mut self) {
        self.known
            .values_mut()
            .for_each(|known| known.program = None);
    }

    /// Puts what a runner said of a test in its row. Of two results of one run the worst stays,
    /// unless one is the last word. False for a test its runner passed over, which is no result.
    pub(super) fn put(
        &mut self,
        at: Placed,
        state: Option<TestState>,
        done: Option<Done>,
        run: u64,
    ) -> bool {
        let named = !self.runs_whole(&at.path);
        let key = (at.path.clone(), at.test.name.clone());
        let file = self
            .files
            .entry(at.path.clone())
            .or_insert_with(|| TestFile {
                path: at.path.clone(),
                loose: at.loose,
                tests: Vec::new(),
            });
        let held = file.tests.iter().find(|test| test.name == at.test.name);
        let known = self.known.entry(key.clone()).or_default();
        let texts = self.texts.get(&run);
        known.text = texts.and_then(|texts| texts.get(&key.0)).copied();
        if at.known.full.is_some() {
            (known.full, known.package) = (at.known.full, at.known.package);
            known.program = at.known.program;
        }
        let mut test = held.cloned().unwrap_or(at.test);
        let Some(state) = state else {
            if held.is_none() {
                file.put(test);
                self.moved.add(key.0, key.1);
            }
            return true;
        };
        // Asked for by name, it stands as it stood: vitest says "skipped" of all a name missed.
        if state == TestState::Skipped && named && self.before.contains_key(&key) {
            if test.run == run && test.state == TestState::Running {
                test.state = TestState::Queued;
                file.put(test);
                self.moved.add(key.0.clone(), key.1.clone());
            }
            self.skipped.add(key.0, key.1);
            return false;
        }
        // One not asked for is not begun: nextest names the ignored tests beside a picked one.
        let begins = state == TestState::Running;
        if begins && (test.run != run || test.state != TestState::Queued) {
            return true;
        }
        let last = done.as_ref().is_some_and(|done| done.last);
        let held = test.run == run && test.state.finished();
        if held && !last && state < test.state {
            return true;
        }
        (test.state, test.run) = (state.clone(), run);
        (test.old, test.missed) = (false, false);
        if let Some(done) = done {
            if !held || last {
                (test.message, test.output) = (None, None);
            }
            test.ms = done.ms.or(test.ms);
            test.message = done.message.map(|text| short(&text)).or(test.message);
            test.output = done.output.or(test.output);
        }
        if state == TestState::Failed {
            test.at = failed_at(&self.root, &self.units, &at.path, &test);
        }
        let of = test.of.clone();
        file.put(test);
        self.moved.add(key.0, key.1);
        if let Some(of) = of
            && let Some(parent) = file.tests.iter().find(|test| test.name == of)
        {
            let next = if state == TestState::Failed {
                state
            } else {
                TestState::Running
            };
            if parent.run != run || !parent.state.finished() {
                let parent = Test {
                    state: next,
                    run,
                    ..parent.clone()
                };
                self.moved.add(at.path, of);
                file.put(parent);
            }
        }
        true
    }

    /// The file at `path` skipped itself, so no word of its tests is no sign that they are gone.
    pub(super) fn skips(&mut self, path: &str) {
        let tests = self
            .files
            .get(path)
            .into_iter()
            .flat_map(|file| &file.tests);
        for test in tests {
            self.skipped.add(path.to_owned(), test.name.clone());
        }
    }

    pub(super) fn said(&self) -> (usize, usize) {
        let problems = self.run.as_ref().map_or(0, |run| run.problems.len());
        (self.results, problems)
    }

    /// A runner is over. `clean` is whether it says that all went well, none where it wrote no
    /// report, and `closed` whether it came to its own end.
    pub(super) fn over(
        &mut self,
        places: &Places,
        code: &str,
        clean: Option<bool>,
        closed: bool,
        before: (usize, usize),
    ) {
        let Some(run) = &self.run else {
            return;
        };
        let runner = places.unit.kind.name();
        let ended = format!("{runner} ended with {code}");
        let (id, lists) = (run.id, run.state == RunState::Listing);
        let (answered, quiet) = (self.results > before.0, run.problems.len() == before.1);
        // Why a file that did not load gave no result is said already.
        let broken = run.problems.iter().flat_map(|problem| &problem.at);
        let mut broken: HashSet<String> = broken.map(|at| at.path.clone()).collect();
        broken.extend(std::mem::take(&mut self.unbegun));
        let loose = self.files.values().filter(|file| file.loose);
        let loose = loose.filter(|file| {
            let pick = || self.one(&file.path, &file.tests.first()?.name);
            pick().is_some_and(|pick| places.unit.owns(&pick))
        });
        let loose: HashSet<String> = loose.map(|file| file.path.clone()).collect();
        let strange = std::mem::take(&mut self.strange);
        let own = |path: &String| loose.contains(path) || strange.contains(path);
        let mut files: Vec<&mut TestFile> = (self.files.values_mut())
            .filter(|file| places.holds(&file.path) || own(&file.path))
            .filter(|file| places.asks(&file.path))
            .collect();
        let has = |files: &[&mut TestFile], state: TestState| {
            files.iter().any(|file| {
                let cased = file.cased();
                let is = |test: &Test| test.run == id && test.state == state;
                let own = |test: &&Test| is(test) && !cased.contains(test.name.as_str());
                file.tests.iter().any(|test| own(&test))
            })
        };
        let failed = has(&files, TestState::Failed) | std::mem::take(&mut self.aside);
        let died = has(&files, TestState::Running)
            || clean.is_none_or(|clean| !clean && !failed && broken.is_empty());
        let closed = closed && !died;
        let kept = !closed | std::mem::take(&mut self.part);
        // Those of a file run whole, and those asked for by name.
        let (mut left, mut missed) = (0_usize, 0_usize);
        for file in &mut files {
            let whole = self.whole.as_ref().is_none_or(|of| of.contains(&file.path));
            // A test of Go's goes through its cases itself, and may stop at one that failed.
            let go = places.unit.kind == Kind::Go;
            let done = file.tests.iter().filter(|test| {
                let failed = go && test.state == TestState::Failed;
                test.run == id && test.state.finished() && !failed
            });
            let of = |test: &Test| test.of.clone().filter(|_| !go);
            let done = done.flat_map(|test| of(test).into_iter().chain([test.name.clone()]));
            let done: HashSet<String> = done.collect();
            let held = file.tests.len();
            // No result alone says nothing: `-x` stops a run in the middle of a file, and `-m` leaves
            // tests out. One is gone where its file reads otherwise since its runner last named it.
            let edited = |test: &Test| {
                let known = self.known.get(&(file.path.clone(), test.name.clone()));
                let now = self.texts.get(&id).and_then(|texts| texts.get(&file.path));
                let then = known.and_then(|known| known.text.as_ref());
                then.zip(now).is_some_and(|(then, now)| then != now)
            };
            let skipped = |test: &Test| self.skipped.has(&file.path, &test.name);
            // A case of a test that has a result is of a parameter that is there no more.
            let gone = |test: &Test| {
                let all = |of: &String| whole || self.named.has(&file.path, of);
                let of = (test.of.as_ref()).is_some_and(|of| done.contains(of) && all(of));
                of && !skipped(test) && test.run == id && test.state.waits() && edited(test)
            };
            let answered = whole && closed && !broken.contains(&file.path);
            // Neither the reading nor a run of all there is names it.
            let read = |name: &String| {
                let known = self.known.get(&(file.path.clone(), name.clone()));
                known.is_some_and(|known| known.read)
            };
            let unknown = |test: &Test| {
                // Nor is there word of a case whose test, there still, has no result.
                let unrun = |of: &String| !done.contains(of) && read(of);
                let read = read(&test.name) || test.of.as_ref().is_some_and(unrun);
                let out = answered && !read && test.run == id && test.state.waits();
                out && !skipped(test) && (file.loose || edited(test))
            };
            file.tests
                .retain(|test| kept || !(gone(test) || unknown(test)));
            let cased: HashSet<String> = file.cased().into_iter().map(str::to_owned).collect();
            for test in &mut file.tests {
                let own = test.run == id && !cased.contains(&test.name);
                if !own || !test.state.waits() || broken.contains(&file.path) {
                    continue;
                }
                let count = if whole { &mut left } else { &mut missed };
                *count = count.saturating_add(1);
                if test.state == TestState::Running {
                    test.state = TestState::Failed;
                    test.message = Some(format!("{ended} while this test was running."));
                    self.moved.add(file.path.clone(), test.name.clone());
                }
            }
            self.dropped |= file.tests.len() < held;
        }
        let below = "What it printed is below.";
        let all = left.saturating_add(missed);
        let text = if closed && all > 0 {
            if let Some(run) = &mut self.run {
                run.left_out = run.left_out.saturating_add(left);
            }
            match missed {
                0 => return,
                1 => format!(
                    "1 test asked for was not run and stands as it did: {runner} skipped it or did not find it."
                ),
                _ => format!(
                    "{missed} tests asked for were not run and stand as they did: {runner} skipped them or did not find them."
                ),
            }
        } else {
            match (all, answered) {
                (_, false) if !quiet => return,
                (0, _) if clean == Some(true) || failed || !quiet || (lists && answered) => return,
                (_, false) => format!("{ended} and no result. {below}"),
                (0, true) => format!("{ended} and no test failed. {below}"),
                (1, true) => format!("1 test gave no result: {ended}"),
                (_, true) => format!("{all} tests gave no result: {ended}"),
            }
        };
        self.problem(TestProblem { text, at: None });
    }

    /// The run is over: a test it never came to stands as it stood before, of an earlier run where
    /// this one was of it, and one with cases as the worst of them.
    pub(super) fn settle(&mut self) {
        let run = self.run.as_ref().map_or(0, |run| run.id);
        let runs = (self.run.as_ref()).is_some_and(|run| run.state == RunState::Running);
        for (path, file) in &mut self.files {
            let cased: HashSet<String> = file.cased().into_iter().map(str::to_owned).collect();
            for test in &mut file.tests {
                // One with cases runs once a case of it has a result.
                let never = test.state == TestState::Queued
                    || (test.state == TestState::Running && !cased.contains(&test.name));
                if test.run != run || !never {
                    continue;
                }
                if let Some(held) = self.before.remove(&(path.clone(), test.name.clone())) {
                    *test = held;
                    self.moved.add(path.clone(), test.name.clone());
                }
            }
            let whole = runs && self.whole.as_ref().is_none_or(|of| of.contains(path));
            for test in &mut file.tests {
                let missed = test.state.finished() && test.run != run && !test.missed;
                if missed && (whole || self.named.holds(path, test)) {
                    (test.missed, test.old) = (true, true);
                    self.moved.add(path.clone(), test.name.clone());
                }
            }
            let mut worst: HashMap<String, TestState> = HashMap::new();
            let ends = |case: &&Test| case.state.finished() && !case.missed;
            for case in file.tests.iter().filter(ends) {
                if let Some(of) = case.of.clone() {
                    let held = worst.entry(of).or_default();
                    *held = case.state.clone().max(held.clone());
                }
            }
            for test in file.tests.iter_mut().filter(|test| test.run == run) {
                let own = Some(test.state.clone()).filter(TestState::finished);
                let cases = worst.remove(&test.name).unwrap_or_default();
                let state = own.unwrap_or_default().max(cases);
                if test.state != state {
                    test.state = state;
                    self.moved.add(path.clone(), test.name.clone());
                }
            }
        }
    }

    /// Lists a problem of the run once; false when it is there already or past the last listed.
    pub(super) fn problem(&mut self, mut problem: TestProblem) -> bool {
        let Some(run) = &mut self.run else {
            return false;
        };
        if run.problems.len() > TEST_PROBLEMS || run.problems.contains(&problem) {
            return false;
        }
        if run.problems.len() == TEST_PROBLEMS {
            problem = TestProblem {
                text: format!(
                    "[… the first {TEST_PROBLEMS} problems are listed (TEST_PROBLEMS {TEST_PROBLEMS}); run again once they are mended for the rest]"
                ),
                at: None,
            };
        }
        run.problems.push(problem);
        true
    }

    /// Takes one line for the log, `gone` bytes of it left out.
    pub(super) fn say(&mut self, line: &str, gone: usize) {
        let whole = line.len().saturating_add(gone).saturating_add(1);
        self.logged = self.logged.saturating_add(whole);
        self.log.push_str(line);
        self.log.push('\n');
        // Cut back only at twice the length, so a line does not move the whole of it.
        if self.log.len() > TEST_LOG.saturating_mul(2) {
            self.clip();
        }
    }

    pub(super) fn clip(&mut self) {
        let from = self.log.len().saturating_sub(TEST_LOG);
        let at = (from..self.log.len()).find(|at| self.log.is_char_boundary(*at));
        let tail = at.filter(|_| from > 0).and_then(|at| self.log.get(at..));
        if let Some(tail) = tail {
            self.log = tail
                .split_once('\n')
                .map_or(tail, |(_, rest)| rest)
                .to_owned();
        }
    }
}

pub(super) fn runner(unit: &Unit) -> TestRunner {
    TestRunner {
        name: unit.kind.name().to_owned(),
        dir: unit.dir.clone(),
        missing: unit.program.as_ref().err().cloned(),
    }
}

pub(super) fn short(text: &str) -> String {
    let mut kept: String = text.chars().take(TEST_MESSAGE).collect();
    if kept.len() < text.len() {
        let all = text.chars().count();
        kept.push_str(&format!("\n[… {TEST_MESSAGE} of {all} characters (TEST_MESSAGE {TEST_MESSAGE}); its output has the rest]"));
    }
    kept
}

/// The first line of the project the failure names, in the test's own file where one is.
pub(super) fn failed_at(root: &Path, units: &[Unit], path: &str, test: &Test) -> Option<TestPlace> {
    let text = test.output.as_deref()?;
    let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
    let mut first = None;
    for (at, _) in text.lines().flat_map(places) {
        let real = resolve(root, units, dir, &at.path);
        let Some(real) = real else { continue };
        let at = TestPlace {
            path: real,
            line: at.line,
        };
        if at.path == path {
            return Some(at);
        }
        first = first.or(Some(at));
    }
    first
}

/// Every `path:line` in a line of output.
pub(super) fn places(line: &str) -> impl Iterator<Item = (TestPlace, &str)> {
    let words = line.split([' ', '(', ')', '\t', '"', '\'']);
    words
        .filter(|word| word.contains(':'))
        .filter_map(read::place)
}

/// `named` as a path of the project's, by the root, by a runner's folder, or beside the test.
pub(super) fn resolve(root: &Path, units: &[Unit], beside: &str, named: &str) -> Option<String> {
    let own = |path: &str| {
        let is = !path
            .split('/')
            .any(|part| matches!(part, "node_modules" | ".venv" | "venv" | ".."));
        (is && root.join(path).is_file()).then(|| path.to_owned())
    };
    if Path::new(named).is_absolute() {
        return own(Path::new(named).strip_prefix(root).ok()?.to_str()?);
    }
    let named = named.trim_start_matches("./");
    let dirs = units.iter().map(|unit| unit.dir.as_str()).chain([beside]);
    own(named).or_else(|| dirs.into_iter().find_map(|dir| own(&join(dir, named))))
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::CommandExt as _;
    use std::sync::Arc;

    use super::super::scan::{self, Known, Placed};
    use super::{Book, Folder, TestState};

    /// Dies with a result lost that came between the reading of the files and the list made of it.
    #[test]
    fn a_file_a_runner_named_since_the_reading_is_kept() -> Result<(), Box<dyn std::error::Error>> {
        let (dir, mut book) = (Folder::new(&std::env::temp_dir())?, Book::new());
        let (root, path) = (dir.0.as_path(), "shop/tests.py");
        std::fs::create_dir(root.join("shop"))?;
        std::fs::write(root.join(path), "")?;
        let read = scan::scan(root, &scan::Held::new());
        book.take(root, &read, Vec::new());
        let at = Placed {
            loose: false,
            ..scan::loose(path.to_owned(), "test_total", Known::default())
        };
        assert!(book.put(at, Some(TestState::Failed), None, 1));
        book.take(root, &read, Vec::new());
        assert!(book.files.contains_key(path));
        std::fs::remove_file(root.join(path))?;
        book.take(root, &read, Vec::new());
        assert!(!book.files.contains_key(path));
        Ok(())
    }

    /// Dies with a press that comes as its chat closes started all the same, and nobody left to stop
    /// it.
    #[test]
    fn nothing_starts_once_the_chat_is_closed() -> Result<(), Box<dyn std::error::Error>> {
        let dir = Folder::new(&std::env::temp_dir())?;
        let root = dir.0.as_path();
        std::fs::create_dir_all(root.join(".venv/bin"))?;
        std::fs::write(root.join(".venv/bin/pytest"), "")?;
        std::fs::write(
            root.join("test_shop.py"),
            "def test_total(): ...
",
        )?;
        let owner = yi_tools::jobs::JobOwner::mint();
        let bench = super::super::of(owner, root, Arc::new(|_| ()), Arc::new(|_| Ok(())));
        super::super::retire(owner);
        let press = yi_types::testing::TestsAsk::Run(yi_types::testing::TestsOf::All);
        let refused = bench.ask(root, &press).err();
        assert_eq!(refused.as_deref(), Some("The chat was closed."));
        Ok(())
    }

    /// Dies with a contained command, in whatever folder, able to write the number of a program
    /// that Yi then ends.
    #[test]
    fn no_contained_command_writes_where_a_run_is_noted() {
        let home = std::path::Path::new("/home/user");
        for cwd in [home, &home.join("work"), &home.join(".yi/lanes/a")] {
            let session = home.join(".yi/sessions/a");
            let sandbox = yi_tools::Sandbox::for_workspace(cwd, home, Some(&session));
            let job = super::runs(home).join("7-1").join(super::JOB);
            assert!(sandbox.denies_write(&job), "{} in {cwd:?}", job.display());
        }
    }

    /// Dies with a program of somebody else's ended by the number a dead host's folder names, or
    /// with the runner that host left going on.
    #[test]
    fn only_the_program_a_dead_host_wrote_down_is_ended() -> Result<(), Box<dyn std::error::Error>>
    {
        let own = std::process::id();
        let home = Folder::new(&std::env::temp_dir())?;
        // No system gives a process so high a number.
        let dead = own.saturating_add(3_000_000_000);
        for (host, began, ends) in [
            (own, None, false),
            (dead, Some("Thu Jan  1 00:00:00 1970\n"), false),
            (dead, Some(""), false),
            (dead, None, true),
        ] {
            let dir = super::runs(&home.0).join(format!("{host}-77"));
            yi_tools::private_dir(&dir)?;
            let (wrote, job) = (dir.join("wrote"), dir.join(super::JOB));
            let script = format!(
                "p=$$; {{ echo $p; {}; }} > '{1}' && mv '{1}' '{2}'; exec sleep 60",
                yi_tools::BEGAN,
                wrote.display(),
                job.display()
            );
            let mut shell = yi_tools::keyless_command("sh");
            let mut shell = shell.args(["-c", &script]).process_group(0).spawn()?;
            while !job.exists() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            if let Some(began) = began {
                std::fs::write(&job, format!("{}\n{began}", shell.id()))?;
            }
            super::orphaned(&home.0, host);
            let ended = (0..50).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(10));
                shell.try_wait().is_ok_and(|status| status.is_some())
            });
            let _gone_already = shell.kill();
            shell.wait()?;
            assert_eq!(ended, ends, "host {host}, began {began:?}");
            assert!(!dir.exists(), "{} is still there", dir.display());
        }
        // What a host left that nobody saw end goes with the next run, and a live host's does not.
        let [gone, stays] = [dead, own].map(|of| super::runs(&home.0).join(format!("{of}-78")));
        std::fs::create_dir_all(&gone)?;
        std::fs::create_dir_all(&stays)?;
        let next = Folder::new(&home.0)?;
        assert!(!gone.exists() && stays.exists() && next.0.exists());
        Ok(())
    }
}
