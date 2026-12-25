//! The permission requests a worker has sent and no client has answered yet: listed by
//! `_yi/pending`, and sent again to a client that attaches after the first delivery.

use std::collections::HashSet;

use serde_json::{Value, json};
use yi_types::acp::{
    AcpPendingRequest, AcpPendingResult, AcpPermissionParams, HANDOFF_METHOD, SHOW_METHOD,
    TOOL_CALL_METHOD,
};
use yi_types::acp_method::AcpPendingParams;

use super::{ClientId, Supervisor, now_ms};

pub(super) struct Held {
    pub(super) root: String,
    frame: Value,
    at_ms: u64,
    sent: HashSet<ClientId>,
    pub(super) only: Option<ClientId>,
}

impl Held {
    pub(super) fn new(root: String, frame: &Value) -> Self {
        Self {
            root,
            frame: frame.clone(),
            at_ms: now_ms(),
            sent: HashSet::new(),
            only: None,
        }
    }

    /// A show is for whoever watches now and a lent tool's call for its lender: neither is sent
    /// again to a client that attaches later.
    fn shown(&self) -> bool {
        let method = self.frame.get("method").and_then(Value::as_str);
        [SHOW_METHOD, HANDOFF_METHOD, TOOL_CALL_METHOD].contains(&method.unwrap_or_default())
    }

    pub(super) fn frame(&self) -> &Value {
        &self.frame
    }

    fn session(&self) -> Option<&str> {
        self.frame.pointer("/params/sessionId")?.as_str()
    }

    fn listed(&self) -> Option<AcpPendingRequest> {
        let params: AcpPermissionParams =
            serde_json::from_value(self.frame.get("params")?.clone()).ok()?;
        Some(AcpPendingRequest {
            request_id: self.frame.get("id")?.as_str()?.to_owned(),
            session_id: params.session_id,
            title: params.title,
            description: params.description,
            options: params.options,
            subject: params.subject,
            at_ms: Some(self.at_ms),
            meta: params.meta,
        })
    }
}

/// The caller's own id for `_yi/host:sup_<n>`, the name the worker gave the ask the daemon's
/// rewritten request raised.
fn host_asker(frame: &Value) -> Option<u64> {
    let call = frame
        .pointer("/params/subject/toolCall/toolCallId")?
        .as_str()?;
    call.strip_prefix("_yi/host:sup_")?.parse().ok()
}

impl Supervisor {
    /// Invariant: an ask a client's `_yi/host` request raised is that client's alone, under its own
    /// id; with the client gone it is refused, never held for another to approve.
    pub(super) fn ask_requester(&mut self, root: &str, frame: &Value) -> bool {
        if frame.get("method").and_then(Value::as_str) != Some("session/request_permission") {
            return false;
        }
        let Some(rewritten) = host_asker(frame) else {
            return false;
        };
        let requester = (self.requests.get(&rewritten))
            .filter(|request| self.clients.contains_key(&request.client));
        let (Some(request), Some(id)) = (requester, frame.get("id").and_then(Value::as_str)) else {
            self.cancel_ask(root, frame);
            return true;
        };
        let (client, original) = (request.client, &request.original);
        let own = original
            .as_str()
            .map_or_else(|| original.to_string(), str::to_owned);
        let mut asked = frame.clone();
        if let Some(call) = asked.pointer_mut("/params/subject/toolCall/toolCallId") {
            *call = json!(format!("_yi/host:{own}"));
        }
        let mut held = Held::new(root.to_owned(), &asked);
        (held.only, held.sent) = (Some(client), HashSet::from([client]));
        self.worker_requests.insert(id.to_owned(), held);
        self.send_client(client, asked.to_string());
        true
    }

