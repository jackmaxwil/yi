//! What each runner prints, read as results. Every shape here is one a real runner wrote, kept
//! under `tests/fixtures/testing`; a line none of them wrote is left for the run's log.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::Value;
use yi_types::testing::{TEST_OUTPUT, TestPlace, TestProblem, TestState};

use super::runners::Kind;
use super::tail::Tail;

/// Where a runner says a test is, as far as it says.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Suite {
    /// A file, under the runner's folder or by its whole path.
    File(String),
    /// A folder of files, for Go's packages.
    Dir(String),
    /// A test binary, and the package it is built from where that is said.
    Binary {
        package: Option<String>,
        binary: String,
        /// The program itself, where that is said too.
        program: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Name {
    pub suite: Suite,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Done {
    pub name: Name,
    pub state: TestState,
    pub ms: Option<u64>,
    pub message: Option<String>,
    pub output: Option<String>,
    /// Stands whatever was read of the test before: a report's word, or a second try's.
    pub last: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Event {
    Found(Name),
    Started(Name),
    Done(Done),
    Problem(TestProblem),
    /// Words of the runner's that no result came of.
    Said(String),
}

/// Which of its suites a runner began, and has not said the end of.
#[derive(Default)]
struct Suites {
    open: HashSet<Suite>,
    ended: bool,
}

impl Suites {
    fn ends(&mut self, suite: &Suite) {
        self.ended |= self.open.remove(suite);
    }
}

pub(super) struct Reader<'a> {
    kind: Kind,
    /// The package a program of cargo's is built from, which `cargo test` does not print.
    owner: &'a dyn Fn(&str) -> Option<String>,
    /// Go's module path, which its package names begin with.
    module: String,
    /// The binary whose results follow, for `cargo test`.
    binary: Option<Suite>,
    /// The failure whose output follows, for `cargo test`.
    failing: Option<(Name, Printed)>,
    /// Failures of the binary whose output is still to come, for `cargo test`.
    broke: Vec<String>,
    /// No more results come, only what the failures printed.
    over: bool,
    /// What each Go test printed so far.
    printed: HashMap<(String, String), Printed>,
    /// A compiler's error, until the blank line that ends it.
    error: Option<(Option<TestPlace>, Printed)>,
    suites: Suites,
}

/// What a test printed. Its end is kept, so one that prints without end holds no more than that.
#[derive(Default)]
struct Printed {
    text: String,
    /// Bytes left out at its front.
    gone: usize,
}

impl Printed {
    fn push(&mut self, more: &str) {
        self.text.push_str(more);
        if self.text.len() > TEST_OUTPUT.saturating_mul(8) {
            let from = self
                .text
                .len()
                .saturating_sub(TEST_OUTPUT.saturating_mul(4));
            let at = (from..self.text.len()).find(|at| self.text.is_char_boundary(*at));
            let at = at.unwrap_or(self.text.len());
            self.gone = self.gone.saturating_add(at);
            self.text.drain(..at);
        }
    }

    fn ending(&self) -> String {
        ending(self.text.trim_end().trim_start_matches('\n'), self.gone)
    }
}

/// `text`, with `gone` bytes before it left out already, as no more than [`TEST_OUTPUT`] bytes of
/// its end, and a row saying so over a cut one.
fn ending(text: &str, gone: usize) -> String {
    let from = text.len().saturating_sub(TEST_OUTPUT);
    if from == 0 && gone == 0 {
        return text.to_owned();
    }
    let at = (from..text.len()).find(|at| text.is_char_boundary(*at));
    let kept = at.and_then(|at| text.get(at..)).unwrap_or_default();
    let kept = kept.split_once('\n').map_or(kept, |(_, rest)| rest);
    format!(
        "[… the last {} of {} bytes (TEST_OUTPUT {TEST_OUTPUT}); run this test alone in a terminal for the whole]\n{kept}",
        kept.len(),
        text.len().saturating_add(gone)
    )
}

/// `path:line` or `path:line:column` at the start of `text`, and what follows its colon.
pub(super) fn place(text: &str) -> Option<(TestPlace, &str)> {
    // A Windows drive or a URL's scheme is no line number, so the first number is looked for.
    let mut from = 0_usize;
    while let Some(at) = text.get(from..)?.find(':') {
        let at = from.checked_add(at)?;
        let rest = text.get(at.checked_add(1)?..)?;
        let digits = rest.split(|c: char| !c.is_ascii_digit()).next()?;
        if let Ok(line) = digits.parse::<usize>() {
            let path = text.get(..at)?.trim_start_matches("file://").to_owned();
            let after = rest.get(digits.len()..)?;
            let after = match after.strip_prefix(':') {
                Some(column) => column.trim_start_matches(|c: char| c.is_ascii_digit()),
                None => after,
            };
            let after = after.strip_prefix(':').unwrap_or(after);
            return (line > 0 && !path.is_empty())
                .then_some((TestPlace { path, line }, after.trim_start()));
        }
        from = at.checked_add(1)?;
    }
    None
}

fn millis(seconds: &Value) -> Option<u64> {
    let seconds = std::time::Duration::try_from_secs_f64(seconds.as_f64()?).ok()?;
    u64::try_from(seconds.as_millis()).ok()
}

/// What a Rust test said as it failed: the lines of its panic, or the error it returned.
fn rust_message(output: &str) -> Option<String> {
    let mut lines = output.lines();
    let panic = lines
        .by_ref()
        .any(|line| line.contains("' panicked at ") || line.contains(") panicked at "));
    if panic {
        let said = lines
            .take_while(|line| !line.starts_with("note: ") && !line.starts_with("stack backtrace"));
        return Some(said.collect::<Vec<_>>().join("\n").trim().to_owned());
    }
    let error = output
        .lines()
        .rev()
        .find(|line| line.starts_with("Error: "))?;
    Some(error.to_owned())
}

impl<'a> Reader<'a> {
    pub(super) fn new(
        kind: Kind,
        module: String,
        owner: &'a dyn Fn(&str) -> Option<String>,
    ) -> Self {
        Self {
            kind,
            owner,
            module,
            binary: None,
            failing: None,
            broke: Vec::new(),
            over: false,
            printed: HashMap::new(),
            error: None,
            suites: Suites::default(),
        }
    }

    /// Whether every suite it began came to its own end; the others say so by writing a report.
    pub(super) fn closed(&self) -> bool {
        match self.kind {
            Kind::Pytest | Kind::Vitest | Kind::Jest => true,
            Kind::Nextest | Kind::Cargo | Kind::Go => {
                self.suites.ended && self.suites.open.is_empty()
            }
        }
    }

    /// Reads one line, `gone` bytes of it left out; true when it is a result and not something to
    /// show as it is.
    pub(super) fn line(&mut self, line: &str, gone: usize, out: &mut Vec<Event>) -> bool {
        match self.kind {
            Kind::Nextest => {
                self.compiler(line, out);
                nextest(line, gone, &mut self.suites, out)
            }
            Kind::Cargo => {
                // Every test is built before the first runs, and may print a compiler's words.
                if self.binary.is_none() {
                    self.compiler(line, out);
                }
                self.cargo(line, out)
            }
            Kind::Go => self.go(line, gone, out),
            Kind::Pytest => {
                // What the failures printed follows, and may read as anything.
                let ends = [" FAILURES ", " ERRORS "];
                self.over |= line.starts_with("===") && ends.iter().any(|end| line.contains(end));
                !self.over && pytest(line, out)
            }
            Kind::Vitest => vitest(line, out),
            Kind::Jest => false,
        }
    }

    /// Reads a line still being printed: pytest names a test before it runs it.
    pub(super) fn partial(&self, line: &str, out: &mut Vec<Event>) {
        if self.kind == Kind::Pytest
            && !self.over
            && let Some((file, name)) = line.trim_end().split_once("::")
            && file.ends_with(".py")
        {
            out.push(Event::Started(Name {
                suite: Suite::File(file.to_owned()),
                name: name.to_owned(),
            }));
        }
    }

    /// The runner ended: what it was in the middle of saying is whole.
    pub(super) fn end(&mut self, out: &mut Vec<Event>) {
        self.compiler("", out);
        self.failed(out);
    }

    /// `error[E0425]: …`, its `--> path:line:column`, and its lines up to a blank one.
    fn compiler(&mut self, line: &str, out: &mut Vec<Event>) {
        if line.starts_with("error") && line.contains(": ") {
            self.compiler("", out);
            self.error = Some((None, Printed::default()));
            if let Some((_, text)) = &mut self.error {
                text.push(line);
            }
        } else if line.trim().is_empty() {
            if let Some((at @ Some(_), text)) = self.error.take() {
                out.push(Event::Problem(TestProblem {
                    text: text.ending(),
                    at,
                }));
            }
        } else if let Some((at, text)) = &mut self.error {
            if at.is_none()
                && let Some(arrow) = line.trim_start().strip_prefix("--> ")
            {
                *at = place(arrow).map(|(place, _)| place);
            }
            text.push("\n");
            text.push(line);
        }
    }

    fn cargo(&mut self, line: &str, out: &mut Vec<Event>) -> bool {
        let block = (line.strip_prefix("---- ")).and_then(|rest| rest.strip_suffix(" stdout ----"));
        let owed = block.and_then(|name| self.broke.iter().position(|broke| broke == name));
        if let Some((_, text)) = &mut self.failing {
            // What a test printed is its own, whatever it reads as.
            let ends = self.broke.is_empty() && line == "failures:";
            if owed.is_none() && !ends && !line.starts_with("test result: FAILED") {
                text.push("\n");
                text.push(line);
                return true;
            }
            self.failed(out);
            if ends {
                return true;
            }
        }
        let code = line.trim_start();
        if let Some((what, file)) = (code.strip_prefix("Running "))
            .and_then(|rest| rest.strip_suffix(')')?.split_once(" ("))
        {
            (self.over, self.broke) = (false, Vec::new());
            // `target/debug/deps/alpha_one-52c6abafa4f7dde8`
            let last = file.rsplit(['/', '\\']).next().unwrap_or(file);
            let binary = last.rsplit_once('-').map_or(last, |(name, _)| name);
            let library = what.starts_with("unittests src/lib.rs");
            self.binary = Some(Suite::Binary {
                package: (self.owner)(file).or_else(|| library.then(|| binary.to_owned())),
                binary: binary.to_owned(),
                program: Some(file.to_owned()),
            });
            return false;
        }
        if let Some(package) = code.strip_prefix("Doc-tests ") {
            (self.over, self.broke) = (false, Vec::new());
            self.binary = Some(Suite::Binary {
                package: Some(package.to_owned()),
                binary: "doc tests".to_owned(),
                program: None,
            });
            return false;
        }
        let Some(suite) = self.binary.clone() else {
            return false;
        };
        let named = |name: &str| Name {
            suite: suite.clone(),
            name: name.trim_end_matches(" - should panic").to_owned(),
        };
        if let Some(at) = owed {
            self.failing = Some((named(&self.broke.remove(at)), Printed::default()));
            return true;
        }
        // `running 6 tests`, which a program with a harness of its own does not say.
        let running = line.strip_prefix("running ");
        if running.is_some_and(|rest| rest.ends_with(" test") || rest.ends_with(" tests")) {
            self.suites.open.insert(suite.clone());
        } else if line.starts_with("test result: ") {
            self.suites.ends(&suite);
        }
        self.over |= line == "failures:" && !self.broke.is_empty();
        if self.over {
            return false;
        }
        if let Some(name) = line.strip_suffix(": test") {
            out.push(Event::Found(named(name)));
            return true;
        }
        let result = line
            .strip_prefix("test ")
            .and_then(|rest| rest.rsplit_once(" ... "));
        let Some((name, said)) = result else {
            return false;
        };
        let state = match said {
            "ok" => TestState::Passed,
            "FAILED" => TestState::Failed,
            said if said.starts_with("ignored") => TestState::Skipped,
            _ => return false,
        };
        let name = named(name);
        if state == TestState::Failed {
            self.broke.push(name.name.clone());
        }
        out.push(Event::Done(Done {
            name,
            state,
            ms: None,
            message: said.strip_prefix("ignored, ").map(str::to_owned),
            output: None,
            last: false,
        }));
        true
    }

    /// The failure being read is whole.
    fn failed(&mut self, out: &mut Vec<Event>) {
        if let Some((name, text)) = self.failing.take() {
            out.push(Event::Done(Done {
                name,
                state: TestState::Failed,
                ms: None,
                message: rust_message(&text.text),
                output: Some(text.ending()),
                last: false,
            }));
        }
    }

    fn go(&mut self, line: &str, gone: usize, out: &mut Vec<Event>) -> bool {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            // Before 1.24 a compile error is not in the JSON.
            return go_error(line, out);
        };
        let text = |key: &str| event.get(key).and_then(Value::as_str);
        let Some(action) = text("Action") else {
            return false;
        };
        let said = text("Output").unwrap_or_default();
        if action == "build-output" {
            go_error(said, out);
        }
        let package = text("Package").unwrap_or_default();
        let under = package
            .strip_prefix(self.module.as_str())
            .unwrap_or(package);
        let suite = Suite::Dir(under.trim_start_matches('/').to_owned());
        let whole = text("Test").is_none();
        // A package's `fail` says too that its program died; only one that ended prints `FAIL`.
        if matches!(action, "start" | "run") {
            self.suites.open.insert(suite.clone());
        } else if whole && (matches!(action, "pass" | "skip") || said == "FAIL\n") {
            self.suites.ends(&suite);
        }
        let Some(test) = text("Test") else {
            // A list is printed as its package's own output, a name to a line.
            let listed = |name: &str| {
                let kinds = ["Test", "Fuzz", "Example"];
                kinds.iter().any(|kind| name.starts_with(kind))
                    && !name.contains(char::is_whitespace)
            };
            if listed(said.trim_end()) {
                let name = said.trim_end().to_owned();
                out.push(Event::Found(Name { suite, name }));
                return true;
            }
            if matches!(action, "output" | "build-output") {
                out.push(Event::Said(said.trim_end().to_owned()));
            }
            return true;
        };
        let name = Name {
            suite,
            name: test.to_owned(),
        };
        let key = (package.to_owned(), test.to_owned());
        let state = match action {
            "run" => {
                out.push(Event::Started(name));
                return true;
            }
            "output" => {
                let marks = ["=== ", "--- PASS", "--- FAIL", "--- SKIP"];
                if !marks.iter().any(|mark| said.trim_start().starts_with(mark)) {
                    let printed = self.printed.entry(key).or_default();
                    printed.push(said);
                    printed.gone = printed.gone.saturating_add(gone);
                }
                return true;
            }
            "pass" => TestState::Passed,
            "skip" => TestState::Skipped,
            "fail" => TestState::Failed,
            _ => return true,
        };
        let printed = self.printed.remove(&key).unwrap_or_default();
        // `    calc_test.go:17: Add(1, 2) = 3, want 4`
        let at = (printed.text)
            .lines()
            .find(|line| line.starts_with("    ") && line.contains(".go:"));
        let message = at.and_then(|line| Some(place(line.trim())?.1.to_owned()));
        let panic = || {
            (printed.text.lines())
                .find(|line| line.starts_with("panic: "))
                .map(str::to_owned)
        };
        out.push(Event::Done(Done {
            name,
            ms: event.get("Elapsed").and_then(millis),
            message: message.or_else(panic),
            output: (state == TestState::Failed && !printed.text.is_empty())
                .then(|| printed.ending()),
            last: false,
            state,
        }));
        true
    }

    /// Reads the file a runner writes as it ends, which says more than the lines did and has the
    /// last word; none where it wrote none.
    pub(super) fn report(&self, path: &Path) -> Option<Vec<Event>> {
        let events = match self.kind {
            Kind::Pytest => junit(path.is_file().then(|| Tail::new(path.to_owned(), 0))?),
            Kind::Vitest | Kind::Jest => {
                script(&String::from_utf8_lossy(&std::fs::read(path).ok()?))
            }
            Kind::Nextest | Kind::Cargo | Kind::Go => return Some(Vec::new()),
        };
        Some(worst(events))
    }
}

/// Two tests of one name in a file are one row, and the worst of them speaks for it.
fn worst(events: Vec<Event>) -> Vec<Event> {
    let mut out: Vec<Event> = Vec::new();
    let mut held: HashMap<Name, usize> = HashMap::new();
    for event in events {
        if let Event::Done(done) = &event {
            let at = *held.entry(done.name.clone()).or_insert(out.len());
            if let Some(Event::Done(other)) = out.get_mut(at) {
                if other.state < done.state {
                    other.clone_from(done);
                }
                continue;
            }
        }
        out.push(event);
    }
    out
}

fn nextest(line: &str, gone: usize, suites: &mut Suites, out: &mut Vec<Event>) -> bool {
    if !line.starts_with('{') {
        return false;
    }
    let Ok(event) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    if let Some(suites) = event.get("rust-suites").and_then(Value::as_object) {
        for suite in suites.values() {
            let text = |key: &str| suite.get(key).and_then(Value::as_str).map(str::to_owned);
            let suite_of = Suite::Binary {
                package: text("package-name"),
                binary: text("binary-name").unwrap_or_default(),
                program: None,
            };
            let names = suite.get("testcases").and_then(Value::as_object);
            out.extend(
                names
                    .into_iter()
                    .flat_map(|names| names.keys())
                    .map(|name| {
                        Event::Found(Name {
                            suite: suite_of.clone(),
                            name: name.clone(),
                        })
                    }),
            );
        }
        return true;
    }
    let text = |key: &str| event.get(key).and_then(Value::as_str);
    let Some(what) = text("event") else {
        return false;
    };
    if text("type") != Some("test") {
        let named = |key: &str| Some(event.get("nextest")?.get(key)?.as_str()?.to_owned());
        let suite = Suite::Binary {
            package: named("crate"),
            binary: named("test_binary").unwrap_or_default(),
            program: None,
        };
        if what == "started" {
            suites.open.insert(suite);
        } else {
            suites.ends(&suite);
        }
        return true;
    }
    // `alpha-one::alpha_one$tests::adds`, and `#2` after a second try.
    let Some((binary, name)) = text("name").and_then(|name| name.split_once('$')) else {
        return false;
    };
    let tried = name
        .rsplit_once('#')
        .filter(|(_, n)| n.parse::<u32>().is_ok());
    let (package, binary) = binary.split_once("::").unwrap_or((binary, binary));
    let name = Name {
        suite: Suite::Binary {
            package: Some(package.to_owned()),
            binary: binary.to_owned(),
            program: None,
        },
        name: tried.map_or(name, |(name, _)| name).to_owned(),
    };
    let state = match what {
        "started" => {
            out.push(Event::Started(name));
            return true;
        }
        "ok" => TestState::Passed,
        "ignored" => TestState::Skipped,
        "failed" => TestState::Failed,
        _ => return false,
    };
    let output = text("stdout").unwrap_or_default();
    let reason = || {
        text("reason")
            .or_else(|| text("message"))
            .map(str::to_owned)
    };
    out.push(Event::Done(Done {
        name,
        ms: event.get("exec_time").and_then(millis),
        message: rust_message(output).or_else(reason),
        output: (state == TestState::Failed).then(|| ending(output.trim(), gone)),
        last: tried.is_some(),
        state,
    }));
    true
}

/// `calc/calc_test.go:33:33: undefined: nowhere`
fn go_error(line: &str, out: &mut Vec<Event>) -> bool {
    if let Some((at, text)) = place(line.trim_end())
        && at.path.ends_with(".go")
        && !line.starts_with([' ', '\t'])
    {
        let text = text.to_owned();
        out.push(Event::Problem(TestProblem { text, at: Some(at) }));
    }
    false
}

/// `tests/test_a.py::test_b PASSED [ 12%]`, `[gw0] [ 25%] PASSED tests/test_a.py::test_b`, and the
/// bare ids of a list.
fn pytest(line: &str, out: &mut Vec<Event>) -> bool {
    const WORDS: [(&str, TestState); 6] = [
        ("PASSED", TestState::Passed),
        ("XPASS", TestState::Passed),
        ("FAILED", TestState::Failed),
        ("ERROR", TestState::Failed),
        ("SKIPPED", TestState::Skipped),
        ("XFAIL", TestState::Skipped),
    ];
    let named = |id: &str| {
        let (file, name) = id.split_once("::")?;
        let file = Some(file).filter(|file| file.ends_with(".py") && !file.contains(' '))?;
        Some(Name {
            suite: Suite::File(file.to_owned()),
            name: name.trim_end().to_owned(),
        })
    };
    let said = if line.starts_with("[gw") {
        let after = line.split_once("%] ").map(|(_, after)| after);
        after.and_then(|after| {
            let (word, id) = after.split_once(' ')?;
            let (_, state) = WORDS.iter().find(|(said, _)| *said == word)?;
            Some((named(id)?, state))
        })
    } else {
        WORDS.iter().find_map(|(word, state)| {
            let (id, after) = line.split_once(&format!(" {word}"))?;
            let ends = after.is_empty() || after.starts_with(' ');
            Some((named(id).filter(|_| ends)?, state))
        })
    };
    if let Some((name, state)) = said {
        out.push(Event::Done(Done {
            name,
            state: state.clone(),
            ms: None,
            message: None,
            output: None,
            last: false,
        }));
        return true;
    }
    // xdist prints the id alone as it starts, and a list prints nothing else.
    match named(line) {
        Some(name) if !name.name.contains(" - ") => {
            out.push(Event::Found(name));
            true
        }
        _ => false,
    }
}

/// ` ✓ src/calc.test.ts > sums > adds 2ms`
fn vitest(line: &str, out: &mut Vec<Event>) -> bool {
    let code = line.trim_start();
    let states = [
        ("✓ ", TestState::Passed),
        ("× ", TestState::Failed),
        ("↓ ", TestState::Skipped),
        ("□ ", TestState::Skipped),
    ];
    let said = states
        .iter()
        .find_map(|(sign, state)| Some((code.strip_prefix(sign)?, state)));
    let Some(((file, name), state)) =
        said.and_then(|(rest, state)| Some((rest.split_once(" > ")?, state)))
    else {
        return false;
    };
    // `src/calc.test.ts:5` where the project asks for places.
    let file = file.split_once(':').map_or(file, |(file, _)| file);
    // `calls 2ms (retry x1)`
    let name = name.rsplit_once(" (retry x").map_or(name, |(name, _)| name);
    let timed = name.rsplit_once(' ').and_then(|(name, took)| {
        let ms = took.strip_suffix("ms")?.parse::<u64>().ok()?;
        Some((name, ms))
    });
    out.push(Event::Done(Done {
        name: Name {
            suite: Suite::File(file.to_owned()),
            name: timed.map_or(name, |(name, _)| name).to_owned(),
        },
        state: state.clone(),
        ms: timed.map(|(_, ms)| ms),
        message: None,
        output: None,
        last: false,
    }));
    true
}

/// The JSON report jest and vitest share, and the list vitest writes.
fn script(text: &str) -> Vec<Event> {
    let Ok(report) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let string = |of: &Value, key: &str| of.get(key).and_then(Value::as_str).map(str::to_owned);
    if let Some(list) = report.as_array() {
        let found = list.iter().filter_map(|test| {
            let (suite, name) = (Suite::File(string(test, "file")?), string(test, "name")?);
            Some(Event::Found(Name { suite, name }))
        });
        return found.collect();
    }
    let mut out = Vec::new();
    let files = report.get("testResults").and_then(Value::as_array);
    for file in files.into_iter().flatten() {
        let Some(path) = string(file, "name") else {
            continue;
        };
        let tests = file.get("assertionResults").and_then(Value::as_array);
        let tests = tests.map(Vec::as_slice).unwrap_or_default();
        let said =
            string(file, "message").filter(|_| string(file, "status").as_deref() == Some("failed"));
        if let Some(said) = said.filter(|said| tests.is_empty() && !said.is_empty()) {
            let text = yi_tools::reduce::strip_ansi(&said);
            // jest names the place in its text, vitest only the file.
            let at = Some(TestPlace {
                path: path.clone(),
                line: 1,
            });
            out.push(Event::Problem(TestProblem {
                text: ending(text.trim(), 0),
                at,
            }));
        }
        for test in tests {
            let titles = test.get("ancestorTitles").and_then(Value::as_array);
            let mut names: Vec<&str> = titles
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            names.extend(test.get("title").and_then(Value::as_str));
            let state = match string(test, "status").as_deref() {
                Some("passed") => TestState::Passed,
                Some("failed") => TestState::Failed,
                _ => TestState::Skipped,
            };
            let failures = test.get("failureMessages").and_then(Value::as_array);
            let failure = failures.into_iter().flatten().find_map(Value::as_str);
            let failure = failure.map(yi_tools::reduce::strip_ansi);
            let message = failure.as_ref().map(|text| {
                let said = text
                    .lines()
                    .take_while(|line| !line.trim_start().starts_with("at "));
                said.collect::<Vec<_>>().join("\n").trim().to_owned()
            });
            out.push(Event::Done(Done {
                name: Name {
                    suite: Suite::File(path.clone()),
                    name: names.join(" > "),
                },
                state,
                ms: test.get("duration").and_then(|ms| {
                    u64::try_from(
                        std::time::Duration::try_from_secs_f64(ms.as_f64()? / 1_000.0)
                            .ok()?
                            .as_millis(),
                    )
                    .ok()
                }),
                message,
                output: failure.map(|text| ending(text.trim(), 0)),
                last: true,
            }));
        }
    }
    out
}

/// pytest's JUnit file: a `testcase` a test, with what failed inside it. Read by the line, since it
/// holds all that the failures printed.
fn junit(mut lines: Tail) -> Vec<Event> {
    let (mut out, mut printed) = (Vec::new(), Printed::default());
    let mut case: Option<(String, usize)> = None;
    let mut whole = false;
    while !whole {
        let (line, cut) = lines.line().unwrap_or_else(|| {
            whole = true;
            (lines.left(), 0)
        });
        printed.gone = printed.gone.saturating_add(cut);
        // In a text every `<` is written `&lt;`, so a line with none is all text.
        if !line.contains('<') {
            printed.push(&line);
            printed.push("\n");
            continue;
        }
        let mut parts = line.split("<testcase ");
        let before = parts.next().unwrap_or_default();
        if let Some((text, gone)) = &mut case {
            let held = std::mem::take(&mut printed);
            *gone = held.gone.saturating_add(*gone);
            *text = [text.as_str(), &held.text, before, "\n"].concat();
        }
        for part in parts {
            let next = Some(([part, "\n"].concat(), 0));
            out.extend(std::mem::replace(&mut case, next).and_then(testcase));
        }
    }
    out.extend(case.and_then(testcase));
    out
}

/// One `testcase` from its first attribute on, with how much of its text was left out.
fn testcase((case, gone): (String, usize)) -> Option<Event> {
    let case = (case.split_once("</testsuite>")).map_or(case.as_str(), |(case, _)| case);
    let (head, body) = split_tag(case);
    let (name, class) = (attribute(head, "name")?, attribute(head, "classname"));
    let file = attribute(head, "file")?;
    let failure = ["failure", "error", "skipped"].iter().find_map(|tag| {
        let (_, rest) = body.split_once(&format!("<{tag} "))?;
        let (head, text) = split_tag(rest);
        let text = text.split("</").next().unwrap_or_default();
        Some((*tag, attribute(head, "message"), unescaped(text)))
    });
    if class.as_deref() == Some("") {
        // A file that does not load is a case with no class, and none of its tests are known.
        let (_, _, text) = failure?;
        let mut places = text.lines().filter_map(place);
        let own = places.find(|(at, _)| at.path == file);
        let whole = TestPlace {
            path: file,
            line: 1,
        };
        // pytest marks the error itself with an `E`, under the way it came.
        let why = text.lines().rev().find_map(|line| line.strip_prefix("E "));
        let why = why.map_or("", str::trim);
        let text = format!("{why}\n{}", ending(&text, gone));
        return Some(Event::Problem(TestProblem {
            text: text.trim_start().to_owned(),
            at: Some(own.map_or(whole, |(at, _)| at)),
        }));
    }
    // `tests.test_calc.TestSum` of `tests/test_calc.py` is the class `TestSum`.
    let module = file.trim_end_matches(".py").replace('/', ".");
    let class = class.unwrap_or_default();
    let within = class.strip_prefix(module.as_str()).unwrap_or_default();
    let mut names: Vec<&str> = within.split('.').filter(|part| !part.is_empty()).collect();
    names.push(&name);
    let state = match failure {
        None => TestState::Passed,
        Some(("skipped", ..)) => TestState::Skipped,
        Some(_) => TestState::Failed,
    };
    let failed = state == TestState::Failed;
    let (message, text) = failure.map_or((None, String::new()), |(_, m, text)| (m, text));
    let printed = ["system-out", "system-err"].iter().filter_map(|tag| {
        let (_, rest) = body.split_once(&format!("<{tag}>"))?;
        let text = unescaped(rest.split("</").next().unwrap_or_default());
        let kept = text
            .lines()
            .filter(|line| !line.starts_with("---") && !line.is_empty());
        Some(kept.collect::<Vec<_>>().join("\n")).filter(|text| !text.is_empty())
    });
    let output: Vec<String> = [text].into_iter().chain(printed).collect();
    Some(Event::Done(Done {
        name: Name {
            suite: Suite::File(file),
            name: names.join("::"),
        },
        state,
        ms: attribute(head, "time")
            .and_then(|time| millis(&Value::from(time.parse::<f64>().ok()?))),
        message,
        output: failed.then(|| ending(output.join("\n").trim(), gone)),
        last: true,
    }))
}

/// A tag's attributes, and what follows it; an attribute's text holds no bare `>`.
fn split_tag(text: &str) -> (&str, &str) {
    let (head, body) = text.split_once('>').unwrap_or((text, ""));
    // `<testcase … />` has nothing in it.
    if head.ends_with('/') {
        (head, "")
    } else {
        (head, body)
    }
}

fn attribute(head: &str, name: &str) -> Option<String> {
    // Every attribute but the first follows a space, and the first follows the tag's own.
    let open = format!("{name}=\"");
    let rest = match head.strip_prefix(open.as_str()) {
        Some(rest) => rest,
        None => head.split_once(&format!(" {open}"))?.1,
    };
    Some(unescaped(rest.split('"').next()?))
}

fn unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        let named = after.split_once(';').and_then(|(name, left)| {
            let number =
                |digits: &str, base| char::from_u32(u32::from_str_radix(digits, base).ok()?);
            let sign = match name {
                "lt" => '<',
                "gt" => '>',
                "amp" => '&',
                "quot" => '"',
                "apos" => '\'',
                _ => match name.strip_prefix("#x") {
                    Some(digits) => number(digits, 16)?,
                    None => number(name.strip_prefix('#')?, 10)?,
                },
            };
            Some((sign, left))
        });
        let (sign, left) = named.unwrap_or(('&', after));
        out.push(sign);
        rest = left;
    }
    out.push_str(rest);
    out
}
