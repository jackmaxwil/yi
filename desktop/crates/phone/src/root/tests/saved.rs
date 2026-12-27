//! The saved view: relaunched with no route to a far host, then the host back.

use std::io::{Cursor, Read};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use yd_core::ids::Millis;
use yd_core::reduce::step::commands::PROMPT;
use yd_core::wire::client::Clock;

use super::*;
use crate::cache;

/// Four connections to `yi serve`, written by `tools/fixtures/resume_cursor.py`: a turn, a
/// resume from 0 and a second turn, a resume from that resume's `replayedTo`, a whole resume.
const CURSOR: &str = include_str!("../../../../../fixtures/wire/resume-cursor.jsonl");
const SESSION: &str = "01a25c88-55a7-7d41-ad8a-39f33a956b5d";
const HOST: &str = "studio";

fn rows(from: usize, to: usize) -> Result<Vec<(bool, Value)>, Box<dyn Error>> {
    let rows = CURSOR
        .lines()
        .skip(from)
        .take(to.saturating_sub(from))
        .map(|line| {
            let row: Value = serde_json::from_str(line)?;
            Ok((row["dir"] == "recv", row["frame"].clone()))
        });
    Ok(rows.collect::<Result<Vec<_>, serde_json::Error>>()?)
}

/// A link that only reads: the second connection's frames as host `.1` sent them.
struct Heard(Vec<u8>, &'static str);

impl Link for Heard {
    fn open(&mut self) -> Result<Stream, Down> {
        let read = Box::new(Cursor::new(std::mem::take(&mut self.0)));
        let close = Arc::new(|| {});
        Ok(Stream {
            read,
            write: Box::new(std::io::sink()),
            close,
        })
    }

    fn far(&self) -> Option<String> {
        Some(self.1.to_owned())
    }
}

/// A far host: no route while `up` is false; once it is, the recorded third connection. Every
/// byte the client offers it is kept, and every attempt to open it counted.
struct Far {
    up: Arc<AtomicBool>,
    rows: Vec<(bool, Value)>,
    offered: Arc<Mutex<Vec<u8>>>,
    tried: Arc<AtomicU64>,
}

struct Kept {
    write: Box<dyn Write + Send>,
    offered: Arc<Mutex<Vec<u8>>>,
}

impl Write for Kept {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Ok(mut offered) = self.offered.lock() {
            offered.extend_from_slice(buf);
        }
        self.write.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.write.flush()
    }
}

impl Link for Far {
    fn open(&mut self) -> Result<Stream, Down> {
        self.tried.fetch_add(1, Ordering::Relaxed);
        if !self.up.load(Ordering::Relaxed) {
            return Err(Down::Closed("no route to host".to_owned()));
        }
        let (heard, _) = channel();
        let rows = self.rows.clone();
        let mut stream = Recorded {
            rows,
            heard,
            far: Some(HOST),
        }
        .open()?;
        let offered = Arc::clone(&self.offered);
        stream.write = Box::new(Kept {
            write: stream.write,
            offered,
        });
        Ok(stream)
    }

    fn far(&self) -> Option<String> {
        Some(HOST.to_owned())
    }
}

fn folder() -> Result<PathBuf, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!("yi-phone-saved-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    Ok(dir)
}

/// The wall clock ten minutes on: the saved lines' files carry the real time they were written.
fn later() -> Clock {
    let wall = yd_sources::server::clock();
    Arc::new(move || Millis(wall().0.saturating_add(600_000)))
}

fn entry_ids(model: &Model) -> Result<Vec<String>, Box<dyn Error>> {
    let thread = model
        .wire
        .threads
        .get(&ThreadId::new(SESSION))
        .ok_or("no session")?;
    let ids = thread
        .transcript
        .messages
        .iter()
        .filter_map(|m| m.entry.as_ref());
    Ok(ids.map(|id| id.as_str().to_owned()).collect())
}

fn texts(phone: &Phone) -> Vec<String> {
    phone
        .runtime
        .elements()
        .into_iter()
        .filter_map(|e| e.text)
        .collect()
}

