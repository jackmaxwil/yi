//! A person's shell on the host, for a client with no machine of its own to run one on. The
//! daemon holds the PTY and a ring of its last output; a link that drops leaves both as they were.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::{Map, Value, json};
use tokio::sync::Notify;
use tokio::sync::mpsc::{WeakSender, error::TrySendError as Refused};
use yi_types::acp_method::{
    AcpPtyOutput, AcpPtyParams, AcpPtyResult, PTY_CLOSE_METHOD, PTY_INPUT_METHOD, PTY_METHOD,
    PTY_OPEN_METHOD, PTY_RESIZE_METHOD,
};

use super::{ClientId, Supervisor, error_frame, result_frame};

/// Output bytes a shell keeps for a client that is away or slow; older bytes are a gap.
pub(crate) const RING: usize = 256 * 1024;
/// Output bytes one `_yi/pty` frame carries.
const CHUNK: usize = 16 * 1024;
/// Frames of any kind a client may have unread before a shell holds its output back for it.
const QUEUED: usize = 16;
/// Shells one session holds; one more is refused until one is closed.
pub(crate) const PER_SESSION: usize = 4;
/// Input bytes one `_yi/pty_input` carries, as base64 text.
const INPUT_MAX: usize = 64 * 1024;
const WRITE_QUEUE: usize = 64;
/// The widest and tallest a shell is sized.
const WIDEST: u16 = 1000;
const TICK: Duration = Duration::from_millis(10);
/// Ticks a hung-up shell has to leave its terminal before it is killed.
const GRACE_TICKS: u32 = 30;
const RETRY: Duration = Duration::from_millis(50);
/// Not allowed, as the pairing verbs refuse.
const REFUSED: i64 = -32002;
const BAD: i64 = -32602;

type Refusal = (i64, String);

#[derive(Default)]
pub(super) struct Terminals {
    open: HashMap<String, Terminal>,
    made: u64,
}

impl Terminals {
    /// Hangs up every shell `which` picks, off this thread: a hangup waits out a grace.
    pub(super) fn end(&mut self, which: impl Fn(&str, &Terminal) -> bool) {
        let ids: Vec<String> = (self.open.iter())
            .filter(|(id, terminal)| which(id, terminal))
            .map(|(id, _)| id.clone())
            .collect();
        let gone: Vec<Terminal> = ids.iter().filter_map(|id| self.open.remove(id)).collect();
        if !gone.is_empty() {
            let _detached = std::thread::Builder::new().spawn(move || drop(gone));
        }
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Notify,
}

#[derive(Default)]
struct State {
    ring: VecDeque<u8>,
    /// Bytes the shell wrote before the ring's first.
    start: u64,
    /// The terminal has no process left on it.
    eof: bool,
    closed: bool,
    watchers: Vec<Watcher>,
}

struct Watcher {
    client: ClientId,
    /// Invariant: weak, so a client the daemon dropped (an unpaired device) is not kept open here.
    sink: WeakSender<String>,
    at: u64,
    told_end: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn wide(len: usize) -> u64 {
    u64::try_from(len).unwrap_or(u64::MAX)
}

impl State {
    fn head(&self) -> u64 {
        self.start.saturating_add(wide(self.ring.len()))
    }

