//! The app at phone size, in process, against a recorded `yi serve` on the faux model.

use std::collections::HashMap;
use std::error::Error;
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use rune::{Env, Key, KeyEvent, Runtime, UserPresenceError};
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
const ALLOWED: &str = include_str!("../../../../fixtures/wire/approval-allow.jsonl");
const THREAD: &str = "01a1de97-c166-7d2e-9ca8-5dee496589e1";
/// The same ask, then the turn stopped while it waits: `tools/fixtures/stop.py` wrote it.
const STOPPED: &str = include_str!("../../../../fixtures/wire/stop.jsonl");
const STOPPED_THREAD: &str = "01a25c8d-ca02-7465-a860-1df04253cef1";
/// An iPhone's points, and its notch and home bar.
const SIZE: (f32, f32) = (390.0, 844.0);
const INSETS: [f32; 4] = [59.0, 0.0, 34.0, 0.0];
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

struct Phone {
    runtime: Runtime<Win>,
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
        let mut runtime = app(false).headless_runtime(SIZE, Env::new(true, 3.0));
        runtime.set_safe_area(INSETS);
        let link = Box::new(Recorded { rows, heard, far });
        start::connect(&mut runtime.state, link, Arc::new(|| {}));
        let mut phone = Self {
            runtime,
            heard: said,
        };
        phone.answer(Ok(()))?;
        Ok(phone)
    }

    /// Answers the face check the app has up, as the system would.
    fn answer(&mut self, said: rune::UserPresenceResult) -> Check {
        self.frame();
        self.runtime.resolve_user_presence(said)?;
        self.frame();
        Ok(())
    }

    /// The app goes to the background and comes back.
    fn away(&mut self) {
        self.runtime.set_live_visible(false);
        self.frame();
        self.runtime.set_live_visible(true);
    }

    fn frame(&mut self) {
        self.runtime.update(|_, _| {});
        self.runtime.frame(1.0 / 60.0);
    }

    /// Draws frames until `done` holds of the model, as the client's threads fill it.
    fn until(&mut self, what: &str, done: impl Fn(&Model) -> bool) -> Check {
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
    fn rect(&self, end: &str) -> Result<[f32; 4], Box<dyn Error>> {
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

    fn press(&mut self, end: &str) -> Check {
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
    let mut runtime = Runtime::new(init(), view, SIZE, Env::new(true, 3.0));
    runtime.poll = Some(poll);
    runtime.set_safe_area(INSETS);
    let mut phone = Phone {
        runtime,
        heard: channel().1,
    };
    phone.answer(Ok(()))?;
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
    runtime.frame(1.0 / 60.0);
    runtime.resolve_user_presence(Ok(()))?;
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

/// Whether an element keyed `key` is on screen.
fn shows(runtime: &Runtime<Win>, key: &str) -> bool {
    let shown = runtime.elements();
    shown
        .iter()
        .any(|e| !e.exiting && e.key.as_deref() == Some(key))
}

#[test]
fn the_app_opens_locked_and_only_a_passed_check_opens_it() -> Check {
    let mut runtime = app(false).headless_runtime(SIZE, Env::new(true, 3.0));
    runtime.frame(1.0 / 60.0);
    assert!(runtime.user_presence().is_some(), "opening asks");
    assert!(shows(&runtime, "phone.lock") && !shows(&runtime, "phone.list"));
    // The toolkit pinned today answers this on iOS: the app stays shut and says why.
    for refused in [
        UserPresenceError::Unavailable,
        UserPresenceError::NotEnrolled,
    ] {
        runtime.resolve_user_presence(Err(refused))?;
        runtime.frame(1.0 / 60.0);
        assert!(
            runtime.user_presence().is_none(),
            "a refusal does not ask again by itself"
        );
        assert!(shows(&runtime, "phone.unlock") && !shows(&runtime, "phone.list"));
        let [x, y, w, h] = runtime
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some("phone.unlock"))
            .ok_or("no Unlock")?
            .rect;
        runtime.pointer_down(x + w / 2.0, y + h / 2.0);
        runtime.pointer_up(x + w / 2.0, y + h / 2.0);
        runtime.frame(1.0 / 60.0);
        assert!(runtime.user_presence().is_some(), "Unlock asks again");
    }
    runtime.resolve_user_presence(Ok(()))?;
    runtime.frame(1.0 / 60.0);
    assert!(shows(&runtime, "phone.list") && !shows(&runtime, "phone.lock"));
    Ok(())
}

#[test]
fn after_away_a_failed_check_leaves_the_typed_words_unsent() -> Check {
    let mut phone = Phone::start(ALLOWED)?;
    phone.until("the host answers", |model| {
        matches!(model.wire.link, yd_core::reduce::state::Link::Up { .. })
    })?;
    let place = thread_list::thing(Kind::Place, "$PROJECT").ok_or("no place")?;
    dispatch(
        &mut phone.runtime.state,
        Msg::Command(Route::Wire, Ran::new(NEW).on(place)),
    );
    phone.until("the session is listed", |model| {
        state(model, THREAD).is_some()
    })?;
    phone.press(&format!("shell.thread.{THREAD}.sidebar-row"))?;
    phone.press(".composer.input")?;
    phone
        .runtime
        .key(KeyEvent::from(Key::Text("run the command".into())));
    phone.frame();

    phone.away();
    phone.frame();
    assert!(phone.runtime.user_presence().is_some(), "coming back asks");
    assert!(
        phone.rect(".composer.send").is_err(),
        "Send is not on screen"
    );
    phone.runtime.key(KeyEvent::from(Key::Enter));
    phone.answer(Err(UserPresenceError::Cancelled))?;
    phone.rect("phone.unlock")?;
    phone.press("phone.unlock")?;
    phone.answer(Err(UserPresenceError::Failed("Face not recognized".into())))?;
    let heard: Vec<Value> = phone.heard.try_iter().collect();
    let methods: Vec<_> = heard.iter().map(|frame| frame["method"].as_str()).collect();
    assert_eq!(
        methods,
        [Some("initialize"), Some("session/new")],
        "nothing went out"
    );

    phone.press("phone.unlock")?;
    phone.answer(Ok(()))?;
    phone.press(".composer.send")?;
    phone.until("the ask arrives", |model| model.wire.asks.len() == 1)?;
    let heard: Vec<Value> = phone.heard.try_iter().collect();
    let prompt = heard.first().ok_or("no prompt")?;
    assert_eq!(prompt["method"], "session/prompt");
    assert_eq!(prompt["params"]["prompt"][0]["text"], "run the command");
    Ok(())
}

const TICK: f64 = 1.0 / 60.0;

/// The app at phone size, opened past its first check.
fn unlocked() -> Result<Runtime<Win>, Box<dyn Error>> {
    let mut runtime = app(false).headless_runtime(SIZE, Env::new(true, 3.0));
    runtime.frame(TICK);
    runtime.resolve_user_presence(Ok(()))?;
    runtime.frame(TICK);
    assert!(shows(&runtime, "phone.list"), "a passed check opens");
    Ok(runtime)
}

/// Presses the element keyed `key` `times` times before the next frame runs.
fn tap(runtime: &mut Runtime<Win>, key: &str, times: usize) -> Check {
    let shown = runtime.elements();
    let found = shown.iter().find(|e| e.key.as_deref() == Some(key));
    let [x, y, w, h] = found.ok_or_else(|| format!("nothing keyed {key}"))?.rect;
    for _ in 0..times {
        runtime.pointer_down(x + w / 2.0, y + h / 2.0);
        runtime.pointer_up(x + w / 2.0, y + h / 2.0);
    }
    runtime.frame(TICK);
    Ok(())
}

/// iOS's order going to the background: inactive first, then hidden.
fn leave(runtime: &mut Runtime<Win>) {
    runtime.window_focus(false);
    runtime.set_live_visible(false);
    runtime.frame(TICK);
}

#[test]
fn losing_focus_draws_the_lock_before_the_switcher_takes_its_picture() -> Check {
    let mut runtime = unlocked()?;
    runtime.window_focus(false);
    runtime.frame(TICK);
    assert!(shows(&runtime, "phone.lock") && !shows(&runtime, "phone.list"));
    Ok(())
}

#[test]
fn coming_back_asks_only_once_the_app_is_active_again() -> Check {
    let mut runtime = unlocked()?;
    leave(&mut runtime);
    runtime.set_live_visible(true);
    runtime.frame(TICK);
    assert!(
        runtime.user_presence().is_none(),
        "shown but not active yet"
    );
    runtime.window_focus(true);
    runtime.frame(TICK);
    assert!(runtime.user_presence().is_some(), "active again, it asks");
    Ok(())
}

#[test]
fn a_second_unlock_waits_for_the_check_that_is_up() -> Check {
    let mut runtime = app(false).headless_runtime(SIZE, Env::new(true, 3.0));
    runtime.frame(TICK);
    runtime.resolve_user_presence(Err(UserPresenceError::Cancelled))?;
    runtime.frame(TICK);
    tap(&mut runtime, "phone.unlock", 2)?;
    runtime.frame(TICK);
    assert!(!shows(&runtime, "phone.unlock"), "no refusal of its own");
    runtime.resolve_user_presence(Ok(()))?;
    runtime.frame(TICK);
    assert!(
        shows(&runtime, "phone.list"),
        "the check that was up opens it"
    );
    Ok(())
}

#[test]
fn coming_back_before_the_old_check_answers_waits_for_it_then_asks() -> Check {
    let mut runtime = app(false).headless_runtime(SIZE, Env::new(true, 3.0));
    runtime.frame(TICK);
    assert!(runtime.user_presence().is_some());
    leave(&mut runtime);
    runtime.set_live_visible(true);
    runtime.window_focus(true);
    runtime.frame(TICK);
    assert!(!shows(&runtime, "phone.unlock"), "no refusal of its own");
    // The system cancels the check from before the app left; only then is a new one asked.
    runtime.resolve_user_presence(Err(UserPresenceError::Cancelled))?;
    runtime.frame(TICK);
    runtime.frame(TICK);
    assert!(runtime.user_presence().is_some(), "a new check is up");
    runtime.resolve_user_presence(Ok(()))?;
    runtime.frame(TICK);
    assert!(shows(&runtime, "phone.list"));
    Ok(())
}

#[test]
fn the_checks_own_sheet_making_the_app_inactive_does_not_undo_it() -> Check {
    let mut runtime = app(false).headless_runtime(SIZE, Env::new(true, 3.0));
    runtime.frame(TICK);
    runtime.window_focus(false);
    runtime.frame(TICK);
    runtime.resolve_user_presence(Ok(()))?;
    runtime.window_focus(true);
    runtime.frame(TICK);
    assert!(
        shows(&runtime, "phone.list"),
        "the pass under the sheet opens"
    );
    Ok(())
}

/// Dies with a held finger on a row doing nothing: the phone has no pointer to rest on a row,
/// so a long press is its way to the row's menu, whose pin is the Mac's own.
#[test]
fn a_long_press_on_a_row_opens_its_menu_with_the_pin() -> Check {
    let mut phone = Phone::start(ALLOWED)?;
    phone.until("the host answers", |model| {
        matches!(model.wire.link, yd_core::reduce::state::Link::Up { .. })
    })?;
    let place = thread_list::thing(Kind::Place, "$PROJECT").ok_or("no place")?;
    dispatch(
        &mut phone.runtime.state,
        Msg::Command(Route::Wire, Ran::new(NEW).on(place)),
    );
    phone.until("the session is listed", |model| {
        state(model, THREAD).is_some()
    })?;
    let [x, y, w, h] = phone.rect(&format!("shell.thread.{THREAD}.sidebar-row"))?;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    phone.runtime.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    let held = Instant::now();
    while held.elapsed() < Duration::from_millis(800) {
        phone.frame();
        std::thread::sleep(Duration::from_millis(10));
    }
    phone.runtime.touch(1, rune::TouchPhase::Ended, x, y, 0.8);
    phone.frame();
    phone.rect("window.context-menu.row.thread.pin")?;
    Ok(())
}
