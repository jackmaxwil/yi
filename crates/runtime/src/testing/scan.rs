//! A project's tests as its files say: which there are, who runs them, and which of them a
//! runner's own name for one means.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Read;
use std::ops::Range;
use std::path::Path;

use regex::Regex;
use yi_permission::{CatastrophicContext, ReadGate};
use yi_types::draft::MAX_DRAFT;
use yi_types::testing::{TESTS_LISTED, Test, TestFile, may_test, outline};

use super::read::{Name, Suite};
use super::runners::{
    Kind, MARKS, Marks, Pick, Unit, join, modules, same_package, template, under,
};

/// Files a folder is looked through for tests.
const FILES: usize = 100_000;

/// What is known of a listed test beside its row.
#[derive(Debug, Clone, Default)]
pub(super) struct Known {
    /// It was found by reading the file, so it goes when a later reading has it no more.
    pub read: bool,
    pub full: Option<String>,
    pub package: Option<String>,
    /// The program it was built into, once a build for the debugger named it.
    pub program: Option<String>,
    /// The text its file had as its runner last named it.
    pub text: Option<u64>,
}

/// The project as its files say it is.
pub(super) struct Scan {
    pub files: BTreeMap<String, TestFile>,
    pub marks: BTreeMap<String, String>,
    pub units: Vec<Unit>,
    pub unit_of: HashMap<String, usize>,
    /// What each file of tests says, by its hash.
    pub texts: HashMap<String, u64>,
    pub cut: Vec<String>,
}

/// What the lines of `text` say, however each of them ends: unsaved words are kept without `\r`.
pub(super) fn hash(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.lines().for_each(|line| line.hash(&mut hasher));
    hasher.finish()
}

/// A file under `root` as a reader may have it.
pub(super) fn text(root: &Path, path: &str) -> Option<String> {
    let gate = CatastrophicContext::detect(root);
    let mut bytes = Vec::new();
    let mut file = ReadGate::new(&gate).open(&root.join(path), &[]).ok()?;
    file.read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The files with rows, and the names of those of them with a result.
pub(super) type Held = BTreeMap<String, HashSet<String>>;

/// The tests under `root`, and the files `held`, in which a runner named tests, whatever is read in
/// them: their names, their size and their own words may say nothing of a test.
pub(super) fn scan(root: &Path, held: &Held) -> Scan {
    let gate = CatastrophicContext::detect(root);
    let gate = ReadGate::new(&gate);
    let paths = yi_tools::list_files(root, FILES);
    let mut cut = Vec::new();
    if paths.len() >= FILES {
        cut.push(format!("[… {FILES} files were looked through (FILES {FILES}); start a chat in a smaller folder for the rest]"));
    }
    let foreign = |path: &str| {
        let kept = [
            "node_modules",
            ".venv",
            "venv",
            "site-packages",
            "vendor",
            "target",
        ];
        path.split('/').any(|part| kept.contains(&part))
    };
    let (mut files, mut marks) = (BTreeMap::new(), BTreeMap::new());
    let mut texts = HashMap::new();
    let (mut listed, mut dropped, mut large) = (0_usize, 0_usize, 0_usize);
    let paths = (paths.into_iter()).filter(|path| !foreign(path) && !held.contains_key(path));
    // Before the others, which would take their places under the limit.
    for path in held.keys().cloned().chain(paths) {
        let finished = held.get(&path);
        let kept = finished.is_some();
        let name = path.rsplit('/').next().unwrap_or(&path);
        let mark = MARKS.contains(&name);
        if !mark && !kept && !may_test(&path) {
            continue;
        }
        let Ok(file) = gate.open(&root.join(&path), &[]) else {
            continue;
        };
        let size = file.metadata().map_or(0, |meta| meta.len());
        if !kept && size > u64::try_from(MAX_DRAFT).unwrap_or(u64::MAX) {
            large = large.saturating_add(1);
            continue;
        }
        let mut bytes = Vec::new();
        if (&file).read_to_end(&mut bytes).is_err() {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if mark {
            let rules = ["python_functions", "python_classes"];
            let rule = rules.iter().find(|rule| {
                let mut said = text
                    .lines()
                    .filter_map(|line| line.trim_start().strip_prefix(*rule));
                // Many projects write down the rule pytest has without one.
                let usual = |rule: &str| ["test", "test_*", "Test", "Test*"].contains(&rule);
                said.any(|rule| !usual(rule.trim_matches([' ', '=', '[', ']', '"', '\''])))
            });
            cut.extend(rule.map(|rule| {
                format!("[… {path} names tests by a rule of its own ({rule}), which is not read here; run pytest in a terminal for those not listed]")
            }));
            marks.insert(path, text);
            continue;
        }
        let (mut tests, mut names) = (Vec::new(), HashSet::new());
        for found in outline(&path, &text) {
            if !names.insert(found.name.clone()) {
                continue;
            }
            let finished = finished.is_some_and(|names| names.contains(&found.name));
            if listed >= TESTS_LISTED && !finished {
                dropped = dropped.saturating_add(1);
            } else {
                listed = listed.saturating_add(1);
                tests.push(Test {
                    name: found.name,
                    line: found.line,
                    ..Test::default()
                });
            }
        }
        if kept || !tests.is_empty() {
            texts.insert(path.clone(), hash(&text));
            files.insert(
                path.clone(),
                TestFile {
                    path,
                    loose: false,
                    tests,
                },
            );
        }
    }
    if dropped > 0 {
        cut.push(format!("[… {listed} of {} tests listed (TESTS_LISTED {TESTS_LISTED}); start a chat in a smaller folder for the rest]", listed.saturating_add(dropped)));
    }
    if large > 0 {
        cut.push(format!("[… {large} files over {MAX_DRAFT} bytes were not looked through (MAX_DRAFT); List asks the runners for the tests in them]"));
    }
    let mut scan = Scan {
        files,
        marks,
        units: Vec::new(),
        unit_of: HashMap::new(),
        texts,
        cut,
    };
    let marks = scan.marks(root);
    let (mut units, mut unit_of) = (Vec::new(), HashMap::new());
    // Files of one folder and kind have one runner, and asking costs a look along PATH.
    let mut asked: HashMap<(String, String), Option<usize>> = HashMap::new();
    for path in scan.files.keys() {
        let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir).to_owned();
        let kind = path
            .rsplit_once('.')
            .map_or("", |(_, kind)| kind)
            .to_owned();
        let at = *asked.entry((dir, kind)).or_insert_with(|| {
            let unit = marks.unit(path)?;
            let same = units.iter().position(|held| *held == unit);
            same.or_else(|| {
                units.push(unit);
                units.len().checked_sub(1)
            })
        });
        if let Some(at) = at {
            unit_of.insert(path.clone(), at);
        }
    }
    scan.files.retain(|path, _| unit_of.contains_key(path));
    (scan.units, scan.unit_of) = (units, unit_of);
    scan
}

impl Scan {
    pub(super) fn marks<'a>(&self, root: &'a Path) -> Marks<'a> {
        Marks {
            root,
            texts: self.marks.clone(),
        }
    }
}

