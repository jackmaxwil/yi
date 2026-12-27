use std::io;
use std::path::{Path, PathBuf};

use crate::catastrophic::{Act, LINK_HOPS, ReadGate, beneath_via};

impl ReadGate {
    /// [`ReadGate::open`]'s judgement alone, so a caller refuses a guarded name before its own
    /// checks can say anything about what the name is.
    pub fn judge_read(&self, path: &Path, walls: &[PathBuf]) -> io::Result<()> {
        self.guard_resolved(&std::fs::canonicalize(path)?, walls, Act::Read)
    }

    /// Refused only for a key store somewhere below it, never as or inside a guarded tree: each
    /// of its subfolders is judged on its own.
    pub fn holds_store_below(&self, path: &Path) -> bool {
        self.denies(path) && !beneath_via(&self.trees, &self.tree_ids, path, LINK_HOPS)
    }
}
