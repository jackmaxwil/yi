//! The host verbs' payload and reply shapes: what each verb `_yi/host` offers takes and answers,
//! the same whether a client sends it as data or a cell sends it through the kernel.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::present;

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
    /// `rlm.service` only: true when the name and brief joined the service already running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attached: Option<bool>,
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

/// `rlm.delete_subagent` reply: the child's last roster row and, for a child that held a
/// worktree, how its work was settled (open JSON, the host's own disposition record).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostDeleteReply {
    pub subagent: HostSubagent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disposition: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm.revoke` payload: absent `grace_ms` takes the host's default grace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostRevokePayload {
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grace_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One letter's receipt: `state` is what the host did with it, `presented` when its reader sees
/// it, `hint` why a plain send was not taken as the answer to a question.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostReceipt {
    pub target: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presented: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm.revoke` reply: the cancel letter's receipts, the child revoked and the grace it was given.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostRevokeReply {
    pub receipts: Vec<HostReceipt>,
    pub revoked: String,
    pub grace_ms: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm.find_models` payload: absent `query` matches every model, absent `limit` keeps 8.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostFindModelsPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm.find_models` reply: `cut` is the row naming how many matches `limit` held back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostModels {
    pub models: Vec<HostModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One model a credential reaches; `cost` is `{input, output}` USD per million tokens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostModel {
    pub provider: String,
    pub id: String,
    pub name: String,
    pub selector: String,
    #[serde(default, deserialize_with = "present")]
    pub cost: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm.service` payload: `name` is the service's address and `prompt` its brief; `kwargs` are
/// `rlm.run`'s, less `name` and `isolation`. The reply is [`HostSpawnReply`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostServicePayload {
    pub name: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restart: Option<u64>,
    #[serde(default)]
    pub kwargs: Map<String, Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `agent_message.send` payload. It names no sender: a root's letters are from `parent`, and a
/// `from` key is read by nothing, from a cell or a client alike.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostSendPayload {
    pub target: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub followup: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `agent_message.send` reply: one receipt per target, several for `all`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostReceipts {
    pub receipts: Vec<HostReceipt>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `agent_message.request` payload: absent `timeout_ms` waits the host's maximum, and a longer
/// one is clamped to it, the reply saying so in `clamped`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostRequestPayload {
    pub target: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `agent_message.request` reply: the reply's text, its whole envelope, the request's receipts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostRequestReply {
    pub receipts: Vec<HostReceipt>,
    pub timeout_ms: u64,
    pub clamped: bool,
    pub reply: String,
    pub envelope: crate::mail::Envelope,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `agent_message.list_agents` reply: `parent` first, then each child by name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostAgents {
    pub agents: Vec<HostAgent>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `role` is `parent` or `child`; a child carries its roster `status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostAgent {
    pub name: String,
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm.receive` payload: absent `timeout_ms` waits the host's maximum; any value is clamped to
/// the host's bounds and the reply says so in `clamped`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostReceivePayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm.receive` reply: the root's own mail not yet shown to it, in send order; empty on timeout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostReceiveReply {
    pub envelopes: Vec<crate::mail::Envelope>,
    pub timeout_ms: u64,
    pub clamped: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
