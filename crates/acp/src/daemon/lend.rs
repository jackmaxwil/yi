//! Tools a client lends a session through the daemon belong to that client's attachment: only
//! it is asked a `_yi/tool_call`, and its leaving takes the tools back from the worker.

use serde_json::{Value, json};
use yi_types::acp::{TOOL_CALL_METHOD, TOOLS_WITHDRAWN_METHOD};

use super::pending::Held;
use super::{ClientId, Input, Supervisor};

fn declared(frame: &Value) -> Option<&Value> {
    let tools = frame.pointer("/params/_meta/yi/tools")?;
    (!tools.is_null() && tools.as_array().is_none_or(|tools| !tools.is_empty())).then_some(tools)
}

impl Supervisor {
    /// Invariant: the worker takes a bare resume as the lender taking its tools back, so one from
    /// another client is sent on carrying the lender's tools.
    pub(super) fn lend_through(&self, client: ClientId, frame: &mut Value) -> Option<Value> {
        let method = frame.get("method").and_then(Value::as_str);
        if !matches!(method, Some("session/new" | "session/resume")) {
            return None;
        }
        if let Some(tools) = declared(frame) {
            return Some(tools.clone());
        }
        let session = frame.pointer("/params/sessionId").and_then(Value::as_str);
        let lender = session.and_then(|session| self.lenders.get(session));
        if let Some((_, tools)) = lender.filter(|(lender, _)| *lender != client)
            && let Some(params) = frame.get_mut("params").and_then(Value::as_object_mut)
        {
            let meta = params.entry("_meta").or_insert_with(|| json!({}));
            if !meta.is_object() {
                *meta = json!({});
            }
            let yi = meta
                .as_object_mut()
                .map(|meta| meta.entry("yi").or_insert(json!({})));
            if let Some(yi) = yi.and_then(Value::as_object_mut) {
                yi.insert("tools".to_owned(), tools.clone());
            }
        }
        None
    }

    pub(super) fn lent(&mut self, client: ClientId, session: &str, lends: Option<Value>) {
        match lends {
            Some(tools) => {
                self.lenders.insert(session.to_owned(), (client, tools));
            }
            None if self
                .lenders
                .get(session)
                .is_some_and(|(lender, _)| *lender == client) =>
            {
                self.lenders.remove(session);
            }
            None => {}
        }
    }

    /// True when `frame` was a call of a lent tool, sent to its lender alone.
    pub(super) fn ask_lender(&mut self, root: &str, frame: &Value, line: &str) -> bool {
        if frame.get("method").and_then(Value::as_str) != Some(TOOL_CALL_METHOD) {
            return false;
        }
        let session = frame.pointer("/params/sessionId").and_then(Value::as_str);
        let lender = (session.and_then(|session| self.lenders.get(session)))
            .map(|(lender, _)| *lender)
            .filter(|lender| self.clients.contains_key(lender));
        let id = frame.get("id").and_then(Value::as_str);
        match (lender, id) {
            (Some(lender), Some(id)) => {
                let mut held = Held::new(root.to_owned(), frame);
                held.only = Some(lender);
                self.worker_requests.insert(id.to_owned(), held);
                self.send_client(lender, line.to_owned());
            }
            _ => self.fail_call(
                root,
                frame,
                "the client that lent it is not attached, so the call did not reach it",
            ),
        }
        true
    }

    fn fail_call(&self, root: &str, frame: &Value, why: &str) {
        let id = frame.get("id").cloned().unwrap_or(Value::Null);
        let error = json!({"code": -32603, "message": why});
        let reply = json!({"jsonrpc": "2.0", "id": id, "error": error});
        let _ = self.input.send(Input::WorkerReply(root.to_owned(), reply));
    }

    pub(super) fn lender_left(&mut self, client: ClientId) {
        let open: Vec<String> = (self.worker_requests.iter())
            .filter(|(_, held)| held.only == Some(client))
            .map(|(id, _)| id.clone())
            .collect();
        for id in open {
            if let Some(held) = self.worker_requests.remove(&id) {
                let why =
                    "the client that lent it detached before answering; it may or may not have run";
                self.fail_call(&held.root, &json!({"id": id}), why);
            }
        }
        let gone: Vec<String> = (self.lenders.iter())
            .filter(|(_, (lender, _))| *lender == client)
            .map(|(session, _)| session.clone())
            .collect();
        for session in gone {
            self.lenders.remove(&session);
            if let Some(entry) = self.sessions.get(&session) {
                let params = json!({"sessionId": session});
                let withdrawn =
                    json!({"jsonrpc": "2.0", "method": TOOLS_WITHDRAWN_METHOD, "params": params});
                let _ = (self.input).send(Input::WorkerReply(entry.root.clone(), withdrawn));
            }
        }
    }
}
