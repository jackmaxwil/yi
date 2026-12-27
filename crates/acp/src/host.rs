//! `_yi/host`: a client sends a host verb and its payload as data and reads the verb's reply as
//! data, with the authority of a cell that client sent to the same kernel and no more.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Map, Value};
use tokio::task::JoinHandle;
use yi_types::acp_method::reshape as shaped;
use yi_types::acp_method::{AcpHostReleaseParams, HOST_FAILED, HOST_REFUSED};
use yi_types::host_verb::{
    HostAgents, HostDeleteReply, HostEmptyPayload, HostExtendPayload, HostExtendReply,
    HostFindModelsPayload, HostInterruptReply, HostModels, HostReceipts, HostReceivePayload,
    HostReceiveReply, HostRequestPayload, HostRequestReply, HostResultPayload, HostResultReply,
    HostRevokePayload, HostRevokeReply, HostRunPayload, HostSendPayload, HostServicePayload,
    HostSpawnReply, HostStatusPayload, HostStatusReply, HostSubagents, HostTargetPayload,
    HostWaitPayload, HostWaitReply,
};
use yi_types::host_verb::{
    HostCompactStatus, HostHeartbeat, HostHeartbeatDeleted, HostHeartbeatUpdatePayload,
    HostHeartbeats, HostJobPayload, HostPlanOpPayload, HostPlanReply, HostWatchCancelled,
    HostWatcher, HostWatchers,
};
use yi_types::host_verb::{
    HostDiscardWorktreePayload, HostMergeWorktreePayload, HostWorktreeDiscard, HostWorktreeMerge,
};
use yi_types::host_verb::{
    HostDone, HostMemoryForgot, HostMemoryHits, HostMemoryNamePayload, HostMemoryNote,
    HostMemorySavePayload, HostMemorySaved, HostMemorySearchPayload, HostTreeDiff,
    HostTreeDiffPayload, HostTreeDiscard, HostTreeFork, HostTreeForkPayload, HostTreeHead,
    HostTreeLog, HostTreeLogPayload, HostTreeMerge, HostTreeMergePayload, HostTreePayload,
    HostTreeRewindPayload,
};
use yi_types::host_verb::{
    HostGoalCreatePayload, HostGoalUpdatePayload, HostHeartbeatCreatePayload, HostTreeCheck,
    HostTreeCheckPayload, HostWatchCheck, HostWatchCreatePayload,
};
use yi_types::search::BUSY;

use crate::LineSink;

/// Invariant: the verbs whose request stays open until the family moves, a reply or a letter comes,
/// or the host's 300 s wait ceiling passes; only these count toward a cap or are dropped unanswered.
const BLOCKING: [&str; 3] = ["rlm.wait", "agent_message.request", "rlm.receive"];

/// Blocking requests one session holds across every client; the daemon caps each of its clients
/// at [`PER_CLIENT`] below this, so a client at its own cap never locks another out.
pub const PER_SESSION: usize = 32;
/// Blocking requests one daemon client holds on one session.
pub(crate) const PER_CLIENT: usize = 8;
/// Incident: a 200,000-character payload came back whole inside its own refusal.
const ECHO_CHARS: usize = 200;

pub(crate) fn blocks(verb: &str) -> bool {
    BLOCKING.contains(&verb)
}

/// The refusal a full cap answers: what is held, the cap by name and value, and what frees a slot.
pub(crate) fn busy(held: usize, cap: &str, value: usize, frees: &str) -> (i64, String) {
    let message = format!(
        "busy: {held} blocking requests ({}) are open, at the {cap} cap of {value}; a slot frees when one answers{frees}",
        BLOCKING.join(", ")
    );
    (BUSY, message)
}

/// Text a peer sent, echoed back no longer than [`ECHO_CHARS`], the cut named where it falls.
fn echoed(text: &str) -> String {
    let total = text.chars().count();
    let Some(cut) = total.checked_sub(ECHO_CHARS).filter(|cut| *cut > 0) else {
        return text.to_owned();
    };
    let half = ECHO_CHARS / 2;
    let head: String = text.chars().take(half).collect();
    let tail: String = text.chars().skip(half.saturating_add(cut)).collect();
    format!(
        "{head}[… kept {ECHO_CHARS} of {total} characters, the ECHO_CHARS cap of {ECHO_CHARS}; the rest is the request you sent …]{tail}"
    )
}

type Shape = fn(Value) -> Result<Value, serde_json::Error>;

