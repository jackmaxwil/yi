//! The tests a file declares, read line by line. A test a macro writes is not seen, and neither is
//! one in a doc comment: the runner's own list has those.

/// A test in a file: its name there, and its line counted from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    pub line: usize,
}

/// Whether `path` is named as a file of tests is; any Rust file may hold them.
#[must_use]
pub fn may_test(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let (stem, kind) = name.rsplit_once('.').unwrap_or((name, ""));
    match kind {
        "rs" => true,
        "py" => stem.starts_with("test_") || stem.ends_with("_test"),
        "go" => stem.ends_with("_test"),
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts" => {
            let kept = path.split('/').any(|part| part == "__tests__");
            kept || stem.ends_with(".test") || stem.ends_with(".spec")
        }
        _ => false,
    }
}

/// The tests in `text`, by what `path` is named; none in a file its runner would not read.
#[must_use]
pub fn outline(path: &str, text: &str) -> Vec<Found> {
    let lines = text.lines().zip(1..);
    match path.rsplit_once('.').map_or("", |(_, kind)| kind) {
        _ if !may_test(path) => Vec::new(),
        "rs" => rust(lines),
        "py" => python(lines),
        "go" => go(lines),
        _ => script(lines),
    }
}

/// The names a line stands under, each with the column its block began at.
#[derive(Default)]
struct Under(Vec<(usize, Option<String>)>);

impl Under {
    /// Leaves every block that `column` is not inside of.
    fn at(&mut self, column: usize) {
        self.0.retain(|(began, _)| *began < column);
    }

    /// `name` under the blocks open now; none inside a block that hides what it holds.
    fn named(&self, name: &str, between: &str) -> Option<String> {
        let blocks: Option<Vec<&str>> = self.0.iter().map(|(_, name)| name.as_deref()).collect();
        let mut names = blocks?;
        names.push(name);
        Some(names.join(between))
    }
}

fn column(line: &str) -> usize {
    line.len().saturating_sub(line.trim_start().len())
}

/// The identifier `text` begins with.
fn word(text: &str) -> &str {
    let end = text.find(|c: char| !c.is_alphanumeric() && c != '_');
    end.and_then(|end| text.get(..end)).unwrap_or(text)
}

/// What follows `keyword` and a space in a line that begins with it, its modifiers left off.
fn after<'a>(line: &'a str, modifiers: &[&str], keyword: &str) -> Option<&'a str> {
    let mut rest = line;
    while let Some(next) = (modifiers.iter()).find_map(|word| rest.strip_prefix(word)) {
        rest = next.trim_start();
    }
    Some(rest.strip_prefix(keyword)?.strip_prefix(' ')?.trim_start())
}

fn rust<'a>(lines: impl Iterator<Item = (&'a str, usize)>) -> Vec<Found> {
    let (mut found, mut under, mut marked) = (Vec::new(), Under::default(), false);
    const BEFORE: [&str; 6] = [
        "pub(crate) ",
        "pub(super) ",
        "pub ",
        "async ",
        "const ",
        "unsafe ",
    ];
    for (line, number) in lines {
        let code = line.trim_start();
        if code.is_empty() || code.starts_with("//") {
            continue;
        }
        if let Some(attribute) = code.strip_prefix("#[") {
            let path = attribute
                .split(['(', ']', ' ', '='])
                .next()
                .unwrap_or_default();
            let last = path.rsplit("::").next().unwrap_or(path);
            marked |= matches!(last, "test" | "rstest" | "test_case" | "wasm_bindgen_test");
            // `#[test] fn short() {}`
            if !code.contains("] fn ") {
                continue;
            }
        }
        let code = code.rsplit_once("] fn ").map_or(code, |(_, name)| name);
        let one_line = code.len() < line.trim_start().len();
        under.at(column(line));
        if let Some(name) = after(code, &BEFORE, "fn").or(Some(code).filter(|_| one_line)) {
            if std::mem::take(&mut marked)
                && let Some(name) = under.named(word(name), "::")
            {
                found.push(Found { name, line: number });
            }
        } else if let Some(name) = after(code, &BEFORE, "mod")
            && code.trim_end().ends_with('{')
        {
            under.0.push((column(line), Some(word(name).to_owned())));
            marked = false;
        }
    }
    found
}

fn python<'a>(lines: impl Iterator<Item = (&'a str, usize)>) -> Vec<Found> {
    let (mut found, mut under) = (Vec::new(), Under::default());
    for (line, number) in lines {
        let code = line.trim_start();
        if code.is_empty() || code.starts_with('#') {
            continue;
        }
        if let Some(name) = after(code, &[], "class") {
            under.at(column(line));
            under.0.push((column(line), Some(word(name).to_owned())));
        } else if let Some(name) = after(code, &["async "], "def") {
            under.at(column(line));
            let name = word(name);
            if name.starts_with("test")
                && let Some(name) = under.named(name, "::")
            {
                found.push(Found { name, line: number });
            }
            // A function in a function is no test of its own.
            under.0.push((column(line), None));
        }
    }
    found
}

fn go<'a>(lines: impl Iterator<Item = (&'a str, usize)>) -> Vec<Found> {
    lines
        .filter_map(|(line, number)| {
            let name = word(line.strip_prefix("func ")?);
            let kinds = ["Test", "Fuzz", "Example"];
            let rest = kinds.iter().find_map(|kind| name.strip_prefix(kind))?;
            // `Testing` is a function, `TestMain` runs the others.
            let is = !rest.starts_with(char::is_lowercase) && name != "TestMain";
            is.then(|| Found {
                name: name.to_owned(),
                line: number,
            })
        })
        .collect()
}

fn script<'a>(lines: impl Iterator<Item = (&'a str, usize)>) -> Vec<Found> {
    let (mut found, mut under) = (Vec::new(), Under::default());
    for (line, number) in lines {
        let code = line.trim_start();
        let called = word(code);
        let groups = matches!(called, "describe" | "suite");
        if !groups && !matches!(called, "it" | "test" | "fit" | "xit" | "xtest") {
            continue;
        }
        let Some(rest) = code
            .strip_prefix(called)
            .filter(|rest| rest.starts_with(['.', '(']))
        else {
            continue;
        };
        let Some(title) = quoted(rest) else {
            continue;
        };
        under.at(column(line));
        if groups {
            under.0.push((column(line), Some(title)));
        } else if let Some(name) = under.named(&title, " > ") {
            found.push(Found { name, line: number });
        }
    }
    found
}

/// The first argument of a call when it is a string: `('adds', …)`, `.each([1, 2])('adds %i', …)`.
fn quoted(rest: &str) -> Option<String> {
    let (at, quote) = ["('", "(\"", "(`"]
        .iter()
        .filter_map(|open| Some((rest.find(open)?.checked_add(1)?, open.chars().nth(1)?)))
        .min()?;
    let before = rest.get(..at)?;
    if !before.starts_with(['.', '(']) || before.contains("=>") {
        return None;
    }
    let mut title = String::new();
    let mut text = rest.get(at..)?.chars().skip(1);
    loop {
        match text.next()? {
            '\\' => title.push(match text.next()? {
                'n' => '\n',
                other => other,
            }),
            end if end == quote => return Some(title),
            other => title.push(other),
        }
    }
}
