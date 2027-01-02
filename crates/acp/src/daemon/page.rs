//! A host browser page for a client: each verb is stamped with who sent it, a paired device by
//! its name and any other client by its connection, and a page's frames go back to its owner.

use serde_json::{Value, json};
pub(super) use yi_types::acp_page::PAGE_VERBS as VERBS;
use yi_types::acp_page::{PAGE_CLOSE_METHOD, PAGE_METHOD};

use super::{ClientId, Origin, Supervisor, error_frame, result_frame};

pub(super) fn handles(verb: &str) -> bool {
    VERBS.contains(&verb)
        || matches!(
            verb,
            yi_types::acp_method::LSP_METHOD
                | yi_types::acp_method::LSP_CANCEL_METHOD
                | yi_types::acp_method::LSP_PERMIT_METHOD
        )
}

/// Who owns a client's pages: a paired device by its name, across its connections, and any
/// other client (this machine's socket, a Mac over ssh) by the connection itself.
fn owner(origin: Option<&Origin>, client: ClientId) -> String {
    match origin {
        Some(Origin::Peer(name)) => format!("peer:{name}"),
        Some(Origin::Local) | None => format!("client:{client}"),
    }
}

impl Supervisor {
    fn owner(&self, client: ClientId) -> String {
        owner(self.origins.get(&client), client)
    }

    /// A page verb stamped with its sender's owner name over whatever the frame said, so a
    /// page is its client's alone; none when the frame has no params to stamp.
    fn stamped(&self, client: ClientId, mut frame: Value) -> Option<Value> {
        let name = self.owner(client);
        let params = frame.get_mut("params").and_then(Value::as_object_mut)?;
        params.insert("peer".to_owned(), json!(name));
        // Every page of a client, and the wait before closing them, are the daemon's to say.
        params.remove("all");
        params.remove("graceMs");
        Some(frame)
    }

    /// A page verb on its way to the session's worker.
    pub(super) async fn page(
        &mut self,
        client: ClientId,
        id: Option<Value>,
        method: &str,
        frame: Value,
    ) {
        if method == yi_types::acp_method::LSP_PERMIT_METHOD {
            self.lsp_permit(client, id, frame);
            return;
        }
        if matches!(
            method,
            yi_types::acp_method::LSP_METHOD | yi_types::acp_method::LSP_CANCEL_METHOD
        ) {
            self.route_session_frame(client, id, method, frame).await;
            return;
        }
        match (self.stamped(client, frame), id) {
            (Some(frame), id) => self.route_session_frame(client, id, method, frame).await,
            (None, Some(id)) => {
                let why = "a page verb takes params";
                self.send_client(client, error_frame(id, -32602, why));
            }
            (None, None) => {}
        }
    }

    /// Incident: a worker ended by a swap kept its permits, and a few swaps left no language server
    /// room to start.
    pub(super) fn keep_serving_permits(&mut self) {
        let serving = self.workers.values().filter_map(|worker| worker.child.id());
        self.lsp_permits
            .keep_processes(&serving.collect::<Vec<u32>>());
    }

    fn lsp_permit(&mut self, client: ClientId, id: Option<Value>, frame: Value) {
        let Some(id) = id else { return };
        let asked: yi_types::acp_method::AcpLspPermitParams =
            crate::method::parse(crate::method::params_of(&frame));
        if asked.owner.is_empty() || asked.root.is_empty() {
            let why = "an LSP permit takes a nonempty owner and root";
            self.send_client(client, error_frame(id, -32602, why));
            return;
        }
        let result = match asked.action.as_str() {
            "acquire" => {
                let limit = asked.max_servers.unwrap_or(8);
                self.keep_serving_permits();
                match self.lsp_permits.acquire(asked.owner, asked.root, limit) {
                    Ok(()) => yi_types::acp_method::AcpLspPermitResult {
                        admitted: true,
                        retry_after_ms: None,
                        released: false,
                        extra: serde_json::Map::new(),
                    },
                    Err(busy) => yi_types::acp_method::AcpLspPermitResult {
                        admitted: false,
                        retry_after_ms: Some(busy.retry_after_ms),
                        released: false,
                        extra: serde_json::Map::new(),
                    },
                }
            }
            "release" => {
                let released = self.lsp_permits.release(&asked.owner);
                yi_types::acp_method::AcpLspPermitResult {
                    admitted: true,
                    retry_after_ms: None,
                    released,
                    extra: serde_json::Map::new(),
                }
            }
            _ => {
                let why = "an LSP permit action is acquire or release";
                self.send_client(client, error_frame(id, -32602, why));
                return;
            }
        };
        self.send_client(client, result_frame(id, crate::method::lsp_permit(result)));
    }

