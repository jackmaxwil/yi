//! A server's side of a debugger, with no server: a scene and a test are told and answered as the
//! app really is, so what they show is the reducer's own state.

use serde_json::{Value, json};
use yi_types::debug::{AcpDebugChanged, DEBUG_CHANGED, DEBUG_METHOD, DebugAsk, DebugParams};

use crate::ids::ThreadId;
use crate::model::Model;
use crate::msg::{Effect, Msg, step};
use crate::wire::event::WireEvent;

/// A notice's words as the notice; an empty one when they are not one.
pub fn read(json: &str) -> AcpDebugChanged {
    serde_json::from_str(json).unwrap_or_default()
}

/// Tells the app what the debugger of `thread` did.
pub fn told(model: &mut Model, thread: &ThreadId, changed: &AcpDebugChanged) -> Vec<Effect> {
    let mut update = json!(changed);
    update["sessionUpdate"] = json!(DEBUG_CHANGED);
    let line = json!({"jsonrpc": "2.0", "method": "session/update",
        "params": {"sessionId": thread.as_str(), "update": update}});
    step(model, Msg::Wire(WireEvent::Line(line.to_string())))
}

fn sent(effects: &[Effect]) -> impl Iterator<Item = Value> {
    let lines = effects.iter().filter_map(|effect| match effect {
        Effect::Wire(request) => serde_json::from_str::<Value>(&request.line).ok(),
        _ => None,
    });
    lines.filter(|line| line["method"] == DEBUG_METHOD)
}

/// What `effects` ask a debugger, in order.
pub fn asks(effects: &[Effect]) -> Vec<DebugAsk> {
    let params =
        sent(effects).filter_map(|mut line| serde_json::from_value(line["params"].take()).ok());
    params.map(|params: DebugParams| params.ask).collect()
}

/// Answers each ask among `effects`: with how the debugger stands, or with an error's code.
pub fn answer(model: &mut Model, effects: &[Effect], answer: Result<&AcpDebugChanged, i64>) {
    for asked in sent(effects) {
        let mut line = json!({"jsonrpc": "2.0", "id": asked["id"]});
        match answer {
            Ok(changed) => line["result"] = json!(changed),
            Err(code) => line["error"] = json!({"code": code, "message": "no"}),
        }
        step(model, Msg::Wire(WireEvent::Line(line.to_string())));
    }
}
