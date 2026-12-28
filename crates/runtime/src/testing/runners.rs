//! What runs a project's tests: the runner and folder of each test file, read off the files that
//! are there, and the commands a person's press comes to. Nothing here starts a program.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::Value;
use yi_tools::quoted;

/// Tests named one by one in a command; past it their whole files or packages are run.
pub(super) const NAMED: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Kind {
    Nextest,
    Cargo,
    Pytest,
    Vitest,
    Jest,
    Go,
}

impl Kind {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Nextest => "cargo nextest",
            Self::Cargo => "cargo test",
            Self::Pytest => "pytest",
            Self::Vitest => "vitest",
            Self::Jest => "jest",
            Self::Go => "go test",
        }
    }

    /// What stands between a test and the names it is under, in the name the list gives it.
    pub(super) fn between(self) -> &'static str {
        match self {
            Self::Nextest | Self::Cargo | Self::Pytest => "::",
            Self::Vitest | Self::Jest => " > ",
            Self::Go => "/",
        }
    }
}

/// One runner in one folder under the session's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Unit {
    pub kind: Kind,
    pub dir: String,
    /// The words that start it, or the command that would install it.
    pub program: Result<Vec<String>, String>,
    /// Where the first of them is, for one that is on PATH and goes by its name in what is shown.
    pub found: Option<String>,
    /// Go's module path.
    pub module: String,
}

impl Unit {
    /// Whether it runs a test that is in no file the reading found.
    pub(super) fn owns(&self, loose: &Pick) -> bool {
        match (&loose.package, self.kind) {
            (Some(_), kind) => matches!(kind, Kind::Nextest | Kind::Cargo),
            (None, kind) => kind == Kind::Go && loose.path.starts_with(&self.dir),
        }
    }

    /// `command` as it is run: with the program that was found, where another of its name on PATH may
    /// be the project's own.
    pub(super) fn started(&self, command: &str) -> String {
        match (self.shell(), &self.found) {
            (Some(name), Some(found)) => command.replacen(&name, &quoted(found), 1),
            _ => command.to_owned(),
        }
    }

    /// How a shell starts it.
    fn shell(&self) -> Option<String> {
        let words = self.program.as_ref().ok()?.iter();
        let words: Vec<String> = words.map(|word| yi_types::debug::quoted(word)).collect();
        Some(words.join(" "))
    }
}

/// The files that say how a folder is tested, by their paths under the root.
pub(super) struct Marks<'a> {
    pub root: &'a Path,
    pub texts: BTreeMap<String, String>,
}

/// The names of files [`Marks`] is made of; those after the third are Python's.
pub(super) const MARKS: [&str; 8] = [
    "Cargo.toml",
    "go.mod",
    "package.json",
    "pyproject.toml",
    "pytest.ini",
    "setup.cfg",
    "setup.py",
    "tox.ini",
];

/// `dir` and every folder over it, down to the root's empty name.
fn over(path: &str) -> impl Iterator<Item = &str> {
    fn up(at: &str) -> Option<&str> {
        (!at.is_empty()).then(|| at.rsplit_once('/').map_or("", |(dir, _)| dir))
    }
    std::iter::successors(Some(up(path).unwrap_or_default()), |at| up(at))
}

pub(super) fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        [dir, "/", name].concat()
    }
}

/// `path` as it reads from `dir`.
pub(super) fn under<'a>(dir: &str, path: &'a str) -> &'a str {
    let rest = path.strip_prefix(dir).filter(|_| !dir.is_empty());
    rest.and_then(|rest| rest.strip_prefix('/')).unwrap_or(path)
}

