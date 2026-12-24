use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The fields a relay routes a frame by, read in place; the frame itself travels as its bytes.
/// A field spelled with an escape fails the read, and the caller parses the whole frame.
#[derive(Debug, Default, Deserialize)]
pub struct AcpRoute<'a> {
    #[serde(borrow, default)]
    pub method: Option<&'a str>,
    /// Presence only, a null included, since presence is what makes a request.
    #[serde(default, deserialize_with = "present")]
    pub id: bool,
    #[serde(borrow, default)]
    pub params: Option<AcpRouteParams<'a>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpRouteParams<'a> {
    #[serde(borrow, default)]
    pub session_id: Option<&'a str>,
    #[serde(borrow, default)]
    pub update: Option<AcpRouteUpdate<'a>>,
    #[serde(rename = "_meta", borrow, default)]
    pub meta: Option<AcpRouteMeta<'a>>,
}

#[derive(Debug, Default, Deserialize)]
pub struct AcpRouteMeta<'a> {
    #[serde(borrow, default)]
    pub yi: Option<AcpRouteYi<'a>>,
}

/// A replay frame's `replayTo`, routed by the daemon's own `sup_` request id.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpRouteYi<'a> {
    #[serde(borrow, default)]
    pub replay_to: Option<&'a str>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpRouteUpdate<'a> {
    #[serde(borrow, default)]
    pub session_update: Option<&'a str>,
}

fn present<'de, D: serde::Deserializer<'de>>(value: D) -> Result<bool, D::Error> {
    serde::de::IgnoredAny::deserialize(value).map(|_| true)
}

/// ACP v2 tool-call upsert: omitted fields leave the client's value unchanged; also the
/// `toolCall` of a permission subject.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpToolCallUpdate {
    pub tool_call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<AcpToolKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<AcpToolCallStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Vec<AcpToolContent>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_input: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_output: Option<Value>,
}

/// The daemon's session ledger on disk, keyed by session id: what a
/// `session/list` without a cwd answers from after a restart.
#[derive(Debug, Serialize, Deserialize)]
pub struct DaemonLedger {
    pub sessions: BTreeMap<String, DaemonLedgerEntry>,
}

/// `daemon.handover.json` beside the socket: the roots a server retired for its successor, which
/// restores them and deletes the file; a server that boots and finds one restores it the same way.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct DaemonHandover {
    pub roots: Vec<DaemonHandoverRoot>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// One retired root: its sessions to load again, and the binary `_yi/worker_replace` last gave it.
#[derive(Debug, Serialize, Deserialize)]
pub struct DaemonHandoverRoot {
    pub cwd: String,
    pub sessions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DaemonLedgerEntry {
    pub cwd: String,
    pub unseen: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_state: Option<String>,
    pub last_event_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// When the session was pinned to the top of the console's sidebar, which lists pins in
    /// this order; absent means unpinned. Not `pinned`: the v1 fixture keeps that as an unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_ms: Option<u64>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// ACP content block — Yi emits text; unknown blocks round-trip via `Other`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AcpContentBlock {
    Text {
        text: String,
    },
    #[serde(untagged)]
    Other(AcpOtherBlock),
}

/// Unknown content block preserved verbatim (§20: unknown tags re-emit).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpOtherBlock {
    #[serde(rename = "type")]
    pub block_type: String,
    #[serde(flatten)]
    pub fields: BTreeMap<String, Value>,
}

/// ACP tool-call content: a content block, a display-only terminal reference, or a diff;
/// unknown types round-trip via `Other`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AcpToolContent {
    Content {
        content: AcpContentBlock,
    },
    #[serde(rename_all = "camelCase")]
    Terminal {
        terminal_id: String,
    },
    /// `changes` is authoritative for the paths; `patch` renders some or all of them.
    Diff {
        changes: Vec<AcpDiffChange>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        patch: Option<AcpDiffPatch>,
    },
    #[serde(untagged)]
    Other(AcpOtherBlock),
}

