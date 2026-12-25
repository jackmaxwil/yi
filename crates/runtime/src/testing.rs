//! `_yi/tests`: a session's tests, found by reading its files and run by their own runners as jobs
//! of the host, so every app on the session sees one list and one run.

mod book;
mod one;
mod read;
mod runners;
mod scan;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use yi_tools::jobs::{JobOwner, JobState, Outcome, registry, spawn_job};
use yi_types::testing::{
    AcpTestsChanged, RunState, TEST_DETAILS, Test, TestPlace, TestProblem, TestRun, TestState,
    TestsAsk, TestsOf, outline,
};

use book::{Book, Folder, Moved, OUTPUT, resolve};
pub use one::Launch;
use read::{Event, Reader};
use runners::{Kind, Marks, NAMED, Pick, Unit};
use scan::{Placed, Places, Scan, scan};

/// How often a run's output is read and the apps are told what moved in it.
const TICK: Duration = Duration::from_millis(200);
/// Bytes of one line of output read as one; a longer one is shown in pieces.
const LINE: usize = 16 << 20;
/// Bytes of output taken in before the apps are told, so a loud run is never held whole.
const PASS: usize = 4 << 20;

pub type Tell = Arc<dyn Fn(AcpTestsChanged) + Send + Sync>;
/// Starts the session's debugger on one test.
pub type Start = Arc<dyn Fn(Launch) -> Result<(), String> + Send + Sync>;

static BENCHES: Mutex<Option<HashMap<JobOwner, Arc<Bench>>>> = Mutex::new(None);

fn locked<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The tests of the session `owner`, which tells its apps through `tell`.
pub fn of(owner: JobOwner, home: &Path, tell: Tell, start: Start) -> Arc<Bench> {
    let mut benches = locked(&BENCHES);
    let bench = benches.get_or_insert_default().entry(owner);
    Arc::clone(bench.or_insert_with(|| {
        let home = home.to_path_buf();
        Arc::new(Bench {
            home,
            tell,
            start,
            book: Mutex::new(Book::new()),
        })
    }))
}

fn held(owner: JobOwner) -> Option<Arc<Bench>> {
    locked(&BENCHES).as_ref()?.get(&owner).cloned()
}

/// Whether a run is going that the end of its session would stop.
#[must_use]
pub fn live(owner: JobOwner) -> bool {
    held(owner).is_some_and(|bench| locked(&bench.book).stop.is_some())
}

/// The session is over: its run ends with it.
pub(crate) fn retire(owner: JobOwner) {
    let gone = locked(&BENCHES)
        .as_mut()
        .and_then(|benches| benches.remove(&owner));
    if let Some(stop) = gone.and_then(|bench| locked(&bench.book).stop.clone()) {
        stop.store(true, Ordering::SeqCst);
    }
}

pub struct Bench {
    home: PathBuf,
    tell: Tell,
    start: Start,
    book: Mutex<Book>,
}

/// One program to run, for one of the scan's units.
struct Step {
    unit: usize,
    /// Whose words its output is read as.
    reads: Kind,
    command: String,
}

/// What a press is for.
#[derive(Clone, Copy)]
enum Goal<'a> {
    List,
    Run(&'a TestsOf),
    /// The test of a file's path and its own name.
    Debug(&'a str, &'a str),
}

/// What an ask comes to: the programs, the tests they are of, and the runners not there.
struct Plan {
    steps: Vec<Step>,
    picked: Moved,
    problems: Vec<TestProblem>,
}

/// An ask under way: what its thread needs to carry it to the end.
struct Begun {
    rev: u64,
    scan: Scan,
    steps: Vec<Step>,
    dir: PathBuf,
    stop: Arc<AtomicBool>,
    at: Instant,
}

fn unknown(path: &str, name: &str) -> String {
    format!("{path} has no test named {name}. Save the file first if you just wrote it.")
}

/// Why the runner of `unit` cannot be started, where it is not there.
fn missing(unit: &Unit) -> Option<String> {
    let install = unit.program.as_ref().err()?;
    let place = match unit.dir.as_str() {
        "" => String::new(),
        dir => format!(" for {dir}"),
    };
    Some(format!(
        "{} is not installed{place}. To install it: {install}",
        unit.kind.name()
    ))
}

