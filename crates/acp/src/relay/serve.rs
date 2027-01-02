//! `yi relay`: joins a host and a peer that name the same rendezvous id and carries their frames.
//! It holds no keys, stores nothing, and sees only the Noise frames of [`crate::pair`].

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::Instant;
use yi_types::pairing_wire::{
    JOIN_ID_MAX, JOIN_MAGIC, JOIN_OK, JOIN_REFUSED_PREFIX, JOIN_VERSION, RELAY_FRAME_MARK,
};

use super::{Purpose, Role, read_line};

/// The abuse limits. Each one that trips is named in the relay's log and to both clients.
#[derive(Clone, Copy)]
pub struct Limits {
    pub per_address: usize,
    pub idle: Duration,
    pub pairing_bytes: u64,
}

/// Invariant: `idle` outlasts a pairing code's ten minutes, so a host waiting under a code keeps
/// its place until the code expires; a pairing exchange is under 2 KiB, so 16 KiB never cuts one.
pub const LIMITS: Limits = Limits {
    per_address: 16,
    idle: Duration::from_secs(900),
    pairing_bytes: 16 * 1024,
};
const ACCEPT_PAUSE: Duration = Duration::from_millis(100);
const JOIN_LINE: Duration = Duration::from_secs(10);
/// A last word to a client that reads nothing waits this long, or it held both ends for ever.
const LAST_WORD: Duration = Duration::from_secs(5);

type Slot = (Purpose, String);
type Arrival = (TcpStream, Held);

#[derive(Default)]
struct Board {
    waiting: HashMap<Slot, (u64, oneshot::Sender<Arrival>)>,
    open: HashMap<IpAddr, usize>,
    next: u64,
}

struct Relay {
    limits: Limits,
    board: Mutex<Board>,
}

impl Relay {
    fn board(&self) -> std::sync::MutexGuard<'_, Board> {
        self.board.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn forget(&self, slot: &Slot, ticket: u64) {
        let mut board = self.board();
        if board.waiting.get(slot).is_some_and(|(at, _)| *at == ticket) {
            board.waiting.remove(slot);
        }
    }
}

/// One open connection from an address, counted against `per_address` until it drops.
struct Held(Arc<Relay>, IpAddr);

impl Drop for Held {
    fn drop(&mut self) {
        let mut board = self.0.board();
        if let Entry::Occupied(mut open) = board.open.entry(self.1) {
            match open.get().checked_sub(1).filter(|left| *left > 0) {
                Some(left) => drop(open.insert(left)),
                None => drop(open.remove()),
            }
        }
    }
}

/// Serves joins on `listener` for good.
pub async fn serve(listener: TcpListener, limits: Limits) -> std::io::Result<()> {
    let relay = Arc::new(Relay {
        limits,
        board: Mutex::default(),
    });
    loop {
        // Incident: one accept refused for want of files ended the relay and every link it carried.
        let Some((stream, from)) = accepted(listener.accept().await).await else {
            continue;
        };
        super::probed(&stream);
        tokio::spawn(admit(Arc::clone(&relay), stream, from.ip()));
    }
}

async fn accepted<T>(taken: std::io::Result<T>) -> Option<T> {
    if let Err(error) = &taken {
        eprintln!("relay: a connection was not taken: {error}");
        tokio::time::sleep(ACCEPT_PAUSE).await;
    }
    taken.ok()
}

async fn admit(relay: Arc<Relay>, mut stream: TcpStream, from: IpAddr) {
    let limit = relay.limits.per_address;
    let admitted = {
        let mut board = relay.board();
        let count = board.open.get(&from).copied().unwrap_or_default();
        (count < limit).then(|| board.open.insert(from, count.saturating_add(1)))
    };
    if admitted.is_none() {
        let why = format!("{limit} connections from {from} are open (limit per_address {limit})");
        return refuse(&mut stream, from, &why).await;
    }
    let held = Held(Arc::clone(&relay), from);
    let line = tokio::time::timeout(JOIN_LINE, read_line(&mut stream)).await;
    let Some((role, slot)) = line.ok().and_then(Result::ok).and_then(|line| parse(&line)) else {
        let why = format!("no join line within {} s", JOIN_LINE.as_secs());
        return refuse(&mut stream, from, &why).await;
    };
    match role {
        Role::Host => wait(relay, stream, held, slot).await,
        Role::Peer => {
            let host = relay.board().waiting.remove(&slot);
            let Some((_, host)) = host else {
                return refuse(&mut stream, from, "no host is waiting under this id").await;
            };
            if let Err((mut stream, _)) = host.send((stream, held)) {
                refuse(&mut stream, from, "the host left as you joined").await;
            }
        }
    }
}

