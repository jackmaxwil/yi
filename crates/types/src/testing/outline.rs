//! The tests a file declares, read line by line. A test a macro writes is not seen, and neither is
//! one in a doc comment: the runner's own list has those.

use std::ops::RangeInclusive;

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
    if !may_test(path) {
        return Vec::new();
    }
    let kind = path.rsplit_once('.').map_or("", |(_, kind)| kind);
    let mut inside = hidden(kind, text).into_iter().peekable();
    let lines = text.lines().zip(1..).filter(move |(_, line)| {
        while inside.next_if(|lines| lines.end() < line).is_some() {}
        !inside.peek().is_some_and(|lines| lines.contains(line))
    });
    match kind {
        "rs" => rust(lines),
        "py" => python(lines),
        "go" => go(lines),
        _ => script(lines),
    }
}

/// The lines that begin inside a comment or a string. One that nothing closes, as while it is
/// typed, hides nothing.
fn hidden(kind: &str, text: &str) -> Vec<RangeInclusive<usize>> {
    let (bytes, mut found) = (text.as_bytes(), Vec::new());
    let (mut at, mut line) = (0_usize, 1_usize);
    while let Some(long) = token(kind, bytes, at) {
        let end = at.saturating_add(long);
        let token = bytes.get(at..end).unwrap_or_default();
        let breaks = token.iter().filter(|byte| **byte == b'\n').count();
        let last = line.saturating_add(breaks);
        if long > 1 && breaks > 0 {
            found.push(line.saturating_add(1)..=last);
        }
        (at, line) = (end, last);
    }
    found
}

/// How long the comment or string at `at` is, 1 where neither begins; none for one with no end.
fn token(kind: &str, bytes: &[u8], at: usize) -> Option<usize> {
    let (before, rest) = bytes.split_at_checked(at)?;
    let first = *rest.first()?;
    if !matches!(first, b'"' | b'\'' | b'`' | b'/' | b'#') {
        return Some(1);
    }
    let next = |by: usize| rest.get(by).copied();
    let until = |from: usize, close: &[u8], escapes: bool, one_line: bool| {
        past(rest, from, close, escapes, one_line)
    };
    let to_the_end = || rest.iter().position(|byte| *byte == b'\n');
    match (kind, first) {
        ("py", b'#') => to_the_end(),
        ("py", b'"' | b'\'') if rest.starts_with(&[first; 3]) => until(3, &[first; 3], true, false),
        ("py", b'`' | b'/') | (_, b'#') => Some(1),
        (_, b'/') if next(1) == Some(b'/') => to_the_end(),
        ("rs", b'/') if next(1) == Some(b'*') => nested(rest),
        (_, b'/') if next(1) == Some(b'*') => until(2, b"*/", false, false),
        ("rs", b'"') => match raw(before) {
            Some(hashes) => until(1, &[b"\"", &*vec![b'#'; hashes]].concat(), false, false),
            None => until(1, b"\"", true, false),
        },
        ("rs" | "go", b'\'') if next(1) == Some(b'\\') => until(3, b"'", false, true),
        // A lifetime has no second quote.
        ("rs" | "go", b'\'') => {
            let after = (2..=5).find(|by| next(*by).is_none_or(|byte| byte.is_ascii()));
            let quoted = after.filter(|by| next(*by) == Some(b'\''));
            Some(quoted.map_or(1, |by| by.saturating_add(1)))
        }
        ("rs", _) | ("go", b'/') => Some(1),
        (_, b'`') => until(1, b"`", kind != "go", false),
        // A pattern may hold a quote; where a value has ended, it is a division.
        (_, b'/') => {
            let last = before.iter().rfind(|byte| !matches!(byte, b' ' | b'\t'));
            let begins = last.is_none_or(|last| b"(,=:[!&|?{};\n".contains(last));
            if begins {
                until(1, b"/", true, true)
            } else {
                Some(1)
            }
        }
        _ => until(1, &[first], true, true),
    }
}

