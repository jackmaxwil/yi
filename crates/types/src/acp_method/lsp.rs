use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::text;
use crate::search::SearchFile;

pub const LSP_METHOD: &str = "_yi/lsp";
pub const LSP_CANCEL_METHOD: &str = "_yi/lsp_cancel";
pub const LSP_PERMIT_METHOD: &str = "_yi/lsp_permit";
/// The update that tells an app a language server has something new to say.
pub const LSP_CHANGED: &str = "_yi/lsp_changed";

fn unset<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// One question to the language server of a file. Lines and columns count from 1, columns in
/// characters.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpLspParams {
    #[serde(default, deserialize_with = "text")]
    pub session_id: String,
    #[serde(default, deserialize_with = "text")]
    pub operation: String,
    #[serde(default, deserialize_with = "text", skip_serializing_if = "unset")]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub col: Option<u32>,
    /// The end of a selection, for `format` and `codeActions`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_col: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_name: Option<String>,
    /// What `symbols` looks for, the character that opened `completion` or `signature`, or the
    /// server `restart` ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// The hash of the text on the asker's screen; the answer is about that text or is `stale`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub over: Option<String>,
    /// The item `resolve` asks the rest of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The asker's own name for this question, for `_yi/lsp_cancel`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    /// The person's answer for this folder, for `trust`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trusted: Option<bool>,
    /// The name `rename` changes: another word at the place asked about is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_name: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpLspPermitParams {
    #[serde(default, deserialize_with = "text")]
    pub owner: String,
    #[serde(default, deserialize_with = "text")]
    pub root: String,
    #[serde(default, deserialize_with = "text")]
    pub action: String,
    #[serde(default)]
    pub max_servers: Option<usize>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpLspPermitResult {
    pub admitted: bool,
    pub retry_after_ms: Option<u64>,
    pub released: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Where a thing is in a file: from 1, columns in characters, the end just past the last one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspSpan {
    pub line: u32,
    pub col: u32,
    pub end_line: u32,
    pub end_col: u32,
}

/// One replacement in one file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspEdit {
    #[serde(default, deserialize_with = "text")]
    pub path: String,
    #[serde(default)]
    pub at: LspSpan,
    #[serde(default, deserialize_with = "text")]
    pub put: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One thing a language server said: a problem, a place, a symbol, a completion or a fix.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspItem {
    /// From the session's folder, or whole when the file is outside it.
    #[serde(default, deserialize_with = "text", skip_serializing_if = "unset")]
    pub path: String,
    /// The file is outside the session's folder: it can be read, not edited.
    #[serde(default, skip_serializing_if = "unset")]
    pub outside: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<LspSpan>,
    #[serde(default, deserialize_with = "text")]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docs: Option<String>,
    /// A problem's `error`, `warning`, `info` or `hint`; a symbol's or completion's kind; a
    /// server's `ready`, `starting` or `failed`, with how it stands in `docs`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// What `resolve` takes to give the rest of this item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// How deep a symbol sits in the outline, from 0.
    #[serde(default, skip_serializing_if = "unset")]
    pub depth: u32,
    /// What a completion is matched by, when that is not its text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    /// The part of a signature's text that is typed next, in characters from 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<[u32; 2]>,
    #[serde(default, skip_serializing_if = "unset")]
    pub preferred: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<LspEdit>,
    /// The same edits file by file, as `_yi/edits` takes them, when they reach past the file that
    /// was asked about.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<SearchFile>,
    /// What a server can do, in words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub can: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/lsp` result: what the server said, for a screen.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpLspResult {
    /// The model's bounded text and its page, which a host sends no app any more.
    #[serde(default, deserialize_with = "text", skip_serializing_if = "unset")]
    pub text: String,
    #[serde(default, deserialize_with = "text")]
    pub operation: String,
    /// `ready`, or why there is no answer: `starting`, `stale`, `cancelled`, `missing`, `full`,
    /// `off`, `failed`, or `unanswered` for this one question, with `note` saying it in words.
    #[serde(default, deserialize_with = "text")]
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default)]
    pub items: Vec<LspItem>,
    /// How many there were, when `items` holds fewer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// The text the answer is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// `restricted`, `trusted`, or `unasked` while nobody has said for this folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust: Option<String>,
    /// What this machine cannot keep a server of an unanswered folder from, in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lacks: Option<String>,
    #[serde(default, deserialize_with = "text", skip_serializing_if = "unset")]
    pub provenance: String,
    #[serde(default, deserialize_with = "text", skip_serializing_if = "unset")]
    pub freshness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returned_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/lsp_changed`: ask again about `path`, or about every open file when there is none.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpLspChanged {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