/// Where the tests of one unit are in the files, looked up by the last of their names.
pub(super) struct Places {
    pub(super) unit: Unit,
    /// Which of the scan's units it is.
    pub(super) at: usize,
    packages: Vec<String>,
    places: Vec<Place>,
    by_name: HashMap<String, Vec<usize>>,
    by_path: HashMap<String, Range<usize>>,
    /// The rows the command is of, none for every one of the unit.
    only: Option<HashSet<String>>,
    /// It is of the doc tests alone.
    pub(super) docs: bool,
}

pub(super) struct Place {
    path: String,
    name: String,
    line: usize,
    /// For Rust: the modules over it, whether it is in a test binary, and its package.
    modules: Vec<String>,
    tests: bool,
    package: Option<String>,
    /// Its file under the package's folder.
    file: String,
    /// For a title with holes in it: what its cases are called.
    cases: OnceCell<Option<Regex>>,
}

/// A runner's test as the list has it.
pub(super) struct Placed {
    pub path: String,
    pub loose: bool,
    pub test: Test,
    pub known: Known,
}

impl Places {
    pub(super) fn new(
        scan: &Scan,
        marks: &Marks<'_>,
        at: usize,
        unit: &Unit,
        picks: &[Pick],
    ) -> Self {
        let paths = (picks.iter()).map(|pick| pick.path.trim_end_matches('/').to_owned());
        let only = (!picks.is_empty()).then(|| paths.collect());
        let mut places: Vec<Place> = Vec::new();
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_path = HashMap::new();
        let mut packages = BTreeSet::new();
        for (path, file) in &scan.files {
            if scan.unit_of.get(path) != Some(&at) {
                continue;
            }
            let rust = matches!(unit.kind, Kind::Nextest | Kind::Cargo);
            let package = rust.then(|| marks.package(path)).flatten();
            let under = package.as_ref().map_or("", |(dir, _)| under(dir, path));
            let (modules, tests) = modules(under);
            let package = package.map(|(_, name)| name);
            packages.extend(package.clone());
            let from = places.len();
            for test in &file.tests {
                let last = test
                    .name
                    .rsplit(unit.kind.between())
                    .next()
                    .unwrap_or(&test.name);
                let own = by_name.entry(last.to_owned()).or_default();
                own.push(places.len());
                places.push(Place {
                    path: path.clone(),
                    name: test.name.clone(),
                    line: test.line,
                    modules: modules.clone(),
                    tests,
                    package: package.clone(),
                    file: under.to_owned(),
                    cases: OnceCell::new(),
                });
            }
            by_path.insert(path.clone(), from..places.len());
        }
        Self {
            unit: unit.clone(),
            at,
            packages: packages.into_iter().collect(),
            places,
            by_name,
            by_path,
            only,
            docs: false,
        }
    }

