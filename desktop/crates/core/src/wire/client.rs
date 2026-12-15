//! The connection: a reader thread with a bounded frame size and a writer thread, over a [`Link`].

mod asker;
#[cfg(test)]
mod tests;

pub use asker::{Answer, Asker, Pending};

use std::fmt;
use std::io::{self, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::thread::{Builder, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::address::uri::hidden;
use crate::ids::Millis;
use crate::inbox::{Closed, Sender};
use crate::msg::Msg;
use crate::wire::event::{Down, WireEvent};
use crate::wire::frame::{Frame, MAX_FRAME, ReadError, Refusal, read_frame};
use crate::wire::request::{Request, RequestId};

/// Requests waiting for the writer; one more is refused, since a full queue is a stuck socket.
pub const OUT_QUEUE: usize = 256;
/// How long the server has to answer `initialize`; a test's silent peer waits out a shorter one.
const HANDSHAKE: Duration = by_test(Duration::from_secs(10), Duration::from_secs(3), cfg!(test));
/// The wait a constant takes: its app value, or its test value when the caller is under test.
pub const fn by_test(app: Duration, test: Duration, under_test: bool) -> Duration {
    if under_test { test } else { app }
}
/// How long one write may block before the connection counts as stuck and is closed.
const WRITE: Duration = Duration::from_secs(10);
/// The wait before the first try to connect again, and the longest wait between tries.
const BACKOFF: (Duration, Duration) = (Duration::from_millis(100), Duration::from_secs(2));
/// How often a server that does not come up is started again.
const START_EVERY: Duration = Duration::from_secs(10);
/// The version of the protocol this client speaks, and the only one it takes.
const PROTOCOL: u64 = 2;
/// The id of the client's own `initialize`; the model's requests are numbers.
const HELLO: &str = "hello";
/// The `_yi/*` revisions this client speaks, sent in `initialize`'s `_meta.yi` as Yi's `AcpHello`
/// (#2811) spells them; its optional Yi version is left out, as this app has none to give.
const REVISIONS: &[u32] = &[1];

/// The app's clock, read on the client's threads to stamp what arrives.
pub type Clock = Arc<dyn Fn() -> Millis + Send + Sync>;
/// Starts `yi serve` on a socket. The app supplies it from where a process may be started.
pub type Starter = Box<dyn FnMut(&Path) -> io::Result<()> + Send>;

/// Opens a byte stream to the server; the client asks again after every loss.
pub trait Link: Send {
    /// One attempt; it bounds its own time, since the client sets no limit on it.
    /// The error is what the app is told while there is no connection.
    fn open(&mut self) -> Result<Stream, Down>;

    /// The host's name when the link reaches another machine, a forwarded socket included;
    /// none for this machine's own daemon. No default: far fails toward sending late.
    fn far(&self) -> Option<String>;
}

/// One open connection, in halves.
pub struct Stream {
    pub read: Box<dyn Read + Send>,
    /// Each line is flushed once written. Writes must time out on a stalled peer: the
    /// client has no limit of its own, and a write that never returns holds its thread.
    pub write: Box<dyn Write + Send>,
    /// Ends the connection both ways: a reader parked in `read` returns, and writes fail.
    pub close: Arc<dyn Fn() + Send + Sync>,
}

pub struct Config {
    pub link: Box<dyn Link>,
    /// How often the thread list is asked for; none never asks.
    pub poll: Option<Duration>,
    /// The name `initialize` gives the server.
    pub client: &'static str,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("poll", &self.poll)
            .field("client", &self.client)
            .finish_non_exhaustive()
    }
}

/// The server's Unix socket, `~/.yi/daemon.sock` unless the app says otherwise.
pub struct UnixLink {
    socket: PathBuf,
    /// Called when nothing listens on the socket, never while the stop marker is there.
    start: Option<Starter>,
    started: Option<Instant>,
}

impl UnixLink {
    pub fn new(socket: PathBuf, start: Option<Starter>) -> Self {
        Self {
            socket,
            start,
            started: None,
        }
    }

    /// Asks the app to start the server, unless it was stopped on purpose or just asked.
    fn start(&mut self) -> Down {
        if stop_marker(&self.socket).exists() {
            return Down::Stopped;
        }
        let due = self.started.is_none_or(|at| at.elapsed() >= START_EVERY);
        let Some(start) = self.start.as_mut().filter(|_| due) else {
            return Down::NoServer;
        };
        self.started = Some(Instant::now());
        match start(&self.socket) {
            Ok(()) => Down::NoServer,
            Err(error) => Down::StartFailed(error.to_string()),
        }
    }
}

impl Link for UnixLink {
    fn open(&mut self) -> Result<Stream, Down> {
        let stream = UnixStream::connect(&self.socket).map_err(|_| self.start())?;
        let failed = |error: io::Error| Down::Handshake(error.to_string());
        stream.set_write_timeout(Some(WRITE)).map_err(failed)?;
        let read = stream.try_clone().map_err(failed)?;
        let shut = stream.try_clone().map_err(failed)?;
        Ok(Stream {
            read: Box::new(read),
            write: Box::new(stream),
            close: Arc::new(move || {
                shut.shutdown(Shutdown::Both).ok();
            }),
        })
    }

    /// The socket the daemon on this machine listens on; a forwarded socket overrides far.
    fn far(&self) -> Option<String> {
        None
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("the wire thread could not start")]
    Spawn(#[source] io::Error),
}

/// Why a request was not queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Unsent {
    #[error("the wire's queue of {max} requests is full")]
    Full { max: usize },
    #[error("the wire client has stopped")]
    Stopped,
}

/// The client did not stop within the time given; its threads end on their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the wire client did not stop within {0:?}")]
pub struct StillRunning(pub Duration);

#[derive(Debug)]
enum Out {
    Send(Request),
    /// The reader of connection `link` has ended.
    Lost {
        link: u64,
        why: Down,
    },
    Stop,
}

/// The app's end of the connection to `yi serve`.
#[derive(Debug)]
pub struct Client {
    out: SyncSender<Out>,
    done: Receiver<()>,
    /// Set when the app lets go of the client; the thread reads it between requests.
    stop: Arc<AtomicBool>,
    waiting: Arc<asker::Waiting>,
}

impl Client {
    /// Starts the client. It connects, starts the server if it may, says `initialize`,
    /// and from then on keeps the connection, telling the model of each change through `inbox`.
    pub fn spawn(config: Config, inbox: Sender, clock: Clock) -> Result<Self, ClientError> {
        let (out, queue) = sync_channel(OUT_QUEUE);
        let (finished, done) = sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let waiting = Arc::new(asker::Waiting::default());
        let supervisor = Supervisor {
            config,
            inbox,
            clock,
            queue,
            lost: out.clone(),
            stop: Arc::clone(&stop),
            link: 0,
            said: None,
            waiting: Arc::clone(&waiting),
        };
        let run = move || {
            let waiting = Arc::clone(&supervisor.waiting);
            supervisor.run();
            waiting.lose_all();
            // Dropping `finished` is the signal: `close` wakes when this thread is done.
            drop(finished);
        };
        let spawned = Builder::new().name("yi-wire".to_owned()).spawn(run);
        spawned.map_err(ClientError::Spawn)?;
        Ok(Self {
            out,
            done,
            stop,
            waiting,
        })
    }

    /// A handle sources call the server with, over this client's connection.
    pub fn asker(&self) -> Asker {
        Asker {
            out: self.out.clone(),
            waiting: Arc::clone(&self.waiting),
        }
    }

    /// Queues a request for the writer. It never waits, so the UI thread may call it.
    pub fn send(&self, request: Request) -> Result<(), Unsent> {
        self.out
            .try_send(Out::Send(request))
            .map_err(|error| match error {
                TrySendError::Full(_) => Unsent::Full { max: OUT_QUEUE },
                TrySendError::Disconnected(_) => Unsent::Stopped,
            })
    }

    /// Asks the thread to stop once it has written what was queued before, and waits up to
    /// `grace` for it; past that, `Drop` raises the flag.
    pub fn close(self, grace: Duration) -> Result<(), StillRunning> {
        // Invariant: the flag cuts the queue short, so only a stop a full queue refuses raises it.
        if self.out.try_send(Out::Stop).is_err() {
            self.stop.store(true, Ordering::Relaxed);
        }
        match self.done.recv_timeout(grace) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => Ok(()),
            Err(RecvTimeoutError::Timeout) => Err(StillRunning(grace)),
        }
    }

    /// Raises the stop flag and wakes the thread if it is idle. With a full queue it is
    /// not idle, and reads the flag when it comes back for the next request.
    fn halt(&self) {
        self.stop.store(true, Ordering::Relaxed);
        self.out.try_send(Out::Stop).ok();
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.halt();
    }
}

