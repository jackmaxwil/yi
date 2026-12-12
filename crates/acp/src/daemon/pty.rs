//! A person's shell on the host, for a paired device with no machine of its own to run one on.
//! The daemon holds the PTY and a ring of its last output; a link that drops leaves both.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use rustix::process::{Pid, Signal, WaitId, WaitidOptions, kill_process, kill_process_group};
use serde_json::{Map, Value, json};
use tokio::sync::Notify;
use tokio::sync::mpsc::{WeakSender, error::TrySendError as Refused};
use yi_types::acp_pty::{
    AcpPtyOutput, AcpPtyParams, AcpPtyResult, PTY_CLOSE_METHOD, PTY_ENDED, PTY_INPUT_METHOD,
    PTY_METHOD, PTY_OPEN_METHOD, PTY_RESIZE_METHOD,
};

use super::{ClientId, Origin, Supervisor, error_frame, result_frame};

/// Output bytes a shell keeps for a client that is away or slow; older bytes are a gap.
pub(crate) const RING: usize = 256 * 1024;
/// Output bytes one `_yi/pty` frame carries.
const CHUNK: usize = 16 * 1024;
/// Frames of any kind a client may have unread before a shell holds its output back for it.
const QUEUED: usize = 16;
/// Shells one session holds, one device holds, and the daemon holds; one more is refused.
pub(crate) const PER_SESSION: usize = 4;
pub(crate) const PER_DEVICE: usize = 8;
pub(crate) const IN_ALL: usize = 32;
/// Input bytes one `_yi/pty_input` carries, as base64 text.
const INPUT_MAX: usize = 64 * 1024;
const WRITE_QUEUE: usize = 64;
/// The widest and tallest a shell is sized.
const WIDEST: u16 = 1000;
const TICK: Duration = Duration::from_millis(10);
/// Ticks a hung-up session has to leave its terminal before it is killed.
const GRACE_TICKS: u32 = 30;
const RETRY: Duration = Duration::from_millis(50);
/// Not allowed, as the pairing verbs refuse.
const REFUSED: i64 = -32002;
const BAD: i64 = -32602;

type Refusal = (i64, String);

/// Which shell: a device's shells are its own, so its name is part of what names one.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Key {
    session: String,
    owner: String,
    id: String,
}

type Open = Arc<Mutex<HashMap<Key, Terminal>>>;

#[derive(Default)]
pub(super) struct Terminals {
    open: Open,
    made: u64,
}

