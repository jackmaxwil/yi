//! A `_yi/branch_diff` answer as `git`'s rows: each file under the name it has after the change,
//! git's C-quoted names and rename spellings read, with its own letter and its own patch.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;
use yd_core::row::Row;
use yd_sources::git::cut;

/// A name as git writes it, its C quoting undone: `"na\303\257ve.txt"` is `naïve.txt`.
pub(super) fn unquoted(name: &str) -> String {
    let Some(inner) = name
        .strip_prefix('"')
        .and_then(|name| name.strip_suffix('"'))
    else {
        return name.to_owned();
    };
    let bytes = inner.as_bytes();
    let (mut out, mut at) = (Vec::new(), 0usize);
    while let Some(&byte) = bytes.get(at) {
        at = at.saturating_add(1);
        if byte != b'\\' {
            out.push(byte);
            continue;
        }
        let digits = bytes.get(at..at.saturating_add(3));
        let octal = digits.and_then(|d| std::str::from_utf8(d).ok());
        if let Some(byte) = octal.and_then(|d| u8::from_str_radix(d, 8).ok()) {
            out.push(byte);
            at = at.saturating_add(3);
            continue;
        }
        let Some(&escaped) = bytes.get(at) else {
            break;
        };
        at = at.saturating_add(1);
        out.push(match escaped {
            b'n' => b'\n',
            b't' => b'\t',
            b'r' => b'\r',
            b'a' => 7,
            b'b' => 8,
            b'f' => 12,
            b'v' => 11,
            other => other,
        });
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The path a numstat name ends at: `src/{a.rs => b.rs}` and `a.rs => b.rs` are renames.
pub(super) fn renamed(name: &str) -> String {
    let braced = name.split_once('{').and_then(|(head, rest)| {
        let (inner, tail) = rest.split_once('}')?;
        let (_, to) = inner.split_once(" => ")?;
        let joined = [head, to, tail].concat().replace("//", "/");
        Some(joined.trim_start_matches('/').to_owned())
    });
    let to = braced.or_else(|| Some(name.split_once(" => ")?.1.to_owned()));
    unquoted(&to.unwrap_or_else(|| name.to_owned()))
}

/// `a/x b/x` from a header that quotes neither name: the two halves that name one path.
fn halves(names: &str) -> Option<String> {
    let rest = names.strip_prefix("a/")?;
    let mut splits = rest.match_indices(" b/").map(|(at, _)| at);
    splits.find_map(|at| {
        let (old, new) = (rest.get(..at)?, rest.get(at.saturating_add(3)..)?);
        (old == new).then(|| new.to_owned())
    })
}

/// Each file's block of `patch`, keyed by the file's name after the change, with its letter.
fn blocks(patch: &str) -> BTreeMap<String, (&'static str, String)> {
    let mut chunks: Vec<String> = Vec::new();
    for line in patch.split_inclusive('\n') {
        match chunks.last_mut() {
            Some(chunk) if !line.starts_with("diff --git ") => chunk.push_str(line),
            _ => chunks.push(line.to_owned()),
        }
    }
    let mut files = BTreeMap::new();
    for chunk in chunks {
        let (mut to, mut plus, mut minus, mut letter) = (None, None, None, "M");
        let side = |line: &str, mark: &str| {
            let name = unquoted(line.trim_end_matches(['\t', '\n']));
            name.strip_prefix(mark).map(str::to_owned)
        };
        for line in chunk
            .lines()
            .skip(1)
            .take_while(|line| !line.starts_with("@@"))
        {
            if let Some(name) = line.strip_prefix("rename to ") {
                (to, letter) = (Some(unquoted(name)), "R");
            } else if line.starts_with("new file mode") {
                letter = "A";
            } else if line.starts_with("deleted file mode") {
                letter = "D";
            } else if let Some(name) = line.strip_prefix("+++ ") {
                plus = side(name, "b/");
            } else if let Some(name) = line.strip_prefix("--- ") {
                minus = side(name, "a/");
            }
        }
        let header = chunk
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("diff --git "));
        let quoted = header.and_then(|names| names.rsplit_once(" \"b/"));
        let quoted = quoted.map(|(_, name)| unquoted(&["\"b/", name].concat()));
        let header = quoted
            .and_then(|name| name.strip_prefix("b/").map(str::to_owned))
            .or_else(|| header.and_then(halves));
        if let Some(name) = to.or(plus).or(minus).or(header) {
            files.insert(name, (letter, chunk));
        }
    }
    files
}

/// The `repo` row and a `change:<path>` row a file, as `git` makes them; the counts are the
/// host's `git diff --numstat`, not counted again here.
pub(super) fn rows(root: &Path, diff: &Value) -> Vec<Row> {
    let patch = diff
        .get("patch")
        .and_then(Value::as_str)
        .unwrap_or_default();
    // The host ends a patch cut at its cap with its own `[…]` row, which is no file's diff.
    let patch = match patch.trim_end_matches('\n').rsplit_once('\n') {
        Some((head, last)) if last.starts_with("[…") => head,
        _ => patch,
    };
    let mut blocks = blocks(patch);
    let listed = diff.get("files").and_then(Value::as_array);
    let (mut rows, mut total) = (Vec::new(), (0u64, 0u64));
    for file in listed.into_iter().flatten() {
        let (Some(name), Some(added), Some(removed)) = (
            file.get(0).and_then(Value::as_str),
            file.get(1).and_then(Value::as_u64),
            file.get(2).and_then(Value::as_u64),
        ) else {
            continue;
        };
        total = (
            total.0.saturating_add(added),
            total.1.saturating_add(removed),
        );
        let path = renamed(name);
        let moved = if name.contains(" => ") { "R" } else { "M" };
        let (letter, patch) = blocks.remove(&path).unwrap_or((moved, String::new()));
        rows.push(
            Row::new(["change:", &path].concat())
                .text("path", &path)
                .text("status", letter)
                .text("added", added.to_string())
                .text("removed", removed.to_string())
                .text("patch", cut(patch)),
        );
    }
    let project = root.file_name().and_then(|name| name.to_str());
    let mut repo = Row::new("repo")
        .text("project", project.unwrap_or_default())
        .text("added", total.0.to_string())
        .text("removed", total.1.to_string());
    if let Some(base) = diff.get("base").and_then(Value::as_str) {
        // The Changes bar reads "vs <base> · <commit>": the host names no head, so what the
        // diff holds goes where the commit would.
        repo = repo.text("base", base).text("commit", holds(diff));
    }
    rows.insert(0, repo);
    rows
}

/// What a diff holds, in the words the Changes bar shows beside its base.
fn holds(diff: &Value) -> String {
    let scope = match diff.get("worktree").and_then(Value::as_bool) {
        Some(true) => "with uncommitted edits",
        _ => "committed changes only",
    };
    match diff.get("untracked").and_then(Value::as_u64).unwrap_or(0) {
        0 => scope.to_owned(),
        1 => format!("{scope} · 1 untracked file not shown"),
        n => format!("{scope} · {n} untracked files not shown"),
    }
}
