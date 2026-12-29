//! The params and results of the `_yi/*` methods a client of `yi acp` calls. Params read as the
//! handlers always read them: a field of the wrong type counts as absent, unknown keys are kept.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::plan::doc::Plan;
use crate::present;
use crate::todo::TodoList;

pub mod lsp;
pub use lsp::{
    AcpLspChanged, AcpLspParams, AcpLspPermitParams, AcpLspPermitResult, AcpLspResult,
    LSP_CANCEL_METHOD, LSP_CHANGED, LSP_METHOD, LSP_PERMIT_METHOD, LspEdit, LspItem, LspSpan,
};

/// Params that are not an object read as all-absent, as a field lookup on them always did; the
/// lenient fields below never refuse, so an object always decodes.
pub fn parse_params<T: DeserializeOwned + Default>(params: &Value) -> T {
    match params {
        Value::Object(_) => T::deserialize(params).unwrap_or_default(),
        _ => T::default(),
    }
}

/// A string field; `""` when absent or not a string.
pub(crate) fn text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(value.as_str().unwrap_or_default().to_owned())
}

/// A string field; `None` when absent or not a string.
fn some_text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(Value::deserialize(deserializer)?
        .as_str()
        .map(str::to_owned))
}

/// True only for a JSON `true`.
fn flag<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    Ok(Value::deserialize(deserializer)?.as_bool() == Some(true))
}

/// The strings of an array, in order; anything else in it, or a non-array, counts for nothing.
fn strings<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    let value = Value::deserialize(deserializer)?;
    let items = value.as_array().map_or(&[][..], Vec::as_slice);
    Ok(items
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect())
}

/// The whole numbers of an array that fit a line number; anything else counts for nothing.
fn line_numbers<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u32>, D::Error> {
    let value = Value::deserialize(deserializer)?;
    let items = value.as_array().map_or(&[][..], Vec::as_slice);
    let lines = items.iter().filter_map(Value::as_u64);
    Ok(lines.filter_map(|line| u32::try_from(line).ok()).collect())
}

/// A rewrite length; `None` when absent or not one of the three.
fn length<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<crate::config::RewriteLength>, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(deserializer)?).ok())
}