    fn take(&mut self, bytes: &[u8]) {
        self.ring.extend(bytes);
        let over = self.ring.len().saturating_sub(RING);
        self.ring.drain(..over);
        self.start = self.start.saturating_add(wide(over));
    }
}

/// Sends each watcher what the ring holds past its place. `(behind, closed)`: whether one could
/// not take it all yet, and whether the shell was closed.
fn flush(shared: &Shared, session: &str, terminal: &str) -> (bool, bool) {
    let mut state = lock(&shared.state);
    let (start, head, closed) = (state.start, state.head(), state.closed);
    let ended = state.eof || closed;
    let mut behind = false;
    let State { ring, watchers, .. } = &mut *state;
    watchers.retain_mut(|watcher| {
        let Some(sink) = watcher.sink.upgrade() else {
            return false;
        };
        loop {
            let from = watcher.at.clamp(start, head);
            let gap = from.saturating_sub(watcher.at);
            let skip = usize::try_from(from.saturating_sub(start)).unwrap_or(usize::MAX);
            let chunk: Vec<u8> = ring.iter().skip(skip).take(CHUNK).copied().collect();
            let next = from.saturating_add(wide(chunk.len()));
            let end = ended && !watcher.told_end && next == head;
            if chunk.is_empty() && gap == 0 && !end {
                return true;
            }
            if sink.max_capacity().saturating_sub(sink.capacity()) >= QUEUED {
                behind = true;
                return true;
            }
            let output = AcpPtyOutput {
                session_id: session.to_owned(),
                terminal_id: terminal.to_owned(),
                seq: from,
                data: encode(&chunk),
                gap: (gap > 0).then_some(gap),
                ended: end,
                extra: Map::new(),
            };
            let line = json!({"jsonrpc": "2.0", "method": PTY_METHOD, "params": output});
            match sink.try_send(line.to_string()) {
                Ok(()) => {
                    watcher.at = next;
                    watcher.told_end |= end;
                }
                Err(Refused::Full(_)) => {
                    behind = true;
                    return true;
                }
                Err(Refused::Closed(_)) => return false,
            }
        }
    });
    (behind, closed)
}

/// One shell's sender: runs from its first open until it is closed.
async fn pump(shared: Arc<Shared>, session: String, terminal: String) {
    loop {
        let (behind, closed) = flush(&shared, &session, &terminal);
        if closed {
            return;
        }
        if behind {
            let _woken_or_due = tokio::time::timeout(RETRY, shared.wake.notified()).await;
        } else {
            shared.wake.notified().await;
        }
    }
}

pub(super) struct Terminal {
    pub(super) session: String,
    master: File,
    writes: SyncSender<Vec<u8>>,
    /// Invariant: reaped only in `drop`, so its pid still names its group and session until then.
    child: Child,
    shared: Arc<Shared>,
}

fn winsize(cols: u16, rows: u16) -> rustix::termios::Winsize {
    rustix::termios::Winsize {
        ws_row: rows.clamp(1, WIDEST),
        ws_col: cols.clamp(1, WIDEST),
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

/// The person's login shell as the daemon's own environment names it, by absolute path.
fn login_shell() -> PathBuf {
    let named = std::env::var_os("SHELL").map(PathBuf::from);
    named
        .filter(|shell| shell.is_absolute())
        .unwrap_or_else(|| PathBuf::from("/bin/sh"))
}

impl Terminal {
    /// `yi __pty <shell>` in `cwd`: the shim makes the shell a session leader on the PTY.
    #[expect(
        clippy::disallowed_methods,
        reason = "the person's own shell, through this binary's PTY shim by absolute path"
    )]
    fn start(
        yi: &Path,
        shell: &Path,
        cwd: &Path,
        session: &str,
        size: (u16, u16),
    ) -> std::io::Result<Self> {
        use rustix::fs::{Mode, OFlags};
        // Incident: a daemon that leads its session (launchd, setsid) took the PTY as its own
        // terminal by opening it, and the shim's claim on it failed: "Operation not permitted".
        let flags = rustix::pty::OpenptFlags::RDWR | rustix::pty::OpenptFlags::NOCTTY;
        let master = rustix::pty::openpt(flags)?;
        rustix::io::fcntl_setfd(&master, rustix::io::FdFlags::CLOEXEC)?;
        rustix::pty::grantpt(&master)?;
        rustix::pty::unlockpt(&master)?;
        let name = rustix::pty::ptsname(&master, Vec::new())?;
        let open = OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC;
        let slave = File::from(rustix::fs::open(name, open, Mode::empty())?);
        rustix::termios::tcsetwinsize(&master, winsize(size.0, size.1))?;
        let mut command = Command::new(yi);
        // Incident: a daemon started by launchd has no LANG, and zsh then echoes typed 日本 as bytes.
        if std::env::var_os("LANG").is_none() {
            command.env("LANG", "en_US.UTF-8");
        }
        let child = command
            .arg("__pty")
            .arg(shell)
            .current_dir(cwd)
            .env("TERM", "xterm-256color")
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave))
            .spawn()?;
        let master = File::from(master);
        let (writes, pending) = sync_channel::<Vec<u8>>(WRITE_QUEUE);
        let terminal = Self {
            session: session.to_owned(),
            master,
            writes,
            child,
            shared: Arc::default(),
        };
        let (mut reader, mut writer) = (terminal.master.try_clone()?, terminal.master.try_clone()?);
        let feed = Arc::clone(&terminal.shared);
        // ponytail: this thread lives until the last process on the terminal goes, so a job
        // that outlived a hangup by leaving the shell's session keeps one thread and one fd.
        std::thread::Builder::new().spawn(move || {
            let mut buf = [0_u8; 8192];
            loop {
                let read = match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(read) => read,
                    Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                lock(&feed.state).take(buf.get(..read).unwrap_or_default());
                feed.wake.notify_one();
            }
            lock(&feed.state).eof = true;
            feed.wake.notify_one();
        })?;
        std::thread::Builder::new().spawn(move || {
            for bytes in pending {
                if writer.write_all(&bytes).is_err() {
                    break;
                }
            }
        })?;
        Ok(terminal)
    }

