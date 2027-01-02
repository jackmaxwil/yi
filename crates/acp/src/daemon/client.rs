//! A client's lines in, its frames out; a `session/new` naming a key twice is answered here, since
//! the parse below keeps one copy and the worker never sees the other.

use serde_json::Value;
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
};
use tokio::sync::mpsc;

use serde_json::json;

use crate::method::params_of;
use yi_types::acp_app::LINE_MAX;
use yi_types::acp_method::AcpSessionParams;

use super::{CLIENT_QUEUE, ClientId, Input, Supervisor};

/// How much of a refused message is kept, to read its id from.
const HEAD: usize = 4096;

/// Incident: a connection closed over a line past `cap` bytes was made again with the same line,
/// for good; its rest is read and dropped, and its head is the error.
async fn capped_line(
    read: &mut (impl AsyncBufRead + Unpin),
    cap: usize,
) -> std::io::Result<Result<String, String>> {
    let mut line = Vec::new();
    let limit = u64::try_from(cap).unwrap_or(u64::MAX);
    let taken = (&mut *read)
        .take(limit)
        .read_until(b'\n', &mut line)
        .await?;
    if taken < cap || line.ends_with(b"\n") {
        return String::from_utf8(line)
            .map(Ok)
            .map_err(std::io::Error::other);
    }
    line.truncate(HEAD);
    line.shrink_to_fit();
    loop {
        let buffered = read.fill_buf().await?;
        let end = buffered.iter().position(|byte| *byte == b'\n');
        let (over, used) = (
            end.is_some() || buffered.is_empty(),
            end.map_or(buffered.len(), |at| at.saturating_add(1)),
        );
        read.consume(used);
        if over {
            return Ok(Err(String::from_utf8_lossy(&line).into_owned()));
        }
    }
}

/// The id a message names before its params, as every client here writes it; null for another.
fn id_in(head: &str) -> Value {
    let before = head.split_once("\"params\"").map(|(before, _)| before);
    let whole = before.map(|before| format!("{}}}", before.trim_end().trim_end_matches(',')));
    let frame = whole.and_then(|whole| serde_json::from_str::<Value>(&whole).ok());
    frame
        .and_then(|mut frame| Some(frame.get_mut("id")?.take()))
        .unwrap_or_default()
}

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

    /// The client shows the session nowhere: nothing of it is sent there until it resumes it. A
    /// session unknown here is not sent either, so it is answered the same, and no worker is asked.
    pub(super) fn detach(&mut self, client: ClientId, id: Option<Value>, frame: &Value) {
        let asked: AcpSessionParams = crate::method::parse(params_of(frame));
        self.let_go(client, Some(&asked.session_id));
        self.drop_unconfirmed();
        if let Some(id) = id {
            self.send_client(client, result_frame(id, crate::method::empty()));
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
        let mut read = BufReader::new(read);
        loop {
            let line = match capped_line(&mut read, LINE_MAX).await {
                Ok(Ok(line)) if !line.is_empty() => line,
                Ok(Ok(_)) => break,
                Ok(Err(head)) => {
                    let why = format!("a message passed {LINE_MAX} bytes and was not taken");
                    let answer = error_frame(id_in(&head), -32600, &why);
                    let _full_or_gone = refuse.upgrade().map(|sink| sink.try_send(answer));
                    continue;
                }
                Err(error) => {
                    let answer = error_frame(Value::Null, -32600, &error.to_string());
                    let _full_or_gone = refuse.upgrade().map(|sink| sink.try_send(answer));
                    break;
                }
            };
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with a message past the cap filling the daemon's memory or closing its connection, which
    /// its client then made again with that same message; or with one of exactly the cap refused.
    #[tokio::test]
    async fn a_message_passes_at_the_cap_and_one_past_it_is_refused_on_a_link_that_stays()
    -> Result<(), Box<dyn std::error::Error>> {
        let (mut near, far) = tokio::io::duplex(64 * 1024);
        let (read, write) = tokio::io::split(far);
        let (input, mut heard) = mpsc::unbounded_channel();
        spawn_client(read, write, 1, Origin::Local, input);
        let Some(Input::Client(_, _sink, _)) = heard.recv().await else {
            return Err("no client registered".into());
        };
        let message = json!({"jsonrpc": "2.0", "method": "x"}).to_string();
        let padded = format!("{message}{}\n", " ".repeat(LINE_MAX - 1 - message.len()));
        near.write_all(padded.as_bytes()).await?;
        assert!(matches!(
            heard.recv().await,
            Some(Input::ClientLine(1, frame)) if frame["method"] == "x"
        ));
        // One byte past the cap, and the cap falls inside a character.
        let head = r#"{"jsonrpc":"2.0","id":"t7","method":"session/prompt","params":{"text":""#;
        let past = format!("{head}{}\n", "é".repeat(LINE_MAX.div_ceil(2)));
        near.write_all(past.as_bytes()).await?;
        near.write_all(format!("{message}\n").as_bytes()).await?;
        assert!(matches!(heard.recv().await, Some(Input::ClientLine(1, _))));
        let mut said = String::new();
        BufReader::new(near).read_line(&mut said).await?;
        let said: Value = serde_json::from_str(&said)?;
        assert_eq!(said["id"], "t7", "{said}");
        let why = said["error"]["message"].as_str().unwrap_or_default();
        assert!(why.contains("a message passed 33554432 bytes"), "{said}");
        Ok(())
    }

    /// Dies with every session a client ever opened still sent to it; with a detach starting a
    /// worker, or refused for a session unknown here, which the client would ask for again.
    #[tokio::test]
    async fn a_session_a_client_let_go_of_is_sent_to_it_no_more() -> Result<(), String> {
        use super::super::{SessionEntry, tests::supervisor_with_rows};
        let mut supervisor = supervisor_with_rows();
        let (sink, mut seen) = mpsc::channel(64);
        supervisor.clients.insert(7, sink);
        for n in 0..20 {
            let entry = SessionEntry::new("/repo".to_owned(), Some(7));
            supervisor.sessions.insert(format!("t{n}"), entry);
        }
        let ids = (0..19)
            .map(|n| format!("t{n}"))
            .chain(["nowhere".to_owned()]);
        for id in ids.chain(["pinned".to_owned(), "loose".to_owned()]) {
            let ask = json!({"jsonrpc": "2.0", "id": id, "method": "_yi/detach",
                "params": {"sessionId": id}});
            supervisor.handle_client_line(7, ask).await;
            let said = seen.try_recv().map_err(|error| error.to_string())?;
            assert_eq!(said, result_frame(json!(id), json!({})));
        }
        let shown = supervisor
            .sessions
            .iter()
            .filter(|(_, entry)| entry.attached.contains(&7));
        assert_eq!(
            shown.map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
            ["t19"]
        );
        assert!(supervisor.workers.is_empty(), "a detach started a worker");
        assert!(!supervisor.sessions.contains_key("nowhere"));
        Ok(())
    }
}