/// Invariant: the only verbs `_yi/host` dispatches, each with the shape its payload must fit and
/// the shape its reply is written in; anything else is refused before it reaches the host.
pub(crate) const OFFERED: [(&str, Shape, Shape); 44] = [
    (
        "rlm.run",
        shaped::<HostRunPayload>,
        shaped::<HostSpawnReply>,
    ),
    (
        "rlm.result",
        shaped::<HostResultPayload>,
        shaped::<HostResultReply>,
    ),
    (
        "rlm.wait",
        shaped::<HostWaitPayload>,
        shaped::<HostWaitReply>,
    ),
    (
        "rlm.status",
        shaped::<HostStatusPayload>,
        shaped::<HostStatusReply>,
    ),
    (
        "rlm.list_subagents",
        shaped::<HostEmptyPayload>,
        shaped::<HostSubagents>,
    ),
    (
        "rlm.interrupt",
        shaped::<HostTargetPayload>,
        shaped::<HostInterruptReply>,
    ),
    (
        "rlm.delete_subagent",
        shaped::<HostTargetPayload>,
        shaped::<HostDeleteReply>,
    ),
    (
        "rlm.revoke",
        shaped::<HostRevokePayload>,
        shaped::<HostRevokeReply>,
    ),
    (
        "rlm.extend",
        shaped::<HostExtendPayload>,
        shaped::<HostExtendReply>,
    ),
    (
        "rlm.find_models",
        shaped::<HostFindModelsPayload>,
        shaped::<HostModels>,
    ),
    (
        "rlm.service",
        shaped::<HostServicePayload>,
        shaped::<HostSpawnReply>,
    ),
    (
        "agent_message.send",
        shaped::<HostSendPayload>,
        shaped::<HostReceipts>,
    ),
    (
        "agent_message.request",
        shaped::<HostRequestPayload>,
        shaped::<HostRequestReply>,
    ),
    (
        "agent_message.list_agents",
        shaped::<HostEmptyPayload>,
        shaped::<HostAgents>,
    ),
    (
        "rlm.receive",
        shaped::<HostReceivePayload>,
        shaped::<HostReceiveReply>,
    ),
    (
        "tree.fork",
        shaped::<HostTreeForkPayload>,
        shaped::<HostTreeFork>,
    ),
    ("tree.start", shaped::<HostEmptyPayload>, shaped::<HostDone>),
    (
        "tree.head",
        shaped::<HostTreePayload>,
        shaped::<HostTreeHead>,
    ),
    (
        "tree.log",
        shaped::<HostTreeLogPayload>,
        shaped::<HostTreeLog>,
    ),
    (
        "tree.diff",
        shaped::<HostTreeDiffPayload>,
        shaped::<HostTreeDiff>,
    ),
    (
        "tree.merge",
        shaped::<HostTreeMergePayload>,
        shaped::<HostTreeMerge>,
    ),
    (
        "tree.rewind",
        shaped::<HostTreeRewindPayload>,
        shaped::<HostDone>,
    ),
    (
        "tree.discard",
        shaped::<HostTreePayload>,
        shaped::<HostTreeDiscard>,
    ),
    (
        "memory.save",
        shaped::<HostMemorySavePayload>,
        shaped::<HostMemorySaved>,
    ),
    (
        "memory.read",
        shaped::<HostMemoryNamePayload>,
        shaped::<HostMemoryNote>,
    ),
    (
        "memory.forget",
        shaped::<HostMemoryNamePayload>,
        shaped::<HostMemoryForgot>,
    ),
    (
        "memory.search",
        shaped::<HostMemorySearchPayload>,
        shaped::<HostMemoryHits>,
    ),
    (
        "rlm_watch.list",
        shaped::<HostEmptyPayload>,
        shaped::<HostWatchers>,
    ),
    (
        "rlm_watch.show",
        shaped::<HostJobPayload>,
        shaped::<HostWatcher>,
    ),
    (
        "rlm_watch.cancel",
        shaped::<HostJobPayload>,
        shaped::<HostWatchCancelled>,
    ),
    (
        "rlm_heartbeat.list",
        shaped::<HostEmptyPayload>,
        shaped::<HostHeartbeats>,
    ),
    (
        "rlm_heartbeat.update",
        shaped::<HostHeartbeatUpdatePayload>,
        shaped::<HostHeartbeat>,
    ),
    (
        "rlm_heartbeat.delete",
        shaped::<HostJobPayload>,
        shaped::<HostHeartbeatDeleted>,
    ),
    (
        "goal.get",
        shaped::<HostEmptyPayload>,
        shaped::<yi_types::goal::Goal>,
    ),
    (
        "plan.op",
        shaped::<HostPlanOpPayload>,
        shaped::<HostPlanReply>,
    ),
    (
        "compact.status",
        shaped::<HostEmptyPayload>,
        shaped::<HostCompactStatus>,
    ),
    (
        "rlm_watch.create",
        shaped::<HostWatchCreatePayload>,
        shaped::<HostWatcher>,
    ),
    (
        "rlm_watch.check",
        shaped::<HostJobPayload>,
        shaped::<HostWatchCheck>,
    ),
    (
        "tree.check",
        shaped::<HostTreeCheckPayload>,
        shaped::<HostTreeCheck>,
    ),
    (
        "rlm_heartbeat.create",
        shaped::<HostHeartbeatCreatePayload>,
        shaped::<HostHeartbeat>,
    ),
    (
        "goal.create",
        shaped::<HostGoalCreatePayload>,
        shaped::<yi_types::goal::Goal>,
    ),
    (
        "goal.update",
        shaped::<HostGoalUpdatePayload>,
        shaped::<yi_types::goal::Goal>,
    ),
    (
        "rlm.merge_worktree",
        shaped::<HostMergeWorktreePayload>,
        shaped::<HostWorktreeMerge>,
    ),
    (
        "rlm.discard_worktree",
        shaped::<HostDiscardWorktreePayload>,
        shaped::<HostWorktreeDiscard>,
    ),
];