/// What there is to build before the one test `name` of `path` runs under the debugger.
fn plan_one(book: &Book, scan: &Scan, root: &Path, path: &str, name: &str) -> Result<Plan, String> {
    let pick = book.one(path, name).ok_or_else(|| unknown(path, name))?;
    let unit = scan.unit_of.get(path).copied();
    let unit = unit.and_then(|at| Some((at, scan.units.get(at)?)));
    let (at, unit) = unit.ok_or_else(|| format!("Nothing says which file {name} is in."))?;
    if let Some(why) = one::refused(unit.kind) {
        return Err(why.to_owned());
    }
    if let Some(why) = missing(unit) {
        return Err(why);
    }
    let cargo = matches!(unit.kind, Kind::Nextest | Kind::Cargo);
    let package = || Some(scan.marks(root).package(&pick.path)?.1);
    let package = cargo
        .then(|| pick.package.clone().or_else(package))
        .flatten();
    let step = |package: String| Step {
        unit: at,
        reads: Kind::Cargo,
        command: one::listed(&package),
    };
    Ok(Plan {
        steps: package.map(step).into_iter().collect(),
        picked: Moved::default(),
        problems: Vec::new(),
    })
}

fn plan(book: &Book, scan: &Scan, root: &Path, goal: Goal<'_>, dir: &Path) -> Result<Plan, String> {
    let of = match goal {
        Goal::List => None,
        Goal::Run(of) => Some(of),
        Goal::Debug(path, name) => return plan_one(book, scan, root, path, name),
    };
    let marks = scan.marks(root);
    let picks = of.map(|of| book.picked(of)).unwrap_or_default();
    let all = matches!(of, None | Some(TestsOf::All));
    if picks.is_empty() && !all {
        return Err(match of {
            Some(TestsOf::One { path, name }) => unknown(path, name),
            Some(TestsOf::File { path }) => format!("No tests found in {path}."),
            _ => "No test has failed.".to_owned(),
        });
    }
    let mut by_unit: BTreeMap<usize, Vec<Pick>> = BTreeMap::new();
    let mut names = Vec::new();
    for (path, pick) in picks {
        // A loose test is one its runner named: the unit whose package or folder it is in.
        let loose = || {
            scan.units
                .iter()
                .position(|unit| match (&pick.package, unit.kind) {
                    (Some(_), kind) => matches!(kind, Kind::Nextest | Kind::Cargo),
                    (None, kind) => kind == Kind::Go && pick.path.starts_with(&unit.dir),
                })
        };
        if let Some(unit) = scan.unit_of.get(&path).copied().or_else(loose) {
            names.push((path, pick.name.clone(), unit));
            by_unit.entry(unit).or_default().push(pick);
        }
    }
    if all {
        by_unit = (0..scan.units.len())
            .map(|unit| (unit, Vec::new()))
            .collect();
    }
    let (mut steps, mut problems, mut runs) = (Vec::new(), Vec::new(), BTreeSet::new());
    for (at, picks) in by_unit {
        let Some(unit) = scan.units.get(at) else {
            continue;
        };
        if let Some(text) = missing(unit) {
            problems.push(TestProblem { text, at: None });
            continue;
        }
        if picks.len() > NAMED {
            let text = format!(
                "[… {NAMED} names fit one command (NAMED {NAMED}), so the {} picked run with every test of their files; press one to run it alone]",
                picks.len()
            );
            problems.push(TestProblem { text, at: None });
        }
        let report = dir.join(format!("report-{at}"));
        let command = match of {
            Some(_) => runners::run(&marks, unit, Some(&picks), &report),
            None => runners::list(unit, &report),
        };
        if let Some(command) = command {
            runs.insert(at);
            steps.push(Step {
                unit: at,
                reads: unit.kind,
                command,
            });
        }
    }
    if steps.is_empty() {
        let why = problems.into_iter().map(|problem| problem.text).next();
        return Err(why.unwrap_or_else(|| match scan.units.is_empty() {
            true => "No tests found in this folder.".to_owned(),
            false => {
                "jest has no list of its own; the tests found in the files are shown.".to_owned()
            }
        }));
    }
    let mut picked = Moved::default();
    for (path, name, unit) in names {
        if runs.contains(&unit) {
            picked.add(path, name);
        }
    }
    Ok(Plan {
        steps,
        picked,
        problems,
    })
}

