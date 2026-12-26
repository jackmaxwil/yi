use std::collections::HashSet;
use std::sync::Arc;

use super::format::{FileTag, compute_file_hash};
use super::rebase::LineMap;

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub path: String,
    /// Invariant: shared, not copied, so a snapshot clone costs a pointer: an edit's reply
    /// reads the same text the tag minted from.
    pub text: Arc<str>,
    pub hash: FileTag,
    pub seen_lines: Option<HashSet<u64>>,
    pub clipped_lines: HashSet<u64>,
    /// Invariant: lines a kernel program's `read` returned, which only a program's edit may
    /// anchor to; the model's own edits still answer to `seen_lines` alone.
    pub program_lines: HashSet<u64>,
}

/// What a version had shown, on the line numbers of the text that replaced it.
#[derive(Default)]
pub(crate) struct Moved {
    pub(crate) seen: Vec<u64>,
    pub(crate) clipped: Vec<u64>,
    pub(crate) program: Vec<u64>,
}

impl Snapshot {
    /// A line whose text changed maps to nothing, so it has to be shown again.
    pub(crate) fn moved(&self, map: &LineMap) -> Moved {
        let rebased = |lines: &mut dyn Iterator<Item = &u64>| -> Vec<u64> {
            lines.filter_map(|line| map.line(*line)).collect()
        };
        Moved {
            seen: rebased(&mut self.seen_lines.iter().flatten()),
            clipped: rebased(&mut self.clipped_lines.iter()),
            program: rebased(&mut self.program_lines.iter()),
        }
    }

    /// Incident: a formatter or a shell command moved the tag, and 110 of 245 "never displayed"
    /// refusals cited a line an earlier tag had shown; a view adds to those that did not change.
    fn show(&mut self, carried: Option<Moved>, view: Option<&[u64]>) {
        if let Some(carried) = carried {
            let whole = |line: &u64| view.is_some_and(|view| view.contains(line));
            merge_seen_lines(self, Some(&carried.seen));
            self.clipped_lines
                .extend(carried.clipped.into_iter().filter(|line| !whole(line)));
            self.program_lines.extend(carried.program);
        }
        merge_seen_lines(self, view);
    }
}

fn merge_seen_lines(snapshot: &mut Snapshot, lines: Option<&[u64]>) {
    let Some(lines) = lines else { return };
    let set = snapshot.seen_lines.get_or_insert_with(HashSet::new);
    set.extend(lines.iter().copied());
}

// Wide sessions touch far more than a few dozen files, and evicting a path downgrades a real
// in-session tag to a misleading rejection. MAX_TOTAL_BYTES still bounds retention.
const MAX_PATHS: usize = 256;
const MAX_VERSIONS_PER_PATH: usize = 4;
const MAX_TOTAL_BYTES: usize = 64 * 1024 * 1024;

/// Per-path history is a short ring of full-file versions, path tracking LRU-bounded. Two
/// texts colliding on the 16-bit tag stay separate: the tag indexes, it does not identify.
#[derive(Default, Clone)]
pub struct SnapshotStore {
    paths: Vec<(String, Vec<Snapshot>)>,
}

