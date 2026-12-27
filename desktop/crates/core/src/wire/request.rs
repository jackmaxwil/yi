//! What the UI asks of the server, for the writer thread to send.

use serde_json::{Value, json};

use crate::ids::{AgentId, EntryId, FeedId, ThreadId};
use crate::row::Rows;

/// The id a request carries and its answer echoes. This app's own are numbers, in the order
/// sent; a recording may hold any JSON, kept as its text.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RequestId {
    Number(u64),
    Text(String),
}

impl RequestId {
    /// The id of the `n`th request this app sends.
    pub fn number(n: u64) -> Self {
        Self::Number(n)
    }

    /// The id a frame carries, whatever JSON it is.
    pub fn of(id: &Value) -> Self {
        id.as_u64()
            .map_or_else(|| Self::Text(id.to_string()), Self::Number)
    }
}

/// One frame for the server.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    /// The id its answer will carry; none when no answer comes.
    pub id: Option<RequestId>,
    /// One JSON-RPC object, serialised, without its newline.
    pub line: String,
}

impl Request {
    /// The `n`th call this app makes; the server answers it by that number.
    pub fn call(n: u64, method: &str, params: Value) -> Self {
        Self {
            id: Some(RequestId::number(n)),
            line: json!({"jsonrpc": "2.0", "id": n, "method": method, "params": params})
                .to_string(),
        }
    }

    /// The answer to a request the server sent, under the id the server gave it.
    pub fn answer(id: &Value, result: Value) -> Self {
        Self {
            id: None,
            line: json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string(),
        }
    }

    /// Tells the server this app has no such method, so it does not wait for an answer.
    pub fn refuse(id: &Value, method: &str) -> Self {
        let message = format!("yi-desktop has no method {method}");
        let error = json!({"code": -32601, "message": message});
        Self {
            id: None,
            line: json!({"jsonrpc": "2.0", "id": id, "error": error}).to_string(),
        }
    }
}

pub const LIST: &str = "session/list";
pub const NEW: &str = "session/new";
pub const RESUME: &str = "session/resume";
pub const PROMPT: &str = "session/prompt";
pub const CANCEL: &str = "session/cancel";
/// The server's ask; this app sends it only to itself, reading back what a restart kept.
pub const PERMISSION: &str = "session/request_permission";
/// The server's ask to put a thing in front of the person: the model's `show` tool.
pub const SHOW: &str = yi_types::acp::SHOW_METHOD;
pub const SET_OPTION: &str = "session/set_config_option";
pub const STEER: &str = "_yi/steer";
/// Takes a steer back before the run reads it.
pub const UNSTEER: &str = "_yi/unsteer";
pub const SLASH: &str = "_yi/slash";
pub const SECRET: &str = "_yi/secret";
/// The skills a `$` may name in a folder.
pub use yi_types::acp_app::{AcpSkill, SKILLS_METHOD as SKILLS};
/// What a subscription has left.
pub const QUOTA: &str = "_yi/quota";
pub const PIN: &str = "_yi/pin";
pub const SEEN: &str = "_yi/seen";
/// The recap of the span since the thread's last user message: `_yi/recap`.
pub const RECAP: &str = "_yi/recap";
pub const FORK: &str = "_yi/fork";
pub const REWIND: &str = "_yi/rewind";
pub const PLAN: &str = "_yi/plan";
pub const SETTINGS: &str = "_yi/settings";
pub const SET_DEFAULT: &str = "_yi/set_default";
pub const EXT_LIST: &str = "_yi/ext_list";
pub const EXT_ACT: &str = "_yi/ext_act";
pub const LOGIN: &str = "_yi/login";
pub const LOCAL: &str = "_yi/local";
pub const PAIR_CODE: &str = "_yi/pair_code";
pub const CHILD_REPLAY: &str = "_yi/child_replay";
pub const CHILD_ANSWER: &str = "_yi/child_answer";
pub const CHILD_ABORT: &str = "_yi/child_abort";
pub const SUGGEST: &str = "_yi/suggest";
pub const REWRITE: &str = "_yi/rewrite";
/// The composer's chosen rewrite length: set live on the thread and saved as the config default.
pub const REWRITE_LENGTH: &str = yi_types::acp_method::REWRITE_LENGTH_METHOD;
/// A file's text or a folder's entries, through the session's own resolver and wall.
pub const READ: &str = yi_types::acp_method::READ_METHOD;
/// A session's committed branch against its base: the files, their counts and the patch.
pub const BRANCH_DIFF: &str = "_yi/branch_diff";
/// Puts back one hunk of a file's change against the base, and merges a checkout's branch into
/// its project folder or says what that would take.
pub const REVERT_HUNK: &str = yi_types::lane::REVERT_HUNK_METHOD;
pub const MERGE: &str = yi_types::lane::MERGE_METHOD;
pub use yi_types::lane::{MergePlan, MergeResult};
/// A browser page on the host for this paired device: open it, send it input, close it.
pub const PAGE_OPEN: &str = yi_types::acp_page::PAGE_OPEN_METHOD;
pub const PAGE_INPUT: &str = yi_types::acp_page::PAGE_INPUT_METHOD;
pub const PAGE_CLOSE: &str = yi_types::acp_page::PAGE_CLOSE_METHOD;
/// The notification a host page's frames, addresses and end come in.
pub const PAGE: &str = yi_types::acp_page::PAGE_METHOD;
pub use yi_types::acp_page::MAX_HTML;
pub const FEED_PUT: &str = yi_types::acp_feed::FEED_PUT_METHOD;
pub const FEED_GET: &str = yi_types::acp_feed::FEED_GET_METHOD;
/// The notification a client hears when Desktop on its host puts a shared feed's rows.
pub const FEED: &str = yi_types::acp_feed::FEED_METHOD;
pub use yi_types::acp_feed::{AcpFeed, FEED_PUT_EVERY_MS, MAX_FEED_ROWS, row_cut};