fn parse(line: &str) -> Option<(Role, Slot)> {
    let [JOIN_MAGIC, JOIN_VERSION, role, purpose, id] = line.split(' ').collect::<Vec<_>>()[..]
    else {
        return None;
    };
    let role = [Role::Host, Role::Peer]
        .into_iter()
        .find(|r| r.word() == role)?;
    let purpose = [Purpose::Pair, Purpose::Connect]
        .into_iter()
        .find(|p| p.word() == purpose)?;
    let sane = (1..=JOIN_ID_MAX).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit());
    sane.then(|| (role, (purpose, id.to_owned())))
}

async fn wait(relay: Arc<Relay>, mut host: TcpStream, held: Held, slot: Slot) {
    let (tx, rx) = oneshot::channel();
    let ticket = {
        let mut board = relay.board();
        board.next = board.next.wrapping_add(1);
        let ticket = board.next;
        board.waiting.insert(slot.clone(), (ticket, tx));
        ticket
    };
    let from = held.1;
    let idle = relay.limits.idle;
    let ended = tokio::select! {
        arrived = rx => arrived.map_err(|_| Some("another host took this id".to_owned())),
        () = tokio::time::sleep(idle) => Err(Some(format!(
            "no peer joined for {} s (limit idle {} s)",
            idle.as_secs(),
            idle.as_secs()
        ))),
        _ = host.read_u8() => Err(None),
    };
    let (mut peer, peer_held) = match ended {
        Ok(arrival) => arrival,
        Err(why) => {
            relay.forget(&slot, ticket);
            if let Some(why) = why {
                refuse(&mut host, from, &why).await;
            }
            return;
        }
    };
    for end in [&mut host, &mut peer] {
        let _ = end.write_all(format!("{JOIN_OK}\n").as_bytes()).await;
    }
    if let Some(why) = pipe(host, peer, relay.limits, slot.0).await {
        eprintln!("relay: cut {from} and {}: {why}", peer_held.1);
    }
}

async fn refuse(stream: &mut TcpStream, from: IpAddr, why: &str) {
    eprintln!("relay: refused {from}: {why}");
    let said = format!("{JOIN_REFUSED_PREFIX}{why}\n");
    let said = async {
        stream.write_all(said.as_bytes()).await?;
        stream.shutdown().await
    };
    let _it_may_read_nothing = tokio::time::timeout(LAST_WORD, said).await;
}

struct Tally {
    last: Mutex<Instant>,
    bytes: AtomicU64,
}

/// Carries frames both ways until both ends close or a limit trips, and returns the limit's words.
pub(crate) async fn pipe<A, B>(a: A, b: B, limits: Limits, purpose: Purpose) -> Option<String>
where
    A: AsyncRead + AsyncWrite + Unpin,
    B: AsyncRead + AsyncWrite + Unpin,
{
    let (mut a_read, mut a_write) = tokio::io::split(a);
    let (mut b_read, mut b_write) = tokio::io::split(b);
    let tally = Tally {
        last: Mutex::new(Instant::now()),
        bytes: AtomicU64::new(0),
    };
    let cap = (purpose == Purpose::Pair).then_some(limits.pairing_bytes);
    let cut = {
        let forth = carry(&mut a_read, &mut b_write, &tally, cap);
        let back = carry(&mut b_read, &mut a_write, &tally, cap);
        let watch = watch(&tally, limits.idle);
        tokio::pin!(forth, back, watch);
        let (mut forth_done, mut back_done) = (false, false);
        loop {
            let ended = tokio::select! {
                ended = &mut forth, if !forth_done => { forth_done = true; ended }
                ended = &mut back, if !back_done => { back_done = true; ended }
                why = &mut watch => Err(why),
            };
            match ended {
                Err(why) => break Some(why),
                Ok(()) if forth_done && back_done => break None,
                Ok(()) => {}
            }
        }
    };
    if let Some(why) = &cut {
        let _one_end_may_read_nothing = tokio::join!(
            tokio::time::timeout(LAST_WORD, notice(&mut a_write, why)),
            tokio::time::timeout(LAST_WORD, notice(&mut b_write, why)),
        );
    }
    cut
}

/// Invariant: a Noise frame is never empty, so an empty frame marks the relay's own notice, which
/// [`crate::pair`] reads as the reason the connection ended; a client may not send one.
async fn notice(write: &mut (impl AsyncWrite + Unpin), why: &str) -> std::io::Result<()> {
    let text = why.as_bytes();
    let len = u16::try_from(text.len()).unwrap_or(u16::MAX);
    let text = text.get(..usize::from(len)).unwrap_or_default();
    write.write_all(&RELAY_FRAME_MARK).await?;
    write.write_all(&len.to_be_bytes()).await?;
    write.write_all(text).await?;
    write.shutdown().await
}