    /// Adds `client` at byte `after`, or at the oldest byte kept; the byte it starts at.
    fn watch(&self, client: ClientId, sink: WeakSender<String>, after: Option<u64>) -> u64 {
        let mut state = lock(&self.shared.state);
        let at = after.unwrap_or(state.start).min(state.head());
        state.watchers.retain(|watcher| watcher.client != client);
        state.watchers.push(Watcher {
            client,
            sink,
            at,
            told_end: false,
        });
        drop(state);
        self.shared.wake.notify_one();
        at.max(lock(&self.shared.state).start)
    }

    fn ended(&self) -> bool {
        lock(&self.shared.state).eof
    }
}

impl Drop for Terminal {
    /// Incident: a command that ignores its hangup outlives the connection that started it, so
    /// closing the PTY is not enough: the shell's group and the foreground job's are killed.
    fn drop(&mut self) {
        lock(&self.shared.state).closed = true;
        self.shared.wake.notify_one();
        // ponytail: a job that left the shell's session (setsid, nohup in the background) is not
        // found, as under sshd; a Linux /proc walk by session id would find it.
        let shell = Pid::from_child(&self.child);
        let front = rustix::termios::tcgetpgrp(&self.master).ok();
        let signal = |signal: Signal| {
            let _gone = kill_process_group(shell, signal);
            // Invariant: the shell is not reaped yet, so its pid is still its session's id and
            // a group that reads as that session's is one of its jobs, never a reused number.
            let ours = |group: &Pid| rustix::process::getsid(Some(*group)).ok() == Some(shell);
            if let Some(front) = front.filter(|group| *group != shell && ours(group)) {
                let _gone = kill_process_group(front, signal);
            }
        };
        signal(Signal::Hup);
        let mut ticks = 0_u32;
        while !self.ended() && ticks < GRACE_TICKS {
            std::thread::sleep(TICK);
            ticks = ticks.saturating_add(1);
        }
        signal(Signal::Kill);
        let _dead = self.child.kill();
        let _reaped = self.child.wait();
    }
}

impl Supervisor {
    /// Answers a `_yi/pty_*` verb, true when it was one; a session that is closed or deleted
    /// takes its shells with it.
    pub(super) fn pty(
        &mut self,
        client: ClientId,
        id: Option<&Value>,
        method: &str,
        frame: &Value,
    ) -> bool {
        let ends = matches!(method, "session/close" | "session/delete");
        if !ends && !method.starts_with("_yi/pty_") {
            return false;
        }
        let asked: AcpPtyParams = crate::method::parse(crate::method::params_of(frame));
        if ends {
            self.terminals
                .end(|_, terminal| terminal.session == asked.session_id);
            return false;
        }
        let answer = self.pty_call(client, method, asked);
        if let Some(id) = id.cloned() {
            let line = match answer {
                Ok(result) => result_frame(id, result),
                Err((code, why)) => error_frame(id, code, &why),
            };
            self.send_client(client, line);
        }
        true
    }