/// One file a diff touches; `path` is absolute.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpDiffChange {
    pub operation: AcpDiffOperation,
    pub path: String,
}

/// ACP v2 diff operations Yi emits; the rest round-trip via `Other`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpDiffOperation {
    Add,
    Modify,
    #[serde(untagged)]
    Other(String),
}

/// Renderable patch text; the unified diff is absolute-pathed so `git apply` takes it verbatim.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpDiffPatch {
    pub format: AcpPatchFormat,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpPatchFormat {
    GitPatch,
    #[serde(untagged)]
    Other(String),
}

/// ACP v2 tool-call status vocabulary; unknown values round-trip via `Other`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpToolCallStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
    Cancelled,
    #[serde(untagged)]
    Other(String),
}

/// ACP v2 tool kind vocabulary; unknown values round-trip via `Unknown`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpToolKind {
    Read,
    Edit,
    Delete,
    Move,
    Search,
    Execute,
    Think,
    Fetch,
    SwitchMode,
    Other,
    #[serde(untagged)]
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpLspCapabilities {
    pub version: u32,
    pub operations: Vec<String>,
    pub cancellation: bool,
}

/// The spec forbids custom fields at the root of its types; Yi's ride `_meta.yi`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AcpMeta {
    pub yi: AcpYiMeta,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpYiMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The entry offset a resume replayed up to, for the next resume's `replayFrom`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replayed_to: Option<u64>,
    /// What the person typed in the entry a `before` fork left out, to ask again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefill: Option<String>,
    /// The child that raised a `session/request_permission`; absent for the root session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asker: Option<AcpAsker>,
    /// The `token` a `_yi/kernel_execute` request carried, on the ask about that cell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell: Option<String>,
    /// Present when the session has a rewriter model: the length its composer control starts at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rewriter: Option<crate::config::RewriteLength>,
    /// Present when the session has a suggester model: next-prompt suggestions may be asked for.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub suggester: bool,
    /// A turn was running when the session was resumed; absent means idle.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub running: bool,
    /// The session holds the launch words its `session/new` gave it, in this worker; a binary
    /// that ignored them leaves this absent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub launched: bool,
    /// On a resume's replay frame: the id of the request that asked for it. A daemon sends the
    /// frame to that client alone, rewritten to the id that client sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_to: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lsp: Option<AcpLspCapabilities>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpAsker {
    pub child_id: String,
}

/// `_yi/pending` result: the permission requests still waiting for an answer, each in the
/// shape it was sent in and answerable by its original `requestId`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpPendingResult {
    pub requests: Vec<AcpPendingRequest>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPendingRequest {
    pub request_id: String,
    pub session_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub options: Vec<AcpPermissionOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<AcpPermissionSubject>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<u64>,
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<AcpMeta>,
}

/// `_yi/fork` params: a new session branched from `entryId`, leaving it out (`before`) or
/// keeping it (`at`); the source session is untouched.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpForkParams {
    pub session_id: String,
    pub entry_id: String,
    #[serde(default)]
    pub position: AcpForkPosition,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpForkPosition {
    #[default]
    Before,
    At,
    #[serde(untagged)]
    Other(String),
}

/// `_yi/committed`: a user or assistant message with intervening active-main entries, so a
/// client can connect a live message through ancestors that are not visible in its transcript.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpCommitted {
    pub entry: crate::entry::Entry,
    /// Ancestors after the prior commit cursor, oldest first;
    /// [`AcpCommitted::entry`] is the suffix's final item.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ancestors: Vec<crate::entry::Entry>,
    /// Cut row after a capped ancestry suffix, naming the replay limits and the full-branch call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ancestors_notice: Option<String>,
}

/// `session/prompt` response: sent once the prompt is inserted, or at once with `queue_place` when queued mid-turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPromptResult {
    pub message_id: String,
    /// Present when the prompt arrived mid-turn and was queued; 1 is next after the running turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_place: Option<u64>,
}

