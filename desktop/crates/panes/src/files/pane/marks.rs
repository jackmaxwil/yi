//! What the agent did to each file, read from the thread's tool calls.

use std::collections::BTreeMap;

use yd_core::reduce::threads::Thread;
use yd_core::reduce::turns::ToolState;

/// One file's marks: whether it was read, whether it was edited, whether a write runs now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Mark {
    pub read: bool,
    pub edited: bool,
    pub writing: bool,
}

/// Each path the thread's `read`, `edit` and `write` calls named, relative to `root`, the
/// folder it works in.
pub fn marks(thread: &Thread, root: &str) -> BTreeMap<String, Mark> {
    let mut marks = BTreeMap::<String, Mark>::new();
    for call in thread.transcript.tools.values() {
        let Some(path) = call.args.get("path").and_then(|p| p.as_str()) else {
            continue;
        };
        let (read, edit) = (
            call.name == "read",
            matches!(call.name.as_str(), "edit" | "write"),
        );
        if !read && !edit {
            continue;
        }
        let path = path
            .strip_prefix(root)
            .map_or(path, |p| p.trim_start_matches('/'));
        let mark = marks
            .entry(path.trim_start_matches("./").to_owned())
            .or_default();
        if read {
            mark.read = true;
        } else {
            mark.edited = true;
            mark.writing |= matches!(call.state, ToolState::Running | ToolState::Asking);
        }
    }
    marks
}