impl SnapshotStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn touch(&mut self, path: &str) -> Option<&mut Vec<Snapshot>> {
        let position = self.paths.iter().position(|(name, _)| name == path)?;
        let entry = self.paths.remove(position);
        self.paths.insert(0, entry);
        self.paths.first_mut().map(|(_, history)| history)
    }

    fn total_bytes(&self) -> usize {
        self.paths
            .iter()
            .flat_map(|(_, history)| history.iter())
            .map(|snapshot| snapshot.text.len())
            .sum()
    }

    fn evict(&mut self) {
        while self.paths.len() > MAX_PATHS
            || (self.total_bytes() > MAX_TOTAL_BYTES && self.paths.len() > 1)
        {
            self.paths.pop();
        }
    }

    pub fn head(&self, path: &str) -> Option<&Snapshot> {
        self.paths
            .iter()
            .find(|(name, _)| name == path)
            .and_then(|(_, history)| history.first())
    }

    /// When two distinct texts collide on the 16-bit tag, the most recent wins.
    pub fn by_hash(&self, path: &str, hash: FileTag) -> Option<&Snapshot> {
        self.paths
            .iter()
            .find(|(name, _)| name == path)
            .and_then(|(_, history)| history.iter().find(|version| version.hash == hash))
    }

    pub fn by_content(&self, path: &str, full_text: &str) -> Option<&Snapshot> {
        self.paths
            .iter()
            .find(|(name, _)| name == path)
            .and_then(|(_, history)| {
                history
                    .iter()
                    .find(|version| version.text.as_ref() == full_text)
            })
    }

    /// The version whose lines are `full_text`'s up to trailing whitespace, which the tag
    /// ignores too: a formatter that strips a trailing space moves no line a view showed.
    pub fn by_lines(&self, path: &str, full_text: &str) -> Option<&Snapshot> {
        fn trimmed(text: &str) -> Vec<&str> {
            text.split('\n').map(str::trim_end).collect()
        }
        (self.by_content(path, full_text)).or_else(|| {
            let (_, history) = self.paths.iter().find(|(name, _)| name == path)?;
            let wanted = trimmed(full_text);
            let hash = compute_file_hash(full_text);
            (history.iter())
                .find(|version| version.hash == hash && trimmed(&version.text) == wanted)
        })
    }

    /// Every retained version whose tag equals `hash`, across all paths —
    /// tag-based path recovery for a section naming a path that does not exist.
    pub fn find_by_hash(&self, hash: FileTag) -> Vec<&Snapshot> {
        self.paths
            .iter()
            .flat_map(|(_, history)| history.iter())
            .filter(|version| version.hash == hash)
            .collect()
    }

    pub fn record(&mut self, path: &str, full_text: &str, seen_lines: Option<&[u64]>) -> FileTag {
        let hash = compute_file_hash(full_text);
        // Incident: one 20 MiB view outweighed the byte budget alone, and eviction dropped every
        // other path's tags to keep it; a text past the read cap is never held.
        if full_text.len() > crate::tool::READ_FILE_CAP {
            return hash;
        }
        if self.touch(path).is_none() {
            self.paths.insert(0, (path.to_owned(), Vec::new()));
        }
        let Some((_, history)) = self.paths.first_mut() else {
            return hash;
        };
        let carried = seen_lines
            .and(history.first())
            .filter(|head| head.text.as_ref() != full_text)
            .map(|head| head.moved(&LineMap::between(&head.text, full_text)));
        // Dedup requires full-text equality, not tag equality: fusing two texts sharing a
        // 4-hex tag corrupts seen-lines and misresolves which snapshot a tag names.
        if let Some(position) = history
            .iter()
            .position(|version| version.hash == hash && version.text.as_ref() == full_text)
        {
            let mut existing = history.remove(position);
            existing.show(carried, seen_lines);
            history.insert(0, existing);
            return hash;
        }
        let mut snapshot = Snapshot {
            path: path.to_owned(),
            text: Arc::from(full_text),
            hash,
            seen_lines: None,
            program_lines: HashSet::new(),
            clipped_lines: HashSet::new(),
        };
        snapshot.show(carried, seen_lines);
        history.insert(0, snapshot);
        history.truncate(MAX_VERSIONS_PER_PATH);
        self.evict();
        hash
    }

    pub fn record_seen_lines(&mut self, path: &str, hash: FileTag, lines: &[u64]) {
        if let Some(history) = self
            .paths
            .iter_mut()
            .find(|(name, _)| name == path)
            .map(|(_, history)| history)
            && let Some(version) = history.iter_mut().find(|snapshot| snapshot.hash == hash)
        {
            merge_seen_lines(version, Some(lines));
        }
    }

    pub fn record_clipped_lines(&mut self, path: &str, hash: FileTag, lines: &[u64]) {
        if let Some(history) = self
            .paths
            .iter_mut()
            .find(|(name, _)| name == path)
            .map(|(_, history)| history)
            && let Some(version) = history.iter_mut().find(|snapshot| snapshot.hash == hash)
        {
            version.clipped_lines.extend(lines.iter().copied());
        }
    }

    pub fn record_program_lines(&mut self, path: &str, hash: FileTag, lines: &[u64]) {
        let history = self.paths.iter_mut().find(|(name, _)| name == path);
        if let Some((_, history)) = history
            && let Some(version) = history.iter_mut().find(|snapshot| snapshot.hash == hash)
        {
            version.program_lines.extend(lines.iter().copied());
        }
    }

    pub fn invalidate(&mut self, path: &str) {
        self.paths.retain(|(name, _)| name != path);
    }

    /// Move retained history from `from` to `to` so tags minted from reads of
    /// the source path stay valid at the destination after a file move.
    pub fn relocate(&mut self, from: &str, to: &str) {
        let Some(position) = self.paths.iter().position(|(name, _)| name == from) else {
            return;
        };
        let (_, source_history) = self.paths.remove(position);
        if source_history.is_empty() {
            return;
        }
        let relocated: Vec<Snapshot> = source_history
            .into_iter()
            .map(|version| Snapshot {
                path: to.to_owned(),
                ..version
            })
            .collect();
        match self.paths.iter_mut().find(|(name, _)| name == to) {
            None => self.paths.insert(0, (to.to_owned(), relocated)),
            Some((_, dest_history)) => {
                let mut seen: HashSet<FileTag> = HashSet::new();
                let mut merged: Vec<Snapshot> = Vec::new();
                for version in relocated.into_iter().chain(dest_history.drain(..)) {
                    if seen.insert(version.hash) {
                        merged.push(version);
                    }
                }
                merged.truncate(MAX_VERSIONS_PER_PATH);
                *dest_history = merged;
            }
        }
    }

    pub fn clear(&mut self) {
        self.paths.clear();
    }
}
