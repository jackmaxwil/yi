//! `_yi/tests`: a session's tests, found by reading its files and run by their own runners as jobs
//! of the host, so every app on the session sees one list and one run.

mod book;
mod one;
mod read;
mod report;
mod runners;
mod scan;
mod tail;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use crate::draft::{Stamps, kept, stamps, unsaved_under};
use yi_tools::jobs::{JobOwner, JobState, Outcome, registry, spawn_job};
use yi_types::testing::{
    AcpTestsChanged, RunState, TEST_DETAILS, TestPlace, TestProblem, TestRun, TestState, TestsAsk,
    TestsOf, outline,
};

pub use book::orphaned;
use book::{Book, Folder, JOB, Moved, OUTPUT, resolve};
pub use one::Launch;
use read::{Event, Reader};
use runners::{Kind, Marks, NAMED, Pick, Unit};
use scan::{Placed, Places, Scan, scan};
use tail::Tail;

/// How often a run's output is read and the apps are told what moved in it.
const TICK: Duration = Duration::from_millis(200);
/// Bytes of output taken in before the apps are told, so a loud run is told of as it goes.
const PASS: usize = 4 << 20;
/// Bytes of output a run may print, all of it on the disk; one that prints more is stopped.
const PRINTED: u64 = 256 << 20;
/// Bytes one file of pytest's may hold: it keeps what a test prints in one the host cannot see. A
/// project's own tests write files of a GB or two, which this leaves alone.
const FILE: u64 = 4 << 30;
/// How often the files with results are looked at for an edit.
const EDITED: Duration = Duration::from_secs(2);

pub type Tell = Arc<dyn Fn(AcpTestsChanged) + Send + Sync>;
/// Starts the session's debugger on one test.
pub type Start = Arc<dyn Fn(Launch) -> Result<(), String> + Send + Sync>;

/// Set as the host ends. Held while a job starts, so that each is one the end stops or none.
static ENDING: Mutex<bool> = Mutex::new(false);
/// Where this host's runs have their folders, once there is a session that may start one.
static HOME: OnceLock<PathBuf> = OnceLock::new();
static BENCHES: Mutex<Option<HashMap<JobOwner, Arc<Bench>>>> = Mutex::new(None);

