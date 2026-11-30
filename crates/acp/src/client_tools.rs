//! A client's lent tools: declared in `_meta.yi.tools` on `session/new` or `session/resume`,
//! and each call asked of that client as a `_yi/tool_call` request, answered as a show is.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use yi_runtime::{ClientAnswer, ClientCall, ClientCaller};
use yi_types::acp::{AcpClientTool, AcpToolCallParams, AcpToolCallResult, TOOL_CALL_METHOD};
use yi_types::acp_method::AcpSessionParams;

use crate::permission::{POLL, PendingAsks, PendingWait, with_pending_ask};
use crate::{AcpState, INVALID_PARAMS, LineSink};

type Refusal = (i64, String);

pub fn tool_call_request(id: &str, params: &AcpToolCallParams) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": TOOL_CALL_METHOD, "params": params})
}

pub fn read_answer(frame: Option<Value>, stopped: bool, gone: bool) -> ClientAnswer {
    let Some(frame) = frame else {
        return match (stopped, gone) {
            (true, _) => ClientAnswer::Cancelled,
            (false, true) => ClientAnswer::Gone,
            (false, false) => ClientAnswer::Silent,
        };
    };
    if let Some(error) = frame.get("error") {
        let message = error.get("message").and_then(Value::as_str);
        return ClientAnswer::Refused(message.map_or_else(|| error.to_string(), str::to_owned));
    }
    let Some(result) = frame.get("result").cloned() else {
        return ClientAnswer::Malformed("it has neither result nor error".to_owned());
    };
    serde_json::from_value::<AcpToolCallResult>(result).map_or_else(
        |error| ClientAnswer::Malformed(error.to_string()),
        ClientAnswer::Replied,
    )
}

/// Written before blocking and answered by the stdin reader thread, as a show is. Stdin ending
/// drops every waiting call at once, as gone.
pub fn bridge_caller(session_id: String, sink: LineSink, pending: PendingAsks) -> ClientCaller {
    let counter = AtomicU64::new(0);
    Arc::new(move |call: &ClientCall<'_>| {
        let n = counter.fetch_add(1, Ordering::Relaxed);
        let id = format!("tool_{session_id}_{n}");
        let params = AcpToolCallParams {
            session_id: session_id.clone(),
            tool_call_id: call.tool_call_id.to_owned(),
            name: call.name.to_owned(),
            arguments: call.arguments.clone(),
        };
        let stopped = || (call.stop)();
        let polls = call.wait.as_millis().div_ceil(POLL.as_millis());
        let wait = PendingWait::Attempts(u32::try_from(polls).unwrap_or(u32::MAX));
        let request = tool_call_request(&id, &params);
        let answer = with_pending_ask(&pending, &id, &sink, &request, wait, &stopped);
        let gone = pending.lock().map_or(true, |asks| asks.is_none());
        read_answer(answer, stopped(), gone)
    })
}

/// The tools `params` lends, each checked as far as it can be without a session, so a
/// `session/new` is refused before it makes one.
pub(crate) fn declared(params: &Value) -> Result<Vec<AcpClientTool>, Refusal> {
    let asked: AcpSessionParams = crate::method::parse(params);
    if asked.meta.yi.tools.is_null() {
        return Ok(Vec::new());
    }
    let lent: Vec<AcpClientTool> = serde_json::from_value(asked.meta.yi.tools)
        .map_err(|error| (INVALID_PARAMS, format!("_meta.yi.tools: {error}")))?;
    yi_runtime::check_lent(&lent).map_err(|error| (INVALID_PARAMS, error))?;
    Ok(lent)
}

impl AcpState {
    fn caller(&self, session_id: &str) -> ClientCaller {
        let (sink, pending) = (Arc::clone(&self.sink), Arc::clone(&self.pending));
        bridge_caller(session_id.to_owned(), sink, pending)
    }

    fn lend(&mut self, id: &str, lent: Vec<AcpClientTool>) -> Result<(), Refusal> {
        self.settle(id);
        let (handle, _) = self.session(&json!({"sessionId": id}))?;
        handle
            .session
            .lend_tools(&lent, &self.caller(id))
            .map_err(|error| (INVALID_PARAMS, error))?;
        self.lent.insert(id.to_owned(), lent);
        Ok(())
    }

    /// A refusal deletes the session the request made.
    pub(crate) fn lend_new(&mut self, id: &str, lent: Vec<AcpClientTool>) -> Result<(), Refusal> {
        if lent.is_empty() {
            return Ok(());
        }
        self.lend(id, lent).inspect_err(|_| {
            self.drop_session(id);
            self.closed.insert(id.to_owned());
            let _gone = yi_runtime::session_store::SessionRepo::delete(&mut self.repo, id);
        })
    }

    /// What a resume lends replaces the tools; lending nothing takes them back.
    pub(crate) fn lend_resumed(&mut self, id: &str, params: &Value) -> Result<(), Refusal> {
        let lent = declared(params)?;
        if !lent.is_empty() {
            return self.lend(id, lent);
        }
        if self.lent.remove(id).is_some()
            && let Some(handle) = self.sessions.get(id)
        {
            let _cleared = handle.session.lend_tools(&[], &self.caller(id));
        }
        Ok(())
    }

    pub(crate) fn withdraw(&mut self, params: &Value) {
        if let Ok(id) = Self::session_id(params) {
            let _bare = self.lend_resumed(&id, &json!({"sessionId": id}));
        }
    }

    pub(crate) fn relend(&self, id: &str, session: &yi_runtime::AgentSession) {
        if let Some(lent) = self.lent.get(id)
            && let Err(error) = session.lend_tools(lent, &self.caller(id))
        {
            eprintln!("worker: session {id} could not take back its lent tools: {error}");
        }
    }
}
