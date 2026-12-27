//! The client over a link with no socket in it: two channels, a peer thread, and a `close`.

use std::io::{self, BufRead, BufReader, Cursor, Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use serde_json::Value;

use super::{Check, Rig};
use crate::reduce::state::Link as State;
use crate::reduce::step::tests::rows;
use crate::wire::client::{Link, Stream};
use crate::wire::event::Down;

/// The name the rig's client gives in `initialize`.
const CLIENT: &str = "yd-core-test";

/// One direction of the link: chunks over a channel, an empty chunk being the end.
struct Pipe {
    from: Receiver<Vec<u8>>,
    chunk: Cursor<Vec<u8>>,
    ended: bool,
}

impl Pipe {
    fn new(from: Receiver<Vec<u8>>) -> Self {
        Self {
            from,
            chunk: Cursor::default(),
            ended: false,
        }
    }
}

impl Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let n = self.chunk.read(buf)?;
            if n > 0 || buf.is_empty() || self.ended {
                return Ok(n);
            }
            match self.from.recv() {
                Ok(next) if !next.is_empty() => self.chunk = Cursor::new(next),
                Ok(_) | Err(_) => self.ended = true,
            }
        }
    }
}

/// The other direction; dropping it ends the stream for the side reading.
struct Sink {
    to: Sender<Vec<u8>>,
    closed: Arc<AtomicBool>,
}

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let gone = io::Error::from(io::ErrorKind::BrokenPipe);
        if self.closed.load(Ordering::Relaxed) {
            return Err(gone);
        }
        // An empty chunk would read as the end.
        if !buf.is_empty() {
            self.to.send(buf.to_vec()).map_err(|_| gone)?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        self.to.send(Vec::new()).ok();
    }
}

/// A link to a peer that `peer` plays on a thread of its own, opened afresh each time.
struct Memory(fn(BufReader<Pipe>, Sink));

impl Link for Memory {
    fn open(&mut self) -> Result<Stream, Down> {
        let (to_peer, from_client) = channel();
        let (to_client, from_peer) = channel();
        let closed = Arc::new(AtomicBool::new(false));
        let (wake, shut, peer) = (to_client.clone(), Arc::clone(&closed), self.0);
        let back = Sink {
            to: to_client,
            closed: Arc::default(),
        };
        std::thread::Builder::new()
            .name("memory-peer".to_owned())
            .spawn(move || peer(BufReader::new(Pipe::new(from_client)), back))
            .map_err(|error| Down::Closed(error.to_string()))?;
        Ok(Stream {
            read: Box::new(Pipe::new(from_peer)),
            write: Box::new(Sink {
                to: to_peer,
                closed,
            }),
            close: Arc::new(move || {
                shut.store(true, Ordering::Relaxed);
                wake.send(Vec::new()).ok();
            }),
        })
    }

    fn far(&self) -> Option<String> {
        None
    }
}

/// Answers `initialize`, if it names this client and its revisions, and every `session/list`,
/// with what the recorded server answered.
fn lister(from: BufReader<Pipe>, mut to: Sink) {
    let Ok(recorded) = rows("lists.jsonl") else {
        return;
    };
    for line in from.lines().map_while(Result::ok) {
        let Ok(asked) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let params = &asked["params"];
        let hello = params["clientInfo"]["name"] == CLIENT
            && params["_meta"]["yi"]["revisions"] == serde_json::json!([1]);
        // Rows 1 and 28 of the recording answer `initialize` and `session/list`.
        let row = match asked["method"].as_str() {
            Some("initialize") if hello => 1,
            Some("session/list") => 28,
            _ => continue,
        };
        let Some((_, answer)) = recorded.get(row) else {
            return;
        };
        let mut answer = answer.clone();
        answer["id"] = asked["id"].clone();
        if writeln!(to, "{answer}").is_err() {
            return;
        }
    }
}

/// Reads what the client says and never answers.
fn silent(from: BufReader<Pipe>, _to: Sink) {
    for _ in from.lines().map_while(Result::ok) {}
}

#[test]
fn a_link_with_no_socket_carries_the_client_and_its_close_ends_the_reader() -> Check {
    let every = Some(Duration::from_millis(20));
    let mut rig = Rig::over(Box::new(Memory(lister)), every, None, CLIENT)?;
    rig.until("the polled list arrives over the link", |model| {
        model.wire.threads.len() == 6
    })?;
    // The reader is parked in `read` here: `finish` fails unless `close` wakes it in time.
    rig.finish()
}

#[test]
fn a_peer_that_never_answers_initialize_is_closed_and_reported_down() -> Check {
    let mut rig = Rig::over(Box::new(Memory(silent)), None, None, CLIENT)?;
    let late = Down::Handshake("no answer in time".to_owned());
    rig.until(
        "the handshake times out",
        |model| matches!(&model.wire.link, State::Down { why, .. } if *why == late),
    )?;
    rig.finish()
}