    /// True when `frame` is a page's notification, which goes to the client that owns the
    /// page, on each connection of it that watches the session, and to nobody else.
    pub(super) fn page_note(&self, method: &str, frame: &Value, line: &str) -> bool {
        if method != PAGE_METHOD {
            return false;
        }
        let peer = frame.pointer("/params/peer").and_then(Value::as_str);
        let session = frame.pointer("/params/sessionId").and_then(Value::as_str);
        let entry = session.and_then(|session| self.sessions.get(session));
        let (Some(peer), Some(entry)) = (peer, entry) else {
            return true;
        };
        for client in &entry.attached {
            if self.clients.contains_key(client) && self.owner(*client) == peer {
                self.send_client(*client, line.to_owned());
            }
        }
        true
    }

    /// Forgets `client`'s origin; the line that tells a worker to close its pages, after a wait
    /// for a paired device (a phone reconnects), else at once; none while it has another connection.
    fn left(&mut self, client: ClientId) -> Option<String> {
        let origin = self.origins.remove(&client);
        let name = owner(origin.as_ref(), client);
        let grace = match origin {
            Some(Origin::Peer(device)) => {
                if self
                    .origins
                    .values()
                    .any(|other| *other == Origin::Peer(device.clone()))
                {
                    return None;
                }
                // A record that will not read pairs nobody: the device's pages close at once.
                let paired = crate::pair::paired(&self.options.home)
                    .is_ok_and(|list| list.clients.contains_key(&device));
                // The wait is the worker's own: one constant says how long a page waits.
                let grace = u64::try_from(yi_runtime::page_host::GRACE.as_millis());
                paired.then_some(grace.unwrap_or(u64::MAX))
            }
            Some(Origin::Local) | None => None,
        };
        let params = json!({"peer": name, "all": true, "graceMs": grace});
        Some(json!({"jsonrpc": "2.0", "method": PAGE_CLOSE_METHOD, "params": params}).to_string())
    }