/// Whether the client's thread goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    Go,
    Stop,
}

type Reader = BufReader<Box<dyn Read + Send>>;

/// A connection whose server answered `initialize`; its reader waits on `go` to pass frames on.
struct Conn {
    writer: Box<dyn Write + Send>,
    close: Arc<dyn Fn() + Send + Sync>,
    reading: JoinHandle<()>,
    go: SyncSender<()>,
    server: String,
    /// How long the server took to answer `initialize`.
    latency: Duration,
}

/// The client's own thread: it connects, writes, and watches over each connection's reader.
struct Supervisor {
    config: Config,
    inbox: Sender,
    clock: Clock,
    queue: Receiver<Out>,
    /// Handed to each reader, to say its connection is gone.
    lost: SyncSender<Out>,
    stop: Arc<AtomicBool>,
    /// Counts connections, so a late word from an old reader is told apart.
    link: u64,
    /// The last reason reported for being down, so a retry does not repeat it.
    said: Option<Down>,
    waiting: Arc<asker::Waiting>,
}

/// Where the server leaves word that it was stopped on purpose.
fn stop_marker(socket: &Path) -> PathBuf {
    socket.with_extension("stopped")
}

fn write_line(writer: &mut dyn Write, mut line: String) -> io::Result<()> {
    line.push('\n');
    writer.write_all(line.as_bytes())?;
    writer.flush()
}