    /// Whether the command is of tests at `path`. Nextest's own is of no doc test.
    pub(super) fn asks(&self, path: &str) -> bool {
        let only = self.only.as_ref();
        let kind = match path.ends_with(" doc tests") {
            true => self.unit.kind != Kind::Nextest,
            false => !self.docs,
        };
        kind && only.is_none_or(|only| only.contains(path))
    }

    /// The rows a program's tests are in, whether the reading found them or only their runner.
    pub(super) fn of(&self, root: &Path, suite: &Suite) -> BTreeSet<String> {
        let name = Name {
            suite: suite.clone(),
            name: String::new(),
        };
        let own = self.place(root, &name).into_iter().map(|at| at.path);
        let mut paths: BTreeSet<String> = own.collect();
        if let Suite::Binary {
            package, binary, ..
        } = suite
        {
            let same = |place: &&Place| {
                let own = place.package.as_deref().unwrap_or_default();
                let named = place.modules.first().unwrap_or(binary) == binary;
                package
                    .as_ref()
                    .is_none_or(|package| same_package(package, own))
                    && if place.tests {
                        named
                    } else {
                        same_package(binary, own)
                    }
            };
            paths.extend(
                self.places
                    .iter()
                    .filter(same)
                    .map(|place| place.path.clone()),
            );
        }
        paths
    }

    /// Whether the file `path` is one of the unit's.
    pub(super) fn holds(&self, path: &str) -> bool {
        self.by_path.contains_key(path)
    }

    fn named(&self, last: &str) -> impl Iterator<Item = &Place> {
        let own = self.by_name.get(last).into_iter().flatten();
        own.filter_map(|at| self.places.get(*at))
    }

    /// The test in the files that `full` names, by how many of its last names are the place's. More
    /// than one where a library and a program have it and `source`, where that began, is not said.
    pub(super) fn rust(&self, suite: &Suite, full: &str) -> Vec<&Place> {
        let Suite::Binary {
            package,
            binary,
            source,
            ..
        } = suite
        else {
            return Vec::new();
        };
        let names: Vec<&str> = full.split("::").collect();
        let held = self.named(names.last().unwrap_or(&full));
        let fits = held.filter_map(|place| {
            let own = place.package.as_deref().unwrap_or_default();
            if package
                .as_ref()
                .is_some_and(|package| !same_package(package, own))
            {
                return None;
            }
            let whole: Vec<&str> = (place.modules.iter().map(String::as_str))
                .chain(place.name.split("::"))
                .collect();
            let same = whole
                .iter()
                .rev()
                .zip(names.iter().rev())
                .take_while(|(a, b)| a == b);
            let same = same.count();
            if same < place.name.split("::").count() {
                return None;
            }
            // `tests/whole.rs` is the binary `whole`, whose own name no test of it carries.
            let own_binary =
                place.tests && place.modules.first().is_some_and(|name| name == binary);
            let missed = whole
                .len()
                .saturating_sub(same)
                .saturating_sub(usize::from(own_binary));
            // `src/bin/aa.rs` and `src/bin/aa/main.rs` are the program `aa`.
            let program = place.file.strip_prefix("src/bin/").map(|file| {
                let name = file.split('/').next().unwrap_or(file);
                same_package(name.trim_end_matches(".rs"), binary)
            });
            let in_tests = !same_package(binary, own);
            let fit = (
                program.unwrap_or(place.tests == in_tests),
                same,
                std::cmp::Reverse(missed),
                source.as_ref() == Some(&place.file),
            );
            Some((fit, place))
        });
        let fits: Vec<_> = fits.collect();
        let best = fits.iter().map(|(fit, _)| *fit).max();
        let fits = fits.into_iter().filter(|(fit, _)| Some(*fit) == best);
        fits.map(|(_, place)| place).collect()
    }