/// Hangs up every shell `which` picks, off this thread: a hangup waits out a grace.
fn end(open: &Mutex<HashMap<Key, Terminal>>, which: impl Fn(&Key, &Terminal) -> bool) {
    let mut held = lock(open);
    let keys: Vec<Key> = (held.iter())
        .filter(|(key, terminal)| which(key, terminal))
        .map(|(key, _)| key.clone())
        .collect();
    let gone: Vec<Terminal> = keys.iter().filter_map(|key| held.remove(key)).collect();
    drop(held);
    if !gone.is_empty() {
        let _detached = std::thread::Builder::new().spawn(move || drop(gone));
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
    /// The shell itself is gone, though a job of its may still hold the terminal.
    exited: bool,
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

/// Sends each watcher what the ring holds past its place. `(behind, closed, exited)`: whether
/// one could not take it all yet, whether the shell was closed, and whether it left by itself.
fn flush(shared: &Shared, key: &Key) -> (bool, bool, bool) {
    let mut state = lock(&shared.state);
    let (start, head, closed) = (state.start, state.head(), state.closed);
    let (ended, exited) = (state.eof || closed, state.exited);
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
                session_id: key.session.clone(),
                terminal_id: key.id.clone(),
                seq: from,
                data: yi_types::encoding::base64(&chunk),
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
    (behind, closed, exited)
}

/// One shell's sender, from its first open until it is closed. A shell that left by itself is
/// taken out of `open` here at once, which frees its place and ends what it left running.
async fn pump(shared: Arc<Shared>, key: Key, open: Weak<Mutex<HashMap<Key, Terminal>>>) {
    loop {
        let (behind, closed, exited) = flush(&shared, &key);
        if closed {
            return;
        }
        if exited && let Some(open) = open.upgrade() {
            end(&open, |held, terminal| {
                *held == key && Arc::ptr_eq(&terminal.shared, &shared)
            });
        }
        if behind {
            let _woken_or_due = tokio::time::timeout(RETRY, shared.wake.notified()).await;
        } else {
            shared.wake.notified().await;
        }
    }
}

pub(super) struct Terminal {
    master: File,
    writes: SyncSender<Vec<u8>>,
    /// Invariant: reaped only in `drop`, so its pid still names its session until then.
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

/// Every process whose session is `shell`'s: the shell, its jobs in front and behind, and what
/// they started. The list is `/proc` where there is one and `ps` where there is not.
#[expect(
    clippy::disallowed_methods,
    reason = "macOS has no /proc: the process list is ps by absolute path, read and nothing else"
)]
fn members(shell: Pid) -> Vec<Pid> {
    let listed: Vec<String> = match std::fs::read_dir("/proc") {
        Ok(entries) => entries
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect(),
        Err(_) => {
            let ps = Command::new("/bin/ps").args(["-axo", "pid="]).output();
            let text = ps.map(|out| String::from_utf8_lossy(&out.stdout).into_owned());
            let text = text.unwrap_or_default();
            text.split_whitespace().map(str::to_owned).collect()
        }
    };
    let pids = listed.iter().filter_map(|pid| pid.parse::<i32>().ok());
    pids.filter_map(Pid::from_raw)
        .filter(|pid| rustix::process::getsid(Some(*pid)).ok() == Some(shell))
        .collect()
}

impl Terminal {
    /// `yi __pty <shell>` in `cwd`: the shim makes the shell a session leader on the PTY.
    #[expect(
        clippy::disallowed_methods,
        reason = "the person's own shell, through this binary's PTY shim by absolute path"
    )]
    fn start(yi: &Path, shell: &Path, cwd: &Path, size: (u16, u16)) -> std::io::Result<Self> {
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
            master,
            writes,
            child,
            shared: Arc::default(),
        };
        let (mut reader, mut writer) = (terminal.master.try_clone()?, terminal.master.try_clone()?);
        let (feed, gone) = (Arc::clone(&terminal.shared), Arc::clone(&terminal.shared));
        // ponytail: this thread lives until the last process on the terminal goes, so a process
        // that took a session of its own (setsid) and kept the terminal keeps a thread and an fd.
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
        let shell = Pid::from_child(&terminal.child);
        // Invariant: this waits without reaping, so the shell's pid names its session until `drop`.
        std::thread::Builder::new().spawn(move || {
            let left = WaitidOptions::EXITED | WaitidOptions::NOWAIT;
            let _exited_or_reaped = rustix::process::waitid(WaitId::Pid(shell), left);
            lock(&gone.state).exited = true;
            gone.wake.notify_one();
        })?;
        Ok(terminal)
    }

    /// Adds `client` at byte `after`, or at the oldest byte kept; the byte it starts at.
    fn watch(&self, client: ClientId, sink: WeakSender<String>, after: Option<u64>) -> u64 {
        let mut state = lock(&self.shared.state);
        let (start, head) = (state.start, state.head());
        state.watchers.retain(|watcher| watcher.client != client);
        state.watchers.push(Watcher {
            client,
            sink,
            at: after.unwrap_or(start).min(head),
            told_end: false,
        });
        drop(state);
        self.shared.wake.notify_one();
        after.unwrap_or(start).clamp(start, head)
    }

    fn wait_for_eof(&self, ticks: u32) {
        let mut waited = 0_u32;
        while !lock(&self.shared.state).eof && waited < ticks {
            std::thread::sleep(TICK);
            waited = waited.saturating_add(1);
        }
    }
}

impl Drop for Terminal {
    /// Incident: a command that ignores its hangup outlives the connection that started it, in
    /// front or behind (`&`), so the whole session is hung up and then killed, not one group.
    fn drop(&mut self) {
        let shell = Pid::from_child(&self.child);
        // Invariant: the shell is not reaped yet, so a process that reads as its session is one
        // of its own. One that took a session of its own (setsid) is no longer, and is left.
        let signal = |signal: Signal| {
            let _gone = kill_process_group(shell, signal);
            for pid in members(shell) {
                let _gone = kill_process(pid, signal);
            }
        };
        signal(Signal::Hup);
        self.wait_for_eof(GRACE_TICKS);
        signal(Signal::Kill);
        let _dead = self.child.kill();
        let _reaped = self.child.wait();
        // The reader ends once nothing holds the terminal, so the last output is sent first.
        self.wait_for_eof(GRACE_TICKS);
        lock(&self.shared.state).closed = true;
        self.shared.wake.notify_one();
    }
}