    /// A client's connection ended: every worker hears, so the client's pages close.
    pub(super) async fn page_left(&mut self, client: ClientId) {
        let Some(line) = self.left(client) else {
            return;
        };
        let roots: Vec<String> = self.workers.keys().cloned().collect();
        for root in roots {
            self.write_worker(&root, line.clone()).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc;

    use super::*;
    use crate::daemon::tests::supervisor_with_rows;

    fn open(peer: Value) -> Value {
        let params = json!({"sessionId": "pinned", "page": 1, "url": "http://127.0.0.1:1/", "peer": peer, "all": true});
        json!({"jsonrpc": "2.0", "id": 5, "method": yi_types::acp_page::PAGE_OPEN_METHOD, "params": params})
    }

    /// Dies with one client opening or driving a page as another: a paired device is stamped
    /// by its name, any other client by its own connection, whatever name the frame claimed.
    #[test]
    fn a_page_verb_is_stamped_with_its_own_sender_whatever_it_claims() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        supervisor.origins.insert(8, Origin::Local);
        supervisor
            .origins
            .insert(7, Origin::Peer("phone".to_owned()));
        for (client, owner) in [(7, "peer:phone"), (8, "client:8"), (9, "client:9")] {
            let stamped = supervisor
                .stamped(client, open(json!("peer:tablet")))
                .ok_or("a client was refused")?;
            assert_eq!(stamped["params"]["peer"], owner, "client {client}");
            assert_eq!(
                stamped["params"].get("all"),
                None,
                "a client named every page"
            );
        }
        Ok(())
    }

    /// Dies with a phone's page verb sent to its worker as the phone wrote it: unstamped, so
    /// the worker refuses every open, or still claiming every page. The worker is `cat`.
    #[tokio::test]
    async fn a_page_verb_from_a_client_reaches_its_worker_stamped() -> Result<(), String> {
        use tokio::io::AsyncBufReadExt;
        let mut supervisor = supervisor_with_rows();
        let mut stub = tokio::process::Command::new("cat");
        stub.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true);
        let mut child = stub.spawn().map_err(|error| error.to_string())?;
        let stdin = child.stdin.take().ok_or("the stub worker has no stdin")?;
        let stdout = child.stdout.take().ok_or("the stub worker has no stdout")?;
        let worker = super::super::Worker {
            child,
            stdin,
            generation: 0,
            idle: Default::default(),
        };
        supervisor.workers.insert("/repo".to_owned(), worker);
        supervisor
            .origins
            .insert(7, Origin::Peer("phone".to_owned()));
        supervisor
            .handle_client_line(7, open(json!("peer:tablet")))
            .await;
        let mut lines = tokio::io::BufReader::new(stdout).lines();
        let limit = std::time::Duration::from_secs(5);
        let Ok(Ok(Some(line))) = tokio::time::timeout(limit, lines.next_line()).await else {
            return Err("the worker never read the open".to_owned());
        };
        let sent: Value = serde_json::from_str(&line).map_err(|error| error.to_string())?;
        assert_eq!(sent["method"], yi_types::acp_page::PAGE_OPEN_METHOD);
        assert_eq!(sent["params"]["peer"], "peer:phone", "{line}");
        assert_eq!(sent["params"].get("all"), None, "{line}");
        Ok(())
    }

