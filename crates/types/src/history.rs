//! `_yi/history`: one file's versions as Yi and git recorded them, what one changed, and the text
//! of one to put back into the file's draft.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::url::version_path;

pub const HISTORY_METHOD: &str = "_yi/history";
/// Rows one page lists; `next` asks for the page after it.
pub const HISTORY_PAGE: usize = 50;

/// `_yi/history` params: the session whose folder `path` is under, and what is asked of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryParams {
    pub session_id: String,
    pub path: String,
    #[serde(flatten)]
    pub ask: HistoryAsk,
}

/// A version is an address: `checkpoint://<tree or saved content>/<path>`, `git://<commit>/<path>`,
/// or `local://<path>` for the file as it is on disk now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
pub enum HistoryAsk {
    /// The newest page, or the one after the row `after` names.
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
    },
    /// The patch from one version to another; null is a file that was not there.
    Compare {
        was: Option<String>,
        now: Option<String>,
    },
    /// The whole text of one version, as an editor of the file holds it.
    Text { version: String },
}

/// `_yi/history` result: a page of rows, a `patch` or a `text`, whichever was asked for.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryResult {
    #[serde(default)]
    pub path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<HistoryRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// Rows on every page together.
    #[serde(default)]
    pub total: u64,
    /// What the list or the patch leaves out, each a `[…]` row to show as it is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One change to the file's content, newest first in a list.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryRow {
    pub id: String,
    pub kind: HistoryKind,
    /// Unix milliseconds.
    pub at: u64,
    /// The step, the turn's first words, or the commit's subject.
    pub title: String,
    /// The versions on either side of the change; null is a file that was not there.
    pub was: Option<String>,
    pub now: Option<String>,
    /// The file's name then, where it was another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The name of the chat `session` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    /// The first words of the turn a step ran in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
    /// A commit's author.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<u64>,
    /// The change was made to another checkout's copy of the file, not to the one asked about.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub elsewhere: bool,
    /// Why the row says less than it could, a `[…]` row to show as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HistoryKind {
    /// One step of a turn.
    #[default]
    Step,
    /// A turn whose steps are not told apart.
    Turn,
    /// Files a person put back with undo.
    Undo,
    /// A person's save.
    Save,
    Commit,
    #[serde(untagged)]
    Other(String),
}

impl HistoryRow {
    /// Who made the change, as every app says it.
    #[must_use]
    pub fn who(&self) -> &str {
        match &self.kind {
            HistoryKind::Step | HistoryKind::Turn => "Yi",
            HistoryKind::Save | HistoryKind::Undo => "You",
            HistoryKind::Commit => self.by.as_deref().unwrap_or("Commit"),
            HistoryKind::Other(kind) => kind,
        }
    }

    /// The name the change took the file from, where it gave it another.
    #[must_use]
    pub fn renamed_from(&self) -> Option<String> {
        let path = |version: &Option<String>| {
            let (_, rest) = version.as_deref()?.split_once("://")?;
            Some(version_path(rest.split_once('/')?.1))
        };
        path(&self.was).filter(|was| path(&self.now).is_some_and(|now| now != *was))
    }

    /// The line under the title: who, the turn, the chat and where, whichever are known.
    #[must_use]
    pub fn under(&self) -> String {
        // A chat with no name of its own goes by its first turn's words, said once.
        let chat = self
            .chat
            .as_ref()
            .filter(|chat| self.turn.as_ref() != Some(chat));
        let chat = chat.map(|chat| format!("in {chat}"));
        let copy = self.elsewhere.then(|| "its own copy".to_owned());
        let was = self.path.as_ref().map(|path| format!("then {path}"));
        let who = Some(self.who().to_owned());
        let from = self
            .renamed_from()
            .map(|from| format!("renamed from {from}"));
        let parts: Vec<String> = [who, from, self.turn.clone(), chat, copy, was]
            .into_iter()
            .flatten()
            .collect();
        parts.join(" · ")
    }

    /// The version a restore puts back: what the change left, or what a deletion took away.
    #[must_use]
    pub fn version(&self) -> Option<&str> {
        self.now.as_deref().or(self.was.as_deref())
    }

    /// What putting [`Self::version`] back is called.
    #[must_use]
    pub fn back(&self) -> &'static str {
        match self.now {
            Some(_) => "restore this version",
            None => "bring the file back",
        }
    }

    /// How a line of the file answers "who wrote this", in one sentence.
    #[must_use]
    pub fn wrote(&self) -> String {
        format!("{} · {}", self.title, self.under())
    }
}