fn locked<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The tests of the session `owner`, which tells its apps through `tell`.
pub fn of(owner: JobOwner, home: &Path, tell: Tell, start: Start) -> Arc<Bench> {
    HOME.get_or_init(|| home.to_path_buf());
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

/// Whether `command` is a job of a run that is going.
pub(crate) fn runs(command: &str) -> bool {
    let benches: Vec<_> = (locked(&BENCHES).iter())
        .flat_map(|benches| benches.values().cloned())
        .collect();
    benches.iter().any(|bench| {
        let book = locked(&bench.book);
        let dir = book.kept.as_ref();
        dir.is_some_and(|dir| command.starts_with(&opening(&dir.0)))
    })
}

/// How the job of a run in `dir` begins: it says which process it is.
fn opening(dir: &Path) -> String {
    let pid = yi_tools::quoted(&dir.join(JOB).to_string_lossy());
    format!("p=$$\n{{ echo $p; {}; }} > {pid}\n", yi_tools::BEGAN)
}

/// The session is over: its run ends with it.
pub(crate) fn retire(owner: JobOwner) {
    let gone = locked(&BENCHES)
        .as_mut()
        .and_then(|benches| benches.remove(&owner));
    let Some(bench) = gone else { return };
    let mut book = locked(&bench.book);
    // A press may be between its scan and its start.
    book.over = true;
    if let Some(stop) = &book.stop {
        stop.store(true, Ordering::SeqCst);
    }
}

/// The host is ending: every run is stopped, and [`tidy`] follows once their jobs are over.
pub(crate) fn halt() {
    *locked(&ENDING) = true;
    let benches = locked(&BENCHES);
    for bench in benches.iter().flat_map(HashMap::values) {
        if let Some(stop) = &locked(&bench.book).stop {
            stop.store(true, Ordering::SeqCst);
        }
    }
}

/// Removes what the runs left on the disk, those of a session that is over too.
pub(crate) fn tidy() {
    if let Some(home) = HOME.get() {
        orphaned(home, std::process::id());
    }
}

pub struct Bench {
    home: PathBuf,
    tell: Tell,
    start: Start,
    book: Mutex<Book>,
}

/// One program to run, for one of the scan's units.
#[derive(Clone)]
struct Step {
    unit: usize,
    /// The tests its command names, none where that is of every one.
    picks: Vec<Pick>,
    /// Whose words its output is read as.
    reads: Kind,
    /// It asks only for the names of its tests, which a command of their own then runs.
    names: bool,
    /// It is of the doc tests, which the command before it left out.
    docs: bool,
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
    /// Files run whole; none is every file.
    whole: Option<BTreeSet<String>>,
    problems: Vec<TestProblem>,
}

/// An ask under way: what its thread needs to carry it to the end.
struct Begun {
    id: u64,
    rev: u64,
    scan: Scan,
    steps: Vec<Step>,
    dir: PathBuf,
    stop: Arc<AtomicBool>,
    at: Instant,
}

/// The line of a shell after which no file it or its programs write passes `bytes`.
fn capped(bytes: u64) -> String {
    // Incident: bash counts in 1,024 bytes and dash, the `sh` of a slim image, in 512.
    let unit = match yi_tools::jobs::interpreter() {
        "bash" => 1024,
        _ => 512,
    };
    format!("ulimit -f {}\n", bytes / unit)
}

fn report(dir: &Path, unit: usize) -> PathBuf {
    dir.join(format!("report-{unit}"))
}

fn unknown(path: &str, name: &str) -> String {
    format!("{path} has no test named {name}. Save the file first if you just wrote it.")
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
    if let Some(why) = book::runner(unit).wanting() {
        return Err(why);
    }
    let cargo = matches!(unit.kind, Kind::Nextest | Kind::Cargo);
    let package = || Some(scan.marks(root).package(&pick.path)?.1);
    let package = cargo
        .then(|| pick.package.clone().or_else(package))
        .flatten();
    let step = |package: String| Step {
        unit: at,
        picks: Vec::new(),
        reads: Kind::Cargo,
        names: false,
        docs: false,
        command: one::listed(&package),
    };
    Ok(Plan {
        steps: package.map(step).into_iter().collect(),
        picked: Moved::default(),
        whole: None,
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
    let file = matches!(of, Some(TestsOf::File { .. }));
    let mut whole = BTreeSet::new();
    if picks.is_empty() && !all {
        return Err(match of {
            Some(TestsOf::One { path, name }) => unknown(path, name),
            Some(TestsOf::File { path }) => format!("No tests found in {path}."),
            _ => "No test has failed.".to_owned(),
        });
    }
    let mut by_unit: BTreeMap<usize, Vec<(String, Pick)>> = BTreeMap::new();
    let mut names = Vec::new();
    for (path, pick) in picks {
        // A loose test is one its runner named: the unit whose package or folder it is in.
        let loose = || scan.units.iter().position(|unit| unit.owns(&pick));
        if let Some(unit) = scan.unit_of.get(&path).copied().or_else(loose) {
            names.push((path.clone(), pick.name.clone(), unit));
            by_unit.entry(unit).or_default().push((path, pick));
        }
    }
    if all {
        by_unit = (0..scan.units.len())
            .map(|unit| (unit, Vec::new()))
            .collect();
    }
    let (mut steps, mut problems, mut runs) = (Vec::new(), Vec::new(), BTreeSet::new());
    // No command names a doc test beside another.
    let apart = by_unit.into_iter().flat_map(|(at, picks)| {
        let (docs, rest): (Vec<_>, Vec<_>) = picks.into_iter().partition(|(_, pick)| pick.doc());
        let there = [all || !rest.is_empty(), !docs.is_empty()];
        let of = [(at, rest), (at, docs)].into_iter().zip(there);
        of.filter_map(|(of, there)| there.then_some(of))
    });
    for (at, picks) in apart {
        let Some(unit) = scan.units.get(at) else {
            continue;
        };
        if let Some(text) = book::runner(unit).wanting() {
            problems.push(TestProblem { text, at: None });
            continue;
        }
        let every = file || picks.len() > NAMED;
        let runs_whole = picks.iter().filter(|(_, pick)| every || pick.doc());
        whole.extend(runs_whole.map(|(path, _)| path.clone()));
        let picks: Vec<Pick> = picks.into_iter().map(|(_, pick)| pick).collect();
        if picks.len() > NAMED {
            let text = format!(
                "[… {NAMED} names fit one command (NAMED {NAMED}), so the {} picked run with every test of their files; press one to run it alone]",
                picks.len()
            );
            problems.push(TestProblem { text, at: None });
        }
        let report = report(dir, at);
        let picks = book.fulls(&picks);
        let alone = picks.first().is_some_and(Pick::doc);
        let few = !alone && (1..=NAMED).contains(&picks.len());
        if few && unit.kind == Kind::Cargo && marks.programs(&picks).is_none() {
            let text = "Every test program of the package is started: its files do not say which one has the test.";
            problems.push(TestProblem {
                text: text.to_owned(),
                at: None,
            });
        }
        let names = runners::names(&marks, unit, &picks);
        let asks = names.is_some();
        let command = match of {
            Some(_) => names.or_else(|| runners::run(&marks, unit, &picks, file, &report)),
            None => runners::list(&marks, unit, &report),
        };
        let docs = all
            .then(|| runners::docs(&marks, unit, of.is_none()))
            .flatten();
        if let Some(command) = command {
            runs.insert(at);
            steps.push(Step {
                unit: at,
                picks,
                reads: if alone { Kind::Cargo } else { unit.kind },
                names: asks,
                docs: alone,
                command,
            });
        }
        steps.extend(docs.map(|command| Step {
            unit: at,
            picks: Vec::new(),
            reads: Kind::Cargo,
            names: false,
            docs: true,
            command,
        }));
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
        whole: (!all).then_some(whole),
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
                let scan = self.scan(&root);
                let mut book = locked(&self.book);
                // A run's rows are of the files it began on.
                if !book.going() {
                    self.take(&mut book, &root, &scan);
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

    fn scan(&self, root: &Path) -> Scan {
        let held = locked(&self.book).held(root);
        scan(root, &held)
    }

    /// The words of a file that are not saved yet.
    fn unsaved(&self, root: &Path, path: &str) -> Option<u64> {
        kept(&self.home, &root.join(path)).map(|draft| scan::hash(&draft.text))
    }

    fn take(&self, book: &mut Book, root: &Path, scan: &Scan) {
        let drafts = book.finished().into_iter().filter_map(|path| {
            let text = self.unsaved(root, &path)?;
            Some((path, text))
        });
        let drafts: Vec<_> = drafts.collect();
        book.take(root, scan, drafts);
    }

    /// A run or a list, on a thread of its own.
    fn go(self: &Arc<Self>, root: PathBuf, goal: Goal<'_>) -> Result<AcpTestsChanged, String> {
        let begun = self.begin(&root, goal)?;
        let (bench, rev, id) = (Arc::clone(self), begun.rev, begun.id);
        std::thread::spawn(move || {
            let whole = bench.drive(&root, &begun);
            bench.end(&begun, whole, None);
            let bench = Arc::downgrade(&{ bench });
            let mut seen = HashMap::new();
            while let Some(bench) = bench.upgrade()
                && bench.look(&root, id, &mut seen)
            {
                drop(bench);
                std::thread::sleep(EDITED);
            }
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
        let scan = self.scan(root);
        let dir = Folder::new(&self.home)
            .map_err(|error| format!("the run's folder could not be made: {error}"))?;
        let mut book = locked(&self.book);
        if book.over {
            return Err("The chat was closed.".to_owned());
        }
        if book.going() {
            return Err(GOING.to_owned());
        }
        self.take(&mut book, root, &scan);
        book.unbuilt();
        let plan = plan(&book, &scan, root, goal, &dir.0)?;
        let id = book.run.as_ref().map_or(1, |run| run.id.saturating_add(1));
        book.ask(id, plan.picked, plan.whole, &scan);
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
                _ => unsaved_under(&self.home, root),
            },
            ..TestRun::default()
        });
        let news = book.news();
        let rev = news.rev;
        // Told under the lock, as every notice is, so they leave in the order they are counted.
        (self.tell)(news);
        drop(book);
        Ok(Begun {
            id,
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
            // What did not build before does not now, and that is said.
            if step.docs && locked(&self.book).unbuilt.contains(&step.unit) {
                continue;
            }
            let mut step = step.clone();
            loop {
                let mut places = Places::new(scan, &marks, step.unit, &unit, &step.picks);
                places.docs = step.docs;
                let Some(left) = self.step(&marks, &places, &step, begun) else {
                    return false;
                };
                let report = report(&begun.dir, step.unit);
                let again = (!left.is_empty())
                    .then(|| runners::run(&marks, &unit, &left, false, &report))
                    .flatten();
                let Some(command) = again else {
                    break;
                };
                (step.command, step.picks, step.names) = (command, left, false);
            }
        }
        !stop.load(Ordering::SeqCst)
    }

    /// The run is over; `whole` when every step of it ran, `why` in place of a run's own reason.
    fn end(&self, begun: &Begun, whole: bool, why: Option<String>) {
        let stopped = !whole;
        let mut book = locked(&self.book);
        book.settle();
        book.say_beside();
        let (results, unbuilt) = (book.results, !book.unbuilt.is_empty());
        if let Some(run) = &mut book.run {
            let lists = run.state == RunState::Listing;
            run.state = if stopped {
                RunState::Stopped
            } else {
                RunState::Done
            };
            run.ms = u64::try_from(begun.at.elapsed().as_millis()).unwrap_or(u64::MAX);
            let own = || match (lists, unbuilt) {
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
        // A row that is gone is told by a gap, over which an app asks for the whole list.
        if std::mem::take(&mut book.dropped) {
            book.rev = book.rev.saturating_add(2);
            (self.tell)(only(book.rev));
        }
    }

    /// Marks each result whose file says something else by now than when run `id` ended; false
    /// once that is no more the last run.
    fn look(&self, root: &Path, id: u64, seen: &mut HashMap<String, Stamps>) -> bool {
        let last = |book: &Book| !book.going() && book.run.as_ref().is_some_and(|run| run.id == id);
        let paths = {
            let book = locked(&self.book);
            if !last(&book) {
                return false;
            }
            book.finished()
        };
        let edited = |path: &String| stamps(&self.home, &root.join(path));
        let stamps: Vec<_> = paths
            .into_iter()
            .map(|path| (edited(&path), path))
            .collect();
        let moved = stamps
            .into_iter()
            .filter(|(at, path)| seen.insert(path.clone(), at.clone()).as_ref() != Some(at));
        let texts: HashMap<String, u64> = moved
            .map(|(_, path)| {
                let saved = || scan::text(root, &path).map(|text| scan::hash(&text));
                let text = self.unsaved(root, &path).or_else(saved);
                (path, text.unwrap_or(0))
            })
            .collect();
        let mut book = locked(&self.book);
        if !last(&book) {
            return false;
        }
        book.age(&texts);
        if !book.moved.is_empty() {
            let news = book.news();
            (self.tell)(news);
        }
        true
    }

    /// One runner from its start to its end, and the tests to run after all, where it ran none for
    /// one it does not know or was asked for their names; none when something else ended it.
    fn step(
        &self,
        marks: &Marks<'_>,
        places: &Places,
        step: &Step,
        begun: &Begun,
    ) -> Option<Vec<Pick>> {
        let root = marks.root;
        let (dir, stop, begun) = (&begun.dir, &begun.stop, begun.at);
        let unit = &places.unit;
        let owner = |program: &str| marks.owner(&unit.dir, program);
        let output = dir.join(OUTPUT);
        if let Some(run) = &mut locked(&self.book).run {
            run.command.clone_from(&step.command);
        }
        let printed = || std::fs::metadata(&output).map_or(0, |meta| meta.len());
        // Into a file and not the job's own pipe, which keeps the last 30,000 bytes: a result
        // printed faster than it is read must not be lost.
        let quoted = |path: &Path| yi_tools::quoted(&path.to_string_lossy());
        let command = format!(
            "{}{}export NO_COLOR=1 CARGO_TERM_COLOR=never PYTHONUNBUFFERED=1\n{{ {}; }} >> {} 2>&1",
            opening(dir),
            if unit.kind == Kind::Pytest {
                capped(FILE)
            } else {
                String::new()
            },
            unit.started(&step.command),
            quoted(&output)
        );
        let flag = Arc::clone(stop);
        let cancelled: yi_tools::CancelFlag = Arc::new(move || flag.load(Ordering::SeqCst));
        let mut tail = Tail::new(output.clone(), printed());
        let before = locked(&self.book).said();
        let job = {
            let ending = locked(&ENDING);
            if *ending {
                return None;
            }
            spawn_job(&command, &root.join(&unit.dir), &cancelled, None, None)
        };
        let job = match job {
            Ok(job) => job,
            Err(why) => {
                self.problem(format!("{} did not start: {why}", unit.kind.name()));
                return Some(Vec::new());
            }
        };
        let lists =
            (locked(&self.book).run.as_ref()).is_some_and(|run| run.state == RunState::Listing);
        let lists = lists || step.names;
        let mut reader = Reader::new(unit.kind, unit.module.clone(), &owner, lists);
        let (mut behind, mut none) = (false, false);
        let ended = loop {
            if !behind {
                registry().wait_settled(Some(job), TICK);
            }
            // Asked before the read, so what was printed up to the end is read after it.
            let state = registry().report(job).map(|report| report.state);
            if printed() > PRINTED {
                if !stop.swap(true, Ordering::SeqCst) {
                    let text = format!(
                        "[… the run was stopped at {PRINTED} bytes of output (PRINTED {PRINTED}); run {} in a terminal for the whole]",
                        unit.kind.name()
                    );
                    self.problem(text);
                }
                // It prints on until it is gone.
                let file = std::fs::File::options().write(true).open(&output);
                let _full_disk_or_not = file.and_then(|file| file.set_len(PRINTED));
            }
            let mut events = Vec::new();
            let mut raw = Vec::new();
            let mut read = 0_usize;
            while read < PASS
                && let Some((line, gone)) = tail.line()
            {
                read = read.saturating_add(line.len()).saturating_add(1);
                let line = yi_tools::reduce::strip_ansi(&line);
                if step.docs && step.picks.is_empty() && line.starts_with(runners::NO_LIBRARY) {
                    none = true;
                } else if !reader.line(&line, gone, &mut events) {
                    raw.push((line, gone));
                }
            }
            reader.partial(&tail.left(), &mut events);
            self.heard(root, places, lists, events, &raw, begun);
            behind = read >= PASS;
            // Of what a stopped run printed no more than this is read.
            if state != Some(JobState::Running) && (!behind || stop.load(Ordering::SeqCst)) {
                break state;
            }
        };
        // Its number may be another program's from here on.
        let _never_begun = std::fs::remove_file(dir.join(JOB));
        let gone_with_the_session = registry().release(job).ok();
        let capture = gone_with_the_session.and_then(|job| job.capture);
        if let Some(why) = capture.and_then(|capture| capture.kill_error) {
            self.problem(format!("A program of this run may still be running: {why}"));
        }
        let code = match ended {
            Some(JobState::Settled(Outcome::Exited { code })) if !stop.load(Ordering::SeqCst) => {
                code
            }
            _ => return None,
        };
        if none {
            // Those of a library that was there before are gone with it.
            locked(&self.book).over(places, "no library", Some(true), true, before);
            return Some(Vec::new());
        }
        // A build that failed: nextest has a code of its own for tests that did.
        if unit.kind == Kind::Nextest && code == Some(101) {
            locked(&self.book).unbuilt.insert(places.at);
        }
        let mut events = Vec::new();
        let rest = tail.left();
        if !rest.is_empty() && !reader.line(&rest, 0, &mut events) {
            locked(&self.book).say(&rest, 0);
        }
        reader.end(&mut events);
        let report = report(dir, step.unit);
        // What a test printed is in pytest's report too, which then ends at the limit as well.
        if unit.kind == Kind::Pytest
            && std::fs::metadata(&report).is_ok_and(|meta| meta.len() >= FILE)
        {
            self.problem(format!(
                "[… no file of a run may pass {FILE} bytes (FILE {FILE}), nor what a test prints while pytest keeps it; run pytest in a terminal for the whole]"
            ));
        }
        let report = report::read(unit.kind, &report, &root.join(&unit.dir));
        let wrote = report.is_some();
        events.extend(report.into_iter().flatten());
        self.heard(root, places, lists, events, &[], begun);
        if step.names && code == Some(0) {
            let mut book = locked(&self.book);
            // A name is no result.
            book.results = before.0;
            return Some(book.fulls(&step.picks));
        }
        // pytest ran nothing at all.
        if code == Some(4)
            && let Some(left) = locked(&self.book).left(&step.picks)
        {
            return Some(left);
        }
        // pytest writes its report when it is cut short too, and 5 is of a run with nothing to run.
        let whole = [Some(0), Some(1), Some(5)].contains(&code);
        let closed = wrote && reader.closed() && (unit.kind != Kind::Pytest || whole);
        let clean = wrote.then_some(code == Some(0) || (code == Some(5) && closed));
        let code = code.map_or_else(
            || "no exit code".to_owned(),
            |code| format!("exit code {code}"),
        );
        locked(&self.book).over(places, &code, clean, closed, before);
        Some(Vec::new())
    }

    fn problem(&self, text: String) {
        locked(&self.book).problem(TestProblem { text, at: None });
    }

    /// Takes what a runner said into the book and tells the apps, when anything was said. One that
    /// `lists` says names.
    fn heard(
        &self,
        root: &Path,
        places: &Places,
        lists: bool,
        events: Vec<Event>,
        raw: &[(String, usize)],
        begun: Instant,
    ) {
        if events.is_empty() && raw.is_empty() {
            return;
        }
        // Placed before the lock: a jest title is matched as a pattern over its file's tests.
        let placed: Vec<(Event, Vec<Placed>)> = (events.into_iter())
            .map(|event| {
                let at = match &event {
                    Event::Found(name) | Event::Started(name) | Event::Gone(name) => {
                        places.place(root, name)
                    }
                    Event::Done(done) => places.place(root, &done.name),
                    Event::Problem(_)
                    | Event::Unbegun(..)
                    | Event::Part
                    | Event::Skipped(_)
                    | Event::Said(_) => Vec::new(),
                };
                (event, at)
            })
            .collect();
        let mut book = locked(&self.book);
        raw.iter().for_each(|(line, gone)| book.say(line, *gone));
        let mut told = !raw.is_empty();
        let id = book.run.as_ref().map_or(0, |run| run.id);
        let placed = placed.into_iter().flat_map(|(mut event, mut at)| {
            let asked = |at: &Placed| book.asked(at) && places.asks(&at.path);
            if at.iter().any(asked) {
                at.retain(asked);
            }
            // Of two programs' tests with one name nobody says whose last try this is.
            if let Event::Done(done) = &mut event {
                done.last &= at.len() < 2;
            }
            let last = (event.clone(), at.pop());
            let others = at.into_iter().map(move |at| (event.clone(), Some(at)));
            others.chain([last]).collect::<Vec<_>>()
        });
        for (event, at) in placed.collect::<Vec<_>>() {
            let strange = |at: &&Placed| !at.loose && !places.holds(&at.path);
            if let Some(at) = at.as_ref().filter(strange) {
                book.strange.insert(at.path.clone());
            }
            match (event, at) {
                // A list says no result, whatever a program prints that is asked for one.
                (Event::Found(_) | Event::Done(_), Some(at)) if lists => {
                    book.results = book.results.saturating_add(1);
                    let _listed = book.put(at, None, None, id);
                }
                (Event::Found(_) | Event::Started(_), Some(at)) => {
                    let _begun = book.put(at, Some(TestState::Running), None, id);
                }
                (Event::Done(mut done), Some(at)) => {
                    if !book.asked(&at) || !places.asks(&at.path) {
                        book.beside(&at, &done.state);
                        continue;
                    }
                    if done.output.is_some() {
                        book.detailed = book.detailed.saturating_add(1);
                        if book.detailed > TEST_DETAILS {
                            done.output = Some(format!(
                                "[… the first {TEST_DETAILS} failures of a run carry their output (TEST_DETAILS {TEST_DETAILS}); run this test alone for its own]"
                            ));
                        }
                    }
                    let state = done.state.clone();
                    let result = book.put(at, Some(state), Some(done), id);
                    book.results = book.results.saturating_add(usize::from(result));
                }
                (Event::Gone(_), Some(at)) => book.gone.add(at.path, at.test.name),
                (Event::Part, _) => book.part = true,
                (Event::Skipped(path), _) => {
                    let unit = std::slice::from_ref(&places.unit);
                    if let Some(path) = resolve(root, unit, "", &path) {
                        book.skips(&path);
                    }
                }
                (Event::Unbegun(suite, said), _) if !lists => {
                    told |= book.unbegun(places.of(root, &suite), &suite, &said);
                }
                (Event::Said(line), _) => {
                    book.say(&line, 0);
                    told = true;
                }
                (Event::Problem(mut problem), _) => {
                    problem.at = problem.at.and_then(|at| {
                        let path = resolve(root, std::slice::from_ref(&places.unit), "", &at.path)?;
                        Some(TestPlace { path, ..at })
                    });
                    let compiles = [Kind::Nextest, Kind::Cargo, Kind::Go];
                    if problem.at.is_some() && compiles.contains(&places.unit.kind) {
                        book.unbuilt.insert(places.at);
                    }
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

#[cfg(test)]
mod tests {
    /// Dies with the limit counted in another unit than the shell's: a file of the project's own
    /// refused at half of it, or one with no end let on to twice as much.
    #[test]
    fn a_file_ends_at_its_limit_to_the_byte() -> Result<(), Box<dyn std::error::Error>> {
        const LIMIT: u64 = 1 << 20;
        let home = crate::scratch::Scratch::new("yi-tests-limit")?;
        let dir = super::Folder::new(&home)?;
        for asked in [LIMIT, LIMIT + 1, LIMIT * 3] {
            let script = format!("{}exec head -c {asked} /dev/zero", super::capped(LIMIT));
            let at = dir.0.join("held");
            let held = std::fs::File::create(&at)?;
            let mut shell = yi_tools::keyless_command(yi_tools::jobs::interpreter());
            let ended = shell.args(["-c", &script]).stdout(held).status()?;
            assert_eq!(ended.success(), asked == LIMIT, "{asked}");
            assert_eq!(std::fs::metadata(&at)?.len(), LIMIT, "{asked}");
        }
        Ok(())
    }
}
