//! The show bridge: a session's `show` call reaches the attached client as a `_yi/show`
//! request, and the client's answer, or a short wait with none, goes back to the tool.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use yi_runtime::{HandoffAsk, Passer, ShowAsk, Shower};
use yi_types::acp::{AcpHandoffParams, AcpShowParams, HANDOFF_METHOD, SHOW_METHOD};
use yi_types::acp_method::AcpSessionParams;

use crate::permission::{PendingAsks, PendingWait, with_pending_ask};
use crate::{AcpState, LineSink};

const SHOW_POLLS: u32 = 50;

/// Written before blocking and answered by the stdin reader thread, as a permission ask is,
/// so the executor never waits on itself. No answer, an error or an abort is `None`.
fn ask_client(
    (sink, pending, polls): (&LineSink, &PendingAsks, u32),
    (id, method, params): (&str, &str, Value),
    stopped: &dyn Fn() -> bool,
) -> Option<Value> {
    let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    let wait = PendingWait::Attempts(polls);
    let answer = with_pending_ask(pending, id, sink, &request, wait, stopped);
    answer?.get("result").cloned()
}

pub fn bridge_shower(
    session_id: String,
    sink: LineSink,
    pending: PendingAsks,
    polls: u32,
) -> Shower {
    let counter = AtomicU64::new(0);
    Arc::new(move |ask: &ShowAsk<'_>| {
        let n = counter.fetch_add(1, Ordering::Relaxed);
        let params = AcpShowParams {
            session_id: session_id.clone(),
            address: ask.address.to_owned(),
            cwd: ask.cwd.to_string_lossy().into_owned(),
            strength: ask.strength.clone(),
        };
        let id = format!("show_{session_id}_{n}");
        let params = serde_json::to_value(params).ok()?;
        let stopped = || ask.stop.is_some_and(|stop| stop());
        let answer = ask_client(
            (&sink, &pending, polls),
            (&id, SHOW_METHOD, params),
            &stopped,
        );
        serde_json::from_value(answer?).ok()
    })
}

pub fn bridge_passer(
    session_id: String,
    sink: LineSink,
    pending: PendingAsks,
    polls: u32,
) -> Passer {
    Arc::new(move |ask: &HandoffAsk<'_>| {
        let params = AcpHandoffParams {
            session_id: session_id.clone(),
            handoff: ask.handoff.0,
            line: ask.line.to_owned(),
            cwd: ask.cwd.to_string_lossy().into_owned(),
        };
        let id = format!("handoff_{session_id}_{}", ask.handoff.0);
        let params = serde_json::to_value(params).ok()?;
        let stopped = || ask.stop.is_some_and(|stop| stop());
        let answer = ask_client(
            (&sink, &pending, polls),
            (&id, HANDOFF_METHOD, params),
            &stopped,
        );
        serde_json::from_value(answer?).ok()
    })
}

impl AcpState {
    /// Notes what the client opening `session_id` asked: in `_meta.yi.shows`, that it can show
    /// things, read when the session is built, its tool set frozen from then on; and its turns.
    pub(crate) fn note_shows(&mut self, session_id: &str, params: &Value) {
        let asked: AcpSessionParams = crate::method::parse(params);
        self.opened.note(session_id, &asked.meta.yi);
        if asked.meta.yi.shows {
            self.shows.insert(session_id.to_owned());
        }
    }

    /// The session a resume names, closed no longer, with its client's word on showing noted.
    pub(crate) fn reopened(&mut self, params: &Value) -> Result<String, (i64, String)> {
        self.named(None, None)?;
        crate::launch::refused_on_reopen(params)?;
        let id = Self::session_id(params)?;
        self.closed.remove(&id);
        self.note_shows(&id, params);
        Ok(id)
    }

    pub(crate) fn shower(&self, session_id: &str) -> Option<Shower> {
        let (sink, pending) = (Arc::clone(&self.sink), Arc::clone(&self.pending));
        let known = self.shows.contains(session_id);
        known.then(|| bridge_shower(session_id.to_owned(), sink, pending, SHOW_POLLS))
    }

    pub(crate) fn passer(&self, session_id: &str) -> Option<Passer> {
        let (sink, pending) = (Arc::clone(&self.sink), Arc::clone(&self.pending));
        let known = self.shows.contains(session_id);
        known.then(|| bridge_passer(session_id.to_owned(), sink, pending, SHOW_POLLS))
    }
}