async fn carry<R, W>(
    read: &mut R,
    write: &mut W,
    tally: &Tally,
    cap: Option<u64>,
) -> Result<(), String>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    loop {
        let mut len = [0u8; 2];
        if read.read_exact(&mut len).await.is_err() {
            let _ = write.shutdown().await;
            return Ok(());
        }
        if len == RELAY_FRAME_MARK {
            return Err("a client sent an empty frame, which only the relay sends".to_owned());
        }
        let size = u16::from_be_bytes(len);
        let mut body = vec![0u8; usize::from(size)];
        if read.read_exact(&mut body).await.is_err() {
            let _ = write.shutdown().await;
            return Ok(());
        }
        let framed = u64::from(size).saturating_add(2);
        let total = tally
            .bytes
            .fetch_add(framed, Ordering::Relaxed)
            .saturating_add(framed);
        if let Some(cap) = cap.filter(|cap| total > *cap) {
            return Err(format!(
                "pairing passed {cap} bytes (limit pairing_bytes {cap})"
            ));
        }
        *tally.last.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
        let sent = async {
            write.write_all(&len).await?;
            write.write_all(&body).await?;
            write.flush().await
        };
        if sent.await.is_err() {
            return Ok(());
        }
    }
}

async fn watch(tally: &Tally, idle: Duration) -> String {
    loop {
        let last = *tally.last.lock().unwrap_or_else(PoisonError::into_inner);
        let due = last.checked_add(idle).unwrap_or(last);
        if Instant::now() > due {
            return format!(
                "no bytes either way for {} s (limit idle {} s)",
                idle.as_secs(),
                idle.as_secs()
            );
        }
        tokio::time::sleep_until(due.checked_add(Duration::from_millis(1)).unwrap_or(due)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pair::{RELAY_CUT, recv};
    use crate::relay::{WAIT, connect, enter};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn limits(per_address: usize, idle_ms: u64, pairing_bytes: u64) -> Limits {
        let idle = Duration::from_millis(idle_ms);
        Limits {
            per_address,
            idle,
            pairing_bytes,
        }
    }

    async fn frame(write: &mut (impl AsyncWrite + Unpin), size: usize) -> std::io::Result<()> {
        let len = u16::try_from(size).unwrap_or(u16::MAX).to_be_bytes();
        write.write_all(&len).await?;
        write.write_all(&vec![7u8; size]).await
    }

    /// Dies with a link to a device that slept or left its network held open for good: the system
    /// asks after an end that says nothing, and ends the link within two minutes.
    #[tokio::test]
    async fn a_silent_link_is_asked_after() -> TestResult {
        use rustix::net::sockopt;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let link = connect(&listener.local_addr()?.to_string()).await?;
        assert!(sockopt::get_socket_keepalive(&link)?, "never asked after");
        let asked = sockopt::get_tcp_keepintvl(&link)?.as_secs()
            * u64::from(sockopt::get_tcp_keepcnt(&link)?);
        let dead = sockopt::get_tcp_keepidle(&link)?.as_secs() + asked;
        assert!(dead <= 120, "noticed after {dead} s");
        Ok(())
    }

    #[tokio::test]
    async fn a_second_connection_from_one_address_is_held_and_a_third_is_refused_by_name()
    -> TestResult {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let url = listener.local_addr()?.to_string();
        let _relay = tokio::spawn(serve(listener, limits(2, 60_000, 1024)));
        let host = (Role::Host, Purpose::Connect);
        let _first = tokio::spawn({
            let url = url.clone();
            async move { enter(connect(&url).await?, &url, host, "a1", WAIT).await }
        });
        let second = tokio::spawn({
            let url = url.clone();
            async move { enter(connect(&url).await?, &url, host, "b2", WAIT).await }
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        let third = enter(
            connect(&url).await?,
            &url,
            (Role::Peer, Purpose::Connect),
            "b2",
            WAIT,
        )
        .await;
        let Err(why) = third else {
            return Err("a third connection was admitted".into());
        };
        assert!(
            why.ends_with("refused: 2 connections from 127.0.0.1 are open (limit per_address 2)"),
            "{why}"
        );
        _first.abort();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let joined = enter(
            connect(&url).await?,
            &url,
            (Role::Peer, Purpose::Connect),
            "b2",
            WAIT,
        )
        .await;
        assert!(
            joined.is_ok(),
            "the second host was not held: {:?}",
            joined.err()
        );
        assert!(second.await?.is_ok(), "the second host was not joined");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_silence_of_idle_carries_on_and_one_millisecond_more_is_cut_by_name() -> TestResult {
        let ((mut host, a), (mut peer, b)) = (tokio::io::duplex(1024), tokio::io::duplex(1024));
        let relay = tokio::spawn(pipe(a, b, limits(4, 1000, 1024), Purpose::Connect));
        tokio::time::sleep(Duration::from_millis(1000)).await;
        frame(&mut host, 20).await?;
        assert_eq!(
            recv(&mut peer).await?.len(),
            20,
            "a frame after exactly idle was not carried"
        );
        tokio::time::sleep(Duration::from_millis(1001)).await;
        let cut = recv(&mut peer).await;
        let other = recv(&mut host).await;
        let want = format!("{RELAY_CUT}no bytes either way for 1 s (limit idle 1 s)");
        assert_eq!(cut, Err(want.clone()));
        assert_eq!(other, Err(want));
        assert!(relay.await?.is_some());
        Ok(())
    }

    /// Dies with a client that stopped reading holding the cut, and the other end, for ever: the
    /// relay's last word waited on a full pipe.
    #[tokio::test(start_paused = true)]
    async fn a_client_that_reads_nothing_does_not_hold_the_cut() -> TestResult {
        let ((mut host, a), (_deaf, b)) = (tokio::io::duplex(1024), tokio::io::duplex(8));
        let relay = tokio::spawn(pipe(a, b, limits(4, 1000, 1024), Purpose::Connect));
        frame(&mut host, 20).await?;
        let cut = tokio::time::timeout(Duration::from_secs(60), relay).await;
        assert!(cut.map_err(|_| "the cut never ended")??.is_some());
        Ok(())
    }

    /// Dies with one accept refused for want of files ending the relay, or tried again at once.
    #[tokio::test(start_paused = true)]
    async fn a_refused_accept_pauses_the_relay_and_does_not_end_it() {
        let since = Instant::now();
        let refused = Err::<(), _>(std::io::Error::other("Too many open files"));
        assert!(accepted(refused).await.is_none());
        assert!(since.elapsed() >= ACCEPT_PAUSE);
        assert!(accepted(Ok(())).await.is_some());
    }

    /// Dies with an address kept for ever once it connected: any sweep grew the relay's map.
    #[tokio::test]
    async fn an_address_is_forgotten_with_its_last_connection() {
        let relay = Arc::new(Relay {
            limits: LIMITS,
            board: Mutex::default(),
        });
        let from = IpAddr::from([127, 0, 0, 1]);
        relay.board().open.insert(from, 2);
        drop(Held(Arc::clone(&relay), from));
        assert_eq!(relay.board().open.get(&from), Some(&1));
        drop(Held(Arc::clone(&relay), from));
        assert!(relay.board().open.is_empty());
    }

    /// Two frames framed at 500 and `last`+2 bytes, the second answered: 1000 bytes is the cap.
    async fn pairing(last: usize) -> Result<Result<Vec<u8>, String>, Box<dyn std::error::Error>> {
        let ((mut host, a), (mut peer, b)) = (tokio::io::duplex(4096), tokio::io::duplex(4096));
        let _relay = tokio::spawn(pipe(a, b, limits(4, 60_000, 1000), Purpose::Pair));
        frame(&mut host, 498).await?;
        assert_eq!(recv(&mut peer).await?.len(), 498);
        frame(&mut peer, last).await?;
        Ok(recv(&mut host).await)
    }

    #[tokio::test]
    async fn pairing_may_use_its_byte_cap_and_one_byte_past_it_is_cut_by_name() -> TestResult {
        assert_eq!(pairing(498).await?.map(|frame| frame.len()), Ok(498));
        let want = format!("{RELAY_CUT}pairing passed 1000 bytes (limit pairing_bytes 1000)");
        assert_eq!(pairing(499).await?, Err(want));
        Ok(())
    }

    #[tokio::test]
    async fn an_empty_frame_from_a_client_is_cut_so_no_client_speaks_as_the_relay() -> TestResult {
        let ((mut host, a), (mut peer, b)) = (tokio::io::duplex(1024), tokio::io::duplex(1024));
        let _relay = tokio::spawn(pipe(a, b, limits(4, 60_000, 1024), Purpose::Connect));
        host.write_all(&[0, 0, 0, 5]).await?;
        host.write_all(b"forge").await?;
        let want = format!("{RELAY_CUT}a client sent an empty frame, which only the relay sends");
        assert_eq!(recv(&mut peer).await, Err(want));
        Ok(())
    }
}
