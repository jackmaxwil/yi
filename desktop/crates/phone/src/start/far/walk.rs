//! The host's tree as `fs` names it: folders read a level at a time, each `.gitignore` met
//! honoured for its plain names, and what the host hid or cut said in a person's words.

use serde_json::{Value, json};
use yd_core::ids::ThreadId;
use yd_core::row::{Row, Value as Cell};
use yd_core::wire::frame::Refusal;
use yd_core::wire::request::READ;
use yd_sources::fs::{MAX_CHILDREN, MAX_DEPTH, MAX_ENTRIES, entry};

use super::{Host, PAGE, address, paged, until};

/// Folder reads a walk keeps in flight at once.
const IN_FLIGHT: usize = 32;
/// Folders the `tree` row names one by one; the rest are counted.
const NOTICES: usize = 3;

/// A plain `.gitignore` line: the folder it sits in, the name or path, whether it is anchored to
/// that folder, and whether it names folders only.
type Rule = (String, String, bool, bool);

/// The rules one `.gitignore` in `base` holds.
// ponytail: plain names and paths only, globs and negations skipped; a matcher when globs matter.
fn rules(base: &str, text: &str) -> Vec<Rule> {
    let lines = text.lines().map(str::trim);
    let plain = lines.filter(|line| !line.is_empty() && !line.contains(['#', '*', '?', '[', '!']));
    let rule = |line: &str| {
        let only = line.ends_with('/');
        let line = line.trim_end_matches('/');
        let anchored = line.contains('/');
        (
            base.to_owned(),
            line.trim_start_matches('/').to_owned(),
            anchored,
            only,
        )
    };
    plain.map(rule).collect()
}

fn skipped(rules: &[Rule], path: &str, folder: bool) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    rules.iter().any(|(base, pattern, anchored, only)| {
        let under = match base.as_str() {
            "" => Some(path),
            base => path
                .strip_prefix(base)
                .and_then(|rest| rest.strip_prefix('/')),
        };
        let hit = under.is_some_and(|rel| {
            if *anchored {
                rel == pattern
            } else {
                name == pattern
            }
        });
        (folder || !only) && hit
    })
}

/// A folder's entries, folders with a trailing `/`, and the host's own row under them.
fn listing(answer: &Value) -> (Vec<&str>, Option<&str>) {
    let text = answer
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut names: Vec<&str> = text.lines().collect();
    let cut = answer.get("next").is_some();
    let row = names
        .last()
        .is_some_and(|last| cut || last.starts_with("[…"));
    let row = row.then(|| names.pop()).flatten();
    (names, row)
}

/// The host's row under `folder`'s listing in a person's words: a listing cut short, or how many
/// entries its rules hid. None at the top when the one hidden entry is the workspace's `.git`.
fn told(folder: &str, row: &str, cut: bool) -> Option<String> {
    let shown = if folder.is_empty() {
        "the top folder"
    } else {
        folder
    };
    if cut {
        return Some(format!(
            "{shown}: listed in part, as the host lists {PAGE} bytes of names"
        ));
    }
    let counts = row.trim_start_matches(['[', '…', ' ']).split_once(" of ");
    let hidden = counts.and_then(|(listed, rest)| {
        let total: usize = rest.split_once(' ')?.0.parse().ok()?;
        total.checked_sub(listed.parse().ok()?)
    });
    // ponytail: the host names nothing it hid; at the top one hidden entry is taken for `.git`.
    let hidden = hidden.map(|n| {
        if folder.is_empty() {
            n.saturating_sub(1)
        } else {
            n
        }
    });
    match hidden {
        Some(0) => None,
        Some(n) => Some(format!("{shown}: {n} hidden by the host's rules")),
        None => Some(format!("{shown}: the host left some entries out")),
    }
}

/// Every folder and file under the session's folder, as `fs` names them; a `tree` row with
/// `truncated` and `cut` says where the walk stopped, and the walk stops whole at a cap.
pub(super) fn walked(host: &Host, session: &ThreadId) -> Result<Vec<Row>, Refusal> {
    let (mut rows, mut said, mut ignore) = (Vec::new(), Vec::new(), Vec::new());
    let (mut level, mut depth, mut stopped) = (vec![String::new()], 0usize, false);
    'walk: while !level.is_empty() {
        let mut below = Vec::new();
        for chunk in level.chunks(IN_FLIGHT) {
            let until = until();
            let asked = |folder: &String| json!({"address": address(folder, true)});
            let sent: Vec<_> = (chunk.iter())
                .map(|f| (f, host.ask(session, READ, asked(f))))
                .collect();
            let mut listed = Vec::new();
            for (folder, pending) in sent {
                match pending.and_then(|pending| pending.wait(until)) {
                    Ok(answer) => listed.push((folder, answer)),
                    Err(Refusal::Server { message, .. }) if !folder.is_empty() => {
                        said.push(format!("{folder}: the host would not list it: {message}"));
                    }
                    Err(why) => return Err(why),
                }
            }
            let kept = |(_, answer): &&(&String, Value)| listing(answer).0.contains(&".gitignore");
            let held: Vec<&String> = listed
                .iter()
                .filter(kept)
                .map(|(folder, _)| *folder)
                .collect();
            let page = |folder: &String| {
                let at = if folder.is_empty() {
                    ".gitignore".to_owned()
                } else {
                    format!("{folder}/.gitignore")
                };
                json!({"address": address(&at, false), "offset": 1, "limit": PAGE})
            };
            let sent: Vec<_> = (held.iter())
                .map(|f| (*f, host.ask(session, READ, page(f))))
                .collect();
            for (folder, pending) in sent {
                if let Ok(answer) = pending.and_then(|pending| pending.wait(until)) {
                    ignore.extend(rules(folder, paged(&answer).0));
                }
            }
            for (folder, answer) in &listed {
                let (names, row) = listing(answer);
                let cut = answer.get("next").is_some();
                said.extend(row.and_then(|row| told(folder, row, cut)));
                stopped |= names.len() > MAX_CHILDREN;
                for name in names.into_iter().take(MAX_CHILDREN) {
                    if rows.len() >= MAX_ENTRIES {
                        stopped = true;
                        break 'walk;
                    }
                    let (name, inner) = name.strip_suffix('/').map_or((name, false), |n| (n, true));
                    let path = if folder.is_empty() {
                        name.to_owned()
                    } else {
                        format!("{folder}/{name}")
                    };
                    if skipped(&ignore, &path, inner) {
                        continue;
                    }
                    rows.push(entry(&path, if inner { "folder" } else { "file" }));
                    if inner && depth < MAX_DEPTH {
                        below.push(path);
                    } else if inner {
                        stopped = true;
                    }
                }
            }
        }
        (level, depth) = (below, depth.saturating_add(1));
    }
    let files = (rows.iter())
        .filter(|row| row.words("kind") == Some("file"))
        .count();
    let mut why = Vec::new();
    if stopped {
        why.push(format!(
            "{files} files shown: the host's folders are read to {MAX_ENTRIES} entries, \
             {MAX_DEPTH} folders deep, {MAX_CHILDREN} per folder"
        ));
    }
    let more = said.len().saturating_sub(NOTICES);
    why.extend(said.into_iter().take(NOTICES));
    if more > 0 {
        why.push(format!("{more} more folders were cut or hid entries"));
    }
    if !why.is_empty() {
        let row = Row::new("tree").cell("truncated", Cell::Flag(true));
        rows.push(row.text("cut", why.join("; ")));
    }
    Ok(rows)
}