impl Supervisor {
    /// Answers a `_yi/pty_*` verb, true when it was one. A session that is closed or deleted
    /// takes its shells with it, and a device that is unpaired loses its own at once.
    pub(super) fn pty(
        &mut self,
        client: ClientId,
        id: Option<&Value>,
        method: &str,
        frame: &Value,
    ) -> bool {
        let params = crate::method::params_of(frame);
        let named = |field: &str| params.get(field).and_then(Value::as_str).unwrap_or("");
        match method {
            "session/close" | "session/delete" => {
                let session = named("sessionId");
                end(&self.terminals.open, |key, _| key.session == session);
                return false;
            }
            "_yi/unpair" => {
                if self.refuse_peer(client, method, "").is_none() {
                    let device = named("name");
                    end(&self.terminals.open, |key, _| key.owner == device);
                }
                return false;
            }
            _ if !method.starts_with("_yi/pty_") => return false,
            _ => {}
        }
        let answer = match serde_json::from_value::<AcpPtyParams>(params.clone()) {
            Ok(asked) => self.pty_call(client, method, &asked),
            Err(error) => Err((BAD, format!("{method} cannot read its params: {error}"))),
        };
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
        end(&self.terminals.open, |key, _| {
            (sessions.get(&key.session)).is_none_or(|entry| entry.root == root)
        });
    }

    /// Invariant: a shell is a paired device's, reached by that device alone. A client on this
    /// machine's socket, or one with no origin record, is refused; this call attaches nobody.
    fn pty_owner(&self, client: ClientId, method: &str, session: &str) -> Result<String, Refusal> {
        let device = match self.origins.get(&client) {
            Some(Origin::Peer(device)) => device,
            Some(Origin::Local) => {
                let why = format!(
                    "{method} runs the person's shell outside the sandbox, so it is refused \
                     for a client on this machine's own socket; only a paired device may use \
                     a terminal, and this machine has a shell of its own"
                );
                return Err((REFUSED, why));
            }
            None => {
                let why = format!(
                    "{method} is refused: the daemon has no record of where this connection \
                     came from, and only a paired device may use a terminal"
                );
                return Err((REFUSED, why));
            }
        };
        let attached =
            (self.sessions.get(session)).is_some_and(|entry| entry.attached.contains(&client));
        if !attached {
            let why = format!(
                "{method} is refused: a terminal runs only on a session this client is attached \
                 to, and {device} is not attached to {session:?}; resume the session first"
            );
            return Err((REFUSED, why));
        }
        Ok(device.clone())
    }