/// `_yi/feed_put`'s params: a shared feed's rows, each as Desktop's row serializes, at most
/// `MAX_FEED_ROWS` of them with the cut from the table's whole count so no row past it is read.
pub fn feed_put(feed: FeedId, table: &impl Rows) -> Value {
    let total = table.len();
    let rows = (0..total.min(MAX_FEED_ROWS))
        .filter_map(|at| table.get(at))
        .filter_map(|row| serde_json::to_value(row).ok())
        .collect();
    let put = AcpFeed {
        feed: feed.source.to_owned(),
        rows,
        cut: row_cut(total),
        ..AcpFeed::default()
    };
    serde_json::to_value(put).unwrap_or_default()
}
/// A session folder's commits a page at a time, or one's patch.
pub const COMMITS: &str = yi_types::lane::COMMITS_METHOD;
/// One host verb and its payload, sent as data: here only the watchers' own.
pub const HOST: &str = "_yi/host";
pub use yi_types::acp_app::{AcpQuota, AcpQuotaGroup, AcpQuotaWindow};
pub use yi_types::lane::CommitsResult;
pub use yi_types::schedule::{Job, JobStatus, WatcherTrigger};
pub use yi_types::secret::{KEYCHAIN_ASKS, SecretName, host_header};
/// A shell on the host for a client attached to the session, and the frames its output comes in.
pub const PTY_OPEN: &str = yi_types::acp_pty::PTY_OPEN_METHOD;
pub const PTY_INPUT: &str = yi_types::acp_pty::PTY_INPUT_METHOD;
pub const PTY_RESIZE: &str = yi_types::acp_pty::PTY_RESIZE_METHOD;
pub const PTY_CLOSE: &str = yi_types::acp_pty::PTY_CLOSE_METHOD;
pub const PTY: &str = yi_types::acp_pty::PTY_METHOD;
/// What the refusal of an open says when the host no longer runs that shell.
pub const PTY_ENDED: &str = yi_types::acp_pty::PTY_ENDED;
pub use yi_types::lane::BranchDiff;
pub const FOLDERS: &str = yi_types::workspace::FOLDERS_METHOD;
pub use yi_types::workspace::FoldersResult;

pub fn new_thread(cwd: &str) -> Value {
    json!({"cwd": cwd, "mcpServers": [], "_meta": {"yi": {"shows": true}}})
}

/// A new thread that works in `cwd` itself, on its branch, claiming no lane of its own.
pub fn new_here(cwd: &str) -> Value {
    let mut params = new_thread(cwd);
    params["_meta"]["yi"]["launch"] = json!({"here": true});
    params
}