    /// The row of the test `name`; two where they share it and its runner does not say whose it is.
    pub(super) fn place(&self, root: &Path, name: &Name) -> Vec<Placed> {
        let between = self.unit.kind.between();
        let full = name.name.as_str();
        // The case `adds::case_1`, `test_each[2]` or `TestTable/small` is of the test before it.
        let bases = || {
            full.match_indices(['[', '/', ':'])
                .rev()
                .filter_map(|(at, _)| full.get(..at))
        };
        let (title, found, of) = match &name.suite {
            Suite::Binary {
                package,
                binary,
                program,
                ..
            } => {
                let find =
                    |full: &str| Some(self.rust(&name.suite, full)).filter(|all| !all.is_empty());
                let own = find(full);
                let case = own.is_none();
                let found = own.or_else(|| bases().find_map(find)).unwrap_or_default();
                let package = package.as_ref().map(|name| {
                    let known = self.packages.iter().find(|known| same_package(known, name));
                    known.unwrap_or(name).clone()
                });
                let title = match &package {
                    Some(package) if same_package(package, binary) => package.clone(),
                    Some(package) => format!("{package} {binary}"),
                    None => binary.clone(),
                };
                let known = Known {
                    full: Some(full.to_owned()),
                    package: (found.first())
                        .and_then(|place| place.package.clone())
                        .or(package),
                    program: program.clone(),
                    ..Known::default()
                };
                if found.is_empty() {
                    return vec![loose(title, full, known)];
                }
                let last = full.rsplit("::").next().unwrap_or(full);
                let at = |place: &Place| {
                    let case = case.then(|| [place.name.as_str(), "::", last].concat());
                    placed(place, case, known.clone())
                };
                return found.into_iter().map(at).collect();
            }
            Suite::File(file) => {
                // Where the runner is started, or a folder over it: pytest names a file by the
                // folder its settings are in.
                let from = root.join(&self.unit.dir);
                let there = |dir: &Path| {
                    let whole = dir.join(file);
                    let path = whole
                        .strip_prefix(root)
                        .ok()?
                        .to_string_lossy()
                        .into_owned();
                    (self.holds(&path) || whole.is_file()).then_some(path)
                };
                let path = from.ancestors().find_map(there);
                let path = path.unwrap_or_else(|| join(&self.unit.dir, file));
                let held = self.by_path.get(&path).cloned();
                let held = held.and_then(|held| self.places.get(held));
                let held = || held.into_iter().flatten();
                let own = held().find(|place| place.name == full);
                let of = own.is_none().then(|| {
                    let base = || held().find(|place| bases().any(|base| base == place.name));
                    let titled = || {
                        held().find(|place| {
                            let cases = place.cases.get_or_init(|| {
                                Regex::new(&format!("^{}$", template(&place.name)?)).ok()
                            });
                            cases.as_ref().is_some_and(|cases| cases.is_match(full))
                        })
                    };
                    if between == " > " { titled() } else { base() }
                });
                (path, own, of.flatten())
            }
            Suite::Dir(dir) => {
                let dir = join(&self.unit.dir, dir);
                let dir = dir.trim_end_matches('/').to_owned();
                let top = full.split('/').next().unwrap_or(full);
                let mut held = self.named(top);
                let there = held
                    .find(|place| place.path.rsplit_once('/').map_or("", |(dir, _)| dir) == dir);
                let own = top == full;
                (dir, there.filter(|_| own), there.filter(|_| !own))
            }
        };
        let known = Known::default();
        vec![match (found, of) {
            (Some(place), _) => placed(place, None, known),
            (None, Some(place)) => placed(place, Some(full.to_owned()), known),
            // A file the reading found no test in is still the file its runner names.
            (None, None) => Placed {
                loose: matches!(name.suite, Suite::Dir(_)),
                ..loose(title, full, known)
            },
        }]
    }
}

pub(super) fn placed(place: &Place, case: Option<String>, known: Known) -> Placed {
    let test = Test {
        of: case.is_some().then(|| place.name.clone()),
        name: case.unwrap_or_else(|| place.name.clone()),
        line: place.line,
        ..Test::default()
    };
    Placed {
        path: place.path.clone(),
        loose: false,
        test,
        known,
    }
}

pub(super) fn loose(title: String, full: &str, known: Known) -> Placed {
    let test = Test {
        name: full.to_owned(),
        ..Test::default()
    };
    Placed {
        path: title,
        loose: true,
        test,
        known,
    }
}
