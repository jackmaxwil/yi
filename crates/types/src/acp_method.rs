//! The params and results of the `_yi/*` methods a client of `yi acp` calls. Params read as the
//! handlers always read them: a field of the wrong type counts as absent, unknown keys are kept.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::plan::doc::Plan;
use crate::present;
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
    /// A prompt's JSON schema: its instruction rides that prompt's own message, the prompt runs
    /// alone, and that run's record, for this prompt's client only, names its checked answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<Value>,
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
            schema: None,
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

/// `_yi/set_default` params: `value` `null` unsets the row; an absent one is refused.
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
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/settings` and `_yi/set_default` result: every row of the settings page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpSettingsResult {
    pub rows: Vec<crate::settings::SettingRow>,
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

/// `_yi/worker_replace` params: the root whose worker moves to `binary`; both or it is refused.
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

/// The keywords `rlm.run` takes; the host refuses any other by name.
pub const RLM_RUN_KWARGS: [&str; 22] = [
    "name",
    "model",
    "thinking",
    "fork",
    "isolation",
    "carry",
    "tree",
    "deny_write",
    "deny_read",
    "deny_url",
    "context",
    "context_chars",
    "check",
    "deadline_s",
    "tokens",
    "parent_close",
    "role",
    "partition",
    "tools",
    "turns",
    "schema",
    "readers",
];

/// `rlm.run` payload. `kwargs` stays open JSON: the host parses each of [`RLM_RUN_KWARGS`] itself,
/// and `context` is a map of name to serialized text, since a client has no kernel variables.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostRunPayload {
    pub prompt: String,
    #[serde(default)]
    pub kwargs: Map<String, Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm.run` reply, the child's handle at admission; `next` is the hint the model reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostSpawnReply {
    pub rlm_child_id: String,
    pub next: String,
    pub name: String,
    pub session_dir: String,
    pub model: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm.result` payload. It never blocks: a running child is refused as `still running`, and a
/// client waits with `rlm.wait`, as the kernel's own `result(timeout=)` does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostResultPayload {
    pub target: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub schema: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm.result` reply. `json`, `value` and `discoveries` are open JSON: the child's own answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostResultReply {
    pub name: String,
    pub text: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub json: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discoveries: Option<Value>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub value: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm.wait` payload. Absent `timeout_ms` waits the host's maximum; any value is clamped to the
/// host's bounds and the reply says so in `clamped`. Absent `cursor` resumes the session's own.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostWaitPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet: Option<bool>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm.wait` reply: `finished` only when `state` is `settled`; `counts` totals by state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostWaitReply {
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished: Option<Vec<String>>,
    pub cursor: u64,
    pub changed: Vec<String>,
    pub causes: Map<String, Value>,
    pub counts: Map<String, Value>,
    pub states: Map<String, Value>,
    pub notes: Map<String, Value>,
    pub timeout_ms: u64,
    pub clamped: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm.status` payload: `name` narrows to one child; `quiet` leaves its notes unshown.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostStatusPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet: Option<bool>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostStatusReply {
    pub members: Vec<HostMember>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One child as its records show it; `cost` is USD, `idle_s` seconds since its last record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostMember {
    pub service: bool,
    pub incarnation: Option<u32>,
    pub name: String,
    pub state: String,
    pub note: Option<String>,
    pub tools: u64,
    pub tokens: u64,
    pub cost: serde_json::Number,
    pub idle_s: u64,
    pub worktree: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The payload of a verb that reads none: `rlm.list_subagents`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostEmptyPayload {
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostSubagents {
    pub subagents: Vec<HostSubagent>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostSubagent {
    pub rlm_child_id: String,
    pub session_name: String,
    pub session_dir: String,
    pub status: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm.interrupt` payload: a child id or name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostTargetPayload {
    pub target: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm.interrupt` reply: the id of the child whose run ended, its record kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostInterruptReply {
    pub interrupted: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