impl Marks<'_> {
    fn text(&self, dir: &str, name: &str) -> Option<&str> {
        self.texts.get(&join(dir, name)).map(String::as_str)
    }

    fn there(&self, dir: &str, name: &str) -> bool {
        self.root.join(dir).join(name).exists()
    }

    /// Where `program` is on PATH, past any the project holds, whole: a command that named it would
    /// start the first there is. With `alone`, only where that is the first.
    fn found(&self, program: &str, alone: bool) -> Option<String> {
        let found = yi_tools::host_path(program, self.root)?;
        (found.first || !alone).then(|| found.path.to_string_lossy().into_owned())
    }

    /// The package a Rust file is in: its folder and its name.
    pub(super) fn package(&self, path: &str) -> Option<(String, String)> {
        over(path).find_map(|dir| {
            let name = package_name(self.text(dir, "Cargo.toml")?)?;
            Some((dir.to_owned(), name))
        })
    }

    /// The program cargo builds of the file `path` alone, after its kind: `tests/x.rs` or
    /// `tests/x/main.rs`, the same under `src/bin`, or `src/main.rs`; none where the manifest names
    /// its own.
    fn binary(&self, path: &str) -> Option<(&'static str, String)> {
        let (dir, package) = self.package(path)?;
        let file = under(&dir, path);
        let (kind, over) = match file.starts_with("tests/") {
            true => ("test", "tests/"),
            false => ("bin", "src/bin/"),
        };
        if (self.text(&dir, "Cargo.toml")?).contains(&["[[", kind, "]]"].concat()) {
            return None;
        }
        if file == "src/main.rs" {
            return Some((kind, package));
        }
        let own = file.strip_prefix(over)?;
        let name = match own.split_once('/') {
            None => own.strip_suffix(".rs"),
            Some((name, _)) => {
                let main = [over, name, "/main.rs"].concat();
                Some(name).filter(|_| self.there(&dir, &main))
            }
        };
        name.map(|name| (kind, name.to_owned()))
    }

    /// The package of `pick`. A doc test says its crate's name, in which each `-` is a `_`.
    fn package_of(&self, pick: &Pick) -> Option<String> {
        let named = |name: &String| self.named(name).unwrap_or_else(|| name.clone());
        let own = || Some(self.package(&pick.path)?.1);
        pick.package.as_ref().map(named).or_else(own)
    }

    /// The options that keep cargo to the packages of `picks`.
    fn packages(&self, picks: &[Pick]) -> String {
        let names: BTreeSet<String> = picks
            .iter()
            .filter_map(|pick| self.package_of(pick))
            .collect();
        let names = names.iter().map(|name| format!(" -p {}", quoted(name)));
        names.collect()
    }

    /// Those that keep `cargo test` to the programs of `picks`, none where a file does not say which.
    pub(super) fn programs(&self, picks: &[Pick]) -> Option<String> {
        let mut own = BTreeSet::new();
        for pick in picks {
            if let Some((kind, name)) = self.binary(&pick.path) {
                own.insert(format!(" --{kind} {}", quoted(&name)));
                continue;
            }
            let (dir, _) = self.package(&pick.path)?;
            if under(&dir, &pick.path).strip_prefix("src/")? != "lib.rs" {
                own.insert(" --bins".to_owned());
            }
            // Cargo refuses the word where there is no library.
            let named = self.text(&dir, "Cargo.toml")?.contains("[lib]");
            if named || self.there(&dir, "src/lib.rs") {
                own.insert(" --lib".to_owned());
            }
        }
        Some(own.into_iter().collect())
    }

    /// The packages of `picks` and their programs, all there are where none can be told.
    fn narrowed(&self, picks: &[Pick]) -> String {
        let programs = self.programs(picks);
        self.packages(picks) + &programs.unwrap_or_else(|| " --tests".to_owned())
    }

    /// The package whose crate is called `name`.
    fn named(&self, name: &str) -> Option<String> {
        let mut names = self.texts.values().filter_map(|text| package_name(text));
        names.find(|own| same_package(own, name))
    }

    /// The package `program` is built from: cargo names its first source in a `.d` file beside it.
    pub(super) fn owner(&self, dir: &str, program: &str) -> Option<String> {
        let notes = self.root.join(dir).join(program).with_extension("d");
        let notes = std::fs::read_to_string(notes).ok()?;
        // A space inside a name has a backslash before it, the next source has none.
        let (_, sources) = notes.lines().next()?.split_once(".d: ")?;
        let ends = |(at, _): &(usize, &str)| !sources.get(..*at).is_some_and(|s| s.ends_with('\\'));
        let end = sources.match_indices(' ').find(ends);
        let source = sources.get(..end.map_or(sources.len(), |(at, _)| at))?;
        Some(self.package(&join(dir, &source.replace("\\ ", " ")))?.1)
    }

    /// The runner of the test file `path`, none where nothing says how it is run.
    pub(super) fn unit(&self, path: &str) -> Option<Unit> {
        match path.rsplit_once('.')?.1 {
            "rs" => self.rust(path),
            "go" => self.go(path),
            "py" => Some(self.python(path)),
            _ => self.script(path),
        }
    }

    /// Whether the manifest in `dir` is a workspace's.
    fn workspace(&self, dir: &str) -> bool {
        let mut lines = self.text(dir, "Cargo.toml").unwrap_or_default().lines();
        lines.any(|line| line.trim() == "[workspace]")
    }

    /// The option by which cargo takes all there is in `dir`: without it only the package at the root
    /// of a workspace, and with it, in a package of one, those outside the chat's folder too.
    fn every(&self, dir: &str) -> &'static str {
        if self.workspace(dir) {
            " --workspace"
        } else {
            ""
        }
    }

    fn rust(&self, path: &str) -> Option<Unit> {
        let holds = |dir: &&str| self.text(dir, "Cargo.toml").is_some();
        let whole = over(path).find(|dir| self.workspace(dir));
        let dir = whole.or_else(|| over(path).find(holds))?;
        // Cargo looks for it itself.
        let nextest = self.found("cargo-nextest", true).is_some();
        let found = self.found("cargo", false);
        Some(Unit {
            kind: if nextest { Kind::Nextest } else { Kind::Cargo },
            dir: dir.to_owned(),
            program: match found {
                Some(_) => Ok(vec!["cargo".to_owned()]),
                None => Err("curl https://sh.rustup.rs -sSf | sh".to_owned()),
            },
            found,
            module: String::new(),
        })
    }

    fn go(&self, path: &str) -> Option<Unit> {
        let found = over(path).find_map(|dir| Some((dir, self.text(dir, "go.mod")?)));
        let (dir, text) = found?;
        let module = text
            .lines()
            .find_map(|line| line.trim().strip_prefix("module "));
        let found = self.found("go", false);
        Some(Unit {
            kind: Kind::Go,
            dir: dir.to_owned(),
            program: match found {
                Some(_) => Ok(vec!["go".to_owned()]),
                None => Err("install Go from https://go.dev/dl".to_owned()),
            },
            found,
            module: module.unwrap_or_default().trim().to_owned(),
        })
    }

    fn python(&self, path: &str) -> Unit {
        let [_, _, _, marks @ ..] = MARKS;
        let marked = |dir: &&str| marks.iter().any(|name| self.text(dir, name).is_some());
        let dir = over(path).find(marked).unwrap_or_default();
        // The project's own environment, in its folder or one over it. One over the session's folder
        // may be anyone's, and is of the project where it has pytest.
        let at = self.root.join(path);
        let own = at.ancestors().skip(1).flat_map(|dir| {
            let names = [".venv/bin", "venv/bin", ".venv/Scripts", "venv/Scripts"];
            names.map(|name| dir.join(name))
        });
        let has = |bin: &Path| bin.join("pytest").exists() || bin.join("pytest.exe").exists();
        let own = own
            .into_iter()
            .find(|bin| has(bin) || (bin.starts_with(self.root) && bin.is_dir()));
        // Then the one the person was in as they started Yi, which may be the project's under a name
        // of its own; what stands on PATH from the project without that is passed over.
        let active = || {
            let active = std::path::PathBuf::from(std::env::var_os("VIRTUAL_ENV")?);
            let mut bins = ["bin", "Scripts"].map(|bin| active.join(bin)).into_iter();
            bins.find(|bin| active.is_absolute() && has(bin))
        };
        let within = |bin: &Path| {
            let python = bin.join("python").to_string_lossy().into_owned();
            vec![python, "-m".to_owned(), "pytest".to_owned()]
        };
        let own = own.or_else(active);
        let found = own.is_none().then(|| self.found("pytest", false)).flatten();
        let program = match own {
            Some(bin) if has(&bin) => Ok(within(&bin)),
            Some(_) if self.there(dir, "uv.lock") => Err("uv add --dev pytest".to_owned()),
            Some(bin) => {
                let bin = bin.strip_prefix(self.root).unwrap_or(&bin);
                Err(format!("{}/python -m pip install pytest", bin.display()))
            }
            None => match found {
                Some(_) => Ok(vec!["pytest".to_owned()]),
                None if self.there(dir, "uv.lock") => Err("uv add --dev pytest".to_owned()),
                None => Err("python3 -m pip install pytest".to_owned()),
            },
        };
        Unit {
            kind: Kind::Pytest,
            dir: dir.to_owned(),
            program,
            found,
            module: String::new(),
        }
    }

    fn script(&self, path: &str) -> Option<Unit> {
        let named = |dir: &str| {
            let package: Value = serde_json::from_str(self.text(dir, "package.json")?).ok()?;
            let needs = |name: &str| {
                let lists = ["devDependencies", "dependencies"];
                lists.iter().any(|list| {
                    package
                        .get(list)
                        .is_some_and(|list| list.get(name).is_some())
                })
            };
            match (needs("vitest"), needs("jest")) {
                (true, _) => Some((dir.to_owned(), Kind::Vitest)),
                (_, true) => Some((dir.to_owned(), Kind::Jest)),
                _ => None,
            }
        };
        let (dir, kind) = over(path).find_map(named)?;
        // A workspace keeps one `node_modules` over its packages, over the session's folder too.
        let at = self.root.join(&dir);
        let bin = at
            .ancestors()
            .map(|dir| dir.join("node_modules/.bin").join(kind.name()));
        let program = bin.into_iter().find(|bin| bin.exists());
        let locks = [
            ("pnpm-lock.yaml", "pnpm install"),
            ("yarn.lock", "yarn"),
            ("bun.lock", "bun install"),
        ];
        let install = || {
            let locked =
                |(lock, _): &&(&str, &str)| over(&join(&dir, "x")).any(|dir| self.there(dir, lock));
            locks
                .iter()
                .find(locked)
                .map_or("npm install", |(_, install)| install)
        };
        Some(Unit {
            kind,
            program: program
                .map(|bin| vec![bin.to_string_lossy().into_owned()])
                .ok_or_else(|| install().to_owned()),
            dir,
            found: None,
            module: String::new(),
        })
    }
}

