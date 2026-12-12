//! The app at phone size, in process, against a recorded `yi serve` on the faux model.

use std::collections::HashMap;
use std::error::Error;
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::Value;
use yd_core::command::table::{Route, Run as Ran};
use yd_core::ids::ThreadId;
use yd_core::kind::Kind;
use yd_core::model::Model;
use yd_core::reduce::step::commands::ALLOW;
use yd_core::reduce::threads::Run;
use yd_core::wire::client::{Link, Stream};
use yd_core::wire::event::Down;
use yd_ui::win::dispatch;

use super::*;

mod far;
mod saved;

type Check = Result<(), Box<dyn Error>>;

/// A bash call asks and is answered `allow_once`, recorded from `yi serve` on `faux/faux-1`.
pub(crate) const ALLOWED: &str = include_str!("../../../../fixtures/wire/approval-allow.jsonl");
const THREAD: &str = "01a1de97-c166-7d2e-9ca8-5dee496589e1";
/// The same ask, then the turn stopped while it waits: `tools/fixtures/stop.py` wrote it.
const STOPPED: &str = include_str!("../../../../fixtures/wire/stop.jsonl");
const STOPPED_THREAD: &str = "01a25c8d-ca02-7465-a860-1df04253cef1";
/// An iPhone's points, and its notch and home bar.
pub(crate) const SIZE: (f32, f32) = (390.0, 844.0);
pub(crate) const INSETS: [f32; 4] = [59.0, 0.0, 34.0, 0.0];
const PATIENCE: Duration = Duration::from_secs(10);

/// The recorded server over a socket pair: each line the client sends that the recorded
/// client sent next, by method, is answered with what the server then sent.
struct Recorded {
    rows: Vec<(bool, Value)>,
    heard: Sender<Value>,
    /// The host's name when the recording plays a machine other than this one.
    far: Option<&'static str>,
}

impl Link for Recorded {
    fn open(&mut self) -> Result<Stream, Down> {
        let failed = |error: std::io::Error| Down::Closed(error.to_string());
        let (ours, theirs) = UnixStream::pair().map_err(failed)?;
        let (rows, heard) = (self.rows.clone(), self.heard.clone());
        std::thread::spawn(move || serve(&theirs, &rows, &heard));
        let read = ours.try_clone().map_err(failed)?;
        let shut = ours.try_clone().map_err(failed)?;
        Ok(Stream {
            read: Box::new(read),
            write: Box::new(ours),
            close: Arc::new(move || {
                shut.shutdown(Shutdown::Both).ok();
            }),
        })
    }

    fn far(&self) -> Option<String> {
        self.far.map(str::to_owned)
    }
}

fn serve(stream: &UnixStream, rows: &[(bool, Value)], heard: &Sender<Value>) -> Option<()> {
    let mut to = stream.try_clone().ok()?;
    let mut at = 0;
    // The recorded client's ids to this client's, for the answers the server sends later.
    let mut ids: HashMap<String, Value> = HashMap::new();
    for line in BufReader::new(stream).lines().map_while(Result::ok) {
        let asked: Value = serde_json::from_str(&line).ok()?;
        let method = asked["method"].as_str();
        let next = rows
            .iter()
            .enumerate()
            .skip(at)
            .find(|(_, (received, frame))| !received && frame["method"].as_str() == method);
        // A call the recorded client never made, such as the list poll, gets no answer.
        let Some((found, (_, recorded))) = next else {
            continue;
        };
        heard.send(asked.clone()).ok();
        at = found.saturating_add(1);
        ids.insert(recorded["id"].to_string(), asked["id"].clone());
        while let Some((true, frame)) = rows.get(at) {
            let mut frame = frame.clone();
            if frame.get("method").is_none()
                && let Some(id) = ids.get(&frame["id"].to_string())
            {
                frame["id"] = id.clone();
            }
            writeln!(to, "{frame}").ok()?;
            at = at.saturating_add(1);
        }
    }
    Some(())
}

pub(crate) struct Phone {
    pub(crate) runtime: Runtime<Win>,
    heard: Receiver<Value>,
}

impl Phone {
    fn start(recording: &str) -> Result<Self, Box<dyn Error>> {
        Self::start_on(recording, None)
    }

    /// The recording played by a host named `far`, another machine, or this one.
    fn start_on(recording: &str, far: Option<&'static str>) -> Result<Self, Box<dyn Error>> {
        let rows = recording.lines().map(|line| {
            let row: Value = serde_json::from_str(line)?;
            Ok((row["dir"] == "recv", row["frame"].clone()))
        });
        let rows = rows.collect::<Result<Vec<_>, serde_json::Error>>()?;
        let (heard, said) = channel();
        let mut phone = Self::bare();
        phone.heard = said;
        let link = Box::new(Recorded { rows, heard, far });
        start::connect(&mut phone.runtime.state, link, Arc::new(|| {}));
        Ok(phone)
    }

