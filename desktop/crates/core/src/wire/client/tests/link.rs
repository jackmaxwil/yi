//! The client over a link with no socket in it: two channels, a peer thread, and a `close`.

use std::io::{self, BufRead, BufReader, Cursor, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Check, Rig};
use crate::reduce::state::Link as State;
use crate::reduce::step::tests::rows;
use crate::wire::client::{LONGEST, Link, SILENT, START_AFTER, Stream, start_gap};
use crate::wire::event::Down;
use crate::wire::request::Request;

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

/// Another machine's link: each opening's time is kept, and a refused one opens nothing.
struct Far {
    peer: fn(BufReader<Pipe>, Sink),
    opened: Arc<Mutex<Vec<Instant>>>,
}

impl Link for Far {
    fn open(&mut self) -> Result<Stream, Down> {
        let gone = |_| Down::Closed("the test ended".to_owned());
        self.opened.lock().map_err(gone)?.push(Instant::now());
        Memory(self.peer).open()
    }

    fn far(&self) -> Option<String> {
        Some("studio".to_owned())
    }
}

fn opened(times: &Mutex<Vec<Instant>>) -> Vec<Instant> {
    times.lock().map(|times| times.clone()).unwrap_or_default()
}

/// Takes the client in, then hangs up: a relay whose host is away.
fn refuses(from: BufReader<Pipe>, mut to: Sink) {
    let Some((_, hello)) = rows("lists.jsonl")
        .ok()
        .and_then(|rows| rows.into_iter().nth(1))
    else {
        return;
    };
    let mut lines = from.lines();
    if let Some(Ok(line)) = lines.next() {
        let asked: Value = serde_json::from_str(&line).unwrap_or_default();
        let mut answer = hello;
        answer["id"] = asked["id"].clone();
        writeln!(to, "{answer}").ok();
    }
}

/// Gives `say` each line with the answer that fits it, which it may write.
fn hears(from: BufReader<Pipe>, say: impl Fn(&str, &Value)) {
    let Some((_, hello)) = rows("lists.jsonl")
        .ok()
        .and_then(|rows| rows.into_iter().nth(1))
    else {
        return;
    };
    for line in from.lines().map_while(Result::ok) {
        let asked: Value = serde_json::from_str(&line).unwrap_or_default();
        let mut answer = hello.clone();
        answer["id"] = asked["id"].clone();
        say(&line, &answer);
    }
}

/// Answers `initialize` and then nothing, as a link whose path went away does.
fn dead(from: BufReader<Pipe>, to: Sink) {
    let to = std::cell::RefCell::new(to);
    hears(from, |line, answer| {
        if line.contains("initialize") {
            writeln!(to.borrow_mut(), "{answer}").ok();
        }
    });
}

#[test]
fn a_relay_that_accepts_and_refuses_is_dialed_less_and_less_often() -> Check {
    let times = Arc::default();
    let link = Far {
        peer: refuses,
        opened: Arc::clone(&times),
    };
    let mut rig = Rig::over(Box::new(link), None, None, CLIENT)?;
    rig.until("five tries", |_| opened(&times).len() >= 5)?;
    let times = opened(&times);
    let gap = match times.as_slice() {
        [_, _, _, fourth, fifth, ..] => fifth.duration_since(*fourth),
        _ => return Err("fewer than five tries".into()),
    };
    assert!(
        gap >= Duration::from_millis(800),
        "the fifth try came {gap:?} after the fourth: a greeting alone resets the wait"
    );
    rig.finish()
}

#[test]
fn a_far_link_that_answers_nothing_is_dialed_again() -> Check {
    let times = Arc::default();
    let link = Far {
        peer: dead,
        opened: Arc::clone(&times),
    };
    let every = Some(Duration::from_millis(20));
    let mut rig = Rig::over(Box::new(link), every, None, CLIENT)?;
    rig.until("a second try", |_| opened(&times).len() >= 2)?;
    rig.finish()
}