/// An answer with nothing in it but how far the notices are.
fn only(rev: u64) -> AcpTestsChanged {
    AcpTestsChanged {
        rev,
        ..AcpTestsChanged::default()
    }
}

impl Bench {
    /// Answers one ask. Blocks while the folder is read, never for a run, and for a test to debug
    /// until its debugger has it: the answer is what tells the app that asked to show that.
    pub fn ask(self: &Arc<Self>, root: &Path, ask: &TestsAsk) -> Result<AcpTestsChanged, String> {
        let root = root.canonicalize().map_err(|error| error.to_string())?;
        match ask {
            TestsAsk::Open => {
                let scan = scan(&root);
                let mut book = locked(&self.book);
                // A run's rows are of the files it began on.
                if !book.going() {
                    book.take(&root, &scan);
                }
                Ok(book.whole())
            }
            TestsAsk::Stop { run } => {
                let book = locked(&self.book);
                if book.run.as_ref().is_some_and(|going| going.id == *run)
                    && let Some(stop) = &book.stop
                {
                    stop.store(true, Ordering::SeqCst);
                }
                Ok(only(book.rev))
            }
            TestsAsk::List => self.go(root, Goal::List),
            TestsAsk::Run(of) => self.go(root, Goal::Run(of)),
            TestsAsk::Debug { path, name } => self.debug(&root, path, name),
        }
    }

    /// A run or a list, on a thread of its own.
    fn go(self: &Arc<Self>, root: PathBuf, goal: Goal<'_>) -> Result<AcpTestsChanged, String> {
        let begun = self.begin(&root, goal)?;
        let (bench, rev) = (Arc::clone(self), begun.rev);
        std::thread::spawn(move || {
            let whole = bench.drive(&root, &begun);
            bench.end(&begun, whole, None);
        });
        Ok(only(rev))
    }

    /// Builds the one test where it has to be built, and starts the debugger on it.
    fn debug(&self, root: &Path, path: &str, name: &str) -> Result<AcpTestsChanged, String> {
        let begun = self.begin(root, Goal::Debug(path, name))?;
        let whole = self.drive(root, &begun);
        let started = match whole {
            true => self.launch(root, &begun.scan, path, name),
            false => Err("Stopped before the debugger started.".to_owned()),
        };
        let started = started.and_then(|launch| (self.start)(launch));
        let why = started.as_ref().err().cloned();
        let why = why.unwrap_or_else(|| "The debugger has it".to_owned());
        self.end(&begun, whole, Some(why));
        started.map(|()| only(begun.rev))
    }

    fn launch(&self, root: &Path, scan: &Scan, path: &str, name: &str) -> Result<Launch, String> {
        let (pick, built, own, line) = {
            let book = locked(&self.book);
            let broke = |run: &TestRun| run.problems.iter().any(|problem| problem.at.is_some());
            if book.run.as_ref().is_some_and(broke) {
                return Err(format!("{name} did not build, so it was not started."));
            }
            let tests = book.files.get(path).map(|file| &file.tests);
            let test = tests.and_then(|tests| tests.iter().find(|test| test.name == name));
            let line = test.map_or(0, |test| test.line);
            let own = test.and_then(|test| test.of.clone());
            let own = own.unwrap_or_else(|| name.to_owned());
            (book.one(path, name), book.built(path, name), own, line)
        };
        let pick = pick.ok_or_else(|| unknown(path, name))?;
        let unit = scan.unit_of.get(path).and_then(|at| scan.units.get(*at));
        let unit = unit.ok_or_else(|| unknown(path, name))?;
        let text = scan::text(root, path).ok_or_else(|| format!("{path} could not be read."))?;
        let seen = outline(path, &text)
            .into_iter()
            .find(|test| test.name == own);
        // A test only its runner named is held where its file begins.
        let line = seen.map_or(line, |test| test.line).max(1);
        let line = one::body(path, &text, line);
        let line = u64::try_from(line).unwrap_or(u64::MAX);
        one::launch(&scan.marks(root), unit, &pick, built, line)
    }

