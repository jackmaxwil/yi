//! Socket IO threads for the daemon connection, deliberately dumb: every protocol decision
//! lives in the synchronous app loop, where the drive harness exercises it deterministically.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

/// A single wire frame is capped; past this the connection is torn down and
/// re-dialed rather than allocating without bound.
const MAX_FRAME_BYTES: usize = yi_types::acp_app::LINE_MAX;
const READ_CHUNK: usize = 64 * 1024;
const BACKOFF_START: Duration = Duration::from_millis(250);
const BACKOFF_CAP: Duration = Duration::from_secs(2);
const STDERR_GRACE: Duration = Duration::from_millis(200);
const STDERR_CAP: u64 = 1024 * 1024;

pub enum ClientEvent {
    Connected,
    Route(String),
    Frame(Value),
    BadFrame,
    Disconnected { reason: String },
    Input(ratatui::crossterm::event::Event),
    InputClosed(String),
    Wake,
}

pub struct Outbound {
    lines: SyncSender<String>,
    shutdown: Arc<AtomicBool>,
    no_restart: Arc<AtomicBool>,
}

impl Outbound {
    /// Queue one frame line. False means the writer is gone or the queue is
    /// full — the caller surfaces that in the status line.
    #[must_use]
    pub fn send(&self, frame: &Value) -> bool {
        match self.lines.try_send(frame.to_string()) {
            Ok(()) => true,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
        }
    }

    #[cfg(test)]
    pub(crate) fn capture() -> (Self, std::sync::mpsc::Receiver<String>) {
        let (lines, sent) = std::sync::mpsc::sync_channel(64);
        let flag = || Arc::new(AtomicBool::new(false));
        let outbound = Self {
            lines,
            shutdown: flag(),
            no_restart: flag(),
        };
        (outbound, sent)
    }

    pub fn stop_restarting(&self) {
        self.no_restart.store(true, Ordering::SeqCst);
    }

    /// Two-phase shutdown, phase one: stop reconnecting and unblock both IO
    /// threads.
    pub fn shutdown(&self) {
        self.no_restart.store(true, Ordering::SeqCst);
        self.shutdown.store(true, Ordering::SeqCst);
    }
}

pub struct ClientThreads {
    pub reader: Option<std::thread::JoinHandle<()>>,
    pub writer: Option<std::thread::JoinHandle<()>>,
}

pub fn events() -> (SyncSender<ClientEvent>, Receiver<ClientEvent>) {
    std::sync::mpsc::sync_channel::<ClientEvent>(4096)
}

pub type RespawnDaemon = Arc<dyn Fn() + Send + Sync>;

/// What a link to another machine knows beyond its program's bytes; the console cannot read a
/// network itself, so the binary that built the link answers for it.
pub trait Remote: Send + Sync {
    /// The path the link takes, shown while it is up.
    fn route(&self) -> Option<String>;
    /// What to run about a failure the link program printed to stderr.
    fn explain(&self, stderr: &str) -> Option<String>;
}

/// Where the daemon's lines come from: its socket on this machine, or a program whose stdin and
/// stdout carry them, such as `ssh <host> yi attach`; each reconnect runs the program again.
#[derive(Clone)]
pub enum Dial {
    Socket(PathBuf),
    Program(Vec<OsString>, Option<Arc<dyn Remote>>),
}

/// One dialed link; `said` holds why a program's link ended, set before its stream closes.
struct Linked {
    stream: UnixStream,
    said: Option<Arc<Mutex<Option<String>>>>,
    route: Option<String>,
}

impl Dial {
    fn connect(&self) -> std::io::Result<Linked> {
        match self {
            Self::Socket(socket) => UnixStream::connect(socket).map(|stream| Linked {
                stream,
                said: None,
                route: None,
            }),
            Self::Program(argv, remote) => bridge(argv, remote.clone()),
        }
    }
}

