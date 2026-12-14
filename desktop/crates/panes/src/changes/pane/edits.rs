//! What the chat itself changed: each file its writing tools touched, the diffs in the order the
//! calls ended, whether or not they were committed since. The host is asked nothing.

use rune_kit::diff::parse;
use yd_core::reduce::threads::Thread;
use yd_core::reduce::turns::ToolState;

use super::File;

/// The status of a file the chat edited: it has no revert, since the working folder may have
/// moved on from the diff.
pub const EDITED: &str = "E";

/// The files `thread`'s writing tool calls changed, first edit first: a path under the chat's
/// folder relative to it, any other whole, so a checkout's edits say where they landed.
pub fn edits(thread: &Thread) -> Vec<File> {
    let mut calls: Vec<_> = thread.transcript.tools.values().collect();
    calls
        .retain(|call| call.state == ToolState::Done && yd_core::writes(&call.name, &call.details));
    calls.sort_by_key(|call| call.order);
    let mut files: Vec<File> = Vec::new();
    let patches = calls
        .iter()
        .filter_map(|call| call.details.get("patch")?.as_str());
    for diff in patches.flat_map(parse) {
        let path = shown(diff.path(), &thread.cwd);
        let (added, removed) = (diff.additions(), diff.deletions());
        match files.iter_mut().find(|file| file.path == path) {
            Some(file) => {
                let count = |n: &str, more: usize| {
                    n.parse::<usize>()
                        .unwrap_or(0)
                        .saturating_add(more)
                        .to_string()
                };
                file.added = count(&file.added, added);
                file.removed = count(&file.removed, removed);
                if let Some(kept) = file.diff.as_mut() {
                    kept.hunks.extend(diff.hunks);
                }
            }
            None => files.push(File {
                path,
                status: EDITED.to_owned(),
                added: added.to_string(),
                removed: removed.to_string(),
                diff: Some(diff),
            }),
        }
    }
    files
}

/// A patch's path as the chat's: relative under `cwd`, else whole.
fn shown(path: &str, cwd: &str) -> String {
    let path = path
        .strip_prefix("a/")
        .or_else(|| path.strip_prefix("b/"))
        .unwrap_or(path);
    let root = cwd.trim_end_matches('/');
    let rest = path
        .strip_prefix(root)
        .and_then(|rest| rest.strip_prefix('/'));
    match rest.filter(|rest| !root.is_empty() && !rest.is_empty()) {
        Some(rest) => rest.to_owned(),
        None => path.to_owned(),
    }
}