/// The `name` under `[package]`.
fn package_name(manifest: &str) -> Option<String> {
    let mut lines = manifest
        .lines()
        .skip_while(|line| line.trim() != "[package]")
        .skip(1);
    let name = lines
        .by_ref()
        .take_while(|line| !line.starts_with('['))
        .find_map(|line| {
            line.trim()
                .strip_prefix("name")?
                .trim_start()
                .strip_prefix('=')
        })?;
    Some(name.trim().trim_matches(['"', '\'']).to_owned())
}

/// A test as a command names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Pick {
    pub path: String,
    pub name: String,
    /// What its runner calls it and the package it says it is in, once it has said so.
    pub full: Option<String>,
    pub package: Option<String>,
}

impl Pick {
    /// Whether it is an example in a comment, which no command can name alone.
    pub(super) fn doc(&self) -> bool {
        self.package.is_some() && self.path.ends_with(" doc tests/")
    }
}

/// The modules a Rust file's tests stand in, and whether it is one of the package's own test
/// binaries, where the first of them may be the binary's name and not a module.
pub(super) fn modules(under_package: &str) -> (Vec<String>, bool) {
    let path = under_package.trim_end_matches(".rs");
    let mut parts: Vec<&str> = path.split('/').collect();
    let first = parts.first().copied().unwrap_or_default();
    let tests = first != "src";
    if parts.len() > 1 {
        parts.remove(0);
    }
    if parts.first() == Some(&"bin") {
        parts.drain(..parts.len().min(2));
    }
    if matches!(parts.last(), Some(&("lib" | "main" | "mod"))) {
        parts.pop();
    }
    (parts.into_iter().map(str::to_owned).collect(), tests)
}