/// Answers `initialize`, and the first list with a line nobody asked for, a moment after the
/// client began to wait; then nothing.
fn fades(from: BufReader<Pipe>, to: Sink) {
    let (to, said) = (std::cell::RefCell::new(to), std::cell::Cell::new(false));
    hears(from, |line, answer| {
        if line.contains("initialize") {
            writeln!(to.borrow_mut(), "{answer}").ok();
        } else if !said.replace(true) {
            std::thread::sleep(SILENT / 5);
            writeln!(to.borrow_mut(), "not a frame").ok();
        }
    });
}

/// Dies with a request never watched because something was heard while the client waited for it.
#[test]
fn a_request_after_a_quiet_wait_is_watched_too() -> Check {
    let times = Arc::default();
    let link = Far {
        peer: fades,
        opened: Arc::clone(&times),
    };
    let every = Some(Duration::from_millis(700));
    let mut rig = Rig::over(Box::new(link), every, None, CLIENT)?;
    rig.until("the unasked line", |model| model.wire.dropped > 0)?;
    rig.client()?
        .send(Request::call(900, "session/list", json!({})))?;
    rig.until("a second try", |_| opened(&times).len() >= 2)?;
    rig.finish()
}

/// Answers all but a large request at once, and that one late: it is still on its way.
fn slow(from: BufReader<Pipe>, to: Sink) {
    let to = std::cell::RefCell::new(to);
    hears(from, |line, answer| {
        if line.len() > 100_000 {
            std::thread::sleep(SILENT * 2);
        }
        writeln!(to.borrow_mut(), "{answer}").ok();
    });
}

/// Dies with a large prompt cut off on a slow link, sent again, and cut off again for ever.
#[test]
fn a_large_request_has_the_time_its_upload_takes() -> Check {
    let times = Arc::default();
    let link = Far {
        peer: slow,
        opened: Arc::clone(&times),
    };
    let every = Some(Duration::from_millis(20));
    let mut rig = Rig::over(Box::new(link), every, None, CLIENT)?;
    rig.until("the link is up", |model| {
        matches!(model.wire.link, State::Up { .. })
    })?;
    let large = json!({"text": "x".repeat(640_000)});
    let (up, answer) = (Instant::now(), SILENT * 3);
    rig.client()?
        .send(Request::call(900, "session/prompt", large))?;
    rig.until("the answer's time", |_| up.elapsed() >= answer)?;
    assert_eq!(opened(&times).len(), 1, "the upload was cut off");
    rig.finish()
}

#[test]
fn a_rested_client_holds_no_connection_until_it_is_woken() -> Check {
    let times = Arc::default();
    let link = Far {
        peer: lister,
        opened: Arc::clone(&times),
    };
    let every = Some(Duration::from_millis(20));
    let mut rig = Rig::over(Box::new(link), every, None, CLIENT)?;
    rig.until("the list arrives", |model| model.wire.threads.len() == 6)?;
    let since = |model: &crate::model::Model| match &model.wire.link {
        State::Up { since, .. } => Some(*since),
        _ => None,
    };
    let first = since(&rig.model).ok_or("the link is not up")?;
    rig.client()?.wake();
    rig.client()?.rest();
    rig.client()?.wake();
    rig.until("the link is back", |model| {
        since(model).is_some_and(|at| at != first)
    })?;
    assert_eq!(opened(&times).len(), 2, "only the wake after a rest dials");
    rig.finish()
}

#[test]
fn a_server_that_does_not_come_up_is_started_less_and_less_often() {
    let mut gap = start_gap(None);
    assert_eq!(gap, START_AFTER);
    for _ in 0..5 {
        gap = start_gap(Some((gap, gap)));
    }
    assert_eq!(gap, LONGEST, "the wait did not grow to a minute");
    let stayed = gap.saturating_mul(2);
    assert_eq!(start_gap(Some((stayed, gap))), START_AFTER);
}