    /// Takes the one run there is for `goal`, once every reason not to is out of the way.
    fn begin(&self, root: &Path, goal: Goal<'_>) -> Result<Begun, String> {
        const GOING: &str = "Tests are running. Stop them first.";
        if locked(&self.book).going() {
            return Err(GOING.to_owned());
        }
        let scan = scan(root);
        let dir = Folder::new()
            .map_err(|error| format!("the run's folder could not be made: {error}"))?;
        let mut book = locked(&self.book);
        if book.going() {
            return Err(GOING.to_owned());
        }
        book.take(root, &scan);
        book.unbuilt();
        let plan = plan(&book, &scan, root, goal, &dir.0)?;
        let id = book.run.as_ref().map_or(1, |run| run.id.saturating_add(1));
        for (path, file) in &mut book.files {
            let Some(names) = plan.picked.get(path) else {
                continue;
            };
            for test in file.tests.iter_mut() {
                if names.contains(&test.name) {
                    *test = Test {
                        name: std::mem::take(&mut test.name),
                        line: test.line,
                        of: test.of.take(),
                        state: TestState::Queued,
                        run: id,
                        ..Test::default()
                    };
                }
            }
        }
        book.moved = plan.picked;
        let at = dir.0.clone();
        book.kept = Some(dir);
        let stop = Arc::new(AtomicBool::new(false));
        book.stop = Some(Arc::clone(&stop));
        (book.detailed, book.results, book.logged) = (0, 0, 0);
        book.log.clear();
        book.run = Some(TestRun {
            id,
            what: match goal {
                Goal::List => "the list".to_owned(),
                Goal::Run(TestsOf::All) => "all tests".to_owned(),
                Goal::Run(TestsOf::Failed) => "failed tests".to_owned(),
                Goal::Run(TestsOf::File { path }) => path.clone(),
                Goal::Run(TestsOf::One { name, .. }) => name.clone(),
                Goal::Debug(_, name) => format!("debug {name}"),
            },
            state: match goal {
                Goal::Run(_) => RunState::Running,
                Goal::List | Goal::Debug(..) => RunState::Listing,
            },
            problems: plan.problems,
            unsaved: match goal {
                Goal::List => Vec::new(),
                _ => crate::draft::unsaved_under(&self.home, root),
            },
            ..TestRun::default()
        });
        let news = book.news();
        let rev = news.rev;
        // Told under the lock, as every notice is, so they leave in the order they are counted.
        (self.tell)(news);
        drop(book);
        Ok(Begun {
            rev,
            scan,
            steps: plan.steps,
            dir: at,
            stop,
            at: Instant::now(),
        })
    }

    /// Runs the steps one after another; false when a stop, or the end of the session, cut them.
    fn drive(&self, root: &Path, begun: &Begun) -> bool {
        let (scan, stop) = (&begun.scan, &begun.stop);
        let marks = scan.marks(root);
        for step in &begun.steps {
            let Some(unit) = scan.units.get(step.unit) else {
                continue;
            };
            let unit = Unit {
                kind: step.reads,
                ..unit.clone()
            };
            let places = Places::new(scan, &marks, step.unit, &unit);
            if !self.step(&marks, &places, step, begun) || stop.load(Ordering::SeqCst) {
                return false;
            }
        }
        !stop.load(Ordering::SeqCst)
    }

    /// The run is over; `whole` when every step of it ran, `why` in place of a run's own reason.
    fn end(&self, begun: &Begun, whole: bool, why: Option<String>) {
        let stopped = !whole;
        let mut book = locked(&self.book);
        book.settle();
        let results = book.results;
        if let Some(run) = &mut book.run {
            let lists = run.state == RunState::Listing;
            run.state = if stopped {
                RunState::Stopped
            } else {
                RunState::Done
            };
            run.ms = u64::try_from(begun.at.elapsed().as_millis()).unwrap_or(u64::MAX);
            let broke = run.problems.iter().any(|problem| problem.at.is_some());
            let own = || match (lists, broke) {
                (_, true) => "The tests did not build".to_owned(),
                (true, false) => "No runner gave a list".to_owned(),
                (false, false) => "No test ran".to_owned(),
            };
            run.why = (!stopped)
                .then(|| why.or_else(|| (results == 0).then(own)))
                .flatten();
        }
        book.stop = None;
        let news = book.news();
        (self.tell)(news);
    }