impl Supervisor {
    fn run(mut self) {
        let mut wait = BACKOFF.0;
        loop {
            let flow = match self.connect() {
                Ok(conn) => {
                    wait = BACKOFF.0;
                    self.serve(conn)
                }
                Err(why) => self.tell_down(why),
            };
            if flow == Flow::Stop || self.pause(wait) == Flow::Stop {
                return;
            }
            wait = wait.saturating_mul(2).min(BACKOFF.1);
        }
    }

    fn tell(&self, event: WireEvent) -> Result<(), Closed> {
        self.inbox.send(Msg::Wire(event))
    }

    fn now(&self) -> Millis {
        (self.clock)()
    }

    /// A request that never left: its source is told if one waits on it, else the model.
    fn unsent(&self, id: RequestId) -> Result<(), Closed> {
        if self.waiting.answer(&id, Err(Refusal::Unsent)) {
            return Ok(());
        }
        let at = self.now();
        self.tell(WireEvent::Unsent { at, id })
    }

    /// Reports why there is no connection, once per reason.
    fn tell_down(&mut self, why: Down) -> Flow {
        if self.said.as_ref() == Some(&why) {
            return Flow::Go;
        }
        self.said = Some(why.clone());
        let at = self.now();
        match self.tell(WireEvent::Down { at, why }) {
            Ok(()) => Flow::Go,
            Err(Closed) => Flow::Stop,
        }
    }

    /// Opens the link and says `initialize`. The reader starts first and hands back the answer,
    /// so the deadline is a wait on a channel and needs nothing of the stream.
    fn connect(&mut self) -> Result<Conn, Down> {
        let Stream {
            read,
            mut write,
            close,
        } = self.config.link.open()?;
        self.link = self.link.saturating_add(1);
        let (said, heard) = sync_channel(1);
        let (go, gate) = sync_channel(1);
        let reading = {
            let (inbox, clock) = (self.inbox.clone(), Arc::clone(&self.clock));
            let (lost, link, close) = (self.lost.clone(), self.link, Arc::clone(&close));
            let waiting = Arc::clone(&self.waiting);
            let mut reader: Reader = BufReader::with_capacity(64 << 10, read);
            Builder::new()
                .name("yi-wire-read".to_owned())
                .spawn(move || {
                    let answer = hello(&mut reader);
                    let greeted = answer.is_ok();
                    said.send(answer).ok();
                    if greeted && gate.recv().is_ok() {
                        self::read(reader, &inbox, &clock, &close, &lost, link, &waiting);
                        // Invariant: calls are written only once `go` is sent, so none rode a link that never read.
                        waiting.lose_all();
                    }
                })
        };
        let reading = match reading {
            Ok(reading) => reading,
            Err(error) => {
                close();
                return Err(Down::Closed(error.to_string()));
            }
        };
        let asked = Instant::now();
        let answered = write_line(&mut write, initialize(self.config.client))
            .map_err(|error| Down::Handshake(error.to_string()))
            .and_then(|()| match heard.recv_timeout(HANDSHAKE) {
                Ok(answer) => answer,
                Err(RecvTimeoutError::Timeout) => {
                    Err(Down::Handshake("no answer in time".to_owned()))
                }
                Err(RecvTimeoutError::Disconnected) => {
                    Err(Down::Handshake("the reader ended".to_owned()))
                }
            })
            .and_then(|answer| greeted(&answer));
        match answered {
            Ok(server) => Ok(Conn {
                writer: write,
                close,
                reading,
                go,
                server,
                latency: asked.elapsed(),
            }),
            Err(why) => {
                // Invariant: the reader is parked on `gate` or in `read`; dropping `go` wakes the
                // one and `close` the other, so the join returns.
                drop(go);
                close();
                reading.join().ok();
                Err(why)
            }
        }
    }

