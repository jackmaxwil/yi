//! The params and results of the `_yi/*` methods a client of `yi acp` calls. Params read as the
//! handlers always read them: a field of the wrong type counts as absent, unknown keys are kept.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::plan::doc::Plan;
use crate::todo::TodoList;

/// Params that are not an object read as all-absent, as a field lookup on them always did; the
/// lenient fields below never refuse, so an object always decodes.
pub fn parse_params<T: DeserializeOwned + Default>(params: &Value) -> T {
    match params {
        Value::Object(_) => T::deserialize(params).unwrap_or_default(),
        _ => T::default(),
    }
}

/// A string field; `""` when absent or not a string.
fn text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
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

/// The `_meta.yi` a client sends on `session/new` and `session/resume`.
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
