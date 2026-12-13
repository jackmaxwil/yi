//! Calls sources make on the client's connection: each answer reaches the one call that waits on
//! it, a call given up drops its late answer, and a lost link fails every call still waiting.

use std::io::{BufRead, BufReader, Lines, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Check, PATIENCE, Rig};
use crate::reduce::state::Link as State;
use crate::wire::client::{Link, Stream};
use crate::wire::event::Down;
use crate::wire::frame::Refusal;

/// A far link over a socket pair whose other half goes to the test, to answer as it likes.
struct Paired(Sender<UnixStream>);

impl Link for Paired {
    fn open(&mut self) -> Result<Stream, Down> {
        let failed = |error: std::io::Error| Down::Closed(error.to_string());
        let (ours, theirs) = UnixStream::pair().map_err(failed)?;
        self.0.send(theirs).map_err(|_| Down::NoServer)?;
        let (read, shut) = (
            ours.try_clone().map_err(failed)?,
            ours.try_clone().map_err(failed)?,
        );
        Ok(Stream {
            read: Box::new(read),
            write: Box::new(ours),
            close: Arc::new(move || drop(shut.shutdown(Shutdown::Both))),
        })
    }

    fn far(&self) -> Option<String> {
        Some("studio".to_owned())
    }
}

/// The host's half of one connection, past `initialize`.
struct Host {
    asked: Lines<BufReader<UnixStream>>,
    to: UnixStream,
}

impl Host {
    fn next(&mut self) -> Result<Value, Box<dyn std::error::Error>> {
        let line = self.asked.next().ok_or("the client hung up")??;
        Ok(serde_json::from_str(&line)?)
    }

    fn answer(&mut self, asked: &Value) -> Check {
        let address = &asked["params"]["address"];
        let answer = json!({"jsonrpc": "2.0", "id": asked["id"], "result": {"text": address}});
        Ok(writeln!(self.to, "{answer}")?)
    }
}

fn joined(peers: &Receiver<UnixStream>, rig: &mut Rig) -> Result<Host, Box<dyn std::error::Error>> {
    let to = peers.recv_timeout(PATIENCE)?;
    let mut host = Host {
        asked: BufReader::new(to.try_clone()?).lines(),
        to,
    };
    let hello = host.next()?;
    let answer = json!({"jsonrpc": "2.0", "id": hello["id"], "result": {"protocolVersion": 2}});
    writeln!(host.to, "{answer}")?;
    rig.until("the link is up", |model| {
        matches!(model.wire.link, State::Up { .. })
    })?;
    Ok(host)
}

fn until() -> Instant {
    Instant::now() + PATIENCE
}

#[test]
fn two_sources_waiting_at_once_each_get_their_own_answer() -> Check {
    let (peers, peer) = channel();
    let mut rig = Rig::over(Box::new(Paired(peers)), None, None, "yd-core-test")?;
    let mut host = joined(&peer, &mut rig)?;
    let asker = rig.client()?.asker();
    let source = |address: &'static str| {
        let asker = asker.clone();
        std::thread::spawn(move || {
            let pending = asker.send("_yi/read", json!({"address": address}));
            pending.and_then(|pending| pending.wait(until()))
        })
    };
    let (a, b) = (source("local://a"), source("local://b"));
    let (first, second) = (host.next()?, host.next()?);
    host.answer(&second)?;
    host.answer(&first)?;
    let (a, b) = (
        a.join().map_err(|_| "a panicked")??,
        b.join().map_err(|_| "b panicked")??,
    );
    assert_eq!(
        (a["text"].as_str(), b["text"].as_str()),
        (Some("local://a"), Some("local://b"))
    );
    rig.finish()
}

#[test]
fn an_answer_to_a_call_given_up_is_dropped_and_the_next_call_gets_its_own() -> Check {
    let (peers, peer) = channel();
    let mut rig = Rig::over(Box::new(Paired(peers)), None, None, "yd-core-test")?;
    let mut host = joined(&peer, &mut rig)?;
    let asker = rig.client()?.asker();
    drop(asker.send("_yi/read", json!({"address": "local://gone"}))?);
    let late = host.next()?;
    let next = asker.send("_yi/read", json!({"address": "local://next"}))?;
    host.answer(&late)?;
    let asked = host.next()?;
    host.answer(&asked)?;
    assert_eq!(next.wait(until())?["text"], "local://next");
    rig.finish()
}

#[test]
fn a_link_lost_while_a_call_waits_fails_it_at_once() -> Check {
    let (peers, peer) = channel();
    let mut rig = Rig::over(Box::new(Paired(peers)), None, None, "yd-core-test")?;
    let mut host = joined(&peer, &mut rig)?;
    let pending = rig
        .client()?
        .asker()
        .send("_yi/read", json!({"address": "local://a"}))?;
    host.next()?;
    let asked = Instant::now();
    host.to.shutdown(Shutdown::Both)?;
    assert_eq!(pending.wait(until()), Err(Refusal::Lost));
    assert!(
        asked.elapsed() < Duration::from_secs(2),
        "{:?}",
        asked.elapsed()
    );
    rig.finish()
}
