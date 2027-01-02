//! A host's side of a commit for scenes and tests: the mockup's uncommitted work, a hook that
//! runs, and answers to what the app really asked.

use serde_json::{Value, json};
use yi_types::commit::COMMIT_CHANGED;

use super::CommitAct;
use crate::ids::ThreadId;
use crate::model::Model;
use crate::msg::{Effect, Msg, step};
use crate::wire::event::WireEvent;
use crate::wire::replay::Sync;

/// The mockup's work as a host tells it: a new file, a file of two pieces, one Yi is editing.
const MOCKUP: &str = include_str!("mockup.json");
/// What the mockup's hook printed before it refused.
const HOOK: &str = "cargo fmt --check\nDiff in src/routes/upload.rs:32\n-    dbg!(&user);\n";
const MESSAGE: &str = "Limit uploads to 30 a minute per user\n\nA blocked request gets 429, with Retry-After counted from the next refill.";

/// What `effect` asks the host: the method, and its params as they are written.
pub fn ask(effect: &Effect) -> Option<(String, String)> {
    let Effect::Wire(request) = effect else {
        return None;
    };
    let line: Value = serde_json::from_str(&request.line).ok()?;
    let method = line.get("method")?.as_str()?.to_owned();
    Some((method, line.get("params")?.to_string()))
}

/// Sends the host's answer to each thing `asked` of it: `body` is the `result` or `error` member
/// as JSON text. Gives what the app asks next.
pub fn answer(model: &mut Model, asked: &[Effect], member: &str, body: &str) -> Vec<Effect> {
    let body: Value = serde_json::from_str(body).unwrap_or_default();
    let mut next = Vec::new();
    for effect in asked {
        if let Effect::Wire(request) = effect
            && let Ok(line) = serde_json::from_str::<Value>(&request.line)
        {
            let line = json!({"jsonrpc": "2.0", "id": line["id"], member: body});
            let line = WireEvent::Line(line.to_string());
            next.extend(step(model, Msg::Wire(line)));
        }
    }
    next
}

/// Has the host tell the uncommitted work of `thread`: `work` is its answer as JSON text.
pub fn looked(model: &mut Model, thread: &ThreadId, work: &str) {
    let look = CommitAct::Look(model.now);
    let asked = step(model, Msg::Commit(thread.clone(), look));
    answer(model, &asked, "result", work);
}

/// Puts the mockup's work in `thread`, one piece of two unticked and the message drafted.
pub fn mockup(model: &mut Model, thread: &ThreadId) {
    if let Some(thread) = model.wire.threads.get_mut(thread) {
        thread.sync = Sync::Live(None);
    }
    let up = WireEvent::Up {
        at: model.now,
        server: "1".to_owned(),
        latency: None,
    };
    step(model, Msg::Wire(up));
    looked(model, thread, MOCKUP);
    let act = |model: &mut Model, act| step(model, Msg::Commit(thread.clone(), act));
    let piece = CommitAct::Tick("src/routes/upload.rs".to_owned(), Some("h2".to_owned()));
    act(model, piece);
    let asked = act(model, CommitAct::Draft);
    let text = json!({ "text": MESSAGE }).to_string();
    answer(model, &asked, "result", &text);
}

/// Commits what is ticked, the hook at work; gives what the host then owes an answer to.
pub fn hook(model: &mut Model, thread: &ThreadId) -> Vec<Effect> {
    let commit = CommitAct::Commit { push: false };
    let asked = step(model, Msg::Commit(thread.clone(), commit));
    let update = json!({"sessionUpdate": COMMIT_CHANGED, "doing": "commit", "running": true, "output": HOOK});
    let params = json!({"sessionId": thread.as_str(), "update": update});
    let line = json!({"jsonrpc": "2.0", "method": "session/update", "params": params});
    step(model, Msg::Wire(WireEvent::Line(line.to_string())));
    asked
}

/// [`hook`], which then refuses.
pub fn refused(model: &mut Model, thread: &ThreadId) {
    let asked = hook(model, thread);
    let why = "The pre-commit hook refused it. Nothing was committed.";
    let body = json!({"refused": why, "output": HOOK}).to_string();
    answer(model, &asked, "result", &body);
}
