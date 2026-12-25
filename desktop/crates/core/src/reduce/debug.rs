//! Each thread's debugger, which the host runs: what an app last heard of it, and what it asks.

use std::collections::BTreeMap;

use serde_json::Value;
pub use yi_types::debug::{
    AcpDebugChanged, Breakpoint, DebugAsk, DebugFrame, DebugLaunch, DebugLine, DebugRole,
    DebugState, DebugStatus, DebugThread, DebugVariable, DebugView, DebugWatch, more, quoted,
    started, toggled,
};
use yi_types::debug::{DEBUG_METHOD, DebugParams};

use crate::ids::ThreadId;
use crate::reduce::state::{Link, Wire};
use crate::wire::frame::Refusal;
use crate::wire::request::Request;

pub mod stand_in;

/// JSON-RPC's "method not found", from a server that predates the debugger.
const UNKNOWN: i64 = -32601;
/// The server's code for a worker being swapped.
const BUSY: i64 = -32000;

/// How a thread's debugger stood when it was last asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Look {
    #[default]
    Never,
    Asked,
    /// The answer was lost: the next poll asks again.
    Again,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Debug {
    pub view: DebugView,
    /// Why the last ask was refused, until one is answered.
    pub refused: Option<String>,
    /// The server has no debugger: [`Self::refused`] says to update it.
    pub older: bool,
    look: Look,
}

/// Every thread's debugger that a pane showed.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Debugs(BTreeMap<ThreadId, Debug>);

impl Debugs {
    pub fn get(&self, thread: &ThreadId) -> Option<&Debug> {
        self.0.get(thread)
    }

    /// Whether a view must ask how the thread's debugger stands.
    pub fn unknown(&self, thread: &ThreadId) -> bool {
        self.get(thread).is_none_or(|held| held.look == Look::Never)
    }
}

impl Wire {
    /// Asks the debugger of `thread`. A [`DebugAsk::Look`] goes once: the server tells the rest.
    pub(crate) fn debug(&mut self, thread: &ThreadId, ask: DebugAsk, out: &mut Vec<Request>) {
        let held = self.debugs.0.entry(thread.clone()).or_default();
        if ask == DebugAsk::Look {
            if held.look == Look::Asked {
                return;
            }
            held.look = match self.link {
                Link::Up { .. } => Look::Asked,
                _ => Look::Again,
            };
            if held.look == Look::Again {
                return;
            }
        }
        let params = DebugParams {
            session_id: thread.as_str().to_owned(),
            ask,
        };
        if let Ok(params) = serde_json::to_value(params) {
            self.call(DEBUG_METHOD, params, self.seen, out);
        }
    }

    /// Asks again how the debugger of `thread`, or of each, stands: its worker was replaced, or
    /// the link came back.
    pub(crate) fn look_debug(&mut self, thread: Option<&ThreadId>, out: &mut Vec<Request>) {
        let known = self.debugs.0.iter_mut();
        let known = known.filter(|(id, held)| {
            thread.is_none_or(|thread| thread == *id) && held.look != Look::Never
        });
        let again = known.map(|(id, held)| {
            held.look = Look::Again;
            id.clone()
        });
        let again: Vec<ThreadId> = again.collect();
        for id in again {
            self.debug(&id, DebugAsk::Look, out);
        }
    }

    /// Asks what an answer was lost for.
    pub(crate) fn poll_debug(&mut self, out: &mut Vec<Request>) {
        let lost = self.debugs.0.iter();
        let lost = lost.filter(|(_, held)| held.look == Look::Again);
        let lost: Vec<ThreadId> = lost.map(|(id, _)| id.clone()).collect();
        for id in lost {
            self.debug(&id, DebugAsk::Look, out);
        }
    }

    pub(crate) fn debugged(&mut self, thread: &ThreadId, answer: Result<Value, &Refusal>) {
        let host = self.host.as_deref().unwrap_or("this computer");
        let held = self.debugs.0.entry(thread.clone()).or_default();
        held.older = matches!(answer, Err(Refusal::Server { code: UNKNOWN, .. }));
        let answer = match answer {
            Ok(result) => serde_json::from_value::<AcpDebugChanged>(result)
                .map_err(|why| format!("the server's answer did not read: {why}")),
            Err(Refusal::Server { code: UNKNOWN, .. }) => Err(format!(
                "Yi on {host} is older than this app: update it there to debug"
            )),
            Err(Refusal::Server { code: BUSY, .. } | Refusal::TimedOut | Refusal::Lost) => {
                held.look = Look::Again;
                Err("Yi did not answer; asking again".to_owned())
            }
            Err(Refusal::Unsent) => {
                held.look = Look::Again;
                Err("Not connected to Yi".to_owned())
            }
            Err(Refusal::Server { message, .. }) => Err(message.clone()),
        };
        match answer {
            Ok(changed) => {
                held.refused = None;
                held.view.take(changed);
            }
            Err(why) => held.refused = Some(why),
        }
    }

    pub(crate) fn debug_told(&mut self, thread: &ThreadId, changed: AcpDebugChanged) {
        let held = self.debugs.0.entry(thread.clone()).or_default();
        held.view.take(changed);
    }
}

#[cfg(test)]
mod tests;