    /// A worker that exits ends its sessions, and their shells with them.
    pub(super) fn pty_end_root(&mut self, root: &str) {
        let sessions = &self.sessions;
        let of_root = |_: &str, terminal: &Terminal| {
            (sessions.get(&terminal.session)).is_none_or(|entry| entry.root == root)
        };
        self.terminals.end(of_root);
    }

    /// Invariant: a client with no origin record is refused, never read as local, and a shell
    /// is reached only by a client attached to its session: this call attaches nobody.
    fn pty_call(
        &mut self,
        client: ClientId,
        method: &str,
        asked: AcpPtyParams,
    ) -> Result<Value, Refusal> {
        let session = asked.session_id.as_str();
        let known = self.origins.contains_key(&client);
        let entry = self.sessions.get(session).filter(|_| known);
        let Some(entry) = entry.filter(|entry| entry.attached.contains(&client)) else {
            let why = format!(
                "{method} is refused: a terminal runs only on a session this client is attached \
                 to, and it is not attached to {session:?}; resume the session first"
            );
            return Err((REFUSED, why));
        };
        if method == PTY_OPEN_METHOD {
            let root = PathBuf::from(&entry.root);
            return self.pty_open(client, &root, &asked);
        }
        let id = asked.terminal_id.as_deref().unwrap_or_default();
        if method == PTY_CLOSE_METHOD {
            (self.terminals).end(|held, terminal| held == id && terminal.session == session);
            return Ok(crate::method::empty());
        }
        let held = self
            .terminals
            .open
            .get(id)
            .filter(|held| held.session == session);
        let Some(terminal) = held else {
            let why = format!("session {session} holds no terminal {id:?}; open one first");
            return Err((BAD, why));
        };
        match method {
            PTY_INPUT_METHOD => {
                let data = asked.data.as_deref().unwrap_or_default();
                let bytes = (data.len() <= INPUT_MAX)
                    .then(|| decode(data))
                    .flatten()
                    .ok_or_else(|| {
                        let why = format!("data is base64 of at most {INPUT_MAX} characters");
                        (BAD, why)
                    })?;
                terminal.writes.try_send(bytes).map_err(|full| match full {
                    TrySendError::Full(_) => (REFUSED, "input dropped: the shell is not reading"),
                    TrySendError::Disconnected(_) => (REFUSED, "the shell's input is closed"),
                })
            }
            PTY_RESIZE_METHOD => {
                let size = winsize(asked.cols.unwrap_or(80), asked.rows.unwrap_or(24));
                rustix::termios::tcsetwinsize(&terminal.master, size).map_err(|_| (REFUSED, ""))
            }
            _ => Err((-32601, "")),
        }
        .map(|()| crate::method::empty())
        .map_err(|(code, why)| match why {
            "" => (code, format!("{method} could not be carried out")),
            why => (code, why.to_owned()),
        })
    }