    /// Waits before the next try, turning away what is asked meanwhile: it cannot be sent.
    fn pause(&mut self, wait: Duration) -> Flow {
        let Some(deadline) = Instant::now().checked_add(wait) else {
            return Flow::Go;
        };
        while !self.stop.load(Ordering::Relaxed) {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.queue.recv_timeout(left) {
                // A request while down is someone waiting: try the server now, not at the deadline.
                Ok(Out::Send(request)) => {
                    let Some(id) = request.id else {
                        return Flow::Go;
                    };
                    if self.unsent(id).is_err() {
                        return Flow::Stop;
                    }
                    return Flow::Go;
                }
                Ok(Out::Lost { .. }) => {}
                Ok(Out::Stop) | Err(RecvTimeoutError::Disconnected) => return Flow::Stop,
                Err(RecvTimeoutError::Timeout) => return Flow::Go,
            }
        }
        Flow::Stop
    }

    /// Keeps one connection: writes what is asked and waits for word that the reader ended.
    fn serve(&mut self, conn: Conn) -> Flow {
        let Conn {
            mut writer,
            close,
            reading,
            go,
            server,
            latency,
        } = conn;
        self.said = None;
        let at = self.now();
        let latency = Some(Millis(
            u64::try_from(latency.as_millis()).unwrap_or(u64::MAX),
        ));
        let up = WireEvent::Up {
            at,
            server,
            latency,
        };
        // Up is told before the reader passes a frame on, so no frame finds the link down.
        let end = match self.tell(up) {
            Ok(()) => {
                go.send(()).ok();
                self.write(&mut writer)
            }
            Err(Closed) => Ok(()),
        };
        // Closing the link ends the reader's blocked read; then it is safe to wait for it.
        drop(go);
        close();
        reading.join().ok();
        match end {
            Ok(()) => Flow::Stop,
            Err(why) => self.tell_down(why),
        }
    }

    /// Writes requests until the app stops the client (`Ok`) or the connection is lost.
    fn write(&mut self, writer: &mut dyn Write) -> Result<(), Down> {
        let mut poll = self.config.poll.map(|every| (Instant::now(), every));
        while !self.stop.load(Ordering::Relaxed) {
            let next = match poll {
                Some((due, _)) => {
                    let left = due.saturating_duration_since(Instant::now());
                    self.queue.recv_timeout(left)
                }
                None => self
                    .queue
                    .recv()
                    .map_err(|_| RecvTimeoutError::Disconnected),
            };
            match next {
                Ok(Out::Send(Request { id, line })) => {
                    if let Err(error) = write_line(writer, line) {
                        // A frame cut off mid-write is no frame: told unsent before the loss.
                        if let Some(id) = id {
                            self.unsent(id).ok();
                        }
                        return Err(Down::Closed(error.to_string()));
                    }
                }
                Ok(Out::Lost { link, why }) if link == self.link => return Err(why),
                Ok(Out::Lost { .. }) => {}
                Ok(Out::Stop) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Err(RecvTimeoutError::Timeout) => {
                    let at = self.now();
                    if self.tell(WireEvent::Poll { at }).is_err() {
                        return Ok(());
                    }
                    // The next poll is a whole interval from now: a missed one is not made up.
                    poll = poll
                        .and_then(|(_, every)| Some((Instant::now().checked_add(every)?, every)));
                }
            }
        }
        Ok(())
    }
}

