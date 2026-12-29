//! A proposed change to one or more files, the `_yi/edits` verb: seen as a diff a file, then made
//! only while every file still holds the text it was proposed on.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const EDITS_METHOD: &str = "_yi/edits";

/// `_yi/edits` params: the session whose folder the files are under, the proposal, and what to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditsParams {
    pub session_id: String,
    pub files: Vec<FileEdits>,
    #[serde(flatten)]
    pub ask: EditsAsk,
    /// What the change is, for the files' timelines; absent for a replace. One that is named is
    /// made whole or not at all, where a replace leaves out what it cannot reach.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<EditsKind>,
}

/// What a change that is no replace was asked for as.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EditsKind {
    Rename,
    Fix,
    Format,
    /// Puts back what one of the others made.
    Undo,
    #[serde(untagged)]
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
pub enum EditsAsk {
    /// A diff a file; nothing is written.
    Preview,
    /// Makes the edits whose ids `keep` holds, or all of them where it is absent.
    Apply {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep: Option<Vec<String>>,
    },
}

/// The edits to one file. Offsets are bytes of the text named by `hash`: what the file reads as in
/// an editor, a person's unsaved text where one is kept.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEdits {
    pub path: String,
    /// Absent in a preview of whatever the file says now; an apply is refused without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    pub edits: Vec<Edit>,
}

/// Replaces `cut` bytes at `at` with `put`; every offset is into the text before any edit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Edit {
    pub id: String,
    pub at: usize,
    pub cut: usize,
    pub put: String,
}

/// `_yi/edits` result: every file asked about, and the edits that put back what was made.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditsResult {
    pub files: Vec<EditedFile>,
    /// Another proposal, held to the same checks: applying it undoes this one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub undo: Vec<FileEdits>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditedFile {
    pub path: String,
    pub state: EditState,
    /// The hash of the text the file reads as now.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hash: String,
    /// Edits asked of this file, after `keep`.
    pub edits: usize,
    /// The change is to the person's unsaved text; the file on disk is as it was.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsaved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
    /// Why it was not made, or which part was not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// How one file of a proposal stands. Only `Made` files were changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EditState {
    /// It can be made; nothing was written.
    #[default]
    Ready,
    Made,
    /// The file says something else than the proposal was made on.
    Moved,
    /// It cannot be edited, for the reason in `why`.
    Refused,
    /// The write failed, for the reason in `why`.
    Failed,
    /// Left as it was, since another file stopped the whole.
    Untouched,
    #[serde(untagged)]
    Other(String),
}

impl EditState {
    fn stops(&self) -> bool {
        !matches!(self, Self::Ready | Self::Made | Self::Untouched)
    }
}

impl FileEdits {
    /// `text` with the edits made; none where they do not fit it.
    #[must_use]
    pub fn made_in(&self, text: &str) -> Option<String> {
        let (mut out, mut from) = (String::with_capacity(text.len()), 0_usize);
        for edit in &self.edits {
            out.push_str(text.get(from..edit.at)?);
            out.push_str(&edit.put);
            from = edit.at.checked_add(edit.cut)?;
        }
        out.push_str(text.get(from..)?);
        Some(out)
    }
}

impl EditsResult {
    /// The files that stopped the whole, none when all of it was made.
    pub fn stopped(&self) -> impl Iterator<Item = &EditedFile> {
        self.files.iter().filter(|file| file.state.stops())
    }

    /// Those files, and the ones a part of the change was left out of.
    pub fn told(&self) -> impl Iterator<Item = &EditedFile> {
        (self.files.iter()).filter(|file| file.why.is_some() || file.state.stops())
    }

    /// Edits made, and the files they were made in.
    #[must_use]
    pub fn made(&self) -> (usize, usize) {
        let made = (self.files.iter()).filter(|file| file.state == EditState::Made);
        made.fold((0, 0), |(edits, files), file| {
            (
                edits.saturating_add(file.edits),
                files.saturating_add(usize::from(file.edits > 0)),
            )
        })
    }
}