/// The address schemes a client subscribes to: an installed adapter runs on the host outside the
/// sandbox, where judging its command as a contained `bash` call would not hold.
const SUBSCRIBED: [&str; 4] = ["clock", "channel", "file", "exec"];

/// Incident: the host reads keys no typed field names (`intent` forged a job's `user://`
/// provenance, `overlap` and `catchUp` multiplied its runs), so these verbs take their fields only.
const KEYED: [(&str, &[&str]); 7] = [
    (
        "rlm_watch.create",
        &[
            "probe",
            "every",
            "everyMs",
            "timeout",
            "timeoutMs",
            "stall",
            "stallMs",
            "success",
            "fail",
            "failProbe",
            "progress",
            "label",
            "deliveryMode",
        ],
    ),
    ("rlm_watch.check", &["id"]),
    ("tree.check", &["tree", "cmd", "wait_s"]),
    (
        "rlm_heartbeat.create",
        &[
            "address",
            "schedule",
            "prompt",
            "label",
            "deliveryMode",
            "filter",
            "batch",
            "windowMs",
            "minIntervalMs",
            "retention",
        ],
    ),
    ("rlm_heartbeat.update", &["id", "status"]),
    (
        "goal.create",
        &["objective", "token_budget", "check", "check_timeout_ms"],
    ),
    ("goal.update", &["status"]),
];

/// A client goal's largest token budget: ten fills of the largest context window the catalogue
/// carries (1,000,000), so a goal a program leaves behind ends within a bounded spend.
pub const GOAL_TOKENS_MAX: u64 = 10_000_000;

/// A request an offered verb takes from a cell but not from a client, refused by why: it would
/// change a plan, run an adapter no gate judges, or work with no end. Each is an exact shape.
fn narrowed(verb: &str, payload: &Map<String, Value>) -> Option<String> {
    if let Some((_, keys)) = KEYED.iter().find(|(name, _)| *name == verb)
        && let Some(stray) = payload.keys().find(|key| !keys.contains(&key.as_str()))
    {
        return Some(format!(
            "{verb} from a client takes only {}; {} is not one of them",
            keys.join(", "),
            echoed(stray)
        ));
    }
    if let Some(why) = bounded(verb, payload) {
        return Some(why);
    }
    let word = |key: &str| payload.get(key).and_then(Value::as_str);
    let absent = |key: &str| payload.get(key).is_none_or(Value::is_null);
    match verb {
        "plan.op" if word("op") != Some("view") => planned(word("op").unwrap_or_default(), payload),
        "plan.op" => {
            // Invariant: the host judges every `on` in the args, at any depth, before it refuses
            // a key, so a view's args are nothing or a bool `full`.
            let bare = |args: &Map<String, Value>| {
                (args.iter()).all(|(key, value)| key == "full" && value.is_boolean())
            };
            let args = payload.get("args").and_then(Value::as_object);
            (!absent("artifacts") || !args.is_none_or(bare)).then(|| {
                "plan.op view from a client takes no artifacts and no args but a bool full: anything else is an op that writes or arms".to_owned()
            })
        }
        "rlm_heartbeat.create" => {
            let address = word("address").unwrap_or("clock://");
            let scheme = address.split_once("://").map(|(scheme, _)| scheme);
            (!scheme.is_some_and(|scheme| SUBSCRIBED.contains(&scheme))).then(|| format!(
                "rlm_heartbeat.create of {} is not offered to a client: _yi/host subscribes to clock://, channel://, file:// and exec://, since an installed adapter runs on the host outside the sandbox",
                echoed(address)
            ))
        }
        "goal.create"
            if !(1..=GOAL_TOKENS_MAX).contains(
                &payload
                    .get("token_budget")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
            ) =>
        {
            Some(format!(
                "goal.create from a client names a token_budget of 1 to GOAL_TOKENS_MAX, {GOAL_TOKENS_MAX}: a goal starts turn after turn until it is complete or blocked, and a client's stops when its budget is spent"
            ))
        }
        _ => None,
    }
}

