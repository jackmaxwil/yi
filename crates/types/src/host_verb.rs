//! The host verbs' payload and reply shapes: what each verb `_yi/host` offers takes and answers,
//! the same whether a client sends it as data or a cell sends it through the kernel.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::present;

/// The keywords `rlm.run` takes; the host refuses any other by name.
pub const RLM_RUN_KWARGS: [&str; 24] = [
    "name",
    "description",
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
    "host",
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

/// `rlm.merge_worktree` payload: `check`, a command judged as a `bash` call with it would be, runs
/// on the settled commit first; red, nothing lands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostMergeWorktreePayload {
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm.discard_worktree` payload: `force` drops changes made over the files it was forked with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostDiscardWorktreePayload {
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One file a child's commit changed, as `git diff --numstat` counts it (a binary file counts 0).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostChangedFile {
    pub path: String,
    pub added: u64,
    pub removed: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm.merge_worktree` reply: `merged` false with `check` (a red check's verdict) or
/// `conflict_provenance` keeps the work on `branch`, and `next` says how to land or drop it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostWorktreeMerge {
    pub branch: String,
    pub candidate: String,
    pub files: Vec<HostChangedFile>,
    pub merged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_provenance: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrated: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_yours: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Invariant: `stopped`, the jobs still running under the removed tree, sits where the host writes
/// it; flattening [`HostTreeDiscard`] in would move it and write each newer key twice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostWorktreeDiscard {
    pub branch: String,
    pub candidate: String,
    pub discarded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<String>,
    pub merged: bool,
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

/// `rlm.extend` payload: the extension a parent adds to a live child's work deadline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostExtendPayload {
    pub target: String,
    pub by_ms: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm.extend` reply: the child whose deadline moved and the new absolute deadline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostExtendReply {
    pub extended: String,
    pub previous_deadline_ms: u64,
    pub deadline_ms: u64,
    pub by_ms: u64,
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

/// `tree.head`, `tree.discard` payload: a tree by the name its fork returned, or `self`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostTreePayload {
    pub tree: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `tree.fork` payload: `from` defaults to `self`, `name` to one the host mints; `at` cuts clean
/// at a tree id; `carry` names ignored paths to copy too.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostTreeForkPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carry: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `tree.fork` reply: the new tree's name, the commit it was cut from, and rows on what it carried.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostTreeFork {
    pub name: String,
    pub base: String,
    pub next: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `tree.head` reply: a tree id naming the tree's files now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostTreeHead {
    pub tree: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `tree.log` payload: `limit` defaults to 20 and is clamped to 256, a full page saying so in a row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostTreeLogPayload {
    pub tree: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `tree.log` reply: one commit a row, newest first, then any cut or snapshot row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostTreeLog {
    pub rows: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `tree.diff` payload: `against` a tree id instead of the cut; `path` asks for one file's patch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostTreeDiffPayload {
    pub tree: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub against: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Where a page starts: a file row of the listing, or a byte of `path`'s patch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `tree.diff` reply: a `path`'s `patch`, `cut` past its cap; else eight `files` rows, a cut row
/// naming the rest, `summary`, and `would_conflict`, null when the merge trial itself failed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostTreeDiff {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub would_conflict: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `tree.merge` payload: the trees folded into `tree`, uncommitted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostTreeMergePayload {
    pub tree: String,
    pub others: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `tree.merge` reply: a tree that conflicted moved nothing and is named in `conflicts`, at most
/// eight rows, `cut` naming the rest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostTreeMerge {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<Vec<String>>,
    pub merged: Vec<String>,
    pub summary: String,
    pub conflicts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `tree.rewind` payload: the files back to `to`, a tree id; `paths` limits it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostTreeRewindPayload {
    pub tree: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `tree.start` and `tree.rewind` reply: nothing beyond success.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostDone {
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `tree.discard` reply: `stopped` names the jobs a free tree still ran when it was removed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostTreeDiscard {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `memory.save` payload: a note as markdown with front matter; `fields` overlays string fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostMemorySavePayload {
    pub markdown: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `memory.save` reply: `scope` is `repo` or `global`; `updated` when the name existed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostMemorySaved {
    pub name: String,
    pub description: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub scope: String,
    pub updated: bool,
    pub warnings: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `memory.read` and `memory.forget` payload: a note by name or hook; no `scope` looks in the
/// repository's store, then the global one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostMemoryNamePayload {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `memory.read` reply: `type` is null for a note with none; a row in `warnings` says when the
/// name matched no note and the closest one by search was opened instead.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostMemoryNote {
    pub name: String,
    pub description: String,
    #[serde(
        rename = "type",
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub kind: Option<Value>,
    pub scope: String,
    pub text: String,
    pub warnings: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `memory.forget` reply.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostMemoryForgot {
    pub name: String,
    pub scope: String,
    pub warnings: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `memory.search` payload: `limit` defaults to 5, and a cut says so in the reply's `notice`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostMemorySearchPayload {
    pub query: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `memory.search` reply: the best `hits` of `total`; `notice` is the cut row when hits were kept
/// back, naming the call that lists them all.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostMemoryHits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    pub hits: Vec<HostMemoryHit>,
    pub total: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm_watch.show`, `rlm_watch.cancel` and `rlm_heartbeat.delete` payload: one job of this session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostJobPayload {
    pub id: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm_heartbeat.update` payload: `status` is `pause` or `resume`; a resume reaches only a live
/// job, and re-arms the command judged when it was armed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostHeartbeatUpdatePayload {
    pub id: String,
    pub status: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm_watch.list` reply: every watcher this session armed, stopped ones included, uncut.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostWatchers {
    pub watchers: Vec<crate::schedule::Job>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm_watch.show` reply: one watcher with its latest probe state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostWatcher {
    pub watcher: crate::schedule::Job,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm_watch.cancel` reply.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostWatchCancelled {
    pub cancelled: bool,
    pub id: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm_heartbeat.list` reply: every subscription and heartbeat of this session, stopped ones
/// included, uncut.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostHeartbeats {
    pub jobs: Vec<crate::schedule::Job>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm_heartbeat.update` reply: the job as it now stands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostHeartbeat {
    pub job: crate::schedule::Job,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm_heartbeat.delete` reply.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostHeartbeatDeleted {
    pub deleted: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `plan.op` payload. A client sends `op` `view` alone, with no `artifacts` and no `args` but
/// `full`; `request_id` is any id, a view journals nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostPlanOpPayload {
    pub request_id: String,
    pub op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifacts: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `plan.op` reply: `ok` false carries `refusal` (open JSON: `code`, `message`, `kind`); true
/// carries `text`, its window cut named in a row, and `plan`, the whole plan as stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostPlanReply {
    pub ok: bool,
    pub request_id: String,
    pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub plan: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notices: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unstarted: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `compact.status` reply: the context's `tokens` of `context_window`, as a whole `percent`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostCompactStatus {
    pub tokens: u64,
    pub context_window: u64,
    pub percent: u64,
    pub scheduled: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One `memory.search` hit: the note's name, its hook, and the store it is in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostMemoryHit {
    pub name: String,
    pub description: String,
    pub scope: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm_watch.create` payload as `rlm.watch` sends it: a duration is a string or milliseconds;
/// `probe`, `failProbe` and `progress` are commands, each judged as a `bash` call before storing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostWatchCreatePayload {
    pub probe: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stall: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stall_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub success: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail_probe: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_mode: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm_watch.check` reply: the watcher after one probe run now, and what that run found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostWatchCheck {
    pub watcher: crate::schedule::Job,
    pub summary: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `rlm_heartbeat.create` payload as `rlm.subscribe` sends it: `address` is `clock://`,
/// `channel://`, `file://` or `exec://` (its command judged first); none takes `schedule`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostHeartbeatCreatePayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_interval_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `tree.check` payload: `cmd` judged as a `bash` call with it would be; with none, the project's
/// configured gate is the command judged and run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostTreeCheckPayload {
    pub tree: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cmd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_s: Option<serde_json::Number>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `tree.check` reply: `state` `running` carries `next`, the call that reads the same run; a
/// finished one carries `exit_code` (null for an abstain, which says `why`), `output` and times.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostTreeCheck {
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub exit_code: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waited_s: Option<serde_json::Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ran_s: Option<serde_json::Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `goal.create` payload. A client names `token_budget`, at least 1: its goal stops continuing
/// once the session spends that many fresh tokens on it. `check` is judged before it is stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostGoalCreatePayload {
    pub objective: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_budget: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_timeout_ms: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `goal.update` payload: `status` is `complete` (which runs the goal's check, judged first) or
/// `blocked`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostGoalUpdatePayload {
    pub status: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