pub(super) fn same_package(a: &str, b: &str) -> bool {
    a.replace('-', "_") == b.replace('-', "_")
}

fn escaped(text: &str) -> String {
    regex::escape(text)
}

/// The pattern that finds a Rust test, by its place in the files before its runner named it. One
/// name may be in more than one package and program.
fn rust_pattern(marks: &Marks<'_>, pick: &Pick) -> String {
    let within = |of: &str, name: Option<String>| {
        let name = name.map(|name| format!("{of}(={name}) & "));
        name.unwrap_or_default()
    };
    let package = within("package", marks.package_of(pick));
    let (kind, binary) = marks.binary(&pick.path).unzip();
    // The library has the name of the package's own program.
    let kind = match pick.path.ends_with("src/lib.rs") {
        true => "not kind(=bin) & ".to_owned(),
        false => within(
            "kind",
            kind.filter(|kind| *kind == "bin").map(str::to_owned),
        ),
    };
    let within = package + &within("binary", binary) + &kind;
    if let Some(full) = &pick.full {
        return format!("({within}test(={full}))");
    }
    let dir = marks
        .package(&pick.path)
        .map(|(dir, _)| dir)
        .unwrap_or_default();
    let (modules, tests) = modules(under(&dir, &pick.path));
    let modules: String = (modules.iter())
        .map(|module| match tests {
            true => format!("({}::)?", escaped(module)),
            false => format!("{}::", escaped(module)),
        })
        .collect();
    // A test with cases (`rstest`) is a module of them to its runner.
    format!(
        "({within}test(/^{modules}{}(::.*)?$/))",
        escaped(&pick.name)
    )
}