    /// The app at phone size, joined to nothing.
    pub(crate) fn bare() -> Self {
        let mut runtime = Runtime::new(init(), view, SIZE, Env::new(true, 3.0));
        runtime.poll = Some(poll);
        runtime.set_safe_area(INSETS);
        let heard = channel().1;
        Self { runtime, heard }
    }

    pub(crate) fn frame(&mut self) {
        self.runtime.update(|_, _| {});
        self.runtime.frame(1.0 / 60.0);
    }

    /// Draws frames until `done` holds of the model, as the client's threads fill it.
    pub(crate) fn until(&mut self, what: &str, done: impl Fn(&Model) -> bool) -> Check {
        let began = Instant::now();
        loop {
            self.frame();
            if done(&self.runtime.state.hub.try_borrow()?.model) {
                self.frame();
                return Ok(());
            }
            if began.elapsed() > PATIENCE {
                return Err(format!("never: {what}").into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// The rectangle of the one element on screen whose key ends with `end`.
    pub(crate) fn rect(&self, end: &str) -> Result<[f32; 4], Box<dyn Error>> {
        let shown = self.runtime.elements();
        let mut found = shown.iter().filter(|e| !e.exiting);
        let found = found.find(|e| e.key.as_deref().is_some_and(|key| key.ends_with(end)));
        Ok(found.ok_or_else(|| format!("nothing keyed …{end}"))?.rect)
    }

    /// Draws until the composer is back inside the safe area: the card takes its room from the
    /// conversation over the frames after it arrives, as on the Mac.
    fn settle(&mut self) -> Check {
        for _ in 0..240 {
            let [_, y, _, h] = self.rect(".composer")?;
            if y + h <= SIZE.1 - INSETS[2] {
                return Ok(());
            }
            self.frame();
        }
        Err("the composer never came back above the home bar".into())
    }

    pub(crate) fn press(&mut self, end: &str) -> Check {
        let [x, y, w, h] = self.rect(end)?;
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        self.runtime.pointer_down(x, y);
        self.runtime.pointer_up(x, y);
        self.frame();
        Ok(())
    }
}

fn state<'a>(model: &'a Model, thread: &str) -> Option<&'a Run> {
    let thread = model.wire.threads.get(&ThreadId::new(thread));
    thread.map(|thread| &thread.state)
}

fn ended(model: &Model, thread: &str) -> bool {
    matches!(state(model, thread), Some(Run::Idle { stop: Some(_) }))
}

/// From the thread list to the conversation: the session made, listed and picked.
fn opened(recording: &str, thread: &'static str) -> Result<Phone, Box<dyn Error>> {
    let mut phone = Phone::start(recording)?;
    phone.until("the host answers", |model| {
        matches!(model.wire.link, yd_core::reduce::state::Link::Up { .. })
    })?;
    // The host has one session: made here by the call the recording made it with.
    let place = thread_list::thing(Kind::Place, "$PROJECT").ok_or("no place")?;
    let new = Ran::new(NEW).on(place);
    dispatch(&mut phone.runtime.state, Msg::Command(Route::Wire, new));
    phone.until("the session is listed", |model| {
        state(model, thread).is_some()
    })?;

    let row = format!("shell.thread.{thread}.sidebar-row");
    let [_, top, wide, _] = phone.rect("phone.list")?;
    assert_eq!(
        (top, wide),
        (INSETS[0], SIZE.0),
        "the list is under the notch"
    );
    assert!(
        phone.rect("phone.back").is_err(),
        "no conversation shows yet"
    );
    phone.press(&row)?;
    phone.frame();
    assert!(phone.rect(&row).is_err(), "the list gave way to the thread");
    phone.rect("phone.back")?;
    Ok(phone)
}

/// From the thread list to the ask: the session picked, a prompt typed and sent, the card up.
fn asked(recording: &str, thread: &'static str) -> Result<Phone, Box<dyn Error>> {
    let mut phone = opened(recording, thread)?;
    phone.press(".composer.input")?;
    let typed = KeyEvent::from(Key::Text("run the command".into()));
    phone.runtime.key(typed);
    phone.frame();
    phone.press(".composer.send")?;
    phone.until("the ask arrives", |model| {
        model.wire.asks.len() == 1 && state(model, thread) == Some(&Run::NeedsYou)
    })?;
    phone.settle()?;
    Ok(phone)
}

#[test]
fn an_approval_goes_round_at_phone_size_from_the_list_to_the_answer() -> Check {
    let mut phone = asked(ALLOWED, THREAD)?;

    let allow = format!(".{}", ALLOW.0);
    let [x, y, w, h] = phone.rect(&allow)?;
    let inside = x >= 0.0 && x + w <= SIZE.0 && y >= INSETS[0] && y + h <= SIZE.1 - INSETS[2];
    assert!(
        inside,
        "Run is on screen inside the safe area: {x} {y} {w} {h}"
    );
    phone.press(&allow)?;
    phone.until("the turn ends", |model| ended(model, THREAD))?;

    let heard: Vec<Value> = phone.heard.try_iter().collect();
    let methods: Vec<_> = heard.iter().map(|frame| frame["method"].as_str()).collect();
    let said = [
        Some("initialize"),
        Some("session/new"),
        Some("session/prompt"),
        None,
    ];
    assert_eq!(methods, said);
    let hello = heard.first().ok_or("no initialize")?;
    assert_eq!(hello["params"]["clientInfo"]["name"], start::CLIENT);
    let prompt = heard.get(2).ok_or("no prompt")?;
    assert_eq!(prompt["params"]["prompt"][0]["text"], "run the command");
    // Row 29 of the recording: what the recorded client answered the ask with.
    let recorded: Value = serde_json::from_str(ALLOWED.lines().nth(29).ok_or("no row 29")?)?;
    let answer = heard.get(3).ok_or("no answer")?;
    assert_eq!(answer["id"], recorded["frame"]["id"]);
    assert_eq!(answer["result"], recorded["frame"]["result"]);

    phone.press("phone.back")?;
    phone.rect(&format!("shell.thread.{THREAD}.sidebar-row"))?;
    Ok(())
}

#[test]
fn stop_cancels_the_turn_and_answers_its_ask_cancelled() -> Check {
    let mut phone = asked(STOPPED, STOPPED_THREAD)?;
    phone.press(".composer.send")?;
    phone.until("the turn ends", |model| ended(model, STOPPED_THREAD))?;
    let asks = phone.runtime.state.hub.try_borrow()?.model.wire.asks.len();
    assert_eq!(asks, 0, "the stopped turn's ask went");
    let heard: Vec<Value> = phone.heard.try_iter().collect();
    let methods: Vec<_> = heard.iter().map(|frame| frame["method"].as_str()).collect();
    let said = [
        Some("initialize"),
        Some("session/new"),
        Some("session/prompt"),
        Some("session/cancel"),
        None,
    ];
    assert_eq!(methods, said);
    // Rows 29 and 30 of the recording: the cancel and the answer the recorded client sent.
    let row = |n: usize| -> Result<Value, Box<dyn Error>> {
        let line = STOPPED.lines().nth(n).ok_or("the recording is short")?;
        Ok(serde_json::from_str::<Value>(line)?["frame"].clone())
    };
    let cancel = heard.get(3).ok_or("no cancel")?;
    assert_eq!(cancel["params"], row(29)?["params"]);
    let answer = heard.get(4).ok_or("no answer")?;
    assert_eq!(answer["id"], row(30)?["id"]);
    assert_eq!(answer["result"], row(30)?["result"]);
    Ok(())
}

/// Dies with the list's New row doing nothing: the window shows New chat and the list stays.
#[test]
fn the_new_row_opens_new_chat_under_a_way_back_to_the_list() -> Check {
    let mut phone = Phone::bare();
    phone.frame();
    assert!(phone.rect("phone.back").is_err(), "the list shows first");
    phone.press("shell.new")?;
    phone.frame();
    phone.rect("new-chat.composer.input")?;
    phone.rect("phone.back")?;
    assert!(
        phone.rect("phone.list").is_err(),
        "New chat took the list's place"
    );
    phone.press("phone.back")?;
    phone.rect("phone.list")?;
    assert!(
        phone.rect("new-chat.composer.input").is_err(),
        "back is the list"
    );
    Ok(())
}

#[test]
fn at_the_grids_floor_the_list_sits_beside_the_grid() -> Check {
    let mut runtime = Runtime::new(init(), view, (720.0, 1000.0), Env::new(true, 2.0));
    runtime.poll = Some(poll);
    runtime.update(|win, _| {
        shown::leave(win);
    });
    runtime.frame(1.0 / 60.0);
    let shown = runtime.elements();
    let keyed = |key: &str| shown.iter().find(|e| e.key.as_deref() == Some(key));
    let list = keyed("phone.list").ok_or("no list")?.rect;
    assert_eq!((list[0], list[2]), (0.0, LIST_W));
    assert!(keyed("phone.back").is_none(), "the grid needs no way back");
    Ok(())
}