/// The `initialize` line: protocol 2, this client's name and version, and its `_yi/*` revisions.
fn initialize(client: &str) -> String {
    let info = json!({"name": client, "version": env!("CARGO_PKG_VERSION")});
    let yi = json!({"revisions": REVISIONS});
    let params = json!({"protocolVersion": PROTOCOL, "clientInfo": info, "_meta": {"yi": yi}});
    json!({"jsonrpc": "2.0", "id": HELLO, "method": "initialize", "params": params}).to_string()
}

/// Reads up to the answer to `initialize`; nothing else is expected this early, so it is passed over.
fn hello(reader: &mut Reader) -> Result<Value, Down> {
    loop {
        let frame = match read_frame(reader, MAX_FRAME) {
            Ok(Some(frame)) => frame,
            Ok(None) => return Err(Down::Handshake("the server hung up".to_owned())),
            Err(ReadError::TooLong { resynced: true, .. }) => continue,
            Err(error) => return Err(Down::Handshake(reason(&error))),
        };
        match serde_json::from_slice::<Value>(&frame) {
            Ok(answer) if answer.get("id").and_then(Value::as_str) == Some(HELLO) => {
                return Ok(answer);
            }
            Ok(_) | Err(_) => {}
        }
    }
}

/// The server's version, if its answer speaks protocol 2; else why it is refused.
fn greeted(answer: &Value) -> Result<String, Down> {
    let version = answer
        .pointer("/result/protocolVersion")
        .and_then(Value::as_u64);
    if version != Some(PROTOCOL) {
        let refusal = answer.pointer("/error/message").and_then(Value::as_str);
        let spoken =
            version.map_or_else(|| "no protocol".to_owned(), |it| format!("protocol {it}"));
        let why = refusal.map_or_else(
            || format!("the server speaks {spoken}, this app protocol {PROTOCOL}"),
            |refusal| shown(refusal).take(200).collect(),
        );
        return Err(Down::Handshake(why));
    }
    let server = answer
        .pointer("/result/info/version")
        .and_then(Value::as_str);
    Ok(shown(server.unwrap_or_default()).take(64).collect())
}

/// The server's own words as the app may show them: it is another machine once a link is far.
fn shown(said: &str) -> impl Iterator<Item = char> + '_ {
    said.chars().filter(|c| !c.is_control() && !hidden(*c))
}

/// A read error's words, with its cause: `io::Error` carries the system's own text.
fn reason(error: &ReadError) -> String {
    match error {
        ReadError::Io(cause) => format!("{error}: {cause}"),
        ReadError::TooLong { .. } | ReadError::Truncated { .. } => error.to_string(),
    }
}

/// The reader thread: every frame the server sends, decoded, stamped and handed to the UI, but an
/// answer a source waits on, which goes to that source. A UI that falls behind slows this thread.
fn read(
    mut reader: Reader,
    inbox: &Sender,
    clock: &Clock,
    close: &Arc<dyn Fn() + Send + Sync>,
    lost: &SyncSender<Out>,
    link: u64,
    waiting: &asker::Waiting,
) {
    let why = loop {
        let event = match read_frame(&mut reader, MAX_FRAME) {
            Ok(Some(line)) => match Frame::decode(&line) {
                Ok(Frame::Reply { id, result }) if waiting.waits(&id) => {
                    waiting.answer(&id, result);
                    continue;
                }
                Ok(Frame::Other(raw)) if waiting.tell(&raw) => continue,
                Ok(frame) => WireEvent::Frame {
                    at: clock(),
                    frame: Box::new(frame),
                },
                Err(bad) => WireEvent::Bad {
                    at: clock(),
                    why: bad.to_string(),
                },
            },
            Ok(None) => break "the server hung up".to_owned(),
            Err(error @ ReadError::TooLong { resynced: true, .. }) => WireEvent::Bad {
                at: clock(),
                why: error.to_string(),
            },
            Err(error) => break reason(&error),
        };
        if inbox.send(Msg::Wire(event)).is_err() {
            return;
        }
    };
    let why = Down::Closed(why);
    // Invariant: never wait here, for the writer may be waiting for this thread to end. If
    // its queue is full it is writing, and on a closed link that fails and tells it.
    close();
    lost.try_send(Out::Lost { link, why }).ok();
}
