//! `_yi/host` through the daemon: each client's blocking requests are capped and, when that
//! client goes away, released in its worker, since only the daemon can tell its clients apart.

use std::collections::HashMap;

use serde_json::{Value, json};
use yi_types::acp_method::{AcpHostParams, AcpHostReleaseParams, HOST_RELEASE_METHOD};

use super::{ClientId, ClientRequest, Supervisor, error_frame};
use crate::host::{PER_CLIENT, blocks, busy};

/// The session a frame's blocking `_yi/host` request holds a slot on; nothing for any other frame.
pub(super) fn blocking_session(frame: &Value) -> Option<String> {
    if frame.get("method").and_then(Value::as_str) != Some("_yi/host") {
        return None;
    }
    let asked: AcpHostParams = crate::method::parse(crate::method::params_of(frame));
    blocks(&asked.verb).then_some(asked.session_id)
}

impl Supervisor {
    pub(super) async fn host(&mut self, client: ClientId, id: Option<Value>, frame: Value) {
        if let Some(session) = blocking_session(&frame) {
            let held = (self.requests.values())
                .filter(|held| held.client == client && held.blocking.as_ref() == Some(&session))
                .count();
            if held >= PER_CLIENT {
                let frees = ", or when this client disconnects, or on session/cancel, session/close or session/delete";
                let (code, message) = busy(held, "per-client", PER_CLIENT, frees);
                if let Some(id) = id {
                    self.send_client(client, error_frame(id, code, &message));
                }
                return;
            }
        }
        self.route_session_frame(client, id, "_yi/host", frame)
            .await;
    }

    /// A gone client's blocking requests, dropped in their workers so each frees its hold now.
    pub(super) async fn release_host(&mut self, gone: Vec<(u64, ClientRequest)>) {
        let mut by_root: HashMap<String, Vec<Value>> = HashMap::new();
        for (id, request) in gone.into_iter().filter(|(_, held)| held.blocking.is_some()) {
            let ids = by_root.entry(request.root).or_default();
            ids.push(json!(format!("sup_{id}")));
        }
        for (root, request_ids) in by_root {
            let params = AcpHostReleaseParams {
                request_ids,
                extra: serde_json::Map::new(),
            };
            let frame = json!({"jsonrpc": "2.0", "method": HOST_RELEASE_METHOD, "params": params});
            if !self.write_worker(&root, frame.to_string()).await {
                self.handle_worker_closed(root);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::Stdio;

    use serde_json::{Value, json};
    use tokio::sync::mpsc;

    use super::super::tests::supervisor_with_rows;
    use super::super::{Supervisor, Worker};
    use crate::host::PER_CLIENT;

    fn host(
        supervisor: &mut Supervisor,
        client: u64,
        id: &str,
        verb: &str,
    ) -> impl Future<Output = ()> {
        let frame = json!({"jsonrpc": "2.0", "id": id, "method": "_yi/host",
            "params": {"sessionId": "pinned", "verb": verb, "payload": {"timeout_ms": 60_000}}});
        supervisor.handle_client_line(client, frame)
    }

    /// Dies with one client's parked waits, requests or receives refusing another client or a verb
    /// that answers at once, the cap off by one or missing, or a gone client's left to run out.
    #[tokio::test]
    async fn waits_are_capped_per_client_and_released_when_it_goes() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("yi-host-cap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let told = dir.join("worker-stdin");
        let mut stub = tokio::process::Command::new("sh");
        stub.args(["-c", &format!("cat > '{}'", told.display())]);
        stub.stdin(Stdio::piped()).kill_on_drop(true);
        let mut child = stub.spawn().map_err(|error| error.to_string())?;
        let stdin = child.stdin.take().ok_or("the stub worker has no stdin")?;
        let mut supervisor = supervisor_with_rows();
        let worker = Worker {
            child,
            stdin,
            generation: 0,
            idle: Default::default(),
        };
        supervisor.workers.insert("/repo".to_owned(), worker);
        let (first, mut first_rx) = mpsc::channel(64);
        let (second, mut second_rx) = mpsc::channel(64);
        supervisor.clients.insert(1, first);
        supervisor.clients.insert(2, second);
        let blocking = ["rlm.wait", "agent_message.request", "rlm.receive"];
        for n in 0..PER_CLIENT {
            let verb = blocking
                .get(n % blocking.len())
                .copied()
                .unwrap_or("rlm.wait");
            host(&mut supervisor, 1, &format!("w{n}"), verb).await;
        }
        assert!(
            first_rx.try_recv().is_err(),
            "a wait under the cap was refused"
        );
        host(&mut supervisor, 1, "over", "rlm.receive").await;
        let refused = first_rx.try_recv().map_err(|error| error.to_string())?;
        let want = format!(
            "busy: {PER_CLIENT} blocking requests (rlm.wait, agent_message.request, rlm.receive) are open, at the per-client cap of {PER_CLIENT};"
        );
        assert!(
            refused.contains("\"over\"") && refused.contains(&want),
            "{refused}"
        );
        host(&mut supervisor, 1, "status", "rlm.status").await;
        host(&mut supervisor, 2, "theirs", "rlm.wait").await;
        assert!(
            first_rx.try_recv().is_err() && second_rx.try_recv().is_err(),
            "refused past its own cap"
        );
        supervisor.handle_client_closed(1).await;
        let mut worker = supervisor
            .workers
            .remove("/repo")
            .ok_or("the worker went")?;
        drop(worker.stdin);
        worker
            .child
            .wait()
            .await
            .map_err(|error| error.to_string())?;
        let text = std::fs::read_to_string(&told).map_err(|error| error.to_string())?;
        let frames: Vec<Value> = text
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        let released: Vec<&Value> = frames
            .iter()
            .filter(|f| f["method"] == "_yi/host_release")
            .collect();
        let [release] = released.as_slice() else {
            return Err(format!("one release, not {released:?}"));
        };
        let waits: Vec<&Value> = frames
            .iter()
            .filter(|f| blocking.iter().any(|verb| f["params"]["verb"] == *verb))
            .collect();
        let ids: Vec<Value> = waits
            .iter()
            .take(PER_CLIENT)
            .map(|f| f["id"].clone())
            .collect();
        assert_eq!(release["params"]["requestIds"], json!(ids), "{release}");
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
