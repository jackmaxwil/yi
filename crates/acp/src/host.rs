//! `_yi/host`: a client sends a host verb and its payload as data and reads the verb's reply as
//! data, with the authority of a cell that client sent to the same kernel and no more.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Map, Value};
use tokio::task::JoinHandle;
use yi_types::acp_method::reshape as shaped;
use yi_types::acp_method::{
    HOST_FAILED, HOST_REFUSED, HostEmptyPayload, HostInterruptReply, HostResultPayload,
    HostResultReply, HostRunPayload, HostSpawnReply, HostStatusPayload, HostStatusReply,
    HostSubagents, HostTargetPayload, HostWaitPayload, HostWaitReply,
};

use crate::LineSink;

/// An `rlm.wait` holds its request up to the host's wait ceiling, so a client is bounded in how
/// many it parks on one session.
pub const MAX_IN_FLIGHT: usize = 8;
const BUSY: i64 = -32000;

/// Invariant: a cancel drops only a wait; any other verb may already have acted (a spawn runs on
/// past its dropped future), so it answers with what it did.
const DROPPED_BY_CANCEL: [&str; 1] = ["rlm.wait"];

type Shape = fn(Value) -> Result<Value, serde_json::Error>;

/// Invariant: the only verbs `_yi/host` dispatches, each with the shape its payload must fit and
/// the shape its reply is written in; anything else is refused before it reaches the host.
pub(crate) const OFFERED: [(&str, Shape, Shape); 6] = [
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
];

fn refusal(verb: &str) -> String {
    let refused_for_good = verb.starts_with("exec.") || verb.starts_with("tool.");
    match verb {
        "tool.call" => yi_runtime::kernel_tools::NOT_THE_AGENTS_CELL.to_owned(),
        _ if refused_for_good || verb == "mcp.connect" => format!(
            "{verb} is refused to a client: exec, tool and mcp.connect run commands or tools with no model in the loop"
        ),
        _ => {
            let offered: Vec<&str> = OFFERED.iter().map(|(name, ..)| *name).collect();
            format!(
                "{verb} is not offered to a client yet; _yi/host offers {}",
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
    check(Value::Object(payload.clone()))
        .map_err(|error| (crate::INVALID_PARAMS, format!("{verb} payload: {error}")))?;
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

struct InFlight {
    id: Value,
    waits: bool,
    answered: Arc<AtomicBool>,
    task: JoinHandle<()>,
}

/// The `_yi/host` requests each session holds open, answered by whichever comes first: the verb
/// or a cancel.
#[derive(Default)]
pub struct HostRequests {
    by_session: HashMap<String, Vec<InFlight>>,
}

impl HostRequests {
    pub fn room(&mut self, session: &str) -> Result<(), (i64, String)> {
        let held = self.by_session.entry(session.to_owned()).or_default();
        held.retain(|request| !request.task.is_finished());
        if held.len() >= MAX_IN_FLIGHT {
            return Err((
                BUSY,
                format!(
                    "busy: {MAX_IN_FLIGHT} _yi/host requests are open on this session; wait for one to answer or send session/cancel"
                ),
            ));
        }
        Ok(())
    }

    pub fn start(
        &mut self,
        session: &str,
        (id, verb): (Value, String),
        future: impl Future<Output = Result<Map<String, Value>, String>> + Send + 'static,
        sink: LineSink,
    ) {
        let answered = Arc::new(AtomicBool::new(false));
        let waits = DROPPED_BY_CANCEL.contains(&verb.as_str());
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
        let held = self.by_session.entry(session.to_owned()).or_default();
        held.push(InFlight {
            id,
            waits,
            answered,
            task,
        });
    }

    /// Every wait still open is answered cancelled and dropped; other verbs answer as they end.
    pub fn cancel(&mut self, session: &str, sink: &LineSink) {
        let held = self.by_session.remove(session).unwrap_or_default();
        let (waits, others): (Vec<_>, Vec<_>) = held.into_iter().partition(|held| held.waits);
        if !others.is_empty() {
            self.by_session.insert(session.to_owned(), others);
        }
        for request in waits {
            if !request.answered.swap(true, Ordering::SeqCst) {
                request.task.abort();
                let cancelled = Err((crate::REQUEST_CANCELLED, "cancelled".to_owned()));
                crate::respond(sink, request.id, cancelled);
            }
        }
    }
}

impl crate::AcpState {
    /// Answered by the verb's own task once it settles; only a refusal answers here.
    pub(crate) fn host(
        &mut self,
        id: Value,
        params: &Value,
    ) -> Option<Result<Value, (i64, String)>> {
        let asked: yi_types::acp_method::AcpHostParams = crate::method::parse(params);
        if !asked.session_id.is_empty() {
            self.ensure_loaded(&asked.session_id);
        }
        let started = self.session(params).and_then(|(handle, session_id)| {
            let session = Arc::clone(&handle.session);
            let payload = admit(&asked.verb, &asked.payload)?;
            let service = (session.kernel_service())
                .ok_or((crate::INTERNAL_ERROR, "no kernel is attached".to_owned()))?;
            Ok((session_id, payload, service))
        });
        let (session_id, payload, service) = match started {
            Ok(started) => started,
            Err(refused) => return Some(Err(refused)),
        };
        if let Err(busy) = self.host_requests.room(&session_id) {
            return Some(Err(busy));
        }
        let Some(future) = service.client_request(&asked.verb, payload) else {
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
