//! What the chat itself changed: each file its writing tools touched, the diffs in the order the
//! calls ended, whether or not they were committed since. The host is asked nothing.

use rune_kit::diff::parse;
use yd_core::reduce::threads::Thread;
use yd_core::reduce::turns::{CallId, ToolCall, ToolState};

use super::{File, Files, parsed};

/// The status of a file the chat edited.
pub const EDITED: &str = "E";

/// The files `thread`'s writing tool calls changed, first edit first: by their path under the
/// chat's folder, or under the folder they landed in, which [`File::folder`] names.
pub fn edits(thread: &Thread) -> Files {
    of(thread, thread.transcript.tools.values().collect())
}

/// [`edits`] of the last turn alone.
pub fn turn(thread: &Thread) -> Files {
    let transcript = &thread.transcript;
    let turns = transcript.turns();
    let last = turns
        .last()
        .map_or(0..0, |turn| turn.first..turn.first.saturating_add(turn.len));
    let messages = transcript.messages.get(last).unwrap_or_default();
    let calls = messages.iter().flat_map(|message| message.calls());
    let calls = calls.filter_map(|id| transcript.tools.get(&CallId::new(id)));
    of(thread, calls.collect())
}

fn of(thread: &Thread, mut calls: Vec<&ToolCall>) -> Files {
    calls
        .retain(|call| call.state == ToolState::Done && yd_core::writes(&call.name, &call.details));
    calls.sort_by_key(|call| call.order);
    let patch = |call: &ToolCall| patch(call).map_or(0, str::len);
    let ended: Vec<_> = calls.iter().map(|call| (&call.id, patch(call))).collect();
    parsed((&thread.id, &thread.cwd, ended), || merged(thread, &calls))
}

/// The diff a call's result carries, which is settled once the call has ended.
fn patch(call: &ToolCall) -> Option<&str> {
    call.details.get("patch").and_then(|patch| patch.as_str())
}

/// The files `calls` wrote, each once with every diff of it.
fn merged(thread: &Thread, calls: &[&ToolCall]) -> Vec<File> {
    let mut files: Vec<(File, usize, usize)> = Vec::new();
    for call in calls {
        let Some(patch) = patch(call) else {
            continue;
        };
        let named = named(call);
        for diff in parse(patch) {
            let (path, folder) = placed(diff.path(), &thread.cwd, named.as_deref());
            let (added, removed) = (diff.additions(), diff.deletions());
            let kept = files
                .iter_mut()
                .find(|(file, ..)| file.path == path && file.folder == folder);
            match kept {
                Some((file, plus, minus)) => {
                    *plus = plus.saturating_add(added);
                    *minus = minus.saturating_add(removed);
                    if let Some(kept) = file.diff.as_mut() {
                        kept.hunks.extend(diff.hunks);
                    }
                }
                None => {
                    let file = File {
                        path,
                        status: EDITED.to_owned(),
                        added: String::new(),
                        removed: String::new(),
                        diff: Some(diff),
                        folder,
                    };
                    files.push((file, added, removed));
                }
            }
        }
    }
    let counted = files.into_iter().map(|(file, added, removed)| File {
        added: added.to_string(),
        removed: removed.to_string(),
        ..file
    });
    counted.collect()
}

/// The path a writing tool's result opens with, `[path#hash]`: where the file sits in the tree
/// it was written in.
fn named(call: &ToolCall) -> Option<String> {
    let printed = crate::chat::tools::output(call);
    let first = printed.lines().next()?.strip_prefix('[')?;
    Some(first.split_once('#')?.0.to_owned())
}

/// A patch's file as the chat's: under `cwd` by its place there; under another tree by `named`,
/// its place there, with the tree it landed in; else whole.
fn placed(path: &str, cwd: &str, named: Option<&str>) -> (String, Option<String>) {
    let path = path
        .strip_prefix("a/")
        .or_else(|| path.strip_prefix("b/"))
        .unwrap_or(path);
    let root = cwd.trim_end_matches('/');
    let rest = path
        .strip_prefix(root)
        .and_then(|rest| rest.strip_prefix('/'));
    if let Some(rest) = rest.filter(|rest| !root.is_empty() && !rest.is_empty()) {
        return (rest.to_owned(), None);
    }
    let tree = named.and_then(|named| {
        let tree = path.strip_suffix(named)?.strip_suffix('/')?;
        Some((named, tree))
    });
    match tree {
        Some((named, tree)) => (named.to_owned(), Some(folder(tree))),
        None => (path.to_owned(), None),
    }
}

/// A tree a file landed in as a person names it: Yi's checkout by its slot, any other whole.
fn folder(tree: &str) -> String {
    match tree.contains(yd_core::address::LANES) {
        true => format!("checkout {}", tree.rsplit('/').next().unwrap_or(tree)),
        false => tree.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::placed;

    /// Dies with an edit made in Yi's checkout shown under a path too long to read on a phone, or
    /// with no word of where it landed: a real chat's header and result line, the home renamed.
    #[test]
    fn an_edit_outside_the_chats_folder_says_which_tree_it_landed_in() {
        let path = "a//home/ana/.yi/lanes/897d6e9162485667/27/crates/tui/src/colors.rs";
        let named = Some("crates/tui/src/colors.rs");
        let (file, tree) = placed(path, "/home/ana/Development/yi", named);
        assert_eq!(
            (file.as_str(), tree.as_deref()),
            ("crates/tui/src/colors.rs", Some("checkout 27"))
        );
        let inside = placed(
            "a//home/ana/Development/yi/README.md",
            "/home/ana/Development/yi",
            None,
        );
        assert_eq!(inside, ("README.md".to_owned(), None));
    }
}