    fn pty_open(
        &mut self,
        client: ClientId,
        root: &Path,
        asked: &AcpPtyParams,
    ) -> Result<Value, Refusal> {
        let session = asked.session_id.as_str();
        let sink = self
            .clients
            .get(&client)
            .map(tokio::sync::mpsc::Sender::downgrade);
        let sink = sink.ok_or_else(|| (REFUSED, "this connection is closed".to_owned()))?;
        let named = asked.terminal_id.as_deref();
        let plain = |id: &str| {
            let fits = (1..=64).contains(&id.len());
            fits && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        };
        if named.is_some_and(|id| !plain(id)) {
            let why = "terminalId is 1 to 64 letters, digits, - or _";
            return Err((BAD, why.to_owned()));
        }
        if let Some((id, held)) = named.and_then(|id| self.terminals.open.get_key_value(id)) {
            if held.session != session {
                let why = format!("terminal {id:?} belongs to another session");
                return Err((REFUSED, why));
            }
            if let (Some(cols), Some(rows)) = (asked.cols, asked.rows) {
                let _same_size = rustix::termios::tcsetwinsize(&held.master, winsize(cols, rows));
            }
            let seq = held.watch(client, sink, asked.after);
            return Ok(opened(id, seq));
        }
        let of_session = |held: &Terminal| held.session == session;
        if self
            .terminals
            .open
            .values()
            .filter(|t| of_session(t))
            .count()
            >= PER_SESSION
        {
            self.terminals
                .end(|_, held| of_session(held) && held.ended());
        }
        let live = self
            .terminals
            .open
            .values()
            .filter(|t| of_session(t))
            .count();
        if live >= PER_SESSION {
            let why = format!(
                "session {session} already holds {live} terminals, the most one session may \
                 (PER_SESSION = {PER_SESSION}); close one with {PTY_CLOSE_METHOD} first"
            );
            return Err((REFUSED, why));
        }
        let id = match named {
            Some(id) => id.to_owned(),
            None => loop {
                self.terminals.made = self.terminals.made.wrapping_add(1);
                let id = format!("t{}", self.terminals.made);
                if !self.terminals.open.contains_key(&id) {
                    break id;
                }
            },
        };
        let yi = self.swap.image.spawned().to_path_buf();
        let size = (asked.cols.unwrap_or(80), asked.rows.unwrap_or(24));
        let terminal =
            Terminal::start(&yi, &login_shell(), root, session, size).map_err(|error| {
                (
                    REFUSED,
                    format!("the shell did not start in {}: {error}", root.display()),
                )
            })?;
        let seq = terminal.watch(client, sink, None);
        tokio::spawn(pump(
            Arc::clone(&terminal.shared),
            session.to_owned(),
            id.clone(),
        ));
        let reply = opened(&id, seq);
        self.terminals.open.insert(id, terminal);
        Ok(reply)
    }
}

fn opened(id: &str, seq: u64) -> Value {
    let result = AcpPtyResult {
        terminal_id: id.to_owned(),
        seq,
        extra: Map::new(),
    };
    serde_json::to_value(result).unwrap_or_default()
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
fn encode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len().div_ceil(3).saturating_mul(4));
    for group in bytes.chunks(3) {
        let at = |i: usize| u32::from(group.get(i).copied().unwrap_or(0));
        let word = (at(0) << 16) | (at(1) << 8) | at(2);
        for (place, shift) in [18_u32, 12, 6, 0].into_iter().enumerate() {
            let six = usize::try_from((word >> shift) & 63).unwrap_or(0);
            let letter = ALPHABET.get(six).copied().unwrap_or(b'A');
            text.push(if place <= group.len() {
                char::from(letter)
            } else {
                '='
            });
        }
    }
    text
}

/// The bytes of standard padded base64; none when `text` is anything else.
fn decode(text: &str) -> Option<Vec<u8>> {
    let text = text.as_bytes();
    if !text.len().is_multiple_of(4) {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len() / 4 * 3);
    let groups = text.len() / 4;
    for (n, group) in text.chunks(4).enumerate() {
        let pad = group.iter().rev().take_while(|b| **b == b'=').count();
        if pad > 2 || (pad > 0 && n.saturating_add(1) != groups) {
            return None;
        }
        let mut word = 0_u32;
        for (place, letter) in group.iter().enumerate() {
            let six = match ALPHABET.iter().position(|a| a == letter) {
                Some(six) => u32::try_from(six).ok()?,
                None if *letter == b'=' && place >= 4_usize.saturating_sub(pad) => 0,
                None => return None,
            };
            word = (word << 6) | six;
        }
        let [_, a, b, c] = word.to_be_bytes();
        bytes.extend([a, b, c].into_iter().take(3_usize.saturating_sub(pad)));
    }
    Some(bytes)
}

#[cfg(test)]
mod tests;