    fn pty_call(
        &mut self,
        client: ClientId,
        method: &str,
        asked: &AcpPtyParams,
    ) -> Result<Value, Refusal> {
        let session = asked.session_id.as_str();
        let owner = self.pty_owner(client, method, session)?;
        if method == PTY_OPEN_METHOD {
            return self.pty_open(client, owner, asked);
        }
        let id = asked.terminal_id.clone().unwrap_or_default();
        let key = Key {
            session: session.to_owned(),
            owner,
            id,
        };
        if method == PTY_CLOSE_METHOD {
            end(&self.terminals.open, |held, _| *held == key);
            return Ok(crate::method::empty());
        }
        let open = lock(&self.terminals.open);
        let Some(terminal) = open.get(&key) else {
            let (device, id) = (&key.owner, &key.id);
            let why = format!("{device} holds no terminal {id:?} on session {session}; open one");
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
                rustix::termios::tcsetwinsize(&terminal.master, size)
                    .map_err(|_| (REFUSED, "the terminal took no new size"))
            }
            _ => Err((-32601, "no such terminal verb")),
        }
        .map(|()| crate::method::empty())
        .map_err(|(code, why)| (code, format!("{method}: {why}")))
    }

    /// The cap this open would pass, said by its name and number, if any.
    fn pty_full(&self, key: &Key) -> Option<String> {
        let open = lock(&self.terminals.open);
        let count = |which: &dyn Fn(&Key) -> bool| open.keys().filter(|held| which(held)).count();
        let (session, device) = (&key.session, &key.owner);
        let caps: [(usize, usize, String); 3] = [
            (
                count(&|held| held.session == key.session),
                PER_SESSION,
                format!(
                    "session {session} already holds {PER_SESSION} terminals, the most one session may (PER_SESSION = {PER_SESSION})"
                ),
            ),
            (
                count(&|held| held.owner == key.owner),
                PER_DEVICE,
                format!(
                    "{device} already holds {PER_DEVICE} terminals, the most one device may (PER_DEVICE = {PER_DEVICE})"
                ),
            ),
            (
                open.len(),
                IN_ALL,
                format!(
                    "this host already runs {IN_ALL} terminals, the most it will (IN_ALL = {IN_ALL})"
                ),
            ),
        ];
        let hit = caps.into_iter().find(|(held, cap, _)| held >= cap);
        hit.map(|(_, _, said)| format!("{said}; close one with {PTY_CLOSE_METHOD} first"))
    }

    /// Attaches to the device's shell of that name, or starts it. Invariant: an open that reads
    /// on (`after`) never starts one, so a shell that ended is not replaced behind the person.
    fn pty_open(
        &mut self,
        client: ClientId,
        owner: String,
        asked: &AcpPtyParams,
    ) -> Result<Value, Refusal> {
        let session = asked.session_id.clone();
        let sink = (self.clients.get(&client)).map(tokio::sync::mpsc::Sender::downgrade);
        let sink = sink.ok_or_else(|| (REFUSED, "this connection is closed".to_owned()))?;
        let plain = |id: &str| {
            let letters = id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
            (1..=64).contains(&id.len()) && letters
        };
        if asked.terminal_id.as_deref().is_some_and(|id| !plain(id)) {
            let why = "terminalId is 1 to 64 letters, digits, - or _";
            return Err((BAD, why.to_owned()));
        }
        let id = match &asked.terminal_id {
            Some(id) => id.clone(),
            None => {
                self.terminals.made = self.terminals.made.wrapping_add(1);
                format!("t{}", self.terminals.made)
            }
        };
        let key = Key { session, owner, id };
        if let Some(held) = lock(&self.terminals.open).get(&key) {
            if let (Some(cols), Some(rows)) = (asked.cols, asked.rows) {
                let _same_size = rustix::termios::tcsetwinsize(&held.master, winsize(cols, rows));
            }
            let seq = held.watch(client, sink, asked.after);
            return Ok(opened(&key.id, seq, false));
        }
        if asked.after.is_some() {
            let id = &key.id;
            let why = format!(
                "terminal {id:?} {PTY_ENDED}; open it without `after` to start a new shell"
            );
            return Err((REFUSED, why));
        }
        if let Some(full) = self.pty_full(&key) {
            return Err((REFUSED, full));
        }
        let root = self
            .sessions
            .get(&key.session)
            .map(|entry| entry.root.clone());
        let root = PathBuf::from(root.unwrap_or_default());
        let yi = self.swap.image.spawned().to_path_buf();
        let size = (asked.cols.unwrap_or(80), asked.rows.unwrap_or(24));
        let terminal = Terminal::start(&yi, &login_shell(), &root, size).map_err(|error| {
            let why = format!("the shell did not start in {}: {error}", root.display());
            (REFUSED, why)
        })?;
        let seq = terminal.watch(client, sink, None);
        let held = Arc::downgrade(&self.terminals.open);
        tokio::spawn(pump(Arc::clone(&terminal.shared), key.clone(), held));
        let reply = opened(&key.id, seq, true);
        lock(&self.terminals.open).insert(key, terminal);
        Ok(reply)
    }
}

fn opened(id: &str, seq: u64, started: bool) -> Value {
    let result = AcpPtyResult {
        terminal_id: id.to_owned(),
        seq,
        started,
        extra: Map::new(),
    };
    serde_json::to_value(result).unwrap_or_default()
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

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