/// A title with `%i` or `$name` in it, as a pattern of what each case is called.
pub(super) fn template(title: &str) -> Option<String> {
    let mut pattern = String::new();
    let mut chars = title.chars().peekable();
    let mut any = false;
    while let Some(c) = chars.next() {
        let next = chars.peek().copied().unwrap_or(' ');
        let holds = (c == '%' && next.is_ascii_alphabetic())
            || (c == '$' && (next.is_alphabetic() || next == '{'));
        if !holds {
            pattern.push_str(&escaped(&c.to_string()));
            continue;
        }
        any = true;
        pattern.push_str(".*");
        if c == '%' {
            chars.next();
        } else if next == '{' {
            chars.by_ref().find(|c| *c == '}');
        } else {
            while chars
                .next_if(|c| c.is_alphanumeric() || matches!(c, '_' | '.'))
                .is_some()
            {}
        }
    }
    any.then_some(pattern)
}

/// A test's titles as the one text they are matched as. Between two of them jest and vitest put a
/// space, and vitest from 5.1 on ` > `.
pub(super) fn titled(name: &str) -> String {
    let titles = name.split(" > ");
    let titles = titles.map(|title| template(title).unwrap_or_else(|| escaped(title)));
    titles.collect::<Vec<_>>().join("( >)? ")
}

/// The command that runs `picks` in `unit`, or all of it for none, its report going to `report`.
/// With `whole` they are every test of their file. Doc tests come without any other.
pub(super) fn run(
    marks: &Marks<'_>,
    unit: &Unit,
    picks: &[Pick],
    whole: bool,
    report: &Path,
) -> Option<String> {
    let program = unit.shell()?;
    let report = quoted(&report.to_string_lossy());
    let named = picks.len() <= NAMED;
    // pytest runs nothing at all when one name is none it finds, so a file goes by its path.
    let whole = whole || !named;
    let list = |items: BTreeSet<String>| -> String {
        items
            .iter()
            .map(|item| format!(" {}", quoted(item)))
            .collect()
    };
    let file = |pick: &Pick| match under(&unit.dir, &pick.path) {
        // Else it is read as an option.
        path if path.starts_with('-') => ["./", path].concat(),
        path => path.to_owned(),
    };
    Some(match unit.kind {
        Kind::Nextest | Kind::Cargo => {
            let packages = match picks.is_empty() {
                true => marks.every(&unit.dir).to_owned(),
                false => marks.packages(picks),
            };
            if picks.first().is_some_and(Pick::doc) {
                return Some(format!(
                    "{program} test --doc --no-fail-fast --color never{packages}"
                ));
            }
            if unit.kind == Kind::Nextest {
                let patterns: Vec<String> =
                    picks.iter().map(|pick| rust_pattern(marks, pick)).collect();
                let filter = (!picks.is_empty() && named)
                    .then(|| format!(" -E {}", quoted(&patterns.join(" | "))));
                let filter = filter.unwrap_or_default();
                format!(
                    "NEXTEST_EXPERIMENTAL_LIBTEST_JSON=1 {program} nextest run --no-fail-fast --color never --status-level none --final-status-level none --failure-output never --message-format libtest-json-plus{packages}{filter}"
                )
            } else {
                // One its runner never named has no name to be found by, which is then said.
                let names = (picks.iter()).map(|pick| pick.full.as_ref().unwrap_or(&pick.name));
                let names = list(names.cloned().collect());
                let of = match picks.is_empty() || !named {
                    true => packages,
                    false => format!("{} -- --exact{names}", marks.narrowed(picks)),
                };
                format!("{program} test --no-fail-fast --color never{of}")
            }
        }
        Kind::Pytest => {
            let ids = picks.iter().map(|pick| match whole {
                true => file(pick),
                false => format!("{}::{}", file(pick), pick.name),
            });
            format!(
                "{program} --verbosity=1 --color=no --continue-on-collection-errors -o junit_family=xunit1 -o junit_logging=all -o junit_log_passing_tests=false --junitxml={report}{}",
                list(ids.collect())
            )
        }
        Kind::Vitest | Kind::Jest => {
            let files = list(picks.iter().map(file).collect());
            let titles: Vec<String> = picks.iter().map(|pick| titled(&pick.name)).collect();
            let filter = match picks.is_empty() || whole {
                true => String::new(),
                false => format!(" -t {}", quoted(&format!("^({})$", titles.join("|")))),
            };
            if unit.kind == Kind::Vitest {
                format!(
                    "{program} run --reporter=verbose --reporter=json --outputFile.json={report}{filter}{files}"
                )
            } else {
                let files = if files.is_empty() {
                    files
                } else {
                    format!(" --runTestsByPath{files}")
                };
                format!("{program} --json --outputFile={report}{filter}{files}")
            }
        }
        Kind::Go => {
            let folder = |pick: &Pick| {
                let path = file(pick);
                let dir = path.rsplit_once('/').map(|(dir, _)| dir.to_owned());
                dir.map_or_else(|| ".".to_owned(), |dir| format!("./{dir}"))
            };
            let folders = list(picks.iter().map(folder).collect());
            let part = |name: &str| format!("^({})$", escaped(name));
            let filter = match picks {
                [] => String::new(),
                _ if !named => String::new(),
                // `^(TestTable)$/^(two_words)$` is one case of it.
                [one] => one.name.split('/').map(part).collect::<Vec<_>>().join("/"),
                _ => {
                    let tests = picks
                        .iter()
                        .map(|pick| pick.name.split('/').next().unwrap_or_default());
                    let tests: BTreeSet<String> = tests.map(escaped).collect();
                    format!("^({})$", tests.into_iter().collect::<Vec<_>>().join("|"))
                }
            };
            let filter = if filter.is_empty() {
                filter
            } else {
                format!(" -run {}", quoted(&filter))
            };
            let folders = if folders.is_empty() {
                " ./...".to_owned()
            } else {
                folders
            };
            format!("{program} test -json{filter}{folders}")
        }
    })
}

