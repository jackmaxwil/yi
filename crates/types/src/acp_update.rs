//! The `_yi/*` session updates a `yi acp` worker emits beside the standard ones, and the
//! `_yi/permission_closed` notification.

use std::borrow::Cow;

use serde::ser::Error as _; // codespell:ignore ser

use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::acp::AcpCommitted;
use crate::ask_close::{CheckLine, FinalKind};
use crate::config::RewriteLength;
use crate::entry::Entry;
use crate::event::{AgentEvent, RunEnd};
use crate::goal::Goal;
use crate::host_verb::HostSubagent;
use crate::lane::Landing;
use crate::message::Usage;
use crate::present;
use crate::subagent::{ChildId, ChildUpdate};
use crate::todo::{Claim, TodoList};
use crate::wire::{SessionStats, Unknown, UnknownTag};

/// One `session/update` extension, named by `sessionUpdate`; a name a newer Yi writes decodes to
/// `Other`, as does a `_yi/<customType>` note whose type names no update here.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "sessionUpdate")]
pub enum AcpYiUpdate<'a> {
    #[serde(rename = "_yi/event")]
    Event(Box<AcpEventUpdate<'a>>),
    #[serde(rename = "_yi/event_gap")]
    EventGap(AcpEventGap),
    #[serde(rename = "_yi/replay")]
    Replay(Box<AcpReplay<'a>>),
    #[serde(rename = "_yi/committed")]
    Committed(Box<AcpCommittedUpdate>),
    #[serde(rename = "_yi/config")]
    Config(AcpConfigUpdate),
    #[serde(rename = "_yi/goal")]
    Goal(Box<AcpGoalUpdate>),
    #[serde(rename = "_yi/todo")]
    Todo(AcpTodoUpdate),
    #[serde(rename = "_yi/claims")]
    Claims(AcpClaimsUpdate),
    #[serde(rename = "_yi/plan_progress")]
    PlanProgress(AcpPlanProgressUpdate),
    #[serde(rename = "_yi/name")]
    Name(AcpNameUpdate),
    #[serde(rename = "_yi/notice")]
    Notice(AcpTextUpdate),
    #[serde(rename = "_yi/workdir")]
    Workdir(AcpWorkdirUpdate),
    /// A lane's landing state, its own fields at the top; a state-tagged body has no extra map.
    #[serde(rename = "_yi/landing")]
    Landing(Landing),
    #[serde(rename = "_yi/subagent_update")]
    SubagentUpdate(Box<AcpChildUpdate>),
    #[serde(rename = "_yi/tool_progress")]
    ToolProgress(AcpToolProgress),
    #[serde(rename = "_yi/heartbeat_changed")]
    HeartbeatChanged(AcpTextUpdate),
    /// Sent by a resume's replay only.
    #[serde(rename = "_yi/compaction")]
    Compaction(AcpCompactionUpdate),
    #[serde(rename = "_yi/prompt_dropped")]
    PromptDropped(AcpPromptDropped),
    /// Sent by the daemon to every client attached to a replaced worker's sessions.
    #[serde(rename = "_yi/worker_replaced")]
    WorkerReplaced(AcpWorkerReplaced),
    #[serde(rename = "_yi/draft_changed")]
    DraftChanged(crate::draft::AcpDraftChanged),
    #[serde(rename = "_yi/tests_changed")]
    TestsChanged(Box<crate::testing::AcpTestsChanged>),
    #[serde(rename = "_yi/debug_changed")]
    DebugChanged(crate::debug::AcpDebugChanged),
    #[serde(rename = "_yi/commit_changed")]
    CommitChanged(crate::commit::CommitRun),
    #[serde(rename = "_yi/lsp_changed")]
    LspChanged(crate::acp_method::AcpLspChanged),
    #[serde(untagged)]
    Other(Unknown<AcpYiUpdateTag>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AcpYiUpdateTag;

impl UnknownTag for AcpYiUpdateTag {
    const TAG: &'static str = "sessionUpdate";
    const KNOWN: &'static [&'static str] = &[
        "_yi/event",
        "_yi/event_gap",
        "_yi/replay",
        "_yi/committed",
        "_yi/config",
        "_yi/goal",
        "_yi/todo",
        "_yi/claims",
        "_yi/plan_progress",
        "_yi/name",
        "_yi/notice",
        "_yi/workdir",
        "_yi/landing",
        "_yi/subagent_update",
        "_yi/tool_progress",
        "_yi/heartbeat_changed",
        "_yi/compaction",
        "_yi/prompt_dropped",
        "_yi/worker_replaced",
        "_yi/draft_changed",
        "_yi/tests_changed",
        "_yi/debug_changed",
        "_yi/commit_changed",
        "_yi/lsp_changed",
    ];
}

impl AcpYiUpdate<'_> {
    /// The `sessionUpdate` name and the update's own keys, which ACP's `OtherSessionUpdate`
    /// carries in a sorted map: on the wire they follow the name sorted.
    pub fn parts(&self) -> (&str, serde_json::Result<Map<String, Value>>) {
        let (kind, body) = match self {
            Self::Event(body) => ("_yi/event", encode(body)),
            Self::EventGap(body) => ("_yi/event_gap", encode(body)),
            Self::Replay(body) => ("_yi/replay", encode(body)),
            Self::Committed(body) => ("_yi/committed", encode(body)),
            Self::Config(body) => ("_yi/config", encode(body)),
            Self::Goal(body) => ("_yi/goal", encode(body)),
            Self::Todo(body) => ("_yi/todo", encode(body)),
            Self::Claims(body) => ("_yi/claims", encode(body)),
            Self::PlanProgress(body) => ("_yi/plan_progress", encode(body)),
            Self::Name(body) => ("_yi/name", encode(body)),
            Self::Notice(body) => ("_yi/notice", encode(body)),
            Self::Workdir(body) => ("_yi/workdir", encode(body)),
            Self::Landing(body) => ("_yi/landing", encode(body)),
            Self::SubagentUpdate(body) => ("_yi/subagent_update", encode(body)),
            Self::ToolProgress(body) => ("_yi/tool_progress", encode(body)),
            Self::HeartbeatChanged(body) => ("_yi/heartbeat_changed", encode(body)),
            Self::Compaction(body) => ("_yi/compaction", encode(body)),
            Self::PromptDropped(body) => ("_yi/prompt_dropped", encode(body)),
            Self::WorkerReplaced(body) => ("_yi/worker_replaced", encode(body)),
            Self::DraftChanged(body) => (crate::draft::DRAFT_CHANGED, encode(body)),
            Self::TestsChanged(body) => (crate::testing::TESTS_CHANGED, encode(body)),
            Self::DebugChanged(body) => (crate::debug::DEBUG_CHANGED, encode(body)),
            Self::CommitChanged(body) => (crate::commit::COMMIT_CHANGED, encode(body)),
            Self::LspChanged(body) => (crate::acp_method::LSP_CHANGED, encode(body)),
            Self::Other(raw) => {
                let kind = raw
                    .fields()
                    .get(AcpYiUpdateTag::TAG)
                    .and_then(Value::as_str);
                let rest = raw
                    .fields()
                    .iter()
                    .filter(|(key, _)| *key != AcpYiUpdateTag::TAG);
                let rest = rest.map(|(key, value)| (key.clone(), value.clone()));
                return (kind.unwrap_or_default(), Ok(rest.collect()));
            }
        };
        let body = body.and_then(|body| match body {
            Value::Object(fields) => Ok(fields),
            _ => Err(serde_json::Error::custom("an update body is an object")),
        });
        (kind, body)
    }
}

thread_local! {
    static STRICT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Invariant: the old builders sent `null` for a field that failed to encode and kept the rest;
/// [`encode`] writes each field into the body once, as a value of its own only after a failure.
fn or_null<T: Serialize, S: Serializer>(value: &T, serializer: S) -> Result<S::Ok, S::Error> {
    if STRICT.with(std::cell::Cell::get) {
        return value.serialize(serializer);
    }
    serde_json::to_value(value)
        .unwrap_or(Value::Null)
        .serialize(serializer)
}

fn encode<T: Serialize>(body: &T) -> serde_json::Result<Value> {
    STRICT.with(|strict| strict.set(true));
    let once = serde_json::to_value(body);
    STRICT.with(|strict| strict.set(false));
    once.or_else(|_| serde_json::to_value(body))
}

/// `_yi/event`: a runtime event verbatim; `childId` names the child that raised it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpEventUpdate<'a> {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_id: Option<ChildId>,
    #[serde(serialize_with = "or_null")]
    pub event: Cow<'a, AgentEvent>,
    pub seq: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/event_gap`: `dropped` events lagged out of the stream before `seq`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpEventGap {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_id: Option<ChildId>,
    pub dropped: u64,
    pub seq: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/replay`: one frame of entries `[from, replayedTo)`; `leafId` rides the last frame, null
/// elsewhere, and `stats`, the ledger's totals a client sets rather than adds, a root's last only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpReplay<'a> {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_id: Option<ChildId>,
    pub context_window: u64,
    /// A `replayAfter` resume's frames keep only the active branch's entries of their range.
    #[serde(serialize_with = "or_null")]
    pub entries: Cow<'a, [Entry]>,
    pub from: u64,
    #[serde(serialize_with = "or_null")]
    pub goal: Option<Goal>,
    pub leaf_id: Option<String>,
    pub name: Option<String>,
    pub replayed_to: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stats: Option<SessionStats>,
    #[serde(serialize_with = "or_null")]
    pub todos: Option<TodoList>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpCommittedUpdate {
    #[serde(flatten)]
    pub committed: AcpCommitted,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/config`: `configOptions` are ACP `SessionConfigOption`s; `rewriter` is null without a
/// rewriter model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpConfigUpdate {
    pub config_options: Vec<Value>,
    pub context_window: u64,
    pub rewriter: Option<RewriteLength>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/goal`: a `Goal`, null once the session has none. JSON as the goal service wrote it,
/// `remainingTokens` included, since the method path forwards that value undecoded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpGoalUpdate {
    pub goal: Value,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpTodoUpdate {
    #[serde(serialize_with = "or_null")]
    pub list: Option<TodoList>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpClaimsUpdate {
    #[serde(serialize_with = "or_null")]
    pub claims: Vec<Claim>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/plan_progress`: null while the session has no plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpPlanProgressUpdate {
    pub plan: Option<AcpPlanProgress>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `running` is the label of the todo running now, null when none is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpPlanProgress {
    pub done: u64,
    pub total: u64,
    pub running: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpNameUpdate {
    pub name: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/notice` and `_yi/heartbeat_changed`: text for the person to read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpTextUpdate {
    pub text: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/workdir`: where the session works; `lane` names the lane's repository, null off a lane.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpWorkdirUpdate {
    pub cwd: String,
    pub lane: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpChildUpdate {
    #[serde(flatten)]
    pub update: ChildUpdate,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/tool_progress`: a running cell's live output; `stream`, the result's `details.stream`
/// passed on as it was (a pipe name today), null when unsaid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpToolProgress {
    pub stream: Value,
    pub text: String,
    pub tool_call_id: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpCompactionUpdate {
    pub summary: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/prompt_dropped`: a queued prompt, already answered, that will never run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPromptDropped {
    pub message_id: String,
    pub reason: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpWorkerReplaced {
    pub binary: String,
    pub generation: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A `_yi/<customType>` update: a custom message's text, and its details when it has any.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpCustomUpdate {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub details: Option<Value>,
    pub text: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The error a request gets when its worker ended first: the work may or may not have been done.
pub const LEFT_OPEN: &str = "Yi stopped before it answered, so this may or may not have been done.";

/// Whether an error is [`LEFT_OPEN`], or the words an older Yi has for it.
pub fn left_open(why: &str) -> bool {
    why == LEFT_OPEN || why == "worker exited"
}

/// The notification that withdraws a permission ask no answer will reach.
pub const PERMISSION_CLOSED_METHOD: &str = "_yi/permission_closed";

/// `_yi/permission_closed` params: `requestId` is the withdrawn ask's JSON-RPC id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPermissionClosed {
    pub session_id: String,
    pub request_id: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// Counts its own encodes, and fails one when asked to, as an unencodable event would.
    struct Counted(Cell<u32>, bool);

    impl Serialize for Counted {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            self.0.set(self.0.get().saturating_add(1));
            match self.1 {
                true => Err(S::Error::custom("refused")),
                false => serializer.serialize_u32(7),
            }
        }
    }

    #[derive(Serialize)]
    struct Body<'a> {
        #[serde(serialize_with = "or_null")]
        field: &'a Counted,
    }

    /// A streamed event is encoded once on its way into the body, and a failing one is `null`,
    /// after the one retry that finds it. A copy of an encoded tree calls no `serialize`.
    #[test]
    fn a_field_is_encoded_once_and_a_failing_one_is_null() -> Result<(), serde_json::Error> {
        for (fails, wire, encodes) in [(false, r#"{"field":7}"#, 1), (true, r#"{"field":null}"#, 2)]
        {
            let field = Counted(Cell::new(0), fails);
            assert_eq!(encode(&Body { field: &field })?.to_string(), wire);
            assert_eq!(field.0.get(), encodes, "{wire}");
            assert_eq!(serde_json::to_string(&Body { field: &field })?, wire);
        }
        Ok(())
    }
}

/// How one run of a session ended: `_meta.yi.turn` on the idle `state_update` that ends it, for
/// a client that opened the session with `turns`, or whose `schema` prompt the run took.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpTurn {
    /// Every prompt the run took in, oldest first; absent for a run no prompt started.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub message_ids: Vec<String>,
    pub end: RunEnd,
    /// The vocabulary of `yi ask`'s `final` line; `class` and `message` ride an error.
    pub kind: FinalKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Every charge after the previous run's end through this run's end, less every `settled`
    /// row (a cut turn's cost, booked after the cut), which is in `_yi/stats` only.
    pub usage: Usage,
    /// A prompt's schema yields the matching value (null is one) or the checker's whole text.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub answer: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_error: Option<String>,
    /// Events the reader lost before this end: `end`, `kind` and `messageIds` may be partial, or
    /// name a run whose own end was lost; `usage` still covers every charge since the last record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events_dropped: Option<u64>,
    /// The session's children still `running` as the run ended, as `rlm.list_subagents` lists
    /// them at that instant; absent when none is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub leftovers: Vec<HostSubagent>,
    /// How a prompt's `check` loop ended; the record then spans every run the loop prompted,
    /// `usage` their sum, and comes once, after the last check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<CheckLine>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