/// The plan ops a client sends, each with the keys of its `args`: the kernel `Plan`'s verbs, and
/// the ones only the person may apply, which reach the engine to be refused in its own words.
const PLAN_OPS: [(&str, &[&str]); 16] = [
    ("init", &["goal", "todos"]),
    ("append", &["todos"]),
    ("start", &["label"]),
    ("submit", &["label", "attempt", "output"]),
    ("done", &["label", "output"]),
    ("fail", &["label", "cause"]),
    ("block", &["label", "on", "note"]),
    ("unblock", &["label"]),
    ("retry", &["label", "delegation"]),
    ("drop", &["label"]),
    ("decompose", &["label", "todos"]),
    ("supersede", &["reason", "todos"]),
    ("repair", &["resolutions"]),
    ("accepted_by_user", &["label", "note", "output"]),
    ("resolve", &["label", "attempt", "resolution"]),
    ("fuse_reset", &[]),
];

/// Invariant: every object a client's plan op carries, by the key that holds it, and the keys it
/// may take; an object under any other key is refused, so no field the host reads goes unlisted.
const PLAN_SHAPES: [(&str, &[&str]); 18] = [
    (
        "plan.op",
        &[
            "request_id",
            "op",
            "plan",
            "expected_revision",
            "args",
            "artifacts",
        ],
    ),
    ("artifacts", &["media_type", "text"]),
    ("todos", &["label", "after", "delegation", "contract"]),
    (
        "delegation",
        &["spec", "accept", "context", "note", "note_ref"],
    ),
    (
        "spec",
        &[
            "role",
            "model",
            "effort",
            "tools",
            "isolation",
            "wall",
            "budget",
        ],
    ),
    ("wall", &["deny_write", "deny_read", "deny_url"]),
    ("accept", &["stated", "command"]),
    ("contract", &["class", "items", "threshold", "min_coverage"]),
    ("items", &["id", "critical", "weight", "decider"]),
    ("decider", &["cmd", "schema", "example"]),
    ("cmd", &["checker", "timeout_ms"]),
    ("criterion", &["schema"]),
    ("example", &["cases", "runner", "timeout_ms"]),
    ("ref", &["digest", "media_type", "length", "provenance"]),
    ("on", &["child", "external", "channel", "watch"]),
    ("external", &["probe"]),
    ("channel", &["address", "filter"]),
    (
        "watch",
        &[
            "probe",
            "everyMs",
            "timeoutMs",
            "success",
            "fail",
            "failProbe",
            "progress",
            "stallMs",
        ],
    ),
];

/// The shape an object takes from the key holding it, where the key alone does not name it.
const PLAN_NESTED: [(&str, &str, &str); 9] = [
    ("decider", "schema", "criterion"),
    ("criterion", "schema", "ref"),
    ("cmd", "checker", "ref"),
    ("example", "cases", "ref"),
    ("example", "runner", "ref"),
    ("delegation", "note_ref", "ref"),
    ("args", "resolution", "action"),
    ("resolutions", "action", "action"),
    ("action", "fail", "failed"),
];

/// The objects a repair or a resolve carries, read by the engine only to refuse a client.
const PLAN_RESOLVED: [(&str, &[&str]); 3] = [
    ("resolutions", &["label", "action"]),
    ("action", &["fail"]),
    ("failed", &["cause"]),
];