    /// One runner from its start to its end; false when something else ended it.
    fn step(&self, marks: &Marks<'_>, places: &Places, step: &Step, begun: &Begun) -> bool {
        let root = marks.root;
        let (dir, stop, begun) = (&begun.dir, &begun.stop, begun.at);
        let unit = &places.unit;
        let owner = |program: &str| marks.owner(&unit.dir, program);
        let output = dir.join(OUTPUT);
        if let Some(run) = &mut locked(&self.book).run {
            run.command.clone_from(&step.command);
        }
        let from = std::fs::metadata(&output).map_or(0, |meta| meta.len());
        // Into a file and not the job's own pipe, which keeps the last 30,000 bytes: a result
        // printed faster than it is read must not be lost.
        let command = format!(
            "export NO_COLOR=1 CARGO_TERM_COLOR=never PYTHONUNBUFFERED=1\n{{ {}; }} >> {} 2>&1",
            step.command,
            yi_tools::quoted(&output.to_string_lossy())
        );
        let flag = Arc::clone(stop);
        let cancelled: yi_tools::CancelFlag = Arc::new(move || flag.load(Ordering::SeqCst));
        let job = match spawn_job(&command, &root.join(&unit.dir), &cancelled, None, None) {
            Ok(job) => job,
            Err(why) => {
                self.problem(format!("{} did not start: {why}", unit.kind.name()));
                return true;
            }
        };
        let mut tail = Tail::new(output, from);
        let mut reader = Reader::new(unit.kind, unit.module.clone(), &owner);
        let said = |book: &Book| {
            (
                book.results,
                book.run.as_ref().map(|run| run.problems.len()),
            )
        };
        let before = said(&locked(&self.book));
        let mut behind = false;
        let ended = loop {
            if !behind {
                registry().wait_settled(Some(job), TICK);
            }
            // Asked before the read, so what was printed up to the end is read after it.
            let state = registry().report(job).map(|report| report.state);
            let mut events = Vec::new();
            let mut raw = Vec::new();
            let mut read = 0_usize;
            while read < PASS
                && let Some(line) = tail.line()
            {
                read = read.saturating_add(line.len()).saturating_add(1);
                let line = yi_tools::reduce::strip_ansi(&line);
                if !reader.line(&line, &mut events) {
                    raw.push(line);
                }
            }
            reader.partial(&tail.left(), &mut events);
            self.heard(root, places, events, &raw, begun);
            behind = read >= PASS;
            if !behind && state != Some(JobState::Running) {
                break state;
            }
        };
        let mut events = Vec::new();
        let rest = tail.left();
        if !rest.is_empty() && !reader.line(&rest, &mut events) {
            locked(&self.book).say(&rest);
        }
        reader.end(&mut events);
        let report = std::fs::read(dir.join(format!("report-{}", step.unit)));
        if let Ok(report) = report {
            events.extend(reader.report(&String::from_utf8_lossy(&report)));
        }
        self.heard(root, places, events, &[], begun);
        let _gone_with_the_session = registry().release(job);
        let code = match ended {
            Some(JobState::Settled(Outcome::Exited { code })) => code,
            _ => return false,
        };
        if said(&locked(&self.book)) == before && code != Some(0) {
            let code = code.map_or_else(
                || "no exit code".to_owned(),
                |code| format!("exit code {code}"),
            );
            self.problem(format!(
                "{} ended with {code} and no result. What it printed is below.",
                unit.kind.name()
            ));
        }
        true
    }

    fn problem(&self, text: String) {
        locked(&self.book).problem(TestProblem { text, at: None });
    }