/// How long `text` is through the first `close` after `from`, or to the end of a `one_line` one.
fn past(text: &[u8], from: usize, close: &[u8], escapes: bool, one_line: bool) -> Option<usize> {
    let mut at = from;
    loop {
        let rest = text.get(at..)?;
        if rest.starts_with(close) {
            return at.checked_add(close.len());
        }
        at = match rest.first()? {
            b'\n' if one_line => return Some(at),
            b'\\' if escapes => at.checked_add(2)?,
            _ => at.checked_add(1)?,
        };
    }
}

/// How long the block comment `text` begins with is: Rust's hold others.
fn nested(text: &[u8]) -> Option<usize> {
    let (mut at, mut deep) = (0_usize, 0_usize);
    loop {
        let rest = text.get(at..)?;
        let (long, now) = match rest.first()? {
            b'/' if rest.starts_with(b"/*") => (2, deep.checked_add(1)?),
            b'*' if rest.starts_with(b"*/") => (2, deep.checked_sub(1)?),
            _ => (1, deep),
        };
        (at, deep) = (at.checked_add(long)?, now);
        if deep == 0 {
            return Some(at);
        }
    }
}

/// The hashes of the raw string whose quote comes after `before`: `r#"`, `br"`.
fn raw(before: &[u8]) -> Option<usize> {
    let hashes = before.iter().rev().take_while(|byte| **byte == b'#');
    let hashes = hashes.count();
    let mut word = before.iter().rev().skip(hashes);
    let begins = |byte: Option<&u8>| !byte.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
    let is = word.next() == Some(&b'r') && {
        let next = word.next();
        begins(next) || (matches!(next, Some(b'b' | b'c')) && begins(word.next()))
    };
    is.then_some(hashes)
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
        let (mut code, mut column) = (line.trim_start(), column(line));
        // `#[cfg(test)] mod tests { use super::*;`
        loop {
            if let Some((attribute, rest)) = attribute(code) {
                let path = attribute.split(['(', ' ', '=']).next().unwrap_or_default();
                let last = path.rsplit("::").next().unwrap_or(path);
                marked |= matches!(last, "test" | "rstest" | "test_case" | "wasm_bindgen_test");
                code = rest;
            } else if let Some((name, rest)) = after(code, &BEFORE, "mod")
                .and_then(|name| name.split_once('{'))
                .filter(|(name, _)| word(name) == name.trim_end())
            {
                under.at(column);
                under.0.push((column, Some(word(name).to_owned())));
                marked = false;
                (code, column) = (rest.trim_start(), column.saturating_add(1));
            } else {
                break;
            }
        }
        if code.is_empty() || code.starts_with("//") {
            continue;
        }
        under.at(column);
        if let Some(name) = after(code, &BEFORE, "fn")
            && std::mem::take(&mut marked)
            && let Some(name) = under.named(word(name), "::")
        {
            found.push(Found { name, line: number });
        }
    }
    found
}

/// The attribute `code` begins with, and what comes after it on its line.
fn attribute(code: &str) -> Option<(&str, &str)> {
    let inner = code.strip_prefix("#[")?;
    let mut deep = 1_usize;
    let end = inner.find(|c: char| {
        match c {
            '[' => deep = deep.saturating_add(1),
            ']' => deep = deep.saturating_sub(1),
            _ => {}
        }
        deep == 0
    });
    let (inner, rest) = end.map_or((inner, "]"), |end| inner.split_at(end));
    Some((inner, rest.strip_prefix(']')?.trim_start()))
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
            // What pytest takes by default: a class named so, or one of unittest's.
            let own = word(name);
            let bases = name.split_once('(').map_or("", |(_, bases)| bases);
            let is = own.starts_with("Test") || bases.contains("Test");
            under.0.push((column(line), is.then(|| own.to_owned())));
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