/// The stored entries from offset `from` on, as `_yi/replay` frames only: the standard replay
/// would send every message a second time. From 0 it is the whole branch again.
pub fn resume(thread: &ThreadId, cwd: &str, from: u64) -> Value {
    let mut params = json!({"sessionId": thread});
    if !cwd.is_empty() {
        params["cwd"] = Value::from(cwd);
    }
    params["replayFrom"] = Value::from(from);
    params["_meta"] = json!({"yi": {"replayUpdates": false, "shows": true}});
    params
}

pub fn prompt(thread: &ThreadId, blocks: &[Value]) -> Value {
    json!({"sessionId": thread, "prompt": blocks})
}

pub fn of_thread(thread: &ThreadId) -> Value {
    json!({"sessionId": thread})
}

/// `auto` when nobody typed `/recap`: the server then may decline, and stays quiet.
pub fn recap(thread: &ThreadId, auto: bool) -> Value {
    json!({"sessionId": thread, "auto": auto})
}

/// One child agent of a thread: what `_yi/child_replay` and `_yi/child_abort` take.
pub fn of_child(thread: &ThreadId, child: &AgentId) -> Value {
    json!({"sessionId": thread, "childId": child.as_str()})
}

/// The user's words for the question `question` a child asked.
pub fn answer_child(thread: &ThreadId, child: &AgentId, question: &str, text: &str) -> Value {
    let mut params = of_child(thread, child);
    params["questionId"] = Value::from(question);
    params["text"] = Value::from(text);
    params
}

pub fn steer(thread: &ThreadId, text: &str) -> Value {
    json!({"sessionId": thread, "text": text})
}

pub fn slash(thread: &ThreadId, line: &str) -> Value {
    json!({"sessionId": thread, "line": line})
}

pub fn secret(thread: &ThreadId, name: &str, value: &str) -> Value {
    json!({"sessionId": thread, "name": name, "value": value})
}

pub fn skills(cwd: &str) -> Value {
    json!({"cwd": cwd})
}

/// Lists the thread's watchers, or with an id checks or cancels one.
pub fn watch(thread: &ThreadId, verb: &str, id: Option<&str>) -> Value {
    let payload = id.map_or_else(|| json!({}), |id| json!({"id": id}));
    json!({"sessionId": thread, "verb": format!("rlm_watch.{verb}"), "payload": payload})
}

pub fn quota(thread: &ThreadId, provider: &str) -> Value {
    json!({"sessionId": thread, "provider": provider})
}

pub fn set_option(thread: &ThreadId, option: &str, value: &str) -> Value {
    json!({"sessionId": thread, "configId": option, "type": "id", "value": value})
}

/// A pin names the thread's folder, as the console's does, so the server need not find it.
pub fn pin(thread: &ThreadId, pinned: bool, cwd: &str) -> Value {
    let mut params = json!({"sessionId": thread, "pinned": pinned});
    if !cwd.is_empty() {
        params["cwd"] = Value::from(cwd);
    }
    params
}

/// A new thread branched from `entry`: keeping it when `at`, else leaving it out.
pub fn fork(thread: &ThreadId, entry: &EntryId, at: bool) -> Value {
    let mut params = json!({"sessionId": thread, "entryId": entry});
    if at {
        params["position"] = Value::from("at");
    }
    params
}

pub fn rewind(thread: &ThreadId, entry: &EntryId, files: bool) -> Value {
    let mut params = json!({"sessionId": thread, "entryId": entry});
    if files {
        params["files"] = Value::from(true);
    }
    params
}

/// The text of a `manage.act` command: the action `_yi/ext_act` takes, as JSON.
pub fn ext_act_text(
    kind: &yi_types::manage::ManageKind,
    id: &str,
    action: &yi_types::manage::ManageAction,
    target: Option<&str>,
) -> String {
    json!({"kind": kind, "id": id, "action": action, "target": target}).to_string()
}

pub fn login_text(id: &str, key: &str) -> String {
    json!({"id": id, "key": key}).to_string()
}

/// `was` is what a list or a table held when it was changed: Yi refuses to write over another.
pub fn set_default(setting: &str, value: Value, was: Option<Value>) -> Value {
    match was {
        Some(was) => json!({"id": setting, "value": value, "was": was}),
        None => json!({"id": setting, "value": value}),
    }
}

/// The body of an answer to a permission ask: one option picked, or none.
pub fn outcome(option: Option<&str>) -> Value {
    match option {
        Some(option) => json!({"outcome": {"outcome": "selected", "optionId": option}}),
        None => json!({"outcome": {"outcome": "cancelled"}}),
    }
}
