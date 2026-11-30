//! The show bridge: a session's `show` call reaches the attached client as a `_yi/show`
//! request, and the client's answer, or a short wait with none, goes back to the tool.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use yi_runtime::{ShowAsk, Shower};
use yi_types::acp::{AcpShowParams, AcpShowResult, SHOW_METHOD};
use yi_types::acp_method::AcpSessionParams;

use crate::permission::{PendingAsks, PendingWait, with_pending_ask};
use crate::{AcpState, LineSink};

const SHOW_POLLS: u32 = 50;

/// Written before blocking and answered by the stdin reader thread, as a permission ask is,
/// so the executor never waits on itself. No answer, an error or an abort is `None`.
pub fn bridge_shower(
    session_id: String,
    sink: LineSink,
    pending: PendingAsks,
    polls: u32,
) -> Shower {
    let counter = AtomicU64::new(0);
    Arc::new(move |ask: &ShowAsk<'_>| {
        let n = counter.fetch_add(1, Ordering::Relaxed);
        let id = format!("show_{session_id}_{n}");
        let params = AcpShowParams {
            session_id: session_id.clone(),
            address: ask.address.to_owned(),
            cwd: ask.cwd.to_string_lossy().into_owned(),
            strength: ask.strength.clone(),
        };
        let request = json!({"jsonrpc": "2.0", "id": id, "method": SHOW_METHOD, "params": params});
        let stopped = || ask.stop.is_some_and(|stop| stop());
        let answer = with_pending_ask(
            &pending,
            &id,
            &sink,
            &request,
            PendingWait::Attempts(polls),
            &stopped,
        );
        let result = answer?.get("result").cloned()?;
        serde_json::from_value::<AcpShowResult>(result).ok()
    })
}

impl AcpState {
    /// Notes what the client opening `session_id` asked: in `_meta.yi.shows`, that it can show
    /// things, read when the session is built, its tool set frozen from then on; and its turns.
    pub(crate) fn note_shows(
        &mut self,
        session_id: &str,
        params: &Value,
    ) -> Result<(), (i64, String)> {
        let asked: AcpSessionParams = crate::method::parse(params);
        let built = self
            .sessions
            .get(session_id)
            .map(|handle| handle.session.as_ref());
        (self.opened.note(session_id, &asked.meta.yi, built))
            .map_err(|e| (crate::INVALID_PARAMS, e))?;
        if asked.meta.yi.shows {
            self.shows.insert(session_id.to_owned());
        }
        Ok(())
    }

    /// The session a resume names, closed no longer, with its client's word on showing noted.
    pub(crate) fn reopened(&mut self, params: &Value) -> Result<String, (i64, String)> {
        let id = Self::session_id(params)?;
        self.note_shows(&id, params)?;
        self.closed.remove(&id);
        Ok(id)
    }

    pub(crate) fn shower(&self, session_id: &str) -> Option<Shower> {
        let (sink, pending) = (Arc::clone(&self.sink), Arc::clone(&self.pending));
        let known = self.shows.contains(session_id);
        known.then(|| bridge_shower(session_id.to_owned(), sink, pending, SHOW_POLLS))
    }
}
