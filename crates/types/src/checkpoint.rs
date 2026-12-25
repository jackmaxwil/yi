use serde::{Deserialize, Serialize};

use crate::edits::EditsKind;

/// The `custom{checkpoint}` entry payload (design §7.7): one shadow-gitdir
/// tree id and the moment it was taken.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointData {
    pub tree: String,
    pub at: CheckpointAt,
    /// On `Undo` only: the tree the restore left, so a redo moves only what the undo moved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// The `main` lane's leaf when the capture ran, so a turn pairs with the conversation it
    /// opened on even after a rewind moved the lane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leaf: Option<String>,
    /// The folder the tree is of: a session's own checkout, or the one it was started in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    /// On `TurnEnd` only: the milliseconds the capture took that turned the turn's snapshots off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps_off: Option<u64>,
}

/// `Undo` marks the state a restore replaced, which is what makes `yi undo`
/// itself undoable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckpointAt {
    TurnStart,
    TurnEnd,
    Undo,
    #[serde(untagged)]
    Other(String),
}

pub const CHECKPOINT_ENTRY_TYPE: &str = "checkpoint";

impl crate::entry::CustomRecord for CheckpointData {
    const TYPE: &'static str = CHECKPOINT_ENTRY_TYPE;
}

/// The `custom{tree_snapshot}` entry payload: a tree captured after a mutating tool call. Restore
/// scope stays the turn's pair of checkpoints, so `/undo` never reads one of these.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeSnapshot {
    pub tree: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
    /// The folder the tree is of, as in [`CheckpointData::root`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
}

pub const TREE_SNAPSHOT_ENTRY_TYPE: &str = "tree_snapshot";

impl crate::entry::CustomRecord for TreeSnapshot {
    const TYPE: &'static str = TREE_SNAPSHOT_ENTRY_TYPE;
}

/// The `custom{file_saved}` entry payload: a person's save of one file. `was` and `now` are trees
/// of the checkpoint store holding that file alone, before and after, kept as snapshots are.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSaved {
    pub root: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<String>,
    pub now: String,
    /// The milliseconds at which the file was written, which the record itself is made after.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    /// The change to several files it was a part of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<EditsKind>,
}

pub const FILE_SAVED_ENTRY_TYPE: &str = "file_saved";

impl crate::entry::CustomRecord for FileSaved {
    const TYPE: &'static str = FILE_SAVED_ENTRY_TYPE;
}

/// The `custom{merged_in}` entry payload: a merge the person finished in the folder `root`. `was`
/// and `now` are the repository's own trees before and after it, which git lists as commits.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergedIn {
    pub root: String,
    pub was: String,
    pub now: String,
    /// The milliseconds at which the folder had it.
    pub at: u64,
}

pub const MERGED_IN_ENTRY_TYPE: &str = "merged_in";

impl crate::entry::CustomRecord for MergedIn {
    const TYPE: &'static str = MERGED_IN_ENTRY_TYPE;
}