/// The command that asks `cargo test` for the whole names of `picks`, where one has none yet: it
/// runs every test whose name holds the words it is given, but for one that is named whole.
pub(super) fn names(marks: &Marks<'_>, unit: &Unit, picks: &[Pick]) -> Option<String> {
    let unnamed = picks.iter().any(|pick| pick.full.is_none()) && picks.len() <= NAMED;
    let program = (unit.kind == Kind::Cargo && unnamed).then(|| unit.shell())??;
    let of = marks.narrowed(picks);
    Some(format!(
        "{program} test --color never{of} -- --list --format terse"
    ))
}

/// The command that runs the doc tests of `unit`, or `lists` them: nextest leaves them out, and
/// plain cargo does not.
pub(super) fn docs(marks: &Marks<'_>, unit: &Unit, lists: bool) -> Option<String> {
    let program = (unit.kind == Kind::Nextest).then(|| unit.shell())??;
    let every = marks.every(&unit.dir);
    let lists = if lists {
        " -- --list --format terse"
    } else {
        ""
    };
    Some(format!(
        "{program} test --doc --no-fail-fast --color never{every}{lists}"
    ))
}

/// What cargo says and ends with where no package has a library, and so none has a doc test.
pub(super) const NO_LIBRARY: &str = "error: no library targets found";

/// The command that asks `unit` for its own names, none for a runner that has none to give.
pub(super) fn list(marks: &Marks<'_>, unit: &Unit, report: &Path) -> Option<String> {
    let program = unit.shell()?;
    let every = marks.every(&unit.dir);
    Some(match unit.kind {
        Kind::Nextest => {
            format!("{program} nextest list --color never --message-format json{every}")
        }
        Kind::Cargo => format!("{program} test --color never{every} -- --list --format terse"),
        // Not `-q`: with one more in the project's settings a count stands in place of the names.
        Kind::Pytest => format!("{program} --collect-only --verbosity=-1 --color=no"),
        Kind::Vitest => format!(
            "{program} list --json={}",
            quoted(&report.to_string_lossy())
        ),
        Kind::Go => format!("{program} test -json -list . ./..."),
        Kind::Jest => return None,
    })
}