/// A `session/prompt`'s `_meta.yi.requestId`, chosen by the client: a resend carrying it is
/// answered with the first answer and inserts nothing.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PromptRequestId(String);

impl PromptRequestId {
    /// Invariant: the id is written into the session log, so a client cannot grow it unbounded.
    pub const MAX_BYTES: usize = 256;

    pub fn new(id: String) -> Result<Self, String> {
        match id.len() {
            0 => Err("_meta.yi.requestId is empty".to_owned()),
            len if len > Self::MAX_BYTES => Err(format!(
                "_meta.yi.requestId is {len} bytes; at most {} are kept",
                Self::MAX_BYTES
            )),
            _ => Ok(Self(id)),
        }
    }
}

/// `custom{prompt_request}`: written once the prompt's `user_message` is in the log, so a worker
/// rebuilt from the file answers a resend; `message_id` is the id the first answer named.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptRequestRecord {
    pub request_id: PromptRequestId,
    pub message_id: String,
}

impl crate::entry::CustomRecord for PromptRequestRecord {
    const TYPE: &'static str = "prompt_request";
}

/// The `_yi/*` revisions this build speaks. A breaking change to a `_yi/*` verb appends the next
/// number, and drops an old one only when no client or daemon still in use needs it.
pub const REVISIONS: &[u32] = &[1];

/// `initialize`'s `_meta.yi`, sent both ways: the sender's Yi version and the `_yi/*` revisions it
/// speaks. An empty list is a peer from before revisions, which speaks revision 1.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpHello {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub revisions: Vec<u32>,
}

/// The side whose newest `_yi/*` revision is older, when a client and a daemon share none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Behind {
    Client,
    Daemon,
}

impl AcpHello {
    pub fn spoken(&self) -> Vec<u32> {
        match self.revisions.is_empty() {
            true => vec![1],
            false => self.revisions.clone(),
        }
    }

    /// `None` when the two share a revision; else the one refusal both sides print, naming both
    /// versions and lists, with `fix(side)` naming the command for the side that is behind.
    pub fn refusal(&self, daemon: &Self, fix: impl FnOnce(Behind) -> String) -> Option<String> {
        let (client_speaks, daemon_speaks) = (self.spoken(), daemon.spoken());
        if client_speaks
            .iter()
            .any(|revision| daemon_speaks.contains(revision))
        {
            return None;
        }
        let newest = |list: &[u32]| list.iter().copied().max().unwrap_or(1);
        let behind = match newest(&client_speaks) < newest(&daemon_speaks) {
            true => Behind::Client,
            false => Behind::Daemon,
        };
        let named = |hello: &Self| {
            hello
                .version
                .clone()
                .unwrap_or_else(|| "unknown".to_owned())
        };
        Some(format!(
            "the client's yi {} speaks _yi revisions {client_speaks:?}, the daemon's yi {} \
             speaks {daemon_speaks:?}: {}",
            named(self),
            named(daemon),
            fix(behind)
        ))
    }
}

/// `session/request_permission` request params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPermissionParams {
    pub session_id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub options: Vec<AcpPermissionOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<AcpPermissionSubject>,
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<AcpMeta>,
}

/// What an ask is about; a diff under approval rides as the tool call's content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AcpPermissionSubject {
    #[serde(rename_all = "camelCase")]
    ToolCall { tool_call: Box<AcpToolCallUpdate> },
    #[serde(untagged)]
    Other(AcpOtherBlock),
}

/// One selectable permission option.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPermissionOption {
    pub option_id: String,
    pub name: String,
    pub kind: AcpPermissionOptionKind,
}

/// ACP v2 permission option kinds; unknown values round-trip via `Other`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpPermissionOptionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
    #[serde(untagged)]
    Other(String),
}

/// A client's read of a background job's output from a byte offset on, to draw it live.
pub const JOB_OUTPUT_METHOD: &str = "_yi/job_output";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpJobOutputParams {
    pub session_id: String,
    pub job: u64,
    /// The `next` of the previous answer; 0 reads all that is kept.
    pub since: u64,
}

