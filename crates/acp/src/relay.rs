//! The relay's join line: each end names a rendezvous id, and once both are there the relay
//! copies bytes between them. It holds no keys and sees only the Noise frames.

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::Instant;
use yi_types::pairing_wire::{
    JOIN_OK, JOIN_PURPOSE_CONNECT, JOIN_PURPOSE_PAIR, JOIN_REFUSED_PREFIX, JOIN_ROLE_HOST,
    JOIN_ROLE_PEER, join_line,
};

mod keep;
mod serve;
pub(crate) use keep::keep;
pub use keep::{answers, orphaned};
pub use serve::{LIMITS, Limits, serve};

/// Where a server waits for its paired devices, and where it keeps a relay of its own, if it does.
#[derive(Clone)]
pub struct Waits {
    pub url: String,
    pub listen: Option<String>,
}

/// Incident: a fresh host made from yi-host has no config, so the relay it dials is built in;
/// the public name waits on the the infra repository deployment, and moving to it changes this line only.
pub const DEFAULT: &str = "relay.example.invalid:7421";
pub const LISTEN: &str = "0.0.0.0:7421";
const CONNECT: Duration = Duration::from_secs(10);
/// How long a host waits for a peer: past the relay's own limit, so a live relay speaks first.
pub(crate) const WAIT: Duration = LIMITS.idle.saturating_add(Duration::from_secs(30));
const LOOK: Duration = Duration::from_secs(15);
/// How long a link says nothing before its end is asked for, and how far apart; with [`PROBES`]
/// unanswered it is dead within two minutes.
const PROBED_AFTER: (Duration, Duration) = (Duration::from_secs(60), Duration::from_secs(15));
const PROBES: u32 = 3;
const LINE: usize = 512;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Host,
    Peer,
}

/// A pairing join is held to the pairing byte cap; a connect join between pinned keys is not.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Purpose {
    Pair,
    Connect,
}

impl Role {
    fn word(self) -> &'static str {
        match self {
            Self::Host => JOIN_ROLE_HOST,
            Self::Peer => JOIN_ROLE_PEER,
        }
    }
}

impl Purpose {
    fn word(self) -> &'static str {
        match self {
            Self::Pair => JOIN_PURPOSE_PAIR,
            Self::Connect => JOIN_PURPOSE_CONNECT,
        }
    }
}

/// Joins `id` at the relay and returns the stream once the other end is there; `wait` bounds that.
pub async fn join(
    url: &str,
    (role, purpose): (Role, Purpose),
    id: &str,
    wait: Duration,
) -> Result<TcpStream, String> {
    enter(connect(url).await?, url, (role, purpose), id, wait).await
}

/// Invariant: a code is shown only once this succeeds, so an unreachable relay is said, not hidden.
pub async fn connect(url: &str) -> Result<TcpStream, String> {
    let fix = format!(
        "the public relay name waits on the the infra repository deployment; set `relay.url` to a relay this machine can reach (the built-in one is {DEFAULT})"
    );
    let stream = tokio::time::timeout(CONNECT, TcpStream::connect(url))
        .await
        .map_err(|_| {
            format!(
                "the relay at {url} did not answer in {} s; {fix}",
                CONNECT.as_secs()
            )
        })?
        .map_err(|error| format!("cannot reach the relay at {url}: {error}; {fix}"))?;
    probed(&stream);
    Ok(stream)
}

/// Has the system ask whether the other end is still there. Incident: a laptop that slept or left
/// its network said nothing, and its link was held open for it for good.
pub(crate) fn probed(stream: &TcpStream) {
    use rustix::net::sockopt;
    let (quiet, apart) = PROBED_AFTER;
    let _system_default = sockopt::set_socket_keepalive(stream, true)
        .and_then(|()| sockopt::set_tcp_keepidle(stream, quiet))
        .and_then(|()| sockopt::set_tcp_keepintvl(stream, apart))
        .and_then(|()| sockopt::set_tcp_keepcnt(stream, PROBES));
}

/// Joins `id` over a stream [`connect`] opened.
pub async fn enter(
    mut stream: TcpStream,
    url: &str,
    (role, purpose): (Role, Purpose),
    id: &str,
    wait: Duration,
) -> Result<TcpStream, String> {
    let line = join_line(role.word(), purpose.word(), id);
    stream
        .write_all(line.as_bytes())
        .await
        .map_err(|error| format!("{url}: {error}"))?;
    let answer = within(wait, read_line(&mut stream))
        .await
        .ok_or_else(|| format!("nobody joined at the relay within {} s", wait.as_secs()))??;
    match answer.strip_prefix(JOIN_REFUSED_PREFIX) {
        _ if answer == JOIN_OK => Ok(stream),
        Some(why) => Err(format!("the relay at {url} refused: {why}")),
        None => Err(format!("the relay at {url} answered `{answer}`")),
    }
}

/// Invariant: the wall clock ends a wait too, since a monotonic one stops while the machine sleeps
/// and the link it waits on is dead by the time it wakes.
async fn within<T>(wait: Duration, work: impl Future<Output = T>) -> Option<T> {
    let ends = Instant::now().checked_add(wait)?;
    let wall =
        crate::daemon::now_ms().saturating_add(u64::try_from(wait.as_millis()).unwrap_or(u64::MAX));
    let mut work = std::pin::pin!(work);
    while Instant::now() < ends && crate::daemon::now_ms() < wall {
        let look = Instant::now().checked_add(LOOK).unwrap_or(ends).min(ends);
        if let Ok(done) = tokio::time::timeout_at(look, work.as_mut()).await {
            return Some(done);
        }
    }
    None
}

/// Invariant: read a byte at a time, since the other end's first frame follows the line at once.
async fn read_line(stream: &mut (impl AsyncRead + Unpin)) -> Result<String, String> {
    let mut line = Vec::new();
    loop {
        let byte = stream
            .read_u8()
            .await
            .map_err(|_| "the relay closed the connection".to_owned())?;
        if byte == b'\n' {
            return Ok(String::from_utf8_lossy(&line).into_owned());
        }
        if line.len() >= LINE {
            return Err(format!("the relay's answer passed {LINE} bytes"));
        }
        line.push(byte);
    }
}
