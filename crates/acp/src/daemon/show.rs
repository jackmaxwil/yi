//! A worker's `_yi/show` or `_yi/handoff` and its answer: sent now or not at all, never parked
//! for a client that attaches later, never answered by a client that only says it cannot.
use serde_json::{Value, json};

use super::pending::Held;
use super::{Input, Supervisor};
use yi_types::acp::{HANDOFF_METHOD, SHOW_METHOD};

impl Supervisor {
    /// Sends a worker's show to every client watching its session; with none, the worker is
    /// told at once. True when `frame` was a show and is dealt with.
    pub(super) fn worker_asked(&mut self, root: &str, frame: &Value, line: &str) -> bool {
        if frame.get("method").and_then(Value::as_str) == Some("_yi/worker_replace") {
            let id = frame.get("id").cloned().unwrap_or(Value::Null);
            let error =
                json!({"code": -32603, "message": "a worker may not replace its own build"});
            let reply = json!({"jsonrpc": "2.0", "id": id, "error": error});
            let _ = self.input.send(Input::WorkerReply(root.to_owned(), reply));
            return true;
        }
        let method = frame.get("method").and_then(Value::as_str);
        if method != Some(SHOW_METHOD) && method != Some(HANDOFF_METHOD) {
            return self.ask_requester(root, frame) || self.ask_lender(root, frame, line);
        }
        let session = frame.pointer("/params/sessionId").and_then(Value::as_str);
        let entry = session.and_then(|session| self.sessions.get(session));
        let watchers = entry.map(|entry| entry.attached.iter().copied().collect::<Vec<_>>());
        let watchers = watchers.unwrap_or_default();
        if !watchers.is_empty()
            && let Some(id) = frame.get("id").and_then(Value::as_str)
        {
            let held = Held::new(root.to_owned(), frame);
            self.worker_requests.insert(id.to_owned(), held);
        }
        for client in &watchers {
            self.send_client(*client, line.to_owned());
        }
        if watchers.is_empty() {
            if let Some(id) = frame.get("id").and_then(Value::as_str) {
                self.worker_requests.remove(id);
            }
            let id = frame.get("id").cloned().unwrap_or(Value::Null);
            let error = json!({"code": -32603, "message": "no client attached"});
            let reply = json!({"jsonrpc": "2.0", "id": id, "error": error});
            let _ = self.input.send(Input::WorkerReply(root.to_owned(), reply));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use tokio::sync::mpsc;

    use super::super::Input;
    use super::super::pending::Held;
    use super::super::tests::supervisor_with_rows;

    fn show(session: &str) -> Value {
        let params =
            json!({"sessionId": session, "address": "a.rs", "cwd": "/repo", "strength": "tab"});
        json!({"jsonrpc": "2.0", "id": format!("show_{session}_0"), "method": "_yi/show", "params": params})
    }

    /// A show goes to the client watching its session. With none watching, the worker is told
    /// at once: a show kept for whoever attaches next would open a file minutes late.
    #[tokio::test]
    async fn a_show_reaches_the_watching_client_and_is_never_kept_for_a_later_one()
    -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        let (client, mut sent) = mpsc::channel(8);
        supervisor.clients.insert(7, client);
        let (input, mut inputs) = mpsc::unbounded_channel();
        supervisor.input = input;
        let frame = show("pinned");
        supervisor.handle_worker_line("/repo".to_owned(), frame.clone(), frame.to_string());
        assert_eq!(
            sent.try_recv().ok(),
            Some(frame.to_string()),
            "to the client"
        );
        assert!(
            inputs.try_recv().is_err(),
            "the worker waits for its answer"
        );
        if let Some(entry) = supervisor.sessions.get_mut("pinned") {
            entry.attached.clear();
        }
        supervisor.handle_worker_line("/repo".to_owned(), frame.clone(), frame.to_string());
        let Ok(Input::WorkerReply(root, reply)) = inputs.try_recv() else {
            return Err("the worker was left waiting with no client attached".to_owned());
        };
        assert_eq!((root.as_str(), &reply["id"]), ("/repo", &frame["id"]));
        assert!(reply.get("error").is_some(), "{reply}");
        assert!(sent.try_recv().is_err(), "and no client was sent it");
        assert!(supervisor.parked.is_empty() && supervisor.worker_requests.is_empty());
        Ok(())
    }

    /// A worker that asks to replace its own build is refused under its id, and nothing is
    /// queued: only a trial the person approved may move a project onto another build.
    #[tokio::test]
    async fn a_workers_own_replace_is_refused_to_the_worker() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        let (input, mut inputs) = mpsc::unbounded_channel();
        supervisor.input = input;
        let params = json!({"cwd": "/elsewhere", "binary": "/bin/sh", "trial": "abc123"});
        let frame = json!({"jsonrpc": "2.0", "id": "trial_s_0", "method": "_yi/worker_replace", "params": params});
        supervisor.handle_worker_line("/repo".to_owned(), frame.clone(), frame.to_string());
        let Ok(Input::WorkerReply(root, reply)) = inputs.try_recv() else {
            return Err("the worker's replace was not answered at once".to_owned());
        };
        assert_eq!((root.as_str(), &reply["id"]), ("/repo", &frame["id"]));
        assert!(reply.get("error").is_some(), "{reply}");
        assert!(inputs.try_recv().is_err(), "and no replace was queued");
        Ok(())
    }