/// The words a shaped key may hold in place of its object: a block on the person, a retry.
const WORDS: [(&str, &str); 2] = [("on", "user"), ("action", "retry")];

/// The first key, by its path, that the shape holding it does not name: an object or a list of
/// objects under a key with no shape is stray whole.
fn stray(shape: &str, keys: &[&str], object: &Map<String, Value>, at: &str) -> Option<String> {
    for (key, value) in object {
        let path = format!("{at}.{key}");
        if !keys.contains(&key.as_str()) {
            return Some(path);
        }
        let inner = (PLAN_NESTED.iter())
            .find(|(outer, held, _)| *outer == shape && held == key)
            .map_or(key.as_str(), |(.., inner)| inner);
        let inner_keys = (PLAN_SHAPES.iter().chain(&PLAN_RESOLVED))
            .find(|(name, _)| *name == inner)
            .map(|(_, keys)| *keys);
        let items = match value {
            Value::Array(items) => items.iter().collect(),
            value => vec![value],
        };
        // Invariant: a shaped key holds its object, never text the parser would read into one
        // (todos as JSON, a cmd shorthand), so what is walked is what the engine stores.
        let found = items.into_iter().find_map(|item| match (item, inner_keys) {
            (Value::Object(object), Some(keys)) => stray(inner, keys, object, &path),
            (Value::Object(_) | Value::Array(_), _) => Some(path.clone()),
            (Value::String(word), Some(_)) if !WORDS.contains(&(inner, word.as_str())) => {
                Some(format!("{path} as text"))
            }
            _ => None,
        });
        if found.is_some() {
            return found;
        }
    }
    None
}

/// A client's plan op past `view`: one of [`PLAN_OPS`], every key its shape's, nested included.
fn planned(op: &str, payload: &Map<String, Value>) -> Option<String> {
    let Some((_, args)) = PLAN_OPS.iter().find(|(name, _)| *name == op) else {
        let offered: Vec<&str> = PLAN_OPS.iter().map(|(name, _)| *name).collect();
        return Some(format!(
            "plan.op {} is not offered to a client: _yi/host offers plan.op view, {}; set, split, reorder, add_edge and reconcile are the model's plan tool's, import reads a plan from a url no gate judges before it is stored, and program records a kernel cell a client does not have",
            echoed(op),
            offered.join(", ")
        ));
    };
    let mut top = payload.clone();
    let given = top.remove("args");
    let top_keys = PLAN_SHAPES.first().map_or(&[][..], |(_, keys)| *keys);
    let stray = stray("plan.op", top_keys, &top, "payload").or_else(|| match given {
        Some(Value::Object(given)) => stray("args", args, &given, "payload.args"),
        _ => None,
    })?;
    Some(format!(
        "plan.op {op} from a client takes only the keys its shape names; {} is not one of them",
        echoed(&stray)
    ))
}

/// The sizes inside a client's allowed keys: a channel's retention keeps a counted few, and a
/// goal's check runs no longer than the longest the goal service gives a check on its own.
fn bounded(verb: &str, payload: &Map<String, Value>) -> Option<String> {
    let keep = yi_runtime::schedule::channel::DEFAULT_RETENTION;
    let ceiling = yi_runtime::goal::DEFAULT_CHECK_TIMEOUT_MS;
    match (
        verb,
        payload.get("retention"),
        payload.get("check_timeout_ms"),
    ) {
        ("rlm_heartbeat.create", Some(retention), _) => {
            let fields = retention.as_object();
            let counted = (fields.and_then(|f| f.get("count")).and_then(Value::as_u64))
                .is_some_and(|count| (1..=keep).contains(&count));
            let known =
                fields.is_some_and(|f| f.keys().all(|key| key == "count" || key == "ageMs"));
            (!counted || !known).then(|| format!(
                "rlm_heartbeat.create from a client takes a retention of count, 1 to DEFAULT_RETENTION ({keep}), and an optional ageMs, nothing else: a channel a client makes keeps a counted few messages"
            ))
        }
        ("goal.create", _, Some(timeout))
            if !timeout
                .as_u64()
                .is_some_and(|ms| (1..=ceiling).contains(&ms)) =>
        {
            Some(format!(
                "goal.create from a client names a check_timeout_ms of 1 to DEFAULT_CHECK_TIMEOUT_MS, {ceiling}"
            ))
        }
        _ => None,
    }
}

