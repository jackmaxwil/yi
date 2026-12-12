//! The saved view: each opened session's stored entries as the host sent them, a recording a
//! session, played at launch to show the last state offline. Deleting it loses nothing.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use yd_core::ids::Millis;
use yd_core::model::Model;
use yd_core::reduce::state;
use yd_core::wire::client::{Clock, Link, Stream};
use yd_core::wire::event::Down;
use yd_core::wire::frame::{Frame, MAX_FRAME, Update};
use yd_core::wire::replay::{Sync, play_line};
use yd_ui::win::{Hub, Win};

#[cfg(test)]
mod tests;

/// Past this the oldest sessions are dropped whole until the folder fits again.
pub const TOTAL_BOUND: u64 = 32 << 20;
/// A session's recording past this is dropped whole. The server caps a replay frame at 8 MiB
/// but replays a long session in many, so one session may fill the folder.
pub const SESSION_BOUND: u64 = TOTAL_BOUND;
const MIB: u64 = 1 << 20;

/// What the folder holds of one session.
#[derive(Debug, Clone, Copy)]
struct Held {
    bytes: u64,
    /// When its last line was written: the file's own time once the app restarts.
    last: Millis,
}

pub struct Cache {
    dir: PathBuf,
    /// The bound of one session's recording, then of the folder.
    bounds: (u64, u64),
    clock: Clock,
    held: BTreeMap<String, Held>,
    /// Sessions dropped whole to stay under a bound, and the last bound that did it.
    dropped: (u32, u64),
}

/// The window's cache, shared with the link's reader thread.
#[derive(Default)]
pub struct Shared(Option<Arc<Mutex<Cache>>>);

impl Cache {
    /// The cache in `dir`, and each session's recording to play. A line a crash cut short is
    /// cut off the file, so the next append starts a whole line.
    pub fn open(dir: PathBuf, bounds: (u64, u64), clock: Clock) -> (Self, Vec<(String, String)>) {
        let mut cache = Self {
            dir,
            bounds,
            clock,
            held: BTreeMap::new(),
            dropped: (0, 0),
        };
        fs::create_dir_all(&cache.dir).ok();
        let names = fs::read_dir(&cache.dir).into_iter().flatten().flatten();
        let names = names.filter_map(|entry| entry.file_name().into_string().ok());
        let sessions: Vec<String> = names
            .filter_map(|name| name.strip_suffix(".jsonl").map(str::to_owned))
            .collect();
        let recordings = sessions
            .into_iter()
            .filter_map(|session| Some((cache.read(&session)?, session)))
            .map(|(text, session)| (session, text))
            .collect();
        (cache, recordings)
    }

    fn path(&self, session: &str) -> PathBuf {
        self.dir.join(format!("{session}.jsonl"))
    }

    fn read(&mut self, session: &str) -> Option<String> {
        let path = self.path(session);
        let bytes = fs::read(&path).ok()?;
        let whole = bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |at| at.saturating_add(1));
        let Some(text) = bytes
            .get(..whole)
            .and_then(|kept| String::from_utf8(kept.to_vec()).ok())
        else {
            self.forget(session);
            return None;
        };
        let file = OpenOptions::new().write(true).open(&path).ok()?;
        let bytes = u64::try_from(text.len()).unwrap_or(u64::MAX);
        file.set_len(bytes).ok()?;
        let modified = file.metadata().and_then(|meta| meta.modified()).ok();
        let since = modified.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
        let last = Millis(since.map_or(0, |at| u64::try_from(at.as_millis()).unwrap_or(u64::MAX)));
        self.held.insert(session.to_owned(), Held { bytes, last });
        Some(text)
    }

    /// Keeps one line from the host if it carries stored entries of a session: a replay from
    /// the start begins the session's recording again; a later part or a commit adds to it.
    fn take(&mut self, line: &[u8]) {
        let Ok(Frame::Update { thread, update }) = Frame::decode(line) else {
            return;
        };
        let start = match &update {
            Update::Replay(replay) => replay.from == 0 && replay.child.is_none(),
            Update::Committed { .. } => false,
            _ => return,
        };
        let session = thread.as_str();
        let named = session.len() <= 128
            && (session.chars()).all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        let Some(text) = std::str::from_utf8(line).ok().filter(|_| named) else {
            return;
        };
        let before = match (start, self.held.get(session)) {
            (true, _) => 0,
            (false, Some(held)) => held.bytes,
            (false, None) => return,
        };
        let row = format!("{{\"dir\":\"recv\",\"frame\":{}}}\n", text.trim_end());
        let path = self.path(session);
        let opened = match start {
            true => File::create(&path),
            false => OpenOptions::new().append(true).open(&path),
        };
        if opened
            .and_then(|mut file| file.write_all(row.as_bytes()))
            .is_err()
        {
            return self.forget(session);
        }
        let bytes = before.saturating_add(u64::try_from(row.len()).unwrap_or(u64::MAX));
        let last = (self.clock)();
        self.held.insert(session.to_owned(), Held { bytes, last });
        self.bound(session);
    }

    /// Drops `session` whole when it passed its own bound, then the oldest others until the
    /// folder is under its bound. A session is never under one bound and over the other.
    fn bound(&mut self, session: &str) {
        let (one, all) = self.bounds;
        if self.held.get(session).is_some_and(|held| held.bytes > one) {
            self.let_go(session, one);
        }
        while self.held.values().map(|held| held.bytes).sum::<u64>() > all {
            let others = self
                .held
                .iter()
                .filter(|(name, _)| name.as_str() != session);
            let Some(oldest) = others
                .min_by_key(|(_, held)| held.last)
                .map(|(name, _)| name.clone())
            else {
                return;
            };
            self.let_go(&oldest, all);
        }
    }

    fn let_go(&mut self, session: &str, bound: u64) {
        self.forget(session);
        self.dropped = (self.dropped.0.saturating_add(1), bound);
    }

    fn forget(&mut self, session: &str) {
        fs::remove_file(self.path(session)).ok();
        self.held.remove(session);
    }
}