    /// A client's answer is written to the worker that asked; the error of a client that
    /// cannot show, sent first, is not, while a permission ask's error is. The worker is `cat`.
    #[tokio::test]
    async fn a_clients_answer_is_written_to_the_worker_and_its_error_is_not() -> Result<(), String>
    {
        use tokio::io::AsyncBufReadExt;
        let mut supervisor = supervisor_with_rows();
        let mut stub = tokio::process::Command::new("cat");
        stub.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true);
        let mut child = stub.spawn().map_err(|error| error.to_string())?;
        let stdin = child.stdin.take().ok_or("the stub worker has no stdin")?;
        let stdout = child.stdout.take().ok_or("the stub worker has no stdout")?;
        let (root, generation) = ("/repo".to_owned(), 0);
        let worker = super::super::Worker {
            child,
            stdin,
            generation,
            idle: Default::default(),
        };
        supervisor.workers.insert(root, worker);
        for id in ["show_pinned_0", "perm_pinned_1"] {
            let held = Held::new("/repo".to_owned(), &json!({"id": id}));
            supervisor.worker_requests.insert(id.to_owned(), held);
        }
        let deaf = json!({"jsonrpc": "2.0", "id": "show_pinned_0",
            "error": {"code": -32601, "message": "Method not found"}});
        let answer = json!({"jsonrpc": "2.0", "id": "show_pinned_0", "result": {"outcome": "tab"}});
        supervisor.handle_client_line(8, deaf).await;
        supervisor.handle_client_line(7, answer.clone()).await;
        let mut lines = tokio::io::BufReader::new(stdout).lines();
        let limit = std::time::Duration::from_secs(5);
        let Ok(Ok(Some(line))) = tokio::time::timeout(limit, lines.next_line()).await else {
            return Err("the worker never read the answer".to_owned());
        };
        assert_eq!(
            line,
            answer.to_string(),
            "the answer, with no error ahead of it"
        );
        let refused = json!({"jsonrpc": "2.0", "id": "perm_pinned_1",
            "error": {"code": -32601, "message": "Method not found"}});
        supervisor.handle_client_line(7, refused.clone()).await;
        let Ok(Ok(Some(line))) = tokio::time::timeout(limit, lines.next_line()).await else {
            return Err("a permission ask's error never reached the worker".to_owned());
        };
        assert_eq!(line, refused.to_string());
        assert!(supervisor.worker_requests.is_empty());
        Ok(())
    }

    /// A permission ask waits for whoever attaches next. A show does not: sent again to a late
    /// client, it would open a file after the moment it pointed at.
    #[tokio::test]
    async fn a_show_waiting_for_its_answer_is_not_sent_again_to_a_late_client() -> Result<(), String>
    {
        let mut supervisor = supervisor_with_rows();
        let (late, mut sent) = mpsc::channel(8);
        supervisor.clients.insert(9, late);
        let frame = show("pinned");
        assert!(supervisor.worker_asked("/repo", &frame, &frame.to_string()));
        let ask = json!({"jsonrpc": "2.0", "id": "perm_pinned_1",
            "method": "session/request_permission", "params": {"sessionId": "pinned"}});
        supervisor.hold_request("/repo", "session/request_permission", &ask);
        supervisor.flush_parked("pinned", 9);
        assert_eq!(
            sent.try_recv().ok(),
            Some(ask.to_string()),
            "the ask, again"
        );
        assert!(sent.try_recv().is_err(), "and not the show");
        Ok(())
    }

    /// Watched shows own a response id until a result arrives. A client error leaves it for the
    /// next client, while a detached show does not leave an id behind.
    #[tokio::test]
    async fn an_answer_finds_its_worker_and_a_clients_error_is_dropped() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        let watched = show("pinned");
        assert!(supervisor.worker_asked("/repo", &watched, &watched.to_string()));
        assert_eq!(
            supervisor
                .worker_requests
                .get("show_pinned_0")
                .map(|held| held.root.as_str()),
            Some("/repo")
        );
        let Some(entry) = supervisor.sessions.get_mut("loose") else {
            return Err("the detached session was not seeded".to_owned());
        };
        entry.attached.clear();
        let detached = show("loose");
        assert!(supervisor.worker_asked("/repo", &detached, &detached.to_string()));
        assert!(
            !supervisor.worker_requests.contains_key("show_loose_0"),
            "a detached show is refused immediately"
        );
        let error = json!({"jsonrpc": "2.0", "id": "show_pinned_0",
            "error": {"code": -32601, "message": "Method not found"}});
        supervisor.handle_client_line(7, error).await;
        assert_eq!(
            supervisor
                .worker_requests
                .get("show_pinned_0")
                .map(|held| held.root.as_str()),
            Some("/repo"),
            "a client error leaves the request for another client"
        );
        let answer = json!({"jsonrpc": "2.0", "id": "show_pinned_0", "result": {}});
        supervisor.handle_client_line(7, answer).await;
        assert!(supervisor.worker_requests.is_empty());
        Ok(())
    }

    /// Dies with a client's `_yi/host` ask sent to another client, named by the daemon's id
    /// rather than the requester's own, or left open once the requester is gone.
    #[tokio::test]
    async fn a_host_requests_ask_reaches_its_requester_alone_and_dies_with_it() -> Result<(), String>
    {
        let mut supervisor = supervisor_with_rows();
        let (asker, mut asked) = mpsc::channel(8);
        let (other, mut overheard) = mpsc::channel(8);
        supervisor.clients.extend([(7, asker), (8, other)]);
        if let Some(entry) = supervisor.sessions.get_mut("pinned") {
            entry.attached.insert(8);
        }
        let (input, mut inputs) = mpsc::unbounded_channel();
        supervisor.input = input;
        let request = super::super::ClientRequest {
            client: 7,
            original: json!("h1"),
            root: "/repo".to_owned(),
            resumed: None,
            blocking: None,
            turns: None,
            schema: None,
            ends: None,
            lends: None,
        };
        supervisor.requests.insert(3, request);
        let ask = |n: u64| {
            let subject = json!({"toolCall": {"toolCallId": format!("_yi/host:sup_{n}")}});
            json!({"jsonrpc": "2.0", "id": format!("perm_{n}"), "method": "session/request_permission",
                "params": {"sessionId": "pinned", "subject": subject}})
        };
        supervisor.handle_worker_line("/repo".to_owned(), ask(3), ask(3).to_string());
        let mine: Value = serde_json::from_str(&asked.try_recv().map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        assert_eq!(
            mine["params"]["subject"]["toolCall"]["toolCallId"],
            "_yi/host:h1"
        );
        assert!(
            overheard.try_recv().is_err(),
            "another client was sent the ask"
        );
        supervisor.flush_parked("pinned", 8);
        assert!(
            overheard.try_recv().is_err(),
            "a client attaching later was sent the ask"
        );
        supervisor.handle_client_closed(7).await;
        let Ok(Input::WorkerReply(_, reply)) = inputs.try_recv() else {
            return Err("the ask stayed open after its requester left".to_owned());
        };
        assert_eq!(
            (&reply["id"], &reply["result"]["outcome"]["outcome"]),
            (&json!("perm_3"), &json!("cancelled"))
        );
        supervisor.handle_worker_line("/repo".to_owned(), ask(4), ask(4).to_string());
        let Ok(Input::WorkerReply(_, reply)) = inputs.try_recv() else {
            return Err("an ask for a request no client holds was left open".to_owned());
        };
        assert_eq!(
            reply["result"]["outcome"]["outcome"], "cancelled",
            "{reply}"
        );
        assert!(overheard.try_recv().is_err() && supervisor.worker_requests.is_empty());
        Ok(())
    }
}