fn refusal(verb: &str) -> String {
    let refused_for_good = verb.starts_with("exec.") || verb.starts_with("tool.");
    match verb {
        "tool.call" => yi_runtime::kernel_tools::NOT_THE_AGENTS_CELL.to_owned(),
        _ if refused_for_good || verb == "mcp.connect" => format!(
            "{} is refused to a client: exec, tool and mcp.connect run commands or tools with no model in the loop",
            echoed(verb)
        ),
        _ => {
            let offered: Vec<&str> = OFFERED.iter().map(|(name, ..)| *name).collect();
            format!(
                "{} is not offered to a client yet; _yi/host offers {}",
                echoed(verb),
                offered.join(", ")
            )
        }
    }
}

/// The payload to dispatch, as the kernel sends it, or the refusal earned before any dispatch.
pub fn admit(verb: &str, payload: &Value) -> Result<Map<String, Value>, (i64, String)> {
    let Some((_, check, _)) = OFFERED.iter().find(|(name, ..)| *name == verb) else {
        return Err((HOST_REFUSED, refusal(verb)));
    };
    let mut payload = match payload {
        Value::Null => Map::new(),
        Value::Object(payload) => payload.clone(),
        _ => {
            let message = format!("{verb} payload: must be an object");
            return Err((crate::INVALID_PARAMS, message));
        }
    };
    check(Value::Object(payload.clone())).map_err(|error| {
        let error = echoed(&error.to_string());
        (crate::INVALID_PARAMS, format!("{verb} payload: {error}"))
    })?;
    if let Some(refused) = narrowed(verb, &payload) {
        return Err((HOST_REFUSED, refused));
    }
    // As the kernel's shim sends it: `type` last, so a payload key cannot reroute the request.
    payload.insert("type".to_owned(), Value::from(verb));
    Ok(payload)
}

pub(crate) fn reply_shape(verb: &str) -> Option<Shape> {
    OFFERED
        .iter()
        .find(|(name, ..)| *name == verb)
        .map(|(_, _, reply)| *reply)
}

struct Wait {
    id: Value,
    answered: Arc<AtomicBool>,
    task: JoinHandle<()>,
}

/// The blocking `_yi/host` requests each session holds open, answered by whichever comes first:
/// the verb, or a cancel, close, delete or release; any other verb answers as it ends.
#[derive(Default)]
pub struct HostRequests {
    waits: HashMap<String, Vec<Wait>>,
}

impl HostRequests {
    fn room(&mut self, session: &str) -> Result<(), (i64, String)> {
        let held = self.waits.entry(session.to_owned()).or_default();
        held.retain(|wait| !wait.task.is_finished());
        if held.len() >= PER_SESSION {
            let frees = ", or on session/cancel, session/close or session/delete";
            return Err(busy(held.len(), "per-session", PER_SESSION, frees));
        }
        Ok(())
    }

    fn start(
        &mut self,
        session: &str,
        (id, verb): (Value, String),
        future: impl Future<Output = Result<Map<String, Value>, String>> + Send + 'static,
        sink: LineSink,
    ) {
        let answered = Arc::new(AtomicBool::new(false));
        let waits = blocks(&verb);
        let task = {
            let (answered, id) = (Arc::clone(&answered), id.clone());
            tokio::spawn(async move {
                let outcome = match future.await {
                    Ok(reply) => crate::method::host(&verb, reply)
                        .map_err(|error| (crate::INTERNAL_ERROR, error)),
                    Err(error) => Err((HOST_FAILED, error)),
                };
                if !answered.swap(true, Ordering::SeqCst) {
                    crate::respond(&sink, id, outcome);
                }
            })
        };
        // A verb that answers at once is not held: it may already have acted, so it answers.
        if waits {
            let wait = Wait { id, answered, task };
            self.waits.entry(session.to_owned()).or_default().push(wait);
        }
    }

    /// Every wait the session holds is answered cancelled and dropped, its hold with it.
    pub fn cancel(&mut self, session: &str, sink: &LineSink) {
        for wait in self.waits.remove(session).unwrap_or_default() {
            drop_wait(wait, sink);
        }
    }

