//! A client's lines in, its frames out; a `session/new` naming a key twice is answered here, since
//! the parse below keeps one copy and the worker never sees the other.

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use super::{CLIENT_QUEUE, ClientId, Input, error_frame};

pub(super) fn spawn_client(
    read: impl AsyncRead + Unpin + Send + 'static,
    mut write: impl AsyncWrite + Unpin + Send + 'static,
    client: ClientId,
    input: mpsc::UnboundedSender<Input>,
) {
    let (sink, mut outgoing) = mpsc::channel::<String>(CLIENT_QUEUE);
    // Invariant: weak, so dropping the daemon's sink still closes this client's socket.
    let refuse = sink.downgrade();
    if input.send(Input::Client(client, sink)).is_err() {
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
    });
    tokio::spawn(async move {
        let mut lines = BufReader::new(read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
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
}
