//! The file vitest, jest and pytest each write as they end. It says more than their lines did and
//! has the last word.

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;
use yi_types::testing::{TestPlace, TestProblem, TestState};

use super::read::{Done, Event, Name, Printed, Suite, ending, millis, place};
use super::runners::Kind;
use super::tail::Tail;

/// What the report of a runner of `kind` at `path` says, which ran in `from`; none where it wrote
/// none.
pub(super) fn read(kind: Kind, path: &Path, from: &Path) -> Option<Vec<Event>> {
    let events = match kind {
        Kind::Pytest => junit(path.is_file().then(|| Tail::new(path.to_owned(), 0))?, from),
        Kind::Vitest | Kind::Jest => {
            script(&String::from_utf8_lossy(&std::fs::read(path).ok()?), kind)
        }
        Kind::Nextest | Kind::Cargo | Kind::Go => return Some(Vec::new()),
    };
    Some(worst(events))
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

/// The JSON report jest and vitest share, and the list vitest writes.
fn script(text: &str, kind: Kind) -> Vec<Event> {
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
        let failed = |of: &Value| string(of, "status").as_deref() == Some("failed");
        // vitest says it of a test it was stopped before, and jest of one it skipped.
        let ended = |test: &&Value| {
            kind == Kind::Jest || string(test, "status").as_deref() != Some("pending")
        };
        if !tests.iter().all(|test| ended(&test)) {
            out.push(Event::Part);
        }
        // It did not load, a hook of it threw, or its process was killed.
        if failed(file) && !tests.iter().any(failed) {
            let said = string(file, "message").filter(|said| !said.trim().is_empty());
            let said = said.unwrap_or_else(|| {
                "No test of this file ended. What was said of it is below.".to_owned()
            });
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
        for test in tests.iter().filter(ended) {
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
fn junit(mut lines: Tail, from: &Path) -> Vec<Event> {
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
        whole |= line.contains("</testsuites>");
        let mut parts = line.split("<testcase ");
        let before = parts.next().unwrap_or_default();
        if let Some((text, gone)) = &mut case {
            let held = std::mem::take(&mut printed);
            *gone = held.gone.saturating_add(*gone);
            *text = [text.as_str(), &held.text, before, "\n"].concat();
        }
        for part in parts {
            let next = Some(([part, "\n"].concat(), 0));
            out.extend(std::mem::replace(&mut case, next).and_then(|case| testcase(case, from)));
        }
    }
    out.extend(case.and_then(|case| testcase(case, from)));
    out
}

/// The file of a test and the classes it is in. `written` is where its lines are, which may be of a
/// class in another file; `tests.test_calc.TestSum` names a file under `from`, or a folder over it.
fn suite<'a>(class: &'a str, written: String, from: &Path) -> (String, Vec<&'a str>) {
    let module = written.trim_end_matches(".py").replace('/', ".");
    let within = class.strip_prefix(module.as_str());
    if let Some(within) = within.filter(|rest| rest.is_empty() || rest.starts_with('.')) {
        return (written, within.split('.').skip(1).collect());
    }
    let parts: Vec<&str> = class.split('.').collect();
    let own = (1..=parts.len()).rev().find_map(|at| {
        let (file, within) = parts.split_at_checked(at)?;
        let file = [&file.join("/"), ".py"].concat();
        let there = from.ancestors().any(|dir| dir.join(&file).is_file());
        there.then(|| (file, within.to_vec()))
    });
    own.unwrap_or((written, Vec::new()))
}

/// One `testcase` from its first attribute on, with how much of its text was left out.
fn testcase((case, gone): (String, usize), from: &Path) -> Option<Event> {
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
        let (tag, _, text) = failure?;
        // One that skips itself is no fault, and its tests are left out.
        if tag == "skipped" {
            return Some(Event::Part);
        }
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
    let class = class.unwrap_or_default();
    let (file, mut names) = suite(&class, file, from);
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