    /// The waits named by request id, wherever they are held: a gone client's, sent by the daemon.
    pub fn release(&mut self, params: &Value, sink: &LineSink) {
        let asked: AcpHostReleaseParams = crate::method::parse(params);
        for held in self.waits.values_mut() {
            let (gone, kept) = std::mem::take(held)
                .into_iter()
                .partition(|wait| asked.request_ids.contains(&wait.id));
            *held = kept;
            gone.into_iter().for_each(|wait| drop_wait(wait, sink));
        }
    }
}

fn drop_wait(wait: Wait, sink: &LineSink) {
    if !wait.answered.swap(true, Ordering::SeqCst) {
        wait.task.abort();
        let cancelled = Err((crate::REQUEST_CANCELLED, "cancelled".to_owned()));
        crate::respond(sink, wait.id, cancelled);
    }
}

/// A request id as text, the form an ask about its command names it by.
fn id_text(id: &Value) -> String {
    id.as_str().map_or_else(|| id.to_string(), str::to_owned)
}

impl crate::AcpState {
    /// Answered by the verb's own task once it settles; only a refusal answers here.
    pub(crate) fn host(
        &mut self,
        id: Value,
        params: &Value,
    ) -> Option<Result<Value, (i64, String)>> {
        let asked: yi_types::acp_method::AcpHostParams = crate::method::parse(params);
        // Refused before any load: a bad verb or payload never reopens a stored session.
        let payload = match admit(&asked.verb, &asked.payload) {
            Ok(payload) => payload,
            Err(refused) => return Some(Err(refused)),
        };
        if blocks(&asked.verb)
            && let Err(busy) = self.host_requests.room(&asked.session_id)
        {
            return Some(Err(busy));
        }
        if !asked.session_id.is_empty() {
            self.ensure_loaded(&asked.session_id);
        }
        let started = self.session(params).and_then(|(handle, session_id)| {
            let service = (handle.session.kernel_service())
                .ok_or((crate::INTERNAL_ERROR, "no kernel is attached".to_owned()))?;
            Ok((session_id, service))
        });
        let (session_id, service) = match started {
            Ok(started) => started,
            Err(refused) => return Some(Err(refused)),
        };
        let Some(future) = service.client_request((&asked.verb, id_text(&id)), payload) else {
            let missing = format!(
                "host request type \"{}\" is not available in this session",
                asked.verb
            );
            return Some(Err((yi_types::acp_method::HOST_REFUSED, missing)));
        };
        let sink = Arc::clone(&self.sink);
        (self.host_requests).start(&session_id, (id, asked.verb), future, sink);
        None
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Arc, Mutex};

    use serde_json::{Value, json};

    use super::*;

