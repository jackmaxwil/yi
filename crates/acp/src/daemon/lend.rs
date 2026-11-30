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
            let yi = (meta.as_object_mut()).map(|meta| meta.entry("yi").or_insert(json!({})));
            let yi = yi.map(|yi| match yi.is_null() {
                true => {
                    *yi = json!({});
                    yi
                }
                false => yi,
            });
            if let Some(yi) = yi.and_then(Value::as_object_mut) {
                yi.insert("tools".to_owned(), tools.clone());
            }
        }
        None
    }

    /// The client that holds a session's lease of tools now: its recorded lender, or one whose
    /// declaration the worker has not answered yet, while that client is attached.
    fn lease_holder(&self, session: &str) -> Option<ClientId> {
        let pending = (self.requests.values())
            .filter(|request| {
                request.lends.is_some() && request.resumed.as_deref() == Some(session)
            })
            .map(|request| request.client);
        let recorded = self.lenders.get(session).map(|(lender, _)| *lender);
        (recorded.into_iter().chain(pending)).find(|client| self.clients.contains_key(client))
    }

    /// Invariant: one lender per session at a time, so no client takes over the tool names, and
    /// the arguments meant for them, of another that is still attached.
    pub(super) fn lease_refusal(&self, client: ClientId, frame: &Value) -> Option<&'static str> {
        declared(frame)?;
        let session = frame.pointer("/params/sessionId").and_then(Value::as_str)?;
        let holder = self.lease_holder(session)?;
        (holder != client).then_some(
            "another client lends this session its tools; a session has one lender at a time, until that client detaches",
        )
    }

    /// Invariant: only the daemon tells a worker a lender left; a client's would strip the
    /// tools another client lent.
    pub(super) fn refuse_withdrawal(&self, client: ClientId, id: Option<Value>) {
        eprintln!(
            "daemon: dropped {TOOLS_WITHDRAWN_METHOD} from client {client}; only the daemon sends it"
        );
        if let Some(id) = id {
            let refused = "only the daemon withdraws a session's lent tools";
            self.send_client(client, super::error_frame(id, -32601, refused));
        }
    }

    pub(super) fn lent(&mut self, client: ClientId, session: &str, lends: Option<Value>) {
        match lends {
            Some(tools) if self.clients.contains_key(&client) => {
                self.lenders.insert(session.to_owned(), (client, tools));
            }
            // The lender left before the worker took its tools; another lend in flight replaces them.
            Some(_) if self.lease_holder(session).is_none() => self.withdraw(session),
            Some(_) => {}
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
            self.withdraw(&session);
        }
    }

    fn withdraw(&self, session: &str) {
        if let Some(entry) = self.sessions.get(session) {
            let params = json!({"sessionId": session});
            let withdrawn =
                json!({"jsonrpc": "2.0", "method": TOOLS_WITHDRAWN_METHOD, "params": params});
            let _ = (self.input).send(Input::WorkerReply(entry.root.clone(), withdrawn));
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::sync::mpsc;

    use super::super::Input;
    use super::super::tests::supervisor_with_rows;

    /// Dies with a client that left before its declaration was answered recorded as the lender:
    /// each other client's plain resume would then lend the worker tools whose calls all fail.
    #[test]
    fn a_lender_gone_before_its_answer_is_never_the_lender_and_its_tools_go() -> Result<(), String>
    {
        let mut supervisor = supervisor_with_rows();
        let (input, mut inputs) = mpsc::unbounded_channel();
        supervisor.input = input;
        supervisor.lent(9, "pinned", Some(json!([{"name": "lookup"}])));
        assert!(supervisor.lenders.is_empty(), "{:?}", supervisor.lenders);
        let withdrawn = json!({"jsonrpc": "2.0", "method": "_yi/tools_withdrawn",
            "params": {"sessionId": "pinned"}});
        match inputs.try_recv() {
            Ok(Input::WorkerReply(root, frame)) => {
                assert_eq!((root.as_str(), frame), ("/repo", withdrawn))
            }
            _ => return Err("the worker was not told its tools are withdrawn".to_owned()),
        }
        Ok(())
    }
}