/// A socket pair stands in for the daemon socket, so the IO threads stay one shape; the program's
/// exit status and the tail of its stderr become the disconnect reason.
#[expect(
    clippy::disallowed_methods,
    reason = "the link to another machine's daemon is the ssh program the user's own config drives"
)]
fn bridge(argv: &[OsString], remote: Option<Arc<dyn Remote>>) -> std::io::Result<Linked> {
    let missing = || std::io::Error::other("the link program has no argv");
    let (program, rest) = argv.split_first().ok_or_else(missing)?;
    let mut child = Command::new(program)
        .args(rest)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (Some(mut stdin), Some(mut stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(std::io::Error::other(
            "the link program's pipes were not opened",
        ));
    };
    let (near, far) = UnixStream::pair()?;
    let mut up = far.try_clone()?;
    std::thread::Builder::new().spawn(move || relay(&mut up, &mut stdin))?;
    let text = Arc::new(Mutex::new(String::new()));
    let heard = Arc::clone(&text);
    let errors = std::thread::Builder::new().spawn(move || {
        let stderr = std::io::BufReader::new(stderr.take(STDERR_CAP));
        for line in std::io::BufRead::lines(stderr).map_while(Result::ok) {
            if let (false, Ok(mut text)) = (line.trim().is_empty(), heard.lock()) {
                text.push_str(line.trim());
                text.push('\n');
            }
        }
    })?;
    let route = remote.as_ref().and_then(|remote| remote.route());
    let said = Arc::new(Mutex::new(None));
    let tell = Arc::clone(&said);
    std::thread::Builder::new().spawn(move || {
        relay(&mut stdout, &far);
        let status = child.wait();
        // An OpenSSH ControlPersist master can inherit stderr and hold it open, so the reason is
        // the last line read within a moment of the exit, never a read to EOF.
        let since = Instant::now();
        while !errors.is_finished() && since.elapsed() < STDERR_GRACE {
            std::thread::sleep(Duration::from_millis(5));
        }
        let text = text.lock().map(|text| text.clone()).unwrap_or_default();
        let reason = match (status, text.lines().last()) {
            (Ok(status), Some(line)) => format!("{line} (link {status})"),
            (Ok(status), None) => format!("link {status}"),
            (Err(error), _) => format!("link: {error}"),
        };
        // Incident: a tailnet policy refusal prints its sentence above ssh's `Connection closed`,
        // so the hint reads all of stderr and leads, ahead of the banner's cut.
        let reason = match remote.and_then(|remote| remote.explain(&text)) {
            Some(hint) => format!("{hint} · {reason}"),
            None => reason,
        };
        if let Ok(mut slot) = tell.lock() {
            *slot = Some(reason);
        }
        let _ = far.shutdown(std::net::Shutdown::Both);
    })?;
    Ok(Linked {
        stream: near,
        said: Some(said),
        route,
    })
}

/// Each chunk is flushed as it arrives. Incident: `io::copy` between a pipe and a socket is
/// `splice(2)` on Linux, and on the forge's runner it held a short reply back until more came.
fn relay(mut from: impl Read, mut to: impl Write) {
    let mut chunk = vec![0_u8; READ_CHUNK];
    loop {
        match from.read(&mut chunk) {
            Ok(0) => return,
            Ok(read) => {
                let sent = chunk
                    .get(..read)
                    .map(|bytes| to.write_all(bytes).and_then(|()| to.flush()));
                if !matches!(sent, Some(Ok(()))) {
                    return;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

/// Spawn the IO threads; the bounded event queue backpressures the
/// socket when the UI lags, never growing a queue.
pub fn spawn(socket: PathBuf, event_tx: SyncSender<ClientEvent>) -> (Outbound, ClientThreads) {
    spawn_restarting(Dial::Socket(socket), event_tx, None)
}

pub fn spawn_restarting(
    dial: Dial,
    event_tx: SyncSender<ClientEvent>,
    respawn: Option<RespawnDaemon>,
) -> (Outbound, ClientThreads) {
    let (line_tx, line_rx) = std::sync::mpsc::sync_channel::<String>(64);
    let (stream_tx, stream_rx) = std::sync::mpsc::channel::<UnixStream>();
    let shutdown = Arc::new(AtomicBool::new(false));
    let no_restart = Arc::new(AtomicBool::new(false));

    let outbound = Outbound {
        lines: line_tx,
        shutdown: Arc::clone(&shutdown),
        no_restart: Arc::clone(&no_restart),
    };

    let refused = event_tx.clone();
    let reader_shutdown = Arc::clone(&shutdown);
    let reader = std::thread::Builder::new().spawn(move || {
        reader_loop(
            &dial,
            &event_tx,
            &stream_tx,
            &reader_shutdown,
            &no_restart,
            respawn.as_deref(),
        );
    });

    let writer_shutdown = Arc::clone(&shutdown);
    let writer = std::thread::Builder::new().spawn(move || {
        writer_loop(&line_rx, &stream_rx, &writer_shutdown);
    });

    let (reader, writer) = (started(reader, &refused), started(writer, &refused));
    (outbound, ClientThreads { reader, writer })
}

/// Without one of its threads a console hears or says nothing, so it ends and says why.
fn started(
    thread: std::io::Result<std::thread::JoinHandle<()>>,
    events: &SyncSender<ClientEvent>,
) -> Option<std::thread::JoinHandle<()>> {
    thread
        .inspect_err(|error| {
            let _full_queue = events.try_send(ClientEvent::InputClosed(error.to_string()));
        })
        .ok()
}

pub fn spawn_input(
    events: SyncSender<ClientEvent>,
    stop: Arc<AtomicBool>,
) -> Option<std::thread::JoinHandle<()>> {
    use ratatui::crossterm::event as ct_event;
    let refused = events.clone();
    let input = std::thread::Builder::new().spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            // Invariant: each check is an idle wakeup, and 50 ms made twenty a second; quitting
            // restores the terminal before it joins this thread, so the check is not quit latency.
            let event = match ct_event::poll(Duration::from_millis(250)) {
                Ok(false) => continue,
                Ok(true) => ct_event::read().map(ClientEvent::Input),
                Err(error) => Err(error),
            };
            let event = event.unwrap_or_else(|error| ClientEvent::InputClosed(error.to_string()));
            let closed = matches!(event, ClientEvent::InputClosed(_));
            if events.send(event).is_err() || closed {
                return;
            }
        }
    });
    started(input, &refused)
}

fn reader_loop(
    dial: &Dial,
    events: &SyncSender<ClientEvent>,
    streams: &std::sync::mpsc::Sender<UnixStream>,
    shutdown: &AtomicBool,
    no_restart: &AtomicBool,
    respawn: Option<&(dyn Fn() + Send + Sync)>,
) {
    let mut backoff = BACKOFF_START;
    let mut spawn_attempted = false;
    while !shutdown.load(Ordering::SeqCst) {
        let linked = dial.connect().or_else(|error| {
            if let Some(respawn) = respawn
                && !spawn_attempted
                && !shutdown.load(Ordering::SeqCst)
                && !no_restart.load(Ordering::SeqCst)
            {
                spawn_attempted = true;
                respawn();
                return dial.connect();
            }
            Err(error)
        });
        let Linked {
            stream,
            said,
            route,
        } = match linked {
            Ok(linked) => linked,
            Err(error) => {
                if events
                    .send(ClientEvent::Disconnected {
                        reason: format!("connect: {error}"),
                    })
                    .is_err()
                {
                    return;
                }
                sleep_interruptible(backoff, shutdown);
                backoff = (backoff * 2).min(BACKOFF_CAP);
                continue;
            }
        };
        let write_half = match stream.try_clone() {
            Ok(clone) => clone,
            Err(error) => {
                let _ = events.send(ClientEvent::Disconnected {
                    reason: format!("clone: {error}"),
                });
                sleep_interruptible(backoff, shutdown);
                backoff = (backoff * 2).min(BACKOFF_CAP);
                continue;
            }
        };
        yi_types::trace::instant("console.socket_connected", serde_json::Map::new());
        if streams.send(write_half).is_err() || events.send(ClientEvent::Connected).is_err() {
            return;
        }
        if let Some(route) = route
            && events.send(ClientEvent::Route(route)).is_err()
        {
            return;
        }
        let connected_at = Instant::now();
        let mut reason = read_frames(&stream, events, shutdown);
        if let Some(told) = said.and_then(|said| said.lock().ok()?.take()) {
            reason = told;
        }
        // Incident: closing both halves here dropped a request queued just before quit; on
        // shutdown the writer closes the socket once its queue is flushed.
        if !shutdown.load(Ordering::SeqCst) {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        if events.send(ClientEvent::Disconnected { reason }).is_err() {
            return;
        }
        // Incident: only the failed-connect path slept, so a daemon that accepted and closed
        // at once re-dialed in a spin. Only a link that outlived the cap resets the backoff.
        if link_rearms(connected_at.elapsed()) {
            backoff = BACKOFF_START;
            spawn_attempted = false;
        }
        sleep_interruptible(backoff, shutdown);
        backoff = (backoff * 2).min(BACKOFF_CAP);
    }
}

fn link_rearms(lived: Duration) -> bool {
    lived > BACKOFF_CAP
}

/// Bounded newline framing by hand: fill from the socket, split complete
/// lines, refuse a line past the cap. Returns the disconnect reason.
fn read_frames(
    mut stream: &UnixStream,
    events: &SyncSender<ClientEvent>,
    shutdown: &AtomicBool,
) -> String {
    let mut pending: Vec<u8> = Vec::new();
    let mut scanned = 0_usize;
    let mut chunk = [0_u8; READ_CHUNK];
    loop {
        if shutdown.load(Ordering::SeqCst) {
            return "shutdown".to_owned();
        }
        let read = match stream.read(&mut chunk) {
            Ok(0) => return "daemon closed the socket".to_owned(),
            Ok(n) => n,
            Err(error) => return format!("read: {error}"),
        };
        let Some(bytes) = chunk.get(..read) else {
            return "read overrun".to_owned();
        };
        pending.extend_from_slice(bytes);
        loop {
            let unread = pending.get(scanned..).unwrap_or_default();
            let Some(offset) = unread.iter().position(|byte| *byte == b'\n') else {
                scanned = pending.len();
                break;
            };
            let newline = scanned.saturating_add(offset);
            scanned = 0;
            let line: Vec<u8> = pending.drain(..=newline).collect();
            let text = String::from_utf8_lossy(&line);
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            let _span = yi_types::trace::span("console.parse_frame").arg("bytes", trimmed.len());
            let event = match serde_json::from_str::<Value>(trimmed) {
                Ok(value) => ClientEvent::Frame(value),
                Err(_) => ClientEvent::BadFrame,
            };
            if events.send(event).is_err() {
                return "app gone".to_owned();
            }
        }
        if pending.len() > MAX_FRAME_BYTES {
            let _ = events.send(ClientEvent::BadFrame);
            return "frame exceeded 32 MiB cap".to_owned();
        }
    }
}

fn writer_loop(lines: &Receiver<String>, streams: &Receiver<UnixStream>, shutdown: &AtomicBool) {
    let mut current: Option<UnixStream> = None;
    loop {
        while let Ok(stream) = streams.try_recv() {
            current = Some(stream);
        }
        let line = match lines.recv_timeout(Duration::from_millis(200)) {
            Ok(line) => line,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if shutdown.load(Ordering::SeqCst) {
                    if let Some(stream) = &current {
                        let _ = stream.shutdown(std::net::Shutdown::Both);
                    }
                    return;
                }
                continue;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(stream) = &current {
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                }
                return;
            }
        };
        // A stream that arrived while blocked above must count for THIS
        // line — the handshake's initialize races the connect otherwise.
        while let Ok(stream) = streams.try_recv() {
            current = Some(stream);
        }
        // The app refuses sends while the link is down, so anything that
        // races a missing stream here is safe to drop.
        let Some(stream) = &mut current else {
            continue;
        };
        let mut payload = line.into_bytes();
        payload.push(b'\n');
        if stream.write_all(&payload).is_err() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
            current = None;
        }
    }
}

fn sleep_interruptible(total: Duration, shutdown: &AtomicBool) {
    let mut remaining = total;
    let step = Duration::from_millis(50);
    while remaining > Duration::ZERO {
        if shutdown.load(Ordering::SeqCst) {
            return;
        }
        let slice = remaining.min(step);
        std::thread::sleep(slice);
        remaining = remaining.saturating_sub(slice);
    }
}

/// Why [`ask`] has no answer: the daemon answered with an error, or no daemon answered at all.
#[derive(Debug)]
pub enum Unanswered {
    Refused(String),
    Unreached(String),
}

/// One request over a fresh link and its answer, asked before the console opens. A link that ends
/// first is named by why it ended.
pub fn ask(dial: &Dial, method: &str, params: Value, wait: Duration) -> Result<Value, Unanswered> {
    let unreached = Unanswered::Unreached;
    let Linked {
        stream,
        said,
        route: _,
    } = dial
        .connect()
        .map_err(|error| unreached(error.to_string()))?;
    let frame =
        serde_json::json!({"jsonrpc": "2.0", "id": "ask", "method": method, "params": params});
    (stream.set_read_timeout(Some(wait)))
        .and_then(|()| (&stream).write_all(format!("{frame}\n").as_bytes()))
        .map_err(|error| unreached(error.to_string()))?;
    let cap = u64::try_from(MAX_FRAME_BYTES).unwrap_or(u64::MAX);
    let lines = std::io::BufReader::new(&stream).take(cap);
    for line in std::io::BufRead::lines(lines) {
        let Ok(line) = line else {
            let silent = format!("no answer to {method} within {} s", wait.as_secs());
            return Err(unreached(silent));
        };
        let Ok(answer) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if answer.get("id").and_then(Value::as_str) != Some("ask") {
            continue;
        }
        let _ = stream.shutdown(std::net::Shutdown::Both);
        return match answer.get("error") {
            Some(error) => Err(Unanswered::Refused(
                error["message"].as_str().unwrap_or("an error").to_owned(),
            )),
            None => Ok(answer.get("result").cloned().unwrap_or_default()),
        };
    }
    let since = Instant::now();
    loop {
        let reason = said.as_ref().and_then(|said| said.lock().ok()?.clone());
        match reason {
            Some(reason) => return Err(unreached(reason)),
            None if since.elapsed() > STDERR_GRACE.saturating_mul(4) || said.is_none() => {
                let closed = format!("the link closed before {method} was answered");
                return Err(unreached(closed));
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A console whose daemon never answers must fork one `yi serve` per outage, not one per
    /// failed connect.
    #[test]
    fn one_outage_respawns_the_daemon_once() -> Result<(), Box<dyn std::error::Error>> {
        let socket = std::env::temp_dir().join(format!("yi-no-daemon-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket);
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        let respawn: RespawnDaemon = Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        let (event_tx, events) = events();
        let (outbound, _threads) =
            spawn_restarting(Dial::Socket(socket.clone()), event_tx, Some(respawn));
        let mut failed = 0;
        while failed < 3 {
            if let ClientEvent::Disconnected { .. } =
                events.recv_timeout(Duration::from_secs(10))?
            {
                failed += 1;
            }
        }
        outbound.shutdown();
        assert_eq!(calls.load(Ordering::SeqCst), 1, "three failed connects");
        Ok(())
    }

    fn program(argv: &[&str]) -> Dial {
        Dial::Program(argv.iter().map(Into::into).collect(), None)
    }

    /// Dies with `--on HOST` mute: a frame sent into the link program must come back out of it.
    #[test]
    fn a_program_link_carries_frames_both_ways() -> Result<(), Box<dyn std::error::Error>> {
        let (event_tx, events) = events();
        let (outbound, _threads) = spawn_restarting(program(&["cat"]), event_tx, None);
        let frame = serde_json::json!({"jsonrpc": "2.0", "id": "echo", "method": "initialize"});
        let mut sent = false;
        loop {
            match events.recv_timeout(Duration::from_secs(10))? {
                ClientEvent::Connected if !sent => sent = outbound.send(&frame),
                ClientEvent::Frame(echoed) => {
                    outbound.shutdown();
                    assert_eq!(echoed, frame);
                    return Ok(());
                }
                _ => {}
            }
        }
    }

    /// Dies with a refused ssh shown as "daemon closed the socket": the status line must carry the
    /// link program's exit and its last stderr line, which is the only place ssh says why.
    #[test]
    fn a_link_program_that_exits_is_named_by_its_stderr() -> Result<(), Box<dyn std::error::Error>>
    {
        let refused = "ssh: connect to host forge port 22: Connection refused";
        let script = format!("echo '{refused}' >&2; exit 255");
        let (event_tx, events) = events();
        let (outbound, _threads) =
            spawn_restarting(program(&["sh", "-c", &script]), event_tx, None);
        loop {
            if let ClientEvent::Disconnected { reason } =
                events.recv_timeout(Duration::from_secs(10))?
            {
                outbound.shutdown();
                assert!(
                    reason.contains(refused) && reason.contains("255"),
                    "{reason}"
                );
                return Ok(());
            }
        }
    }

    struct Policy;

    impl Remote for Policy {
        fn route(&self) -> Option<String> {
            Some("forge · direct".to_owned())
        }

        fn explain(&self, stderr: &str) -> Option<String> {
            stderr
                .contains("tailscale: tailnet policy")
                .then(|| "add an ssh rule for this login".to_owned())
        }
    }

    /// Dies with a tailnet refusal shown as ssh's `Connection closed` alone, or no path while up:
    /// the remote's route follows the connect, and its hint, read from every stderr line, leads.
    #[test]
    fn a_remote_link_shows_its_route_and_leads_its_refusal_with_the_hint()
    -> Result<(), Box<dyn std::error::Error>> {
        let script = "echo 'tailscale: tailnet policy does not permit you to SSH to this node' >&2; \
            echo 'Connection closed by 192.0.2.2 port 22' >&2; exit 255";
        let argv = ["sh", "-c", script].map(Into::into).to_vec();
        let (event_tx, events) = events();
        let link = Dial::Program(argv, Some(Arc::new(Policy)));
        let (outbound, _threads) = spawn_restarting(link, event_tx, None);
        let mut seen = Vec::new();
        let reason = loop {
            match events.recv_timeout(Duration::from_secs(10))? {
                ClientEvent::Connected => seen.push("connected".to_owned()),
                ClientEvent::Route(route) => seen.push(route),
                ClientEvent::Disconnected { reason } => break reason,
                _ => {}
            }
        };
        outbound.shutdown();
        assert_eq!(seen, ["connected", "forge · direct"]);
        assert!(
            reason.starts_with("add an ssh rule for this login · Connection closed by"),
            "{reason}"
        );
        Ok(())
    }

    /// Only a link that outlived the backoff cap re-arms the respawn and resets the backoff.
    #[test]
    fn a_link_rearms_the_respawn_only_past_the_backoff_cap() {
        assert!(!link_rearms(BACKOFF_CAP), "a link at the cap");
        assert!(
            link_rearms(BACKOFF_CAP + Duration::from_millis(1)),
            "a link one tick past the cap"
        );
    }
}