    /// Takes what a runner said into the book and tells the apps, when anything was said.
    fn heard(
        &self,
        root: &Path,
        places: &Places,
        events: Vec<Event>,
        raw: &[String],
        begun: Instant,
    ) {
        if events.is_empty() && raw.is_empty() {
            return;
        }
        // Placed before the lock: a jest title is matched as a pattern over its file's tests.
        let placed: Vec<(Event, Option<Placed>)> = (events.into_iter())
            .map(|event| {
                let at = match &event {
                    Event::Found(name) | Event::Started(name) => Some(places.place(root, name)),
                    Event::Done(done) => Some(places.place(root, &done.name)),
                    Event::Problem(_) | Event::Said(_) => None,
                };
                (event, at)
            })
            .collect();
        let mut book = locked(&self.book);
        raw.iter().for_each(|line| book.say(line));
        let mut told = !raw.is_empty();
        let (id, lists) = book
            .run
            .as_ref()
            .map_or((0, false), |run| (run.id, run.state == RunState::Listing));
        for (event, at) in placed {
            match (event, at) {
                (Event::Found(_), Some(at)) if lists => {
                    book.results = book.results.saturating_add(1);
                    book.put(at, None, None, id);
                }
                (Event::Found(_) | Event::Started(_), Some(at)) => {
                    book.put(at, Some(TestState::Running), None, id);
                }
                (Event::Done(mut done), Some(at)) => {
                    book.results = book.results.saturating_add(1);
                    if done.output.is_some() {
                        book.detailed = book.detailed.saturating_add(1);
                        if book.detailed > TEST_DETAILS {
                            done.output = Some(format!(
                                "[… the first {TEST_DETAILS} failures of a run carry their output (TEST_DETAILS {TEST_DETAILS}); run this test alone for its own]"
                            ));
                        }
                    }
                    let state = done.state.clone();
                    book.put(at, Some(state), Some(done), id);
                }
                (Event::Said(line), _) => {
                    book.say(&line);
                    told = true;
                }
                (Event::Problem(mut problem), _) => {
                    problem.at = problem.at.and_then(|at| {
                        let path = resolve(root, std::slice::from_ref(&places.unit), "", &at.path)?;
                        Some(TestPlace { path, ..at })
                    });
                    told |= book.problem(problem);
                }
                _ => {}
            }
        }
        if !told && book.moved.is_empty() {
            return;
        }
        if let Some(run) = &mut book.run {
            run.ms = u64::try_from(begun.elapsed().as_millis()).unwrap_or(u64::MAX);
        }
        let news = book.news();
        (self.tell)(news);
    }
}

/// The lines a file grows by, read as they come.
struct Tail {
    path: PathBuf,
    file: Option<File>,
    from: u64,
    held: Vec<u8>,
    /// Bytes of `held` handed out already.
    read: usize,
}

impl Tail {
    fn new(path: PathBuf, from: u64) -> Self {
        Self {
            path,
            file: None,
            from,
            held: Vec::new(),
            read: 0,
        }
    }

    /// The next whole line, with no newline; reads on when none is held.
    fn line(&mut self) -> Option<String> {
        loop {
            let left = self.held.get(self.read..).unwrap_or_default();
            if let Some(end) = left.iter().position(|byte| *byte == b'\n') {
                let line = String::from_utf8_lossy(left.get(..end)?).into_owned();
                self.read = self.read.saturating_add(end).saturating_add(1);
                return Some(line.trim_end_matches('\r').to_owned());
            }
            if left.len() >= LINE {
                let line = String::from_utf8_lossy(left).into_owned();
                self.read = self.held.len();
                return Some(line);
            }
            if !self.more() {
                return None;
            }
        }
    }

    fn more(&mut self) -> bool {
        use std::io::{Seek, SeekFrom};
        self.held.drain(..self.read);
        self.read = 0;
        if self.file.is_none() {
            self.file = File::open(&self.path).ok();
            let sought = self
                .file
                .as_mut()
                .map(|file| file.seek(SeekFrom::Start(self.from)));
            if !matches!(sought, Some(Ok(_))) {
                self.file = None;
                return false;
            }
        }
        let Some(file) = &self.file else {
            return false;
        };
        let mut chunk = file.take(1 << 20);
        chunk.read_to_end(&mut self.held).is_ok_and(|read| read > 0)
    }

    /// The line being printed, not ended yet.
    fn left(&self) -> String {
        String::from_utf8_lossy(self.held.get(self.read..).unwrap_or_default()).into_owned()
    }
}