    /// Dies with a released wait still holding its client's cell, a release that drops a wait it
    /// did not name, or a released wait left unanswered.
    #[tokio::test]
    async fn a_release_drops_only_the_waits_it_names_and_frees_their_hold() -> Result<(), String> {
        let written: Arc<Mutex<Vec<Value>>> = Arc::default();
        let sink: LineSink = {
            let written = Arc::clone(&written);
            Arc::new(move |frame: &Value| {
                written
                    .lock()
                    .map(|mut seen| seen.push(frame.clone()))
                    .unwrap_or(())
            })
        };
        let holds = Arc::new(AtomicUsize::new(0));
        let mut requests = HostRequests::default();
        for id in ["gone", "kept"] {
            let holds = Arc::clone(&holds);
            let parked = async move {
                holds.fetch_add(1, Ordering::SeqCst);
                let _held = Unhold(holds);
                std::future::pending::<Result<Map<String, Value>, String>>().await
            };
            requests.start(
                "s",
                (json!(id), "rlm.wait".to_owned()),
                parked,
                Arc::clone(&sink),
            );
        }
        tokio::task::yield_now().await;
        assert_eq!(holds.load(Ordering::SeqCst), 2);
        requests.release(&json!({"requestIds": ["gone"]}), &sink);
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            holds.load(Ordering::SeqCst),
            1,
            "the released wait still holds its cell"
        );
        let answered: Vec<Value> = written.lock().map_err(|e| e.to_string())?.clone();
        assert_eq!(answered.len(), 1, "{answered:?}");
        assert_eq!(
            (
                answered[0]["id"].clone(),
                answered[0]["error"]["code"].clone()
            ),
            (json!("gone"), json!(-32800))
        );
        Ok(())
    }

    struct Unhold(Arc<AtomicUsize>);

    impl Drop for Unhold {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Dies with a key the host reads let through a client's plan op at any depth, a list of
    /// objects under a key with no shape, or a plan op past the kernel `Plan`'s verbs offered.
    #[test]
    fn a_clients_plan_op_takes_only_its_shapes_keys() -> Result<(), String> {
        let sent = |op: &str, args: Value| {
            admit(
                "plan.op",
                &json!({"request_id": "r", "op": op, "args": args}),
            )
        };
        let checker = json!({"digest": "d", "media_type": "m", "length": 1});
        let item = |checker: Value| {
            json!({"id": "c", "critical": true, "weight": 1,
                "decider": {"cmd": {"checker": checker, "timeout_ms": 1}}})
        };
        let writer =
            json!({"spec": {"role": "writer", "isolation": "worktree"}, "accept": {"stated": "x"}});
        let todo = json!({"label": "t", "after": ["s"], "delegation": writer,
            "contract": {"class": "writer", "items": [item(checker.clone())]}});
        sent("append", json!({"todos": [todo]})).map_err(|refused| refused.1)?;
        let mut stray = checker;
        stray["extra"] = json!(1);
        let contracted = json!({"label": "t", "contract": {"items": [item(stray)]}});
        for (op, args, path) in [
            (
                "append",
                json!({"todos": [{"label": "t", "children": []}]}),
                "payload.args.todos.children",
            ),
            (
                "append",
                json!({"todos": [{"label": "t", "intent": ["user://1"]}]}),
                "payload.args.todos.intent",
            ),
            (
                "append",
                json!({"todos": [], "for_task": "t"}),
                "payload.args.for_task",
            ),
            (
                "append",
                json!({"todos": [contracted]}),
                "payload.args.todos.contract.items.decider.cmd.checker.extra",
            ),
            (
                "retry",
                json!({"label": "t", "delegation": {"spec": {"budget": 9, "parent_close": {}}}}),
                "payload.args.delegation.spec.parent_close",
            ),
            (
                "block",
                json!({"label": "t", "on": {"watch": {"probe": "p", "todo": "x"}}}),
                "payload.args.on.watch.todo",
            ),
            (
                "done",
                json!({"label": "t", "output": {"url": "x"}}),
                "payload.args.output",
            ),
            (
                "done",
                json!({"label": "t", "output": [["x"]]}),
                "payload.args.output",
            ),
        ] {
            let (code, message) = sent(op, args).err().ok_or(op)?;
            assert_eq!(code, HOST_REFUSED);
            assert!(
                message.ends_with(&format!("{path} is not one of them")),
                "{message}"
            );
        }
        let forged =
            json!({"request_id": "r", "op": "start", "actor": "user://1", "args": {"label": "t"}});
        let (_, message) = admit("plan.op", &forged).err().ok_or("an actor passed")?;
        assert!(
            message.ends_with("payload.actor is not one of them"),
            "{message}"
        );
        for op in [
            "set",
            "split",
            "import",
            "program",
            "reorder",
            "add_edge",
            "reconcile",
        ] {
            let (_, message) = sent(op, json!({})).err().ok_or(op)?;
            assert!(message.contains("is not offered to a client"), "{message}");
        }
        Ok(())
    }

    /// Dies with a client's oversized verb or payload echoed back whole in its own refusal.
    #[test]
    fn a_refusal_echoes_at_most_the_cap_and_says_so() -> Result<(), String> {
        let huge = "A".repeat(200_000);
        let (code, message) = admit("rlm.wait", &json!({"timeout_ms": huge}))
            .err()
            .ok_or("a string timeout passed")?;
        assert_eq!(code, crate::INVALID_PARAMS);
        assert!(
            message.len() < 600,
            "{} characters came back",
            message.len()
        );
        assert!(
            message.contains(
                "characters, the ECHO_CHARS cap of 200; the rest is the request you sent"
            ),
            "{message}"
        );
        assert!(message.ends_with("expected u64"), "{message}");
        let (_, refused) =
            (admit(&"v".repeat(100_000), &json!({})).err()).ok_or("an unlisted verb passed")?;
        let (_, plain) = (admit("v", &json!({})).err()).ok_or("an unlisted verb passed")?;
        assert!(
            refused.len() < plain.len() + 400 && refused.contains("kept 200 of 100000 characters"),
            "{refused}"
        );
        let (_, short) = (admit("rlm.wait", &json!({"timeout_ms": "soon"})).err())
            .ok_or("a string timeout passed")?;
        assert_eq!(
            short,
            "rlm.wait payload: invalid type: string \"soon\", expected u64"
        );
        Ok(())
    }
}