/// The folder of `host` under `dir`: its name with every other character made an underscore.
fn folder(dir: &Path, host: &str) -> PathBuf {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
    let name: String = (host.chars())
        .map(|c| if plain(c) { c } else { '_' })
        .collect();
    dir.join(name)
}

/// Deletes what `dir` saved of `host`. A host with no name has no folder: never `dir` itself.
pub fn forget(dir: &Path, host: &str) {
    if !host.is_empty() {
        fs::remove_dir_all(folder(dir, host)).ok();
    }
}

/// Plays what `dir` saved of the link's host into the window's model, and wraps `link` so what
/// it brings is saved. Each host has its own folder: a second host never shows the first's.
pub fn keep(win: &mut Win, dir: PathBuf, link: Box<dyn Link>, clock: Clock) -> Box<dyn Link> {
    let host = link.far().unwrap_or_else(|| "local".to_owned());
    let dir = folder(&dir, &host);
    let (mut cache, recordings) = Cache::open(dir, (SESSION_BOUND, TOTAL_BOUND), clock);
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return link;
    };
    play(&mut hub.model, &mut cache, recordings);
    let cache = Arc::new(Mutex::new(cache));
    if let Some(shared) = hub.panes.get_mut::<Shared>(None) {
        shared.0 = Some(Arc::clone(&cache));
    }
    Box::new(Saving { link, cache })
}

/// Each recording into the model; one that does not play is deleted, and its session comes
/// whole with the next resume. Nothing played is followed yet: a view's open resumes it.
fn play(model: &mut Model, cache: &mut Cache, recordings: Vec<(String, String)>) {
    for (session, text) in recordings {
        if text.lines().any(|line| play_line(model, line).is_err()) {
            cache.forget(&session);
        }
    }
    for thread in model.wire.threads.values_mut() {
        thread.sync = Sync::Apart;
    }
}

/// The line under the header: the far host not yet answering, or not answering, and how old
/// the view is; and any session the cache dropped whole.
pub fn line(hub: &Hub) -> Option<String> {
    let wire = &hub.model.wire;
    let cache = hub
        .panes
        .get::<Shared>(None)
        .and_then(|shared| shared.0.as_ref());
    let cache = cache.and_then(|cache| cache.lock().ok());
    let mut said = Vec::new();
    if let (true, Some(host)) = (wire.offline(), wire.far.as_deref()) {
        let newest = cache.as_ref().and_then(|cache| {
            let last = cache.held.values().map(|held| held.last).max()?;
            Some((cache.clock)().age(last))
        });
        let saved = match newest.as_deref() {
            Some("now") => "saved just now".to_owned(),
            Some(age) => format!("saved {age} ago"),
            None => "nothing saved".to_owned(),
        };
        // Before the first attempt the host is not known to be gone; the view is read only still.
        said.push(match wire.link {
            state::Link::Starting => format!("connecting to {host} · {saved}"),
            state::Link::Down { .. } | state::Link::Up { .. } => {
                format!("{host} is unreachable · read only, {saved}")
            }
        });
    }
    if let Some((count, bound)) = cache.map(|cache| cache.dropped).filter(|(n, _)| *n > 0) {
        let (mib, sessions) = (bound / MIB, if count == 1 { "session" } else { "sessions" });
        said.push(format!(
            "{count} saved {sessions} dropped whole, past the {mib} MiB bound"
        ));
    }
    (!said.is_empty()).then(|| said.join(" · "))
}

/// A link whose reader also hands each whole line to the cache.
struct Saving {
    link: Box<dyn Link>,
    cache: Arc<Mutex<Cache>>,
}

impl Link for Saving {
    fn open(&mut self) -> Result<Stream, Down> {
        let Stream { read, write, close } = self.link.open()?;
        let cache = Arc::clone(&self.cache);
        let read = Box::new(Tee {
            read,
            cache,
            line: Vec::new(),
            over: false,
        });
        Ok(Stream { read, write, close })
    }

    fn far(&self) -> Option<String> {
        self.link.far()
    }
}

struct Tee {
    read: Box<dyn Read + Send>,
    cache: Arc<Mutex<Cache>>,
    line: Vec<u8>,
    /// The line passed the frame bound: the client drops it, so the cache skips it too.
    over: bool,
}

impl Read for Tee {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.read.read(buf)?;
        let cap = usize::try_from(MAX_FRAME).unwrap_or(usize::MAX);
        for piece in buf
            .get(..n)
            .unwrap_or_default()
            .split_inclusive(|byte| *byte == b'\n')
        {
            let (body, ends) = match piece.strip_suffix(b"\n") {
                Some(body) => (body, true),
                None => (piece, false),
            };
            self.over |= self.line.len().saturating_add(body.len()) > cap;
            if !self.over {
                self.line.extend_from_slice(body);
            }
            if ends {
                if let (false, Ok(mut cache)) = (self.over, self.cache.lock()) {
                    cache.take(&self.line);
                }
                self.line.clear();
                self.over = false;
            }
        }
        Ok(n)
    }
}