#[test]
fn relaunched_with_no_route_the_last_state_shows_read_only_and_nothing_is_sent() -> Check {
    let dir = folder()?;
    // The first launch: the second connection's frames reach the app through the saving link.
    let heard: Vec<u8> = rows(27, 49)?
        .into_iter()
        .filter(|(received, _)| *received)
        .flat_map(|(_, frame)| format!("{frame}\n").into_bytes())
        .collect();
    let mut first = init();
    let mut link = cache::keep(
        &mut first,
        dir.clone(),
        Box::new(Heard(heard, HOST)),
        later(),
    );
    let mut read = link.open().map_err(|why| why.to_string())?.read;
    let mut chunk = [0_u8; 777];
    while read.read(&mut chunk)? > 0 {}
    // A second paired host has a folder of its own.
    let mut other = init();
    cache::keep(
        &mut other,
        dir.clone(),
        Box::new(Heard(Vec::new(), "attic")),
        later(),
    );
    let shown = other.hub.try_borrow()?.model.wire.threads.len();
    assert_eq!(shown, 0, "another host's sessions show");

    // The second launch, offline.
    let up = Arc::new(AtomicBool::new(false));
    let offered = Arc::new(Mutex::new(Vec::new()));
    let tried = Arc::new(AtomicU64::new(0));
    let far = Far {
        up: Arc::clone(&up),
        rows: rows(49, 54)?,
        offered: Arc::clone(&offered),
        tried: Arc::clone(&tried),
    };
    let mut runtime = Runtime::new(init(), view, SIZE, Env::new(true, 3.0));
    runtime.poll = Some(poll);
    runtime.set_safe_area(INSETS);
    let link = cache::keep(&mut runtime.state, dir.clone(), Box::new(far), later());
    start::connect(&mut runtime.state, link, Arc::new(|| {}));
    let (_, said) = channel();
    let mut phone = Phone {
        runtime,
        heard: said,
    };
    phone.answer(Ok(()))?;
    phone.until("the host is tried", |_| tried.load(Ordering::Relaxed) > 0)?;

    let reference = played_whole()?;
    let shown = entry_ids(&phone.runtime.state.hub.try_borrow()?.model)?;
    assert_eq!(
        shown,
        entry_ids(&reference)?,
        "the saved view is not the last state"
    );
    let line = "studio is unreachable · read only, saved 10m ago";
    assert!(
        texts(&phone).iter().any(|text| text == line),
        "no line: {:?}",
        texts(&phone)
    );

    phone.press("phone.back")?;
    phone.press(&format!("shell.thread.{SESSION}.sidebar-row"))?;
    phone.rect("narrow.back")?;
    assert!(
        phone.rect(".composer.input").is_err(),
        "the composer is on offline"
    );
    let typed = Ran {
        text: Some("are you there".to_owned()),
        ..Ran::new(PROMPT)
    };
    let typed = typed.on(thread_list::thing(Kind::Thread, SESSION).ok_or("no thread")?);
    dispatch(&mut phone.runtime.state, Msg::Command(Route::Wire, typed));
    phone.frame();
    assert!(
        offered.lock().map_err(|_| "poisoned")?.is_empty(),
        "bytes went out offline"
    );

    // The host comes back: the view resumes from the saved cursor, and only that is asked.
    up.store(true, Ordering::Relaxed);
    phone.until("the host answers", |model| {
        let thread = model.wire.threads.get(&ThreadId::new(SESSION));
        matches!(model.wire.link, yd_core::reduce::state::Link::Up { .. })
            && thread.is_some_and(|thread| thread.cursor == 15)
    })?;
    let offered = offered.lock().map_err(|_| "poisoned")?.clone();
    let frames: Vec<Value> = String::from_utf8(offered)?
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    let methods: Vec<&str> = frames.iter().filter_map(|f| f["method"].as_str()).collect();
    assert!(
        !methods.contains(&"session/prompt"),
        "a prompt typed offline went: {methods:?}"
    );
    let resume = frames
        .iter()
        .find(|f| f["method"] == "session/resume")
        .ok_or("no resume")?;
    assert_eq!(
        resume["params"]["replayFrom"], 8,
        "not from the saved cursor"
    );
    let model = &phone.runtime.state.hub.try_borrow()?.model;
    assert_eq!(
        entry_ids(model)?,
        entry_ids(&reference)?,
        "an entry lost or doubled"
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// The fourth connection's whole replay, played into an app that held nothing.
fn played_whole() -> Result<Model, Box<dyn Error>> {
    let mut model = Model::default();
    let last: Vec<&str> = CURSOR.lines().skip(54).collect();
    yd_core::wire::replay::play(&mut model, &last.join("\n"))?;
    Ok(model)
}
