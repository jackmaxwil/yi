//! A `_yi/branch_diff` answer as `git`'s rows: each file under the name it has after the change,
//! git's C-quoted names and rename spellings read, with its own letter and its own patch.

use std::collections::BTreeMap;
use std::path::Path;

use yd_core::row::Row;
use yd_core::wire::request::BranchDiff;
use yd_panes::changes::pane::noun;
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
            } else if let Some(name) = line.strip_prefix("copy to ") {
                (to, letter) = (Some(unquoted(name)), "C");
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

/// One file the host listed: its name after the change, git's letter when the host sent its
/// name-status, whether its display name was a rename, and its counts, none for a binary file.
struct Listed {
    path: String,
    letter: Option<String>,
    moved: bool,
    counts: Option<(u64, u64)>,
}

/// The files of `git diff --numstat -z`, each with its letter from `--name-status -z`: names as
/// git wrote them, so nothing is unquoted or split on ` => `.
fn nul(numstat: &str, status: &str) -> Vec<Listed> {
    let mut letters = BTreeMap::new();
    let mut fields = status.split('\0');
    while let Some(code) = fields.next().filter(|code| !code.is_empty()) {
        let first = fields.next().unwrap_or_default();
        let path = match code.starts_with(['R', 'C']) {
            true => fields.next().unwrap_or_default(),
            false => first,
        };
        letters.insert(path.to_owned(), code.get(..1).unwrap_or("M").to_owned());
    }
    let (mut listed, mut fields) = (Vec::new(), numstat.split('\0'));
    while let Some(head) = fields.next().filter(|head| !head.is_empty()) {
        let mut cells = head.splitn(3, '\t');
        let (added, removed) = (cells.next(), cells.next());
        let path = match cells.next().unwrap_or_default() {
            "" => fields.nth(1).unwrap_or_default(),
            path => path,
        };
        let count = |cell: Option<&str>| cell.and_then(|cell| cell.parse::<u64>().ok());
        listed.push(Listed {
            letter: letters.remove(path),
            moved: false,
            counts: count(added).zip(count(removed)),
            path: path.to_owned(),
        });
    }
    listed
}

/// The files of the host's own `files` list, as a host that sends no `-z` forms writes it.
fn spelled(files: &[(String, u64, u64)]) -> Vec<Listed> {
    let listed = files.iter().map(|(name, added, removed)| Listed {
        path: renamed(name),
        letter: None,
        moved: name.contains(" => "),
        counts: Some((*added, *removed)),
    });
    listed.collect()
}

/// The host's `[…]` row under a patch it cut, in a person's words: the cap, and how many files
/// that leaves with no patch here.
fn patch_cut(row: &str, bare: usize) -> String {
    let bytes = row
        .split_once("cap is ")
        .and_then(|(_, rest)| rest.split_once(' '));
    let bytes = bytes.and_then(|(bytes, _)| bytes.parse::<u64>().ok());
    let cap = match bytes {
        Some(bytes) if bytes % (1 << 20) == 0 => format!("{} MiB", bytes >> 20),
        Some(bytes) => format!("{bytes} bytes"),
        None => "the host's cap".to_owned(),
    };
    match bare {
        1 => format!("patch cut at {cap}; 1 file has no patch here"),
        n => format!("patch cut at {cap}; {n} files have no patch here"),
    }
}

/// The `repo` row and a `change:<path>` row a file, as `git` makes them; the counts are the
/// host's `git diff --numstat`, not counted again here.
pub(super) fn rows(root: &Path, diff: &BranchDiff) -> Vec<Row> {
    let patch = diff.patch.as_str();
    // The host ends a patch cut at its cap with its own `[…]` row, which is no file's diff.
    let (patch, cut_row) = match patch.trim_end_matches('\n').rsplit_once('\n') {
        Some((head, last)) if last.starts_with("[…") => (head, Some(last)),
        _ => (patch, None),
    };
    let loose = diff.untracked_patch.as_deref().map(|untracked| {
        // The host ends a patch cut at its cap with its own `[…]` row, which is no file's diff.
        let untracked = match untracked.trim_end_matches('\n').rsplit_once('\n') {
            Some((head, last)) if last.starts_with("[…") => head,
            _ => untracked,
        };
        blocks(untracked)
    });
    let mut blocks = blocks(patch);
    let listed = match (&diff.numstat_z, &diff.name_status_z) {
        (Some(numstat), Some(status)) => nul(numstat, status),
        _ => spelled(&diff.files),
    };
    let (mut rows, mut total, mut bare) = (Vec::new(), (0u64, 0u64), 0usize);
    for file in listed {
        let block = blocks.remove(&file.path);
        bare = bare.saturating_add(usize::from(block.is_none()));
        let (found, patch) = block.map_or((None, String::new()), |(l, p)| (Some(l), p));
        let guess = if file.moved { "R" } else { "M" };
        let letter = file
            .letter
            .unwrap_or_else(|| found.unwrap_or(guess).to_owned());
        let (added, removed) = match file.counts {
            Some((added, removed)) => {
                total = (
                    total.0.saturating_add(added),
                    total.1.saturating_add(removed),
                );
                (added.to_string(), removed.to_string())
            }
            None => ("binary".to_owned(), "0".to_owned()),
        };
        rows.push(
            Row::new(["change:", &file.path].concat())
                .text("path", &file.path)
                .text("status", letter)
                .text("added", added)
                .text("removed", removed)
                .text("patch", cut(patch)),
        );
    }
    for (name, (_, chunk)) in loose.unwrap_or_default() {
        let added = chunk
            .lines()
            .filter(|line| line.starts_with('+') && !line.starts_with("+++"))
            .count() as u64;
        total.0 = total.0.saturating_add(added);
        rows.push(
            Row::new(["change:", &name].concat())
                .text("path", &name)
                .text("status", "A")
                .text("added", added.to_string())
                .text("removed", "0")
                .text("patch", cut(chunk)),
        );
    }
    let project = root.file_name().and_then(|name| name.to_str());
    let mut repo = Row::new("repo")
        .text("project", project.unwrap_or_default())
        .text("added", total.0.to_string())
        .text("removed", total.1.to_string());
    // The Changes bar reads "vs <base> · <commit>": the host names no head, so what the diff
    // holds goes where the commit would.
    let cut = cut_row.map(|row| patch_cut(row, bare));
    repo = repo
        .text("base", &diff.base)
        .text("commit", holds(diff, cut));
    rows.insert(0, repo);
    rows
}

/// What a diff holds, in the words the Changes bar shows beside its base.
fn holds(diff: &BranchDiff, cut: Option<String>) -> String {
    let scope = match diff.worktree {
        true => "with uncommitted edits",
        false => "committed changes only",
    };
    let shown = diff.untracked_patch.is_some();
    let untracked = match (diff.untracked as u64, diff.untracked_cut) {
        (0, false) => None,
        (0, true) => Some("untracked files not counted".to_owned()),
        (n, true) if shown => Some(format!("at least {n} untracked {} shown", noun(n))),
        (n, false) if shown => Some(format!("{n} untracked {} shown", noun(n))),
        (n, true) => Some(format!("at least {n} untracked {} not shown", noun(n))),
        (n, false) => Some(format!("{n} untracked {} not shown", noun(n))),
    };
    let parts = [Some(scope.to_owned()), cut, untracked];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}