/// `_yi/steer` params. `prompt` is ACP content blocks, read for images as `session/prompt` reads.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpSteerParams {
    #[serde(default, deserialize_with = "text")]
    pub session_id: String,
    #[serde(default, deserialize_with = "text")]
    pub text: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub prompt: Value,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/rewind` params: `files` restores the files from before `entryId` too.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpRewindParams {
    #[serde(default, deserialize_with = "text")]
    pub session_id: String,
    #[serde(default, deserialize_with = "text")]
    pub entry_id: String,
    #[serde(default, deserialize_with = "flag")]
    pub files: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/rewind` result: `restored` describes the files put back, null when none were asked for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpRewindResult {
    pub leaf_id: Option<String>,
    pub unsent: Option<String>,
    pub summarizing: bool,
    pub restored: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/unqueue` params: the `_yi/queue` prompt, by the message id its reply named, to drop.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpUnqueueParams {
    #[serde(default, deserialize_with = "text")]
    pub session_id: String,
    #[serde(default, deserialize_with = "text")]
    pub message_id: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/child_replay` and `_yi/child_abort` params.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpChildParams {
    #[serde(default, deserialize_with = "text")]
    pub session_id: String,
    #[serde(default, deserialize_with = "text")]
    pub child_id: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpChildAnswerParams {
    #[serde(default, deserialize_with = "text")]
    pub session_id: String,
    #[serde(default, deserialize_with = "text")]
    pub child_id: String,
    #[serde(default, deserialize_with = "text")]
    pub question_id: String,
    #[serde(default, deserialize_with = "text")]
    pub text: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/plan` params: `submit` hands the whole params object to the plan service as its request.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPlanParams {
    #[serde(default, deserialize_with = "text")]
    pub session_id: String,
    #[serde(default, deserialize_with = "text")]
    pub action: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/plan` result for a read; a submit answers with the plan service's own reply.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpPlanResult {
    pub plan: Plan,
    pub subplans: Vec<Plan>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpTodoResult {
    pub list: Option<TodoList>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpKernelExecuteParams {
    #[serde(default, deserialize_with = "text")]
    pub session_id: String,
    #[serde(default, deserialize_with = "text")]
    pub code: String,
    /// A client's own name for the cell, carried back on the ask about it as `_meta.yi.cell`.
    #[serde(
        default,
        deserialize_with = "some_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub token: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/kernel_execute` result: the cell's output arrives as `ipython` tool events under `callId`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpKernelExecuteResult {
    pub call_id: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpTrackedParams {
    #[serde(default, deserialize_with = "text")]
    pub session_id: String,
    #[serde(default, deserialize_with = "text")]
    pub root: String,
    #[serde(default, deserialize_with = "strings")]
    pub paths: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/tracked` result: one flag per path, in the order asked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpTrackedResult {
    pub tracked: Vec<bool>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpWhyParams {
    #[serde(default, deserialize_with = "text")]
    pub session_id: String,
    #[serde(default, deserialize_with = "text")]
    pub path: String,
    #[serde(default, deserialize_with = "line_numbers")]
    pub lines: Vec<u32>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/why` result: the first `cap` lines answered, the rest handed back in `unasked`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpWhyResult {
    pub path: String,
    pub answers: Vec<AcpWhyAnswer>,
    pub cap: u64,
    pub unasked: Vec<u32>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One line's answer: the commit that wrote it, a line not yet committed, or why blame failed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AcpWhyAnswer {
    Found {
        line: u32,
        commit: String,
        subject: String,
        todo: Option<String>,
        goal: Option<String>,
    },
    Uncommitted {
        line: u32,
        uncommitted: bool,
        /// The turn or save that wrote the line, where Yi recorded it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<Box<crate::history::HistoryRow>>,
        /// Why `by` is not known, where the look back stopped at a limit.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    Failed {
        line: u32,
        error: String,
    },
    Other(Map<String, Value>),
}

/// `_yi/slash` params: one slash line, verb first, without the slash.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpSlashParams {
    #[serde(default, deserialize_with = "text")]
    pub session_id: String,
    #[serde(default, deserialize_with = "text")]
    pub line: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpHeartbeatParams {
    #[serde(default, deserialize_with = "text")]
    pub session_id: String,
    #[serde(default, deserialize_with = "text")]
    pub command: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/goal` params: the goal service reads the whole object, `action` naming what it does.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpGoalParams {
    #[serde(default, deserialize_with = "text")]
    pub session_id: String,
    #[serde(default, deserialize_with = "text")]
    pub action: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/goal` result: the goal service's JSON as it wrote it, `remainingTokens` included.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpGoalResult {
    pub goal: Value,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/rewrite` params; a missing or unknown `length`, or a `draft` that is not text, is refused.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpRewriteParams {
    #[serde(default, deserialize_with = "text")]
    pub session_id: String,
    #[serde(
        default,
        deserialize_with = "some_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub draft: Option<String>,
    #[serde(
        default,
        deserialize_with = "length",
        skip_serializing_if = "Option::is_none"
    )]
    pub length: Option<crate::config::RewriteLength>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/rewrite` result: the rewritten `text`, or the `reason` no rewrite ran.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpRewriteResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/suggest` result: the suggested `text`, null when nothing follows plainly, or the
/// `reason` no suggestion ran.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpSuggestResult {
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The `text` reply of `_yi/child_answer`, `_yi/slash` and `_yi/heartbeat`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpTextResult {
    pub text: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The `{}` a method answers with when it has nothing to say.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AcpEmptyResult {
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The `_meta.yi` a client sends on `session/new`, `session/resume` and `session/prompt`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AcpRequestMeta {
    #[serde(default)]
    pub yi: AcpRequestYiMeta,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `shows`: the client answers `_yi/show`; `replayUpdates: false` skips the standard replay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpRequestYiMeta {
    #[serde(default, deserialize_with = "flag")]
    pub shows: bool,
    #[serde(default = "yes", deserialize_with = "not_false")]
    pub replay_updates: bool,
    /// Each run's idle `state_update` carries its [`crate::acp_update::AcpTurn`], for this
    /// client's attachment only: every `session/new` or `session/resume` sets it afresh.
    #[serde(
        default,
        deserialize_with = "flag",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub turns: bool,
    /// On `session/resume`: `_yi/replay` frames of the active branch after this entry id, a
    /// cursor offsets cannot be; an id off that branch refuses the resume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_after: Option<String>,
    /// A prompt's JSON schema: its instruction rides that prompt's own message, the prompt runs
    /// alone, and that run's record, for this prompt's client only, names its checked answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<Value>,
    /// A prompt's check commands, the launcher's and never the model's: each reruns after the
    /// prompt's run until it exits 0, the run re-prompted with the red one's evidence.
    #[serde(
        default,
        deserialize_with = "strings",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub check: Vec<String>,
    /// On `session/new`: that one session's [`AcpLaunchWords`], kept raw here so a word of the
    /// wrong shape refuses the session instead of reading as absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<Value>,
    /// On `session/cancel`: the stopped run's end starts the user's steers queued behind it,
    /// which a plain cancel leaves for the next turn.
    #[serde(
        default,
        deserialize_with = "flag",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub send_queued: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The words a `session/new` binds to that one session as `yi acp`'s launch flags bind its root;
/// a daemon's worker holds many sessions, so a flag would bind them all. Unknown keys refuse.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpLaunchWords {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny_write: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny_read: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny_url: Vec<String>,
    /// `permissions.allow` entries, `TOOL PATTERN`, for this session only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<crate::plan::doc::TokenBudget>,
    /// The session's wall clock in whole seconds from each build of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_s: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub here: bool,
    /// `none` or `worktree`, as `--isolation` takes them for a root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolation: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn yes() -> bool {
    true
}

impl Default for AcpRequestYiMeta {
    fn default() -> Self {
        Self {
            shows: false,
            replay_updates: true,
            turns: false,
            replay_after: None,
            schema: None,
            check: Vec::new(),
            launch: None,
            send_queued: false,
            extra: Map::new(),
        }
    }
}

/// False only for a JSON `false`.
fn not_false<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    Ok(Value::deserialize(deserializer)?.as_bool() != Some(false))
}

/// What Yi reads of `session/new` and `session/resume` params beside ACP's own: `replayFrom`
/// replays when present and not null, from its offset when a whole number, else from the start.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpSessionParams {
    #[serde(default, deserialize_with = "text")]
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub replay_from: Value,
    #[serde(rename = "_meta", default, deserialize_with = "meta")]
    pub meta: AcpRequestMeta,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A `_meta` that is not an object reads as none.
fn meta<'de, D: Deserializer<'de>>(deserializer: D) -> Result<AcpRequestMeta, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(deserializer)?).unwrap_or_default())
}

/// A request's `_meta.yi` read whole, or the field that does not read: [`AcpSessionParams`] reads a
/// malformed one as none, which on `session/new` would open a session without its launch words.
pub fn request_meta(params: &Value) -> Result<AcpRequestYiMeta, String> {
    let yi = match params.get("_meta") {
        None | Some(Value::Null) => return Ok(AcpRequestYiMeta::default()),
        Some(Value::Object(meta)) => meta.get("yi"),
        Some(other) => return Err(format!("_meta is {other}, not an object")),
    };
    let fields = match yi {
        None | Some(Value::Null) => return Ok(AcpRequestYiMeta::default()),
        Some(Value::Object(fields)) => fields,
        Some(other) => return Err(format!("_meta.yi is {other}, not an object")),
    };
    for (key, value) in fields {
        let alone = Value::Object(Map::from_iter([(key.clone(), value.clone())]));
        if let Err(why) = serde_json::from_value::<AcpRequestYiMeta>(alone) {
            return Err(format!("_meta.yi.{key} does not read: {why}"));
        }
    }
    serde_json::from_value(Value::Object(fields.clone())).map_err(|why| format!("_meta.yi: {why}"))
}

/// The first key one object of `json` names twice: a reader keeps the last copy and drops the
/// first unseen, so a request that repeats a key is refused rather than read either way.
pub fn duplicated_key(json: &str) -> Option<String> {
    serde_json::from_str::<Twice>(json).ok()?.0
}

struct Twice(Option<String>);

impl<'de> Deserialize<'de> for Twice {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(TwiceVisitor)
    }
}

struct TwiceVisitor;

impl<'de> serde::de::Visitor<'de> for TwiceVisitor {
    type Value = Twice;

    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("JSON")
    }
    fn visit_bool<E>(self, _: bool) -> Result<Twice, E> {
        Ok(Twice(None))
    }
    fn visit_i64<E>(self, _: i64) -> Result<Twice, E> {
        Ok(Twice(None))
    }
    fn visit_u64<E>(self, _: u64) -> Result<Twice, E> {
        Ok(Twice(None))
    }
    fn visit_f64<E>(self, _: f64) -> Result<Twice, E> {
        Ok(Twice(None))
    }
    fn visit_str<E>(self, _: &str) -> Result<Twice, E> {
        Ok(Twice(None))
    }
    fn visit_unit<E>(self) -> Result<Twice, E> {
        Ok(Twice(None))
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Twice, A::Error> {
        let mut found = None;
        while let Some(Twice(inner)) = seq.next_element()? {
            found = found.or(inner);
        }
        Ok(Twice(found))
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Twice, A::Error> {
        let (mut keys, mut found) = (std::collections::HashSet::new(), None);
        while let Some(key) = map.next_key::<String>()? {
            let Twice(inner) = map.next_value()?;
            found = found.or(inner);
            if !keys.insert(key.clone()) {
                found = found.or(Some(key));
            }
        }
        Ok(Twice(found))
    }
}

/// `session/list` result as a worker answers it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpSessionList {
    pub sessions: Vec<AcpListedSession>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `title` is the session's name, null when it has none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpListedSession {
    pub session_id: String,
    pub cwd: String,
    pub title: Option<String>,
    #[serde(rename = "_meta")]
    pub meta: AcpListedMeta,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpListedMeta {
    pub yi: AcpListedYi,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `attached`: the session is live in this worker; `createdAt` is epoch milliseconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpListedYi {
    pub attached: bool,
    pub created_at: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A JSON `true` or `false`; `None` for anything else or nothing.
fn some_bool<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<bool>, D::Error> {
    Ok(Value::deserialize(deserializer)?.as_bool())
}

/// `_yi/pending` params: without a `sessionId`, every attached session's asks.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPendingParams {
    #[serde(
        default,
        deserialize_with = "some_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub session_id: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/seen` params.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpSeenParams {
    #[serde(default, deserialize_with = "text")]
    pub session_id: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/pin` params: both `sessionId` and a bool `pinned` or the pin is refused; `cwd` lets a pin
/// name a session the daemon has not seen.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPinParams {
    #[serde(
        default,
        deserialize_with = "some_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub session_id: Option<String>,
    #[serde(
        default,
        deserialize_with = "some_bool",
        skip_serializing_if = "Option::is_none"
    )]
    pub pinned: Option<bool>,
    #[serde(
        default,
        deserialize_with = "some_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub cwd: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/pin` result: when the session was pinned, null once unpinned.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPinResult {
    pub pinned_ms: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/set_default` params: `value` `null` unsets the row; an absent one is refused. `was` is
/// the value the change was made from, refused once the row holds another; absent, none is asked.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AcpSetDefaultParams {
    #[serde(
        default,
        deserialize_with = "some_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub id: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub value: Option<Value>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub was: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/settings` and `_yi/set_default` result: every row of the settings page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpSettingsResult {
    pub rows: Vec<crate::settings::SettingRow>,
    /// Every `provider/id` the model search offers; empty on a save, which changes no list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/open` params: `name` is an app listed in config.json, handed `text`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AcpOpenParams {
    #[serde(default, deserialize_with = "text")]
    pub name: String,
    #[serde(default, deserialize_with = "text")]
    pub text: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/open` result: the command line the daemon started.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpOpenResult {
    pub argv: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/unpair` params: the paired device whose live connections close; `name` is required.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpUnpairParams {
    pub name: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/unpair` result: how many live connections of that device were closed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpUnpairResult {
    pub closed: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/worker_replace` params: the root whose worker moves to `binary`, or neither for the whole
/// server onto the file at its own path; one alone is refused.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AcpWorkerReplaceParams {
    #[serde(
        default,
        deserialize_with = "some_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub cwd: Option<String>,
    #[serde(
        default,
        deserialize_with = "some_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub binary: Option<String>,
    /// The whole-server form only: a kernel variable its snapshot cannot hold stops blocking, and
    /// is lost when its worker retires. Consent follows retries of this image only, never unread input.
    #[serde(
        rename = "acceptKernelLoss",
        default,
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub accept_kernel_loss: bool,
    /// A per-root replace a blocker holds instead of refusing: it is answered at once with what
    /// it waits on, and runs once the worker is idle.
    #[serde(
        rename = "whenIdle",
        default,
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub when_idle: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake: Option<AcpWorkerWake>,
    /// The commit a trial build was made from: its file is pinned, and a server handover drops it.
    #[serde(
        default,
        deserialize_with = "some_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub trial: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The session a per-root replace starts a turn in once its sessions are loaded again, with the
/// host message that turn reads; a replace that falls back says so in its place.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpWorkerWake {
    pub session_id: String,
    pub text: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/worker_replace` result: the worker generations before and after, and the sessions moved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpWorkerReplaceResult {
    pub replacement_id: u64,
    pub from: u64,
    pub to: u64,
    pub binary: String,
    pub sessions: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/worker_replace` with neither `cwd` nor `binary`: the server that took over the socket,
/// as its successor prints it on its one stdout line, and the sessions it loaded or could not.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpServerReplaceResult {
    pub pid: u32,
    pub version: String,
    pub binary: String,
    pub sessions: Vec<String>,
    pub failed: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A server upgrade queued until these blockers clear: the error
/// `data` of a held `_yi/worker_replace`, and `_meta.yi.upgrade` of `initialize`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AcpUpgradeWaiting {
    pub waiting: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `session/list` result as the daemon answers it without a `cwd`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpDaemonSessionList {
    pub sessions: Vec<AcpDaemonListedSession>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `cwd` is the worker root the session lives under; `title` its name, null when it has none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpDaemonListedSession {
    pub session_id: String,
    pub cwd: String,
    pub title: Option<String>,
    #[serde(rename = "_meta")]
    pub meta: AcpDaemonListedMeta,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpDaemonListedMeta {
    pub yi: AcpDaemonListedYi,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `unseen` counts updates no client saw; `lastState` is null before the first; times are epoch ms.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpDaemonListedYi {
    pub attached: bool,
    pub unseen: u64,
    pub last_state: Option<String>,
    pub last_event_ms: u64,
    pub pinned_ms: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `value` read as `T` and written back: what a shape keeps, in its order, or why it does not fit.
pub fn reshape<T: DeserializeOwned + Serialize>(value: Value) -> Result<Value, serde_json::Error> {
    serde_json::to_value(serde_json::from_value::<T>(value)?)
}

/// `_yi/host` refused the verb before dispatching it: unlisted, unknown, or refused to a client.
pub const HOST_REFUSED: i64 = -32001;
/// The verb ran and its handler answered an error; the message is the host's own.
pub const HOST_FAILED: i64 = -32002;

/// `_yi/host` params: one host verb and its payload, sent as data instead of as a cell's source.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpHostParams {
    #[serde(default, deserialize_with = "text")]
    pub session_id: String,
    #[serde(default, deserialize_with = "text")]
    pub verb: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub payload: Value,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The daemon's notification to a worker that a client went away holding open `_yi/host` waits.
pub const HOST_RELEASE_METHOD: &str = "_yi/host_release";

/// `_yi/host_release` params: the gone client's waits, by the request ids the worker was sent.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpHostReleaseParams {
    #[serde(default)]
    pub request_ids: Vec<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The composer's chosen rewrite length, set live on the session and saved as the config default.
pub const REWRITE_LENGTH_METHOD: &str = "_yi/rewrite_length";

/// A far client's read of one address, served by the resolver the agent's own `read` uses.
pub const READ_METHOD: &str = "_yi/read";

/// `_yi/read` params: an address (`local://src/`, `plan://…`), never a bare path. `offset` is
/// 1-based as the `read` tool's is; both page as that tool pages.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpReadParams {
    #[serde(default, deserialize_with = "text")]
    pub session_id: String,
    #[serde(default, deserialize_with = "text")]
    pub address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/read` result: the text the model would see, cut row included, and the `offset` that
/// reads on from where it stopped; absent when nothing is left.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpReadResult {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/login` params: a provider id and the pasted key. The key is write-only and never
/// rides `_yi/ext_act.target`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpLoginParams {
    #[serde(default, deserialize_with = "text")]
    pub id: String,
    #[serde(default, deserialize_with = "text")]
    pub key: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl std::fmt::Debug for AcpLoginParams {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AcpLoginParams")
            .field("id", &self.id)
            .field("key", &"***")
            .field("extra", &self.extra)
            .finish()
    }
}