    #[test]
    fn lsp_permits_are_bounded_released_and_freed_with_the_worker() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        let (sink, mut heard) = mpsc::channel(8);
        supervisor.clients.insert(7, sink);
        let call = |id: u64, owner: &str, root: &str, action: &str| json!({"jsonrpc": "2.0", "id": id, "params": {"owner": owner, "root": root, "action": action, "maxServers": 1}});
        supervisor.lsp_permit(7, Some(json!(1)), call(1, "a", "/a", "acquire"));
        let first: Value = serde_json::from_str(&heard.try_recv().map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        assert_eq!(first["result"]["admitted"], true);
        supervisor.lsp_permit(7, Some(json!(2)), call(2, "b", "/b", "acquire"));
        let busy: Value = serde_json::from_str(&heard.try_recv().map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        assert_eq!(busy["result"]["admitted"], false);
        assert_eq!(busy["result"]["retryAfterMs"], 50);
        supervisor.lsp_permit(7, Some(json!(3)), call(3, "a", "/a", "release"));
        let released: Value = serde_json::from_str(&heard.try_recv().map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        assert_eq!(released["result"]["released"], true);
        supervisor.lsp_permit(7, Some(json!(4)), call(4, "b", "/b", "acquire"));
        let admitted: Value = serde_json::from_str(&heard.try_recv().map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        assert_eq!(admitted["result"]["admitted"], true);
        assert!(handles(yi_types::acp_method::LSP_PERMIT_METHOD));
        supervisor.handle_worker_closed("/b".to_owned());
        assert!(supervisor.lsp_permits.is_empty());

        // A worker a swap took away ends with no close to count, and its permit ends with it.
        let swapped = supervisor
            .lsp_permits
            .acquire("lsp:1:1".into(), "/c".into(), 1);
        assert!(swapped.is_ok());
        supervisor.lsp_permit(7, Some(json!(5)), call(5, "b", "/b", "acquire"));
        let admitted: Value = serde_json::from_str(&heard.try_recv().map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        assert_eq!(admitted["result"]["admitted"], true, "{admitted}");
        Ok(())
    }

    /// Dies with a page's frames sent to every client watching the session, or lost to a phone
    /// that reconnected: they go to each connection of the client that owns the page.
    #[test]
    fn a_pages_frames_go_to_its_owner_on_whichever_connection_it_has() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        let mut heard = Vec::new();
        let phone = || Origin::Peer("phone".to_owned());
        let tablet = Origin::Peer("tablet".to_owned());
        for (client, origin) in [(7, phone()), (8, Origin::Local), (9, tablet), (10, phone())] {
            let (sink, told) = mpsc::channel(4);
            supervisor.clients.insert(client, sink);
            supervisor.origins.insert(client, origin);
            heard.push(told);
        }
        let entry = supervisor.sessions.get_mut("pinned").ok_or("no row")?;
        entry.attached.extend([7, 8, 9]);
        let note = |peer: &str, session: &str| {
            let params =
                json!({"sessionId": session, "page": 1, "peer": peer, "seq": 1, "data": "AAAA"});
            json!({"jsonrpc": "2.0", "method": PAGE_METHOD, "params": params})
        };
        let count = |heard: &mut Vec<mpsc::Receiver<String>>| -> Vec<usize> {
            let told = heard.iter_mut();
            told.map(|told| std::iter::from_fn(|| told.try_recv().ok()).count())
                .collect()
        };
        let tell = |supervisor: &mut Supervisor, frame: Value| {
            supervisor.handle_worker_line("/repo".to_owned(), frame.clone(), frame.to_string());
        };
        for frame in [
            note("peer:phone", "pinned"),
            note("peer:phone", "nowhere"),
            note("peer:laptop", "pinned"),
            note("client:7", "pinned"),
        ] {
            tell(&mut supervisor, frame);
        }
        assert_eq!(count(&mut heard), [1, 0, 0, 0], "the phone alone, once");
        tell(&mut supervisor, note("client:8", "pinned"));
        assert_eq!(count(&mut heard), [0, 1, 0, 0], "a local client's own page");
        let entry = supervisor.sessions.get_mut("pinned").ok_or("no row")?;
        entry.attached.remove(&7);
        entry.attached.insert(10);
        tell(&mut supervisor, note("peer:phone", "pinned"));
        assert_eq!(
            count(&mut heard),
            [0, 0, 0, 1],
            "the phone's new connection"
        );
        Ok(())
    }

    /// Dies with a client's pages left open for good when it disconnects or is unpaired, or
    /// closed under a phone that still has another connection.
    #[test]
    fn a_client_that_left_has_its_pages_closed_after_a_wait_or_at_once() -> Result<(), String> {
        let home = std::env::temp_dir().join(format!("yi-page-left-{}", std::process::id()));
        std::fs::create_dir_all(home.join(".yi")).map_err(|error| error.to_string())?;
        let paired = r#"{"version":1,"clients":{"phone":{"key":"e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5","pairedMs":1796782967054}}}"#;
        std::fs::write(home.join(".yi/paired.json"), paired).map_err(|error| error.to_string())?;
        let mut supervisor = supervisor_with_rows();
        supervisor.options.home = home.clone();
        let phone = || Origin::Peer("phone".to_owned());
        let stranger = Origin::Peer("unpaired".to_owned());
        for (client, origin) in [
            (7, phone()),
            (8, Origin::Local),
            (9, stranger),
            (10, phone()),
        ] {
            supervisor.origins.insert(client, origin);
        }
        let line = |peer: &str, grace: Value| {
            let params = json!({"peer": peer, "all": true, "graceMs": grace});
            json!({"jsonrpc": "2.0", "method": PAGE_CLOSE_METHOD, "params": params}).to_string()
        };
        assert_eq!(supervisor.left(8), Some(line("client:8", Value::Null)));
        assert_eq!(supervisor.left(7), None, "the phone has another connection");
        assert_eq!(supervisor.left(10), Some(line("peer:phone", json!(60_000))));
        assert_eq!(supervisor.left(9), Some(line("peer:unpaired", Value::Null)));
        assert!(supervisor.origins.is_empty(), "{:?}", supervisor.origins);
        std::fs::remove_dir_all(home).map_err(|error| error.to_string())
    }
}
