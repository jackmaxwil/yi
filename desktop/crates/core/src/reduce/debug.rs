//! Each thread's debugger, which the host runs: what an app last heard of it, and what it asks.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::Value;
pub use yi_types::debug::{
    AcpDebugChanged, Breakpoint, DebugAsk, DebugField, DebugFrame, DebugHeld, DebugLaunch,
    DebugLine, DebugRole, DebugState, DebugStatus, DebugThread, DebugVariable, DebugView,
    DebugWatch, UNDER_CLASHES, UNDER_TIMELINE, more, quoted, toggled,
};
use yi_types::debug::{DEBUG_METHOD, DebugParams, UNSURE};
use yi_types::search::{BUSY, RESTARTING};

use crate::ids::ThreadId;
use crate::reduce::state::{Link, Wire};
use crate::wire::frame::Refusal;
use crate::wire::request::Request;

pub mod stand_in;

/// JSON-RPC's "method not found", from a server that predates the debugger.
const UNKNOWN: i64 = -32601;

/// Every thread's debugger that a pane showed.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Debugs(pub(super) BTreeMap<ThreadId, DebugHeld>);

impl Debugs {
    pub fn get(&self, thread: &ThreadId) -> Option<&DebugHeld> {
        self.0.get(thread)
    }

    /// Whether a view must ask how the thread's debugger stands.
    pub fn unknown(&self, thread: &ThreadId) -> bool {
        self.get(thread).is_none_or(|held| !held.asked())
    }
}

impl Wire {
    /// Asks the debugger of `thread`. A [`DebugAsk::Look`] goes once: the server tells the rest.
    pub(crate) fn debug(&mut self, thread: &ThreadId, ask: DebugAsk, out: &mut Vec<Request>) {
        let (up, now) = (matches!(self.link, Link::Up { .. }), self.seen);
        let held = self.debugs.0.entry(thread.clone()).or_default();
        if ask == DebugAsk::Look && !(up && held.look(Duration::from_millis(now.0))) {
            return;
        }
        let params = DebugParams {
            session_id: thread.as_str().to_owned(),
            ask,
        };
        if let Ok(params) = serde_json::to_value(params) {
            self.call(DEBUG_METHOD, params, now, out);
        }
    }

    /// Asks again how the debugger of `thread`, or of each, stands: its worker was replaced, or
    /// the link came back.
    pub(crate) fn look_debug(&mut self, thread: Option<&ThreadId>, out: &mut Vec<Request>) {
        for (id, held) in &mut self.debugs.0 {
            if thread.is_none_or(|thread| thread == id) {
                held.forget();
            }
        }
        self.poll_debug(out);
    }

    /// Asks each debugger that has not said how it stands, once it has had time to.
    pub(crate) fn poll_debug(&mut self, out: &mut Vec<Request>) {
        let known: Vec<ThreadId> = self.debugs.0.keys().cloned().collect();
        for id in known {
            self.debug(&id, DebugAsk::Look, out);
        }
    }

    pub(crate) fn debugged(
        &mut self,
        thread: &ThreadId,
        look: bool,
        answer: Result<Value, &Refusal>,
    ) {
        let host = self.host.as_deref().unwrap_or("this computer");
        let held = self.debugs.0.entry(thread.clone()).or_default();
        held.older = matches!(answer, Err(Refusal::Server { code: UNKNOWN, .. }));
        let read = |result| serde_json::from_value::<AcpDebugChanged>(result);
        let why = match answer.map(read) {
            Ok(Ok(changed)) => return held.answered(look, changed),
            Ok(Err(why)) => format!("the server's answer did not read: {why}"),
            Err(Refusal::Server { code: UNKNOWN, .. }) => {
                format!("Yi on {host} is older than this app: update it there to debug")
            }
            Err(Refusal::Unsent) => "Not connected to Yi".to_owned(),
            Err(Refusal::Server { code: BUSY, .. }) if !look => RESTARTING.to_owned(),
            Err(Refusal::TimedOut | Refusal::Lost) if !look => UNSURE.to_owned(),
            Err(Refusal::Server { code: BUSY, .. } | Refusal::TimedOut | Refusal::Lost) => {
                "Yi did not answer; asking again".to_owned()
            }
            Err(Refusal::Server { message, .. }) => message.clone(),
        };
        held.refuse(look, why);
    }

    pub(crate) fn debug_told(&mut self, thread: &ThreadId, changed: AcpDebugChanged) {
        let held = self.debugs.0.entry(thread.clone()).or_default();
        held.view.take(changed);
    }
}

#[cfg(test)]
mod tests;
