//! A client's lines in, its frames out; a `session/new` naming a key twice is answered here, since
//! the parse below keeps one copy and the worker never sees the other.

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use serde_json::json;

use super::{CLIENT_QUEUE, ClientId, Input, Supervisor};

/// Where a connection came from: this machine's socket, or a paired device through the relay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    Local,
    Peer(String),
}

impl Supervisor {
    /// A client with no record is local: the unix socket registers no name.
    pub(crate) fn origin(&self, client: ClientId) -> Origin {
        self.origins.get(&client).cloned().unwrap_or(Origin::Local)
    }

    /// Invariant: a peer registers only while `paired.json` holds its name (the CLI drops the key
    /// before `_yi/unpair`), and a line from an unregistered client is never handled.
    pub(super) fn register(
        &mut self,
        client: ClientId,
        sink: mpsc::Sender<String>,
        origin: Origin,
    ) {
        let paired = match &origin {
            Origin::Local => true,
            Origin::Peer(name) => crate::pair::paired(&self.options.home)
                .is_ok_and(|list| list.clients.contains_key(name)),
        };
        if paired {
            self.clients.insert(client, sink);
            self.origins.insert(client, origin);
        }
    }

    /// A client that cannot keep up is dropped, never queued without bound; it heals on reconnect.
    pub(crate) fn send_client(&self, client: ClientId, line: String) {
        let Some(sink) = self.clients.get(&client) else {
            return;
        };
        if let Err(mpsc::error::TrySendError::Full(_)) = sink.try_send(line) {
            let _ = self.input.send(Input::ClientClosed(client));
        }
    }
}

pub(super) fn spawn_client(
    read: impl AsyncRead + Unpin + Send + 'static,
    mut write: impl AsyncWrite + Unpin + Send + 'static,
    client: ClientId,
    origin: Origin,
    input: mpsc::UnboundedSender<Input>,
) {
    let (sink, mut outgoing) = mpsc::channel::<String>(CLIENT_QUEUE);
    // Invariant: weak, so dropping the daemon's sink still closes this client's socket.
    let refuse = sink.downgrade();
    if input.send(Input::Client(client, sink, origin)).is_err() {
        return;
    }
    tokio::spawn(async move {
        while let Some(line) = outgoing.recv().await {
            let mut payload = line.into_bytes();
            payload.push(b'\n');
            if write.write_all(&payload).await.is_err() {
                break;
            }
        }
        // Invariant: a relay tunnel closes only on shutdown, not on drop of this half.
        let _ = write.shutdown().await;
    });
    tokio::spawn(async move {
        let mut lines = BufReader::new(read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            // Incident: a relay tunnel keeps the device-to-host direction open after the daemon
            // drops the client, so a dropped peer's later lines would otherwise run as local.
            if refuse.upgrade().is_none() {
                break;
            }
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(&line) {
                Ok(value) => {
                    if value["method"] == "session/new"
                        && let Some(refused) =
                            crate::launch::refused_request("session/new", &line, &Value::Null)
                    {
                        let id = value.get("id").cloned().unwrap_or_default();
                        let answer = error_frame(id, -32602, &refused);
                        let _full_or_gone = refuse.upgrade().map(|sink| sink.try_send(answer));
                        continue;
                    }
                    if input.send(Input::ClientLine(client, value)).is_err() {
                        break;
                    }
                }
                Err(_) => continue,
            }
        }
        let _ = input.send(Input::ClientClosed(client));
    });
}

impl super::Supervisor {
    /// Incident: a far client's `session/new` named `/srv/nope-2840`; a worker was spawned with
    /// no check and ran a turn in no folder. Answers it with the folder's name; true when it did.
    pub(super) fn refuses_missing(&self, client: ClientId, id: Option<&Value>, root: &str) -> bool {
        if std::path::Path::new(root).is_dir() {
            return false;
        }
        let said = format!("{root} is not a folder on this host");
        if let Some(id) = id {
            self.send_client(client, error_frame(id.clone(), -32602, &said));
        }
        true
    }

    /// A frame with an id and no method answers a worker-originated request; the permission
    /// bridge's reply is the one that must never be dropped.
    pub(super) async fn worker_response(&mut self, client: ClientId, frame: Value) {
        let Some(request_id) = frame.get("id").and_then(Value::as_str).map(str::to_owned) else {
            return;
        };
        let shown = ["show_", "handoff_"]
            .iter()
            .any(|kind| request_id.starts_with(kind));
        let held = self.worker_requests.get(&request_id);
        let foreign = held
            .and_then(|held| held.only)
            .is_some_and(|only| only != client);
        let asked = if (frame.get("error").is_some() && shown) || foreign {
            None
        } else {
            self.worker_requests.remove(&request_id)
        };
        if let Some(held) = asked {
            self.forward_response_to_worker(&held.root, frame).await;
        }
    }
}

pub(crate) fn error_frame(id: Value, code: i64, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}).to_string()
}

pub(crate) fn result_frame(id: Value, result: Value) -> String {
    crate::update::result_envelope(id, result).to_string()
}