    pub(super) fn cancel_ask(&self, root: &str, frame: &Value) {
        let outcome = json!({"outcome": {"outcome": "cancelled"}});
        let id = frame.get("id").cloned().unwrap_or(Value::Null);
        let reply = json!({"jsonrpc": "2.0", "id": id, "result": outcome});
        let _ = self
            .input
            .send(super::Input::WorkerReply(root.to_owned(), reply));
    }

    /// Answers what clients asked of a worker that is gone, in the words they show: with no answer
    /// an app would wait for good.
    pub(crate) fn answer_open(&mut self, root: &str) {
        let open = (self.requests).extract_if(|_, request| request.root == root);
        for request in open.map(|(_, request)| request).collect::<Vec<_>>() {
            let why = "Yi stopped before it answered, so this may or may not have been done.";
            let frame = super::error_frame(request.original, crate::INTERNAL_ERROR, why);
            self.send_client(request.client, frame);
        }
    }

    /// Remembers a worker's request until a client answers it or the worker closes it.
    pub(super) fn hold_request(&mut self, root: &str, method: &str, frame: &Value) {
        let id = frame.get("id").and_then(Value::as_str);
        if method == yi_types::acp_update::PERMISSION_CLOSED_METHOD {
            let closed = frame.pointer("/params/requestId").and_then(Value::as_str);
            self.worker_requests.remove(closed.unwrap_or_default());
        } else if let Some(id) = id {
            self.worker_requests
                .insert(id.to_owned(), Held::new(root.to_owned(), frame));
        }
    }

    pub(super) fn mark_sent(&mut self, request_id: Option<&str>, clients: &[ClientId]) {
        if let Some(held) = request_id.and_then(|id| self.worker_requests.get_mut(id)) {
            held.sent.extend(clients);
        }
    }

    pub(super) fn pending(&self, client: ClientId, id: Option<Value>, frame: &Value) {
        let Some(id) = id else { return };
        let asked: AcpPendingParams = crate::method::parse(crate::method::params_of(frame));
        let session = asked.session_id.as_deref();
        let attached: HashSet<&str> = self
            .sessions
            .iter()
            .filter(|(_, entry)| entry.attached.contains(&client))
            .map(|(session, _)| session.as_str())
            .collect();
        let mut held: Vec<&Held> = self
            .worker_requests
            .values()
            .filter(|held| {
                held.only.is_none_or(|only| only == client)
                    && held.session().is_some_and(|held_session| {
                        attached.contains(held_session)
                            && session.is_none_or(|session| held_session == session)
                    })
            })
            .collect();
        held.sort_by_key(|held| held.at_ms);
        let requests = held.into_iter().filter_map(Held::listed).collect();
        let result = json!(AcpPendingResult { requests });
        self.send_client(client, super::result_frame(id, result));
    }

    pub(super) fn flush_parked(&mut self, session_id: &str, client: ClientId) {
        let mut entry = self.sessions.get_mut(session_id);
        if let Some(entry) = entry.as_deref_mut() {
            (entry.headless, entry.owed) = (false, Vec::new());
        }
        let mut lines = Vec::new();
        for frame in self.parked.remove(session_id).unwrap_or_default() {
            let reads = |entry: &mut super::SessionEntry| super::readers(entry, &frame);
            let opted = entry.as_deref_mut().map(reads);
            let bare =
                super::without_turn(&frame).filter(|_| !opted.is_some_and(|r| r.contains(&client)));
            lines.push(bare.unwrap_or(frame).to_string());
        }
        for line in lines {
            self.send_client(client, line);
        }
        let mut held: Vec<&mut Held> = self
            .worker_requests
            .values_mut()
            .filter(|held| {
                held.session() == Some(session_id) && !held.shown() && held.only.is_none()
            })
            .collect();
        held.sort_by_key(|held| held.at_ms);
        let lines: Vec<String> = held
            .into_iter()
            .filter_map(|held| held.sent.insert(client).then(|| held.frame.to_string()))
            .collect();
        for line in lines {
            self.send_client(client, line);
        }
    }
}