/// `_yi/job_output` answer: the text since `since`, the offset to ask from next, the bytes
/// trimmed off the front before `since` was reached, and the exit once the job settled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpJobOutput {
    pub command: String,
    pub text: String,
    pub next: u64,
    pub dropped: u64,
    pub done: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

/// The agent's request that its client type a command into a shell of the user's own, not run:
/// it runs on the user's Enter, outside Yi's sandbox. Sent only to a client that set `_meta.yi.shows`.
pub const HANDOFF_METHOD: &str = "_yi/handoff";

/// The client's word that a hand-off's shell exited, with what the pane showed.
pub const HANDOFF_DONE_METHOD: &str = "_yi/handoff_done";

/// `_yi/handoff` request params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpHandoffParams {
    pub session_id: String,
    /// The number `_yi/handoff_done` names back.
    pub handoff: u64,
    /// The line typed at the prompt, already ending in `; exit` so the shell ends with the
    /// command's status.
    pub line: String,
    pub cwd: String,
}

/// `_yi/handoff` response: whether the line was typed into a pane, and the client's words on why
/// not when it was not.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpHandoffResult {
    pub opened: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// `_yi/handoff_done` request params; the answer is `{}`, or -32602 for a hand-off the worker
/// does not hold.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpHandoffDone {
    pub session_id: String,
    pub handoff: u64,
    /// The shell's exit status; absent when it was killed or the pane closed first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// The pane's text, scrollback then screen, one line a row, unredacted; the worker redacts.
    pub output: String,
}

/// The agent's request that its client show a thing; only a client that set `_meta.yi.shows`
/// when it opened the session is sent one.
pub const SHOW_METHOD: &str = "_yi/show";

/// `_yi/show` request params: the agent asks its client to put one thing in front of the user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpShowParams {
    pub session_id: String,
    /// A path, `path:LINE` or a `yi://` address, as the model wrote it; the client resolves it.
    pub address: String,
    /// The session's working directory: what a relative path in `address` is relative to.
    pub cwd: String,
    pub strength: AcpShowStrength,
}

/// How hard a `_yi/show` asks; `front` may still land as a tab when the user is busy there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpShowStrength {
    Peek,
    Tab,
    Front,
    #[serde(untagged)]
    Other(String),
}

/// `_yi/show` response: what the client did, and its own words on why when it has any.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpShowResult {
    pub outcome: AcpShowOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// The agent's request that the client which lent a tool, in `_meta.yi.tools` on `session/new`
/// or `session/resume`, run one call of it; no other client is ever sent one.
pub const TOOL_CALL_METHOD: &str = "_yi/tool_call";

/// The daemon's word to a worker that a session's lender of tools detached: `{sessionId}`,
/// a notification; the worker takes the tools back as if the lender resumed lending nothing.
pub const TOOLS_WITHDRAWN_METHOD: &str = "_yi/tools_withdrawn";

/// One tool a client lends its session: the model sees `name` and `description` beside Yi's own
/// tools, and its arguments are checked against `inputSchema`, an object schema, before the call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpClientTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    /// How long a call waits for the client's reply, at most 600000; 60000 when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

/// `_yi/tool_call` request params: the model's call of a lent tool, its arguments already
/// checked against the declared schema and passed by the permission gate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpToolCallParams {
    pub session_id: String,
    pub tool_call_id: String,
    pub name: String,
    pub arguments: serde_json::Map<String, Value>,
}

/// `_yi/tool_call` response: text blocks that become the tool result, a failed one when
/// `isError` is true.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpToolCallResult {
    pub content: Vec<AcpContentBlock>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_error: bool,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

/// What became of a `_yi/show`; `refused` is a thing the client cannot show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpShowOutcome {
    Peek,
    Tab,
    Front,
    Refused,
    #[serde(untagged)]
    Other(String),
}
