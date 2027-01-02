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
use yd_core::grid::step::GridMsg;
use yd_core::ids::{PaneId, ThreadId};
use yd_core::kind::Kind;
use yd_core::model::Model;
use yd_core::reduce::step::commands::ALLOW;
use yd_core::reduce::threads::Run;
use yd_core::wire::client::{Link, Stream};
use yd_core::wire::event::Down;
use yd_ui::win::dispatch;

use super::*;

mod all;
mod far;
mod folders;
mod list;
mod pace;
mod rows;
mod saved;
mod trace;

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
            if method.is_some_and(|method| method.starts_with("_yi/push_")) {
                heard.send(asked.clone()).ok();
                let refused = asked["params"]["token"] == "dead";
                let said = serde_json::json!({"code": -32602, "message": "no longer paired"});
                let mut frame = serde_json::json!({"jsonrpc": "2.0", "id": asked["id"]});
                frame[if refused { "error" } else { "result" }] =
                    if refused { said } else { serde_json::json!({}) };
                writeln!(to, "{frame}").ok()?;
            }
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
    pub(crate) heard: Receiver<Value>,
}

impl Phone {
    pub(crate) fn start(recording: &str) -> Result<Self, Box<dyn Error>> {
        Self::start_on(recording, None)
    }

    /// The recording played by a host named `far`, another machine, or this one.
    pub(crate) fn start_on(
        recording: &str,
        far: Option<&'static str>,
    ) -> Result<Self, Box<dyn Error>> {
        let mut runtime = app(false).headless_runtime(SIZE, Env::new(true, 3.0));
        runtime.set_safe_area(INSETS);
        let heard = channel().1;
        let mut phone = Self { runtime, heard };
        phone.join_on(recording, far)?;
        phone.answer(Ok(()))?;
        Ok(phone)
    }

    /// Joins the recorded host over a new connection, as picking a host does.
    pub(crate) fn join(&mut self, recording: &str) -> Result<(), Box<dyn Error>> {
        self.join_on(recording, None)
    }

    fn join_on(
        &mut self,
        recording: &str,
        far: Option<&'static str>,
    ) -> Result<(), Box<dyn Error>> {
        let rows = recording.lines().map(|line| {
            let row: Value = serde_json::from_str(line)?;
            Ok((row["dir"] == "recv", row["frame"].clone()))
        });
        let rows = rows.collect::<Result<Vec<_>, serde_json::Error>>()?;
        let (heard, said) = channel();
        self.heard = said;
        let link = Box::new(Recorded { rows, heard, far });
        start::connect(&mut self.runtime.state, link, Arc::new(|| {}));
        Ok(())
    }

    /// The app at phone size, joined to nothing, past the face check.
    pub(crate) fn bare() -> Result<Self, Box<dyn Error>> {
        let mut runtime = Runtime::new(init(), view, SIZE, Env::new(true, 3.0));
        runtime.poll = Some(poll);
        runtime.set_safe_area(INSETS);
        let heard = channel().1;
        let mut phone = Self { runtime, heard };
        phone.answer(Ok(()))?;
        Ok(phone)
    }

    /// Answers the face check the app has up, as the system would.
    pub(crate) fn answer(&mut self, said: rune::UserPresenceResult) -> Check {
        self.frame();
        self.runtime.resolve_user_presence(said)?;
        self.frame();
        Ok(())
    }

    /// The app goes to the background and comes back.
    pub(crate) fn away(&mut self) {
        self.runtime.set_live_visible(false);
        self.frame();
        lock::age(&mut self.runtime.state, lock::GRACE);
        self.runtime.set_live_visible(true);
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

    pub(crate) fn rect(&self, end: &str) -> Result<[f32; 4], Box<dyn Error>> {
        place(&self.runtime, end)
    }

    /// Draws until the composer is back above the bar and an ask's card stands still: the card takes
    /// its room over the frames after it arrives, and a press while it moved landed beside the button.
    fn settle(&mut self) -> Check {
        let (mut last, mut still) = (None, 0);
        for _ in 0..240 {
            let [_, y, _, h] = self.rect(".composer")?;
            // With the keyboard up there is no bar to stand above.
            let bar = self.rect("narrow.bar").map_or(f32::MAX, |[_, y, ..]| y);
            let at = Some((y, self.rect(&format!(".{}", ALLOW.0)).ok()));
            still = if at == last { still + 1 } else { 0 };
            last = at;
            if y + h <= bar + 0.5 && still >= 10 {
                return Ok(());
            }
            self.frame();
        }
        Err("the composer never came back above the bar".into())
    }

    /// Presses the element keyed `…end`, scrolled into view first as a finger scrolls to it: a
    /// tile pushed below the bar was pressed through the bar and opened nothing.
    pub(crate) fn press(&mut self, end: &str) -> Check {
        press(&mut self.runtime, end)
    }
}

/// Presses the middle of the element keyed `…end`, scrolled into view first as a finger scrolls
/// to it: a tile pushed below the bar was pressed through the bar and opened nothing.
pub(crate) fn press(runtime: &mut Runtime<Win>, end: &str) -> Check {
    let shown = runtime.elements();
    let mut found = shown.iter().filter(|e| !e.exiting);
    let key = found.find_map(|e| e.key.clone().filter(|key| key.ends_with(end)));
    if let Some(key) = key {
        let reveal = rune::rune_a11y::Action::ScrollIntoView;
        runtime.accessibility_action(&key, reveal, None);
        runtime.update(|_, _| {});
        runtime.frame(1.0 / 60.0);
    }
    let [x, y, w, h] = place(runtime, end)?;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.update(|_, _| {});
    runtime.frame(1.0 / 60.0);
    Ok(())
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
    phone.rect("new-chat.composer.input")?;
    phone.press("phone.back")?;
    // The host has one session: made here by the call the recording made it with.
    let place = thread_list::thing(Kind::Place, "$PROJECT").ok_or("no place")?;
    let new = Ran::new(NEW).on(place);
    dispatch(&mut phone.runtime.state, Msg::Command(Route::Wire, new));
    phone.until("the session is listed", |model| {
        state(model, thread).is_some()
    })?;

    let row = format!("shell.thread.{thread}.sidebar-row");
    // The narrow view is zoomed: its points are the window's over the zoom.
    let k = phone.runtime.zoom();
    // The list's heading, Hosts at its right end, is what sits under the notch.
    let [_, top, wide, _] = phone.rect("narrow.threads")?;
    assert!(
        (top - INSETS[0] / k).abs() < 0.01 && (wide - SIZE.0 / k).abs() < 0.01,
        "the list is under the notch and across the window: {top} {wide}"
    );
    assert!(
        phone.rect("narrow.back").is_err(),
        "no conversation shows yet"
    );
    phone.press(&row)?;
    phone.frame();
    assert!(phone.rect(&row).is_err(), "the list gave way to the thread");
    phone.rect("narrow.back")?;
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

/// Dies with a phone starting on a Mac's row a step, or with the view a person chose lost to it.
#[test]
fn a_phone_starts_with_work_on_one_line_until_another_view_is_chosen() -> Check {
    use yd_panes::chat::pane::View;
    let mut win = init();
    assert_eq!(View::of(&*win.hub.try_borrow()?), View::Collapsed);
    View::Compact.choose(&mut win);
    assert_eq!(View::of(&*win.hub.try_borrow()?), View::Compact);
    Ok(())
}

#[test]
fn an_approval_goes_round_at_phone_size_from_the_list_to_the_answer() -> Check {
    let mut phone = asked(ALLOWED, THREAD)?;

    let allow = format!(".{}", ALLOW.0);
    let [x, y, w, h] = phone.rect(&allow)?;
    // The narrow view is zoomed: its points are the window's over the zoom.
    let k = phone.runtime.zoom();
    let (right, over, under) = (SIZE.0 / k, INSETS[0] / k, (SIZE.1 - INSETS[2]) / k);
    let inside = x >= 0.0 && x + w <= right && y >= over && y + h <= under;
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

    phone.press("narrow.back")?;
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

/// Dies with the app opening on the list, as it did: New chat shows first, the list is one press
/// or one swipe from the left edge away, and All's New chat comes back to it.
#[test]
fn the_phone_opens_on_new_chat_with_the_list_a_press_or_a_swipe_away() -> Check {
    let mut phone = Phone::bare()?;
    phone.frame();
    phone.rect("new-chat.composer.input")?;
    assert!(
        phone.rect("narrow.threads").is_err(),
        "New chat, not the list"
    );
    phone.press("phone.back")?;
    phone.rect("narrow.threads")?;
    assert!(phone.rect("phone.back").is_err(), "back is the list");
    phone.press("narrow.bar.all")?;
    phone.press("narrow.all.new")?;
    phone.rect("phone.back")?;

    // One finger in from the left edge, as the narrow view's own swipe tests draw it.
    use rune::TouchPhase::{Ended, Moved, Started};
    let y = SIZE.1 / 2.0;
    phone.runtime.touch(1, Started, 2.0, y, 0.0);
    for step in 1..=8_u8 {
        let x = 2.0 + 158.0 * f32::from(step) / 8.0;
        phone.runtime.touch(1, Moved, x, y, f64::from(step) * 0.02);
        phone.frame();
    }
    phone.runtime.touch(1, Ended, 160.0, y, 0.2);
    phone.frame();
    phone.rect("narrow.threads")?;
    Ok(())
}

/// Dies with "New chat's empty box says: Describe it, or paste an error": the box is blank until
/// something is typed, and only its spoken name says what it is for.
#[test]
fn new_chats_empty_box_shows_no_words() -> Check {
    let mut phone = Phone::bare()?;
    phone.frame();
    phone.rect("new-chat.composer.input")?;
    let tree = phone.runtime.accessibility_tree();
    let ghosts: Vec<&str> = tree
        .nodes
        .iter()
        .filter_map(|(_, n)| n.placeholder())
        .collect();
    assert!(ghosts.is_empty(), "New chat's empty box says: {ghosts:?}");
    Ok(())
}

/// Dies with "the box stopped at 109 of the 357 points it may grow to": New chat's box grows line
/// by line to 40% of the window above the keyboard, then scrolls inside, never past the window.
#[test]
fn a_long_draft_grows_new_chats_box_to_two_fifths_of_the_room() -> Check {
    let mut phone = Phone::bare()?;
    phone.frame();
    phone.press("new-chat.composer.input")?;
    let long = "a draft long enough to wrap many times over ".repeat(40);
    phone.runtime.key(KeyEvent::from(Key::Text(long)));
    for _ in 0..40 {
        phone.frame();
    }
    let k = phone.runtime.zoom();
    let room = (SIZE.1 - INSETS[0] - INSETS[2]) / k;
    let [x, _, w, h] = phone.rect("new-chat.composer")?;
    let most = room * 0.4;
    assert!(
        h > most * 0.8 && h < most * 1.15,
        "the box stopped at {h} of the {most} points it may grow to"
    );
    assert!(
        x + w <= SIZE.0 / k,
        "the box runs past the window's right edge"
    );
    Ok(())
}

/// Dies with "Hosts is not on the phone.back row": Hosts had a row of its own under "‹ Sessions"
/// and over the list's heading. It is the right end of each, so neither screen gives up a row.
#[test]
fn hosts_is_the_right_end_of_new_chats_top_row_and_the_lists_heading() -> Check {
    let mut phone = Phone::bare()?;
    phone.frame();
    let k = phone.runtime.zoom();
    for (row, then) in [("phone.back", Some("phone.back")), ("narrow.threads", None)] {
        let [_, y, _, h] = phone.rect(row)?;
        let [x, top, w, tall] = phone.rect("phone.hosts.open")?;
        let mid = top + tall / 2.0;
        assert!(mid > y && mid < y + h, "Hosts is not on the {row} row");
        let gap = SIZE.0 / k - (x + w);
        assert!(
            (0.0..40.0).contains(&gap),
            "Hosts ends {gap} short of the right edge"
        );
        if let Some(end) = then {
            phone.press(end)?;
        }
    }
    Ok(())
}

/// Dies with the bar drawn over the keyboard while New chat is typed in: the bar goes while the
/// keyboard is up, as an iOS tab bar does, and the composer sits on the keyboard.
#[test]
fn the_bar_hides_while_the_keyboard_is_up() -> Check {
    let mut phone = Phone::bare()?;
    phone.press("new-chat.composer.input")?;
    // An iPhone's keyboard with its suggestion row, over the home bar.
    phone.runtime.set_keyboard_inset(336.0);
    // The page glides up over the frames after the keyboard comes.
    for _ in 0..6 {
        phone.frame();
    }
    assert!(
        phone.rect("narrow.bar").is_err(),
        "the bar is under the keyboard"
    );
    let [_, y, _, h] = phone.rect("new-chat.composer")?;
    let k = phone.runtime.zoom();
    assert!(
        (y + h) * k <= SIZE.1 - 336.0 + 0.5,
        "the composer is above the keyboard: {} > {}",
        (y + h) * k,
        SIZE.1 - 336.0
    );
    phone.runtime.set_keyboard_inset(0.0);
    phone.frame();
    phone.rect("narrow.bar.chat")?;
    Ok(())
}

/// Dies with a Mac's key chords on the glass: the improve row's ⌘I and the ask's ↵ and ⌘↵ name
/// keys a phone has no way to press. The row's lengths are still there to tap.
#[test]
fn a_phone_draws_no_key_chords() -> Check {
    let mut phone = asked(ALLOWED, THREAD)?;
    if let Ok(mut hub) = phone.runtime.state.hub.try_borrow_mut()
        && let Some(thread) = hub.model.wire.threads.get_mut(&ThreadId::new(THREAD))
    {
        thread.rewriter = Some(yd_core::reduce::threads::RewriteLength::Medium);
    }
    phone.frame();
    let shown = phone.runtime.elements();
    let chords: Vec<String> = shown
        .iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.text.clone())
        .filter(|words| words.contains('⌘') || words.contains('↵'))
        .collect();
    assert_eq!(chords, [""; 0], "chords on a phone");
    phone.press("narrow.bar.all")?;
    phone.press("narrow.all.settings")?;
    let shown = phone.runtime.elements();
    let keycaps = shown
        .iter()
        .filter(|e| !e.exiting && e.role == "keycap")
        .count();
    assert_eq!(keycaps, 0, "keycaps in Settings on a phone");
    Ok(())
}

/// Dies with the bar dead under New chat: a press on All or a panel changed the narrow view
/// behind New chat, which kept the screen.
#[test]
fn the_bar_under_new_chat_opens_what_it_names() -> Check {
    let mut phone = Phone::bare()?;
    phone.rect("new-chat.composer.input")?;
    phone.press("narrow.bar.all")?;
    phone.rect("narrow.all.new")?;
    assert!(
        phone.rect("new-chat.composer.input").is_err(),
        "All, not New chat"
    );
    phone.press("narrow.all.new")?;
    phone.rect("new-chat.composer.input")?;
    Ok(())
}

/// Dies with no way back to New chat once a conversation is open: the list has the box a new
/// chat is typed in, and All has the page.
#[test]
fn a_new_chat_is_one_press_from_the_list_and_from_all() -> Check {
    let mut phone = opened(ALLOWED, THREAD)?;
    phone.press("narrow.back")?;
    phone.rect("narrow.threads")?;
    phone.rect("new-chat.composer.input")?;
    phone.press(&format!("shell.thread.{THREAD}.sidebar-row"))?;
    phone.press("narrow.bar.all")?;
    phone.press("narrow.all.new")?;
    phone.rect("phone.back")?;
    Ok(())
}

/// Dies with Terminal gone from the bar in a session that has run no command yet: the phone
/// starts a shell on the host from any session, so its button does not come and go.
#[test]
fn the_bar_offers_terminal_before_any_command_ran() -> Check {
    let mut phone = Phone::start(ALLOWED)?;
    phone.until("the host answers", |model| {
        matches!(model.wire.link, yd_core::reduce::state::Link::Up { .. })
    })?;
    phone.rect("new-chat.composer.input")?;
    phone
        .rect("narrow.bar.terminal")
        .map_err(|_| "no Terminal under New chat")?;
    Ok(())
}

/// Dies with a send from the phone's New chat leaving New chat up: the session is made in the
/// folder typed, the words are its first prompt, and its conversation fills the window.
#[test]
fn a_send_from_new_chat_starts_the_session_and_opens_its_chat() -> Check {
    let mut phone = Phone::start(ALLOWED)?;
    phone.until("the host answers", |model| {
        matches!(model.wire.link, yd_core::reduce::state::Link::Up { .. })
    })?;
    phone.press(yd_panes::new_chat::view::HOST_FOLDER)?;
    let folder = KeyEvent::from(Key::Text("$PROJECT".into()));
    phone.runtime.key(folder);
    phone.runtime.key(KeyEvent::from(Key::Enter));
    phone.frame();
    phone.press("new-chat.composer.input")?;
    let typed = KeyEvent::from(Key::Text("run the command".into()));
    phone.runtime.key(typed);
    phone.frame();
    phone.press("new-chat.composer.send")?;
    phone.until("the session is made", |model| {
        state(model, THREAD).is_some()
    })?;
    for _ in 0..4 {
        phone.frame();
    }
    assert!(!fresh(&phone)?, "the new session shows, not New chat");
    phone.rect("narrow.back")?;
    assert!(
        phone.rect("new-chat.composer.input").is_err(),
        "New chat went"
    );
    let hub = phone.runtime.state.hub.try_borrow()?;
    let shown = shown::thread(&hub, MAIN).map(|thread| thread.id.clone());
    assert_eq!(shown, Some(ThreadId::new(THREAD)));
    drop(hub);
    let heard: Vec<Value> = phone.heard.try_iter().collect();
    let prompt = heard
        .iter()
        .find(|frame| frame["method"] == "session/prompt");
    let prompt = prompt.ok_or("no prompt went")?;
    assert_eq!(prompt["params"]["prompt"][0]["text"], "run the command");
    let made = heard.iter().find(|frame| frame["method"] == "session/new");
    let cwd = made.map(|frame| frame["params"]["cwd"].clone());
    assert_eq!(
        cwd,
        Some(Value::from("$PROJECT")),
        "the Mac's folder, not the phone's"
    );
    Ok(())
}

/// Dies with the plus menu's first row under the status bar, where the Dynamic Island hides it:
/// a menu taller than the room above the box stays below the window's top inset.
#[test]
fn the_plus_menu_stays_clear_of_the_status_bar() -> Check {
    let mut phone = asked(ALLOWED, THREAD)?;
    if let Ok(mut hub) = phone.runtime.state.hub.try_borrow_mut()
        && let Some(thread) = hub.model.wire.threads.get_mut(&ThreadId::new(THREAD))
    {
        thread.rewriter = Some(yd_core::reduce::threads::RewriteLength::Medium);
    }
    phone.frame();
    phone.press(".composer.plus")?;
    for _ in 0..4 {
        phone.frame();
    }
    let shown = phone.runtime.elements();
    let zoom = phone.runtime.zoom();
    let menu = shown
        .iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some("window.popup-menu"));
    let top = menu.ok_or("the plus opened no menu")?.visible[1] * zoom;
    assert!(
        top >= INSETS[0],
        "the menu's top at {top} is under the {} inset",
        INSETS[0]
    );
    Ok(())
}

/// Dies with a Return meant for the plus button's menu allowing what the chat under it asks for.
#[test]
fn a_return_over_the_plus_menu_answers_no_ask() -> Check {
    for menu in [true, false] {
        let mut phone = asked(ALLOWED, THREAD)?;
        phone.frame();
        if menu {
            phone.press(".composer.plus")?;
        }
        phone.runtime.update(|_, tx| tx.blur());
        (0..4).for_each(|_| phone.frame());
        let (key, mods) = (Key::Enter, rune::Mods::default());
        phone.runtime.key(KeyEvent { key, mods });
        phone.frame();
        let mut heard = phone.heard.try_iter();
        let answered = heard.any(|frame| frame["result"]["outcome"].is_object());
        assert_eq!(answered, !menu, "menu: {menu}");
    }
    Ok(())
}

/// Dies with a Theme button on New chat, or a theme kept from the first fit: Ink picked in the
/// gallery Settings opens is drawn at a phone's sizes and kept in the settings.
#[test]
fn a_theme_picked_on_the_phone_draws_at_phone_size_and_is_kept() -> Check {
    let mut phone = Phone::bare()?;
    phone.frame();
    assert!(phone.rect("phone.themes").is_err(), "no Theme on New chat");
    phone.press("narrow.bar.all")?;
    phone.press("narrow.all.settings")?;
    phone.press(".group.Appearance")?;
    phone.press(".control.appearance.theme.edit")?;
    phone.press(".row.ink")?;
    for _ in 0..4 {
        phone.frame();
    }
    let ink = yd_ui::theme::files::Library::default()
        .theme(&yd_core::ids::ThemeId::new("ink"))
        .ok_or("no Ink")?
        .tokens();
    let k = phone.runtime.zoom();
    let hub = phone.runtime.state.hub.try_borrow()?;
    let tokens = &hub.model.tokens;
    assert_eq!((tokens.window, tokens.accent), (ink.window, ink.accent));
    assert!(
        (tokens.row * k - 44.0).abs() < 0.5,
        "a row is a finger tall on the glass: {} at zoom {k}",
        tokens.row
    );
    let kept = hub.model.settings.value(yd_panes::themes::pane::THEME);
    assert_eq!(
        kept,
        Some(&yd_core::settings::schema::SettingValue::Text("ink".into()))
    );
    Ok(())
}

/// Dies with no bar under the list the app opens on, then under New chat: the bar is the phone
/// shell's, under every screen.
#[test]
fn the_bar_is_under_the_list_and_new_chat() -> Check {
    let mut runtime = Runtime::new(init(), view, SIZE, Env::new(true, 3.0));
    runtime.poll = Some(poll);
    runtime.set_safe_area(INSETS);
    let mut phone = Phone {
        runtime,
        heard: channel().1,
    };
    phone.answer(Ok(()))?;
    phone.rect("new-chat.composer.input")?;
    phone
        .rect("narrow.bar.chat")
        .map_err(|_| "no bar under New chat")?;
    phone.press("phone.back")?;
    phone.rect("narrow.threads")?;
    phone
        .rect("narrow.bar.chat")
        .map_err(|_| "no bar under the list")?;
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
    assert_eq!((list[0], list[2]), (0.0, thread_list::LIST_W));
    assert!(keyed(compact::KEY).is_none(), "the grid needs no way back");
    Ok(())
}

/// An iPad's window at its full width.
const WIDE: (f32, f32) = (1024.0, 768.0);
/// The least window the grid draws in, the grid's floor.
const FLOOR: (f32, f32) = (MIN_WINDOW.w, MIN_WINDOW.h);

/// The panes, the session shown, the asks up and the composer's words.
type Kept = (String, Option<ThreadId>, usize, Option<String>);

impl Phone {
    /// Resizes the window as Split View does, and draws what the new size asks for.
    fn resize(&mut self, size: (f32, f32)) {
        self.runtime.set_viewport(size, 3.0);
        for _ in 0..4 {
            self.frame();
        }
    }

    /// What the window keeps across a resize: its panes, the session shown, the turn's ask and the
    /// words typed in the composer.
    fn kept(&self) -> Result<Kept, Box<dyn Error>> {
        let hub = self.runtime.state.hub.try_borrow()?;
        // `unseen` is not kept: drawing a pane is what sees it.
        let panes: Vec<_> = hub
            .model
            .grid
            .panes
            .iter()
            .map(|p| (p.id, p.kind))
            .collect();
        let panes = format!("{panes:?} new chat: {}", shown::fresh(&hub, MAIN));
        let thread = shown::thread(&hub, MAIN).map(|thread| thread.id.clone());
        let shown = self.runtime.elements();
        let input = shown.iter().find(|e| {
            e.key
                .as_deref()
                .is_some_and(|k| k.ends_with(".composer.input"))
        });
        let words = input.and_then(|input| input.text.clone());
        Ok((panes, thread, hub.model.wire.asks.len(), words))
    }
}

/// Either side of the grid's floor, drawn at the width alone: the narrow view's own root under
/// it, the list beside the grid at it.
#[test]
fn a_window_draws_the_narrow_view_under_720_points_and_the_grid_at_720() -> Check {
    for (width, wide) in [(719.0, false), (720.0, true), (1024.0, true)] {
        let mut runtime = Runtime::new(init(), view, (width, 1000.0), Env::new(true, 2.0));
        runtime.poll = Some(poll);
        pass(&mut runtime)?;
        runtime.update(|win, _| {
            shown::leave(win);
        });
        runtime.frame(1.0 / 60.0);
        let shown = runtime.elements();
        let keyed = |key: &str| shown.iter().any(|e| e.key.as_deref() == Some(key));
        assert_eq!(
            keyed("phone.list"),
            wide,
            "{width}: the list beside the grid"
        );
        assert_eq!(keyed(compact::KEY), !wide, "{width}: the narrow view");
    }
    Ok(())
}

/// Split View narrows the window mid-turn, the person's ask up: the session, ask, panes and
/// half-typed answer are the ones it had, and widening it again gives the same.
#[test]
fn a_resize_across_the_floor_mid_turn_loses_nothing() -> Check {
    let mut phone = asked(ALLOWED, THREAD)?;
    phone.press(".composer.input")?;
    phone
        .runtime
        .key(KeyEvent::from(Key::Text("and then".into())));
    phone.frame();
    let before = phone.kept()?;
    let draft = before.3.as_deref().unwrap_or_default();
    assert!(draft.ends_with("and then"), "the draft is typed: {draft:?}");
    assert_eq!(before.2, 1, "the ask waits");

    phone.resize(WIDE);
    phone.rect("phone.list")?;
    assert!(phone.rect(compact::KEY).is_err(), "the narrow view went");
    assert_eq!(phone.kept()?, before, "widened");

    phone.resize(SIZE);
    phone.rect(compact::KEY)?;
    assert!(phone.rect("phone.list").is_err(), "the list went");
    assert_eq!(phone.kept()?, before, "narrowed again");

    // A pane the person filled on the wide side is filled when the window is wide again.
    phone.resize(WIDE);
    let filled = |phone: &Phone| -> Result<Option<PaneId>, Box<dyn Error>> {
        Ok(phone.runtime.state.hub.try_borrow()?.model.grid.fills(MAIN))
    };
    // The chat: the one pane every grid has, whatever the host sends.
    let fill = Msg::Grid(GridMsg::Fill(PaneId(1)));
    phone.runtime.update(move |win, _| dispatch(win, fill));
    phone.frame();
    assert_eq!(filled(&phone)?, Some(PaneId(1)), "filled on the wide side");
    let wide = phone.kept()?;
    phone.resize(SIZE);
    phone.resize(WIDE);
    assert_eq!(filled(&phone)?, Some(PaneId(1)), "still filled");
    assert_eq!(phone.kept()?, wide, "the wide side as it was left");
    Ok(())
}

/// A hardware keyboard's ⌘N at the iPad's window runs New chat: the key arrives as Rune's iOS
/// presses make it, `Key::Command` with ⌘ held, and nothing in the window has the focus.
#[test]
fn a_command_key_from_a_hardware_keyboard_runs_the_shortcut_map_command() -> Check {
    let mut phone = asked(ALLOWED, THREAD)?;
    phone.resize(WIDE);
    assert!(!fresh(&phone)?, "a thread, not New chat, shows");
    let mods = rune::Mods {
        cmd: true,
        ..rune::Mods::default()
    };
    phone.runtime.key(KeyEvent {
        key: Key::Command('n'),
        mods,
    });
    phone.frame();
    assert!(fresh(&phone)?, "⌘N asked for New chat");
    Ok(())
}

fn fresh(phone: &Phone) -> Result<bool, Box<dyn Error>> {
    let hub = phone.runtime.state.hub.try_borrow()?;
    Ok(shown::fresh(&hub, MAIN))
}

/// A session of 207 recorded lines, many tool calls: the conversation is longer than a phone.
const LONG: &str = include_str!("../../../../fixtures/wire/tools-turn.jsonl");
/// The steps after the fourth opened in place, so the conversation is longer than the grid's
/// pane at its floor below the row the reader keeps.
const OPENED: [&str; 3] = ["t6", "t7", "t8"];

/// The long conversation opened in a phone's window, settled on its newest line.
fn long() -> Result<Runtime<Win>, Box<dyn Error>> {
    long_with(&[])
}

/// [`long`] with a row a step, the steps `opened` opened in place.
fn long_with(opened: &[&str]) -> Result<Runtime<Win>, Box<dyn Error>> {
    let mut win = init();
    yd_core::wire::replay::play(&mut win.hub.try_borrow_mut()?.model, LONG)?;
    let at = LONG.find("\"sessionId\":\"").ok_or("no session")? + 13;
    let id = LONG.get(at..at + 36).ok_or("short id")?;
    shown::show(&mut win, ThreadId::new(id));
    if let Ok(mut hub) = win.hub.try_borrow_mut() {
        yd_panes::chat::pane::View::Compact.first(&mut hub);
        let chats: Vec<PaneId> = hub.model.grid.panes.iter().map(|pane| pane.id).collect();
        for pane in chats {
            if let Some(chat) = hub.panes.get_mut::<yd_panes::chat::pane::Chat>(Some(pane)) {
                let open = opened
                    .iter()
                    .map(|id| yd_core::reduce::turns::CallId::new(*id));
                chat.steps = open.collect();
            }
        }
    }
    let mut runtime = Runtime::new(win, view, SIZE, Env::new(true, 3.0));
    runtime.poll = Some(poll);
    runtime.on_key = Some(on_key);
    pass(&mut runtime)?;
    frames(&mut runtime, SIZE);
    Ok(runtime)
}

/// A phone's screen with its keyboard up, which [`long`]'s conversation is taller than.
const LOW: (f32, f32) = (SIZE.0, 500.0);

/// Past the face check the app asks first, as one the system passed.
fn pass(runtime: &mut Runtime<Win>) -> Check {
    runtime.frame(1.0 / 60.0);
    runtime.resolve_user_presence(Ok(()))?;
    runtime.frame(1.0 / 60.0);
    Ok(())
}

fn frames(runtime: &mut Runtime<Win>, size: (f32, f32)) {
    runtime.set_viewport(size, 3.0);
    for _ in 0..6 {
        runtime.update(|_, _| {});
        runtime.frame(1.0 / 60.0);
    }
}

/// The rectangle of the one element on screen whose key ends with `end`.
fn place(runtime: &Runtime<Win>, end: &str) -> Result<[f32; 4], Box<dyn Error>> {
    let shown = runtime.elements();
    let mut found = shown.iter().filter(|e| !e.exiting);
    let found = found.find(|e| e.key.as_deref().is_some_and(|k| k.ends_with(end)));
    Ok(found.ok_or_else(|| format!("nothing keyed …{end}"))?.rect)
}

/// How far down the conversation the window shows: its timeline's own offset.
fn offset(runtime: &Runtime<Win>) -> Result<f32, Box<dyn Error>> {
    let conversation = place(runtime, ".conversation")?;
    Ok(conversation[1] - place(runtime, ".timeline")?[1])
}

/// The reader scrolled up a long conversation stays where they were when the window crosses the
/// floor and back: the grid does not draw it from its newest line.
#[test]
fn a_resize_across_the_floor_keeps_a_long_conversation_where_it_was_read() -> Check {
    let mut runtime = long()?;
    for _ in 0..10 {
        frames(&mut runtime, LOW);
    }
    let [x, y, w, h] = place(&runtime, ".conversation")?;
    let bottom = |runtime: &Runtime<Win>| runtime.scroll_at_bottom("chat-1.conversation");
    assert_eq!(
        bottom(&runtime),
        Some(true),
        "a conversation opens on its newest line"
    );
    let end = offset(&runtime)?;
    runtime.wheel(x + w / 2.0, y + h / 2.0, end / 2.0);
    frames(&mut runtime, LOW);
    let read = offset(&runtime)?;
    assert!(
        read > 20.0 && read < end - 20.0,
        "partway up: {read} of {end}"
    );

    // Wide it is clamped to what the grid's taller pane can scroll, and still off the newest line
    // of the narrow view's: the window comes back to where the reader was, on its first frame.
    runtime.set_viewport(WIDE, 3.0);
    runtime.update(|_, _| {});
    runtime.frame(1.0 / 60.0);
    place(&runtime, ".conversation")?;
    frames(&mut runtime, WIDE);
    runtime.set_viewport(LOW, 3.0);
    for frame in 0..6 {
        runtime.update(|_, _| {});
        runtime.frame(1.0 / 60.0);
        let at = offset(&runtime)?;
        assert!(
            (at - read).abs() < 1.0,
            "frame {frame}: {at} where {read} was read"
        );
    }
    Ok(())
}

/// Each tool step's row of the conversation and how far its top sits below the conversation's.
fn steps(runtime: &Runtime<Win>) -> Result<Vec<(String, f32)>, Box<dyn Error>> {
    let top = place(runtime, ".conversation")?[1];
    let shown = runtime.elements();
    let rows = shown.iter().filter(|e| !e.exiting).filter_map(|e| {
        let key = e.key.as_deref()?;
        let id = key.strip_prefix("chat-1.step.")?;
        (!id.contains('.')).then(|| (key.to_owned(), e.rect[1] - top))
    });
    Ok(rows.collect())
}

/// Dies with the place kept in points: every row above the reader rewraps at the new width, so
/// the same offset puts the row read wholly off the top of the grid's pane.
#[test]
fn a_resize_across_the_floor_keeps_the_row_read_at_the_top() -> Check {
    let mut runtime = long_with(&OPENED)?;
    // Read with the keyboard up, as the reply is being written: the conversation is a strip.
    runtime.set_keyboard_inset(336.0);
    frames(&mut runtime, SIZE);
    let [x, y, w, h] = place(&runtime, ".conversation")?;
    runtime.wheel(x + w / 2.0, y + h / 2.0, offset(&runtime)? + 100.0);
    frames(&mut runtime, SIZE);
    // The fourth step, its top 10 points over the window's: a row half read.
    let (row, top) = steps(&runtime)?.get(3).cloned().ok_or("no fourth step")?;
    runtime.wheel(x + w / 2.0, y + h / 2.0, -(top + 10.0));
    frames(&mut runtime, SIZE);
    let read = steps(&runtime)?;
    let at = read.iter().find(|(key, _)| *key == row).map(|(_, at)| *at);
    assert_eq!(at.map(f32::round), Some(-10.0), "{row} half read narrow");
    // On the glass: the narrow view is zoomed, the grid is not.
    let glass = -10.0 * runtime.zoom();

    runtime.set_keyboard_inset(0.0);
    runtime.set_viewport(FLOOR, 3.0);
    // The first frame draws the offset in points; the row lands, placed from its own layout,
    // on the next.
    runtime.update(|_, _| {});
    runtime.frame(1.0 / 60.0);
    // At the floor in the glass's points, not the narrow view's zoomed ones: the grid is back.
    place(&runtime, "phone.list")?;
    for frame in 1..6 {
        runtime.update(|_, _| {});
        runtime.frame(1.0 / 60.0);
        let wide = steps(&runtime)?;
        let wide = wide.iter().find(|(key, _)| *key == row).map(|(_, at)| *at);
        let wide = wide.ok_or("the row read is not drawn at the floor")?;
        assert!(
            (wide - glass).abs() < 1.0,
            "frame {frame}: {row} {glass} narrow, {wide} at the floor"
        );
    }
    Ok(())
}

/// The roles a press acts on, as Rune's focus table lists them.
const PRESSED: [&str; 9] = [
    "button", "link", "tab", "checkbox", "switch", "radio", "combobox", "treeitem", "gridcell",
];

/// What a finger presses on the screen as it is, each too small for one (44 points) with its key
/// and size. The wide grid is not zoomed, so its points are the glass's.
fn small_hits(phone: &Phone) -> Vec<String> {
    let zoom = phone.runtime.zoom();
    let shown = phone.runtime.elements();
    let hits = shown.iter().filter(|e| !e.exiting && !e.inert);
    let hits = hits.filter(|e| e.focusable || PRESSED.contains(&e.role));
    let small = hits.filter(|e| e.rect[2].min(e.rect[3]) * zoom < 43.99);
    small
        .map(|e| format!("{} {:?}", e.key.as_deref().unwrap_or(&e.path), e.rect))
        .collect()
}

/// The recorded approval turn on an iPad's window: the grid with the thread list, the tab strip and
/// the ask's card up, and nothing a press acts on under a finger.
#[test]
fn on_an_ipad_nothing_a_finger_must_hit_is_under_44_points() -> Check {
    let mut phone = asked(ALLOWED, THREAD)?;
    phone.resize(FLOOR);
    for _ in 0..120 {
        phone.frame();
    }
    let hits = phone.runtime.elements().len();
    assert!(hits > 20, "the grid is drawn: {hits} elements");
    assert_eq!(small_hits(&phone), Vec::<String>::new());
    Ok(())
}

/// The app the iPad runs hears keys nothing focused took: without the hook a ⌘ chord goes nowhere,
/// whatever the window does with it.
#[test]
fn the_app_the_ipad_runs_has_the_key_hook() {
    assert!(spec(true).on_key.is_some());
}

/// Five threads `session/list` gave, recorded from `yi serve`.
const LISTED: &str = include_str!("../../../../fixtures/wire/lists.jsonl");

/// A list first drawn from one thread under another heading stays at its top when the host's
/// forty arrive: the rows above that thread show, not scroll off to keep it where it was.
#[test]
fn the_list_stays_at_its_top_when_newer_threads_arrive_above_its_first_row() -> Check {
    let send = LISTED
        .lines()
        .find(|line| line.contains("\"session/list\""))
        .ok_or("no ask")?;
    let listed = LISTED
        .lines()
        .find(|line| line.contains("\"sessions\":[{"))
        .ok_or("no list")?;
    let mut row: Value = serde_json::from_str(listed)?;
    let one = row["frame"]["result"]["sessions"][0].clone();
    let mut many = Vec::new();
    for copy in 0..40u64 {
        let mut session = one.clone();
        session["sessionId"] = format!("01a1de97-0000-7000-8000-{copy:012}").into();
        session["_meta"]["yi"]["lastEventMs"] = (1_794_735_853_801 - copy * 1000).into();
        many.push(session);
    }
    let mut last = many.last().cloned().ok_or("no rows")?;
    last["cwd"] = "$PROJECT".into();
    row["frame"]["result"]["sessions"] = Value::Array(vec![last]);
    let alone = format!("{send}\n{row}\n");
    row["frame"]["result"]["sessions"] = Value::Array(many);
    let all = format!("{send}\n{row}\n");
    let win = init();
    yd_core::wire::replay::play(&mut win.hub.try_borrow_mut()?.model, &alone)?;
    let mut runtime = Runtime::new(win, view, SIZE, Env::new(true, 3.0));
    runtime.poll = Some(poll);
    runtime.set_safe_area(INSETS);
    pass(&mut runtime)?;
    frames(&mut runtime, SIZE);
    tap(&mut runtime, "phone.back", 1)?;
    frames(&mut runtime, SIZE);
    yd_core::wire::replay::play(&mut runtime.state.hub.try_borrow_mut()?.model, &all)?;
    frames(&mut runtime, SIZE);
    let [_, top, _, _] = place(&runtime, "shell.sidebar.scroll")?;
    let [_, rows, _, _] = place(&runtime, "shell.sidebar.rows")?;
    assert!(
        rows >= top,
        "the list's first row is under its top, not above it: {rows} < {top}"
    );
    Ok(())
}

/// The composer's words in the window.
fn drafted(runtime: &Runtime<Win>) -> Option<String> {
    let shown = runtime.elements();
    let field = shown.iter().find(|e| {
        !e.exiting
            && e.key
                .as_deref()
                .is_some_and(|k| k.ends_with(".composer.input"))
    });
    field.and_then(|e| e.text.clone())
}

/// Dies with words typed in one session's box showing in the next session's: the phone's one
/// chat pane follows the session shown, and its draft followed the pane, not the session.
#[test]
fn a_draft_stays_with_the_session_it_was_typed_in() -> Check {
    let send = LISTED
        .lines()
        .find(|line| line.contains("\"session/list\""))
        .ok_or("no ask")?;
    let listed = LISTED
        .lines()
        .find(|line| line.contains("\"sessions\":[{"))
        .ok_or("no list")?;
    let mut win = init();
    yd_core::wire::replay::play(
        &mut win.hub.try_borrow_mut()?.model,
        &format!("{send}\n{listed}\n"),
    )?;
    let (one, two) = (
        ThreadId::new("01a1de97-d02c-79c2-940c-f7bb1e2b2cd8"),
        ThreadId::new("01a1de97-c28d-7c67-a51d-8d977b7c7930"),
    );
    shown::show(&mut win, one.clone());
    let mut runtime = Runtime::new(win, view, SIZE, Env::new(true, 3.0));
    runtime.poll = Some(poll);
    pass(&mut runtime)?;
    frames(&mut runtime, SIZE);
    let [x, y, w, h] = place(&runtime, ".composer.input")?;
    runtime.pointer_down(x + w / 2.0, y + h / 2.0);
    runtime.pointer_up(x + w / 2.0, y + h / 2.0);
    runtime.frame(TICK);
    runtime.key(KeyEvent::from(Key::Text("only for the first".into())));
    frames(&mut runtime, SIZE);
    assert_eq!(drafted(&runtime).as_deref(), Some("only for the first"));
    runtime.update(move |win, _| shown::show(win, two.clone()));
    frames(&mut runtime, SIZE);
    assert_eq!(
        drafted(&runtime).as_deref(),
        Some(""),
        "the second session's box"
    );
    runtime.update(move |win, _| shown::show(win, one.clone()));
    frames(&mut runtime, SIZE);
    assert_eq!(
        drafted(&runtime).as_deref(),
        Some("only for the first"),
        "the first session's words wait in its box"
    );
    Ok(())
}

/// Whether an element keyed `key` is on screen.
/// What an unlocked phone shows first: New chat's box.
const OPEN: &str = "new-chat.composer.input";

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
    assert!(shows(&runtime, "phone.lock") && !shows(&runtime, OPEN));
    // A build that cannot ask for Face ID stays shut and says why.
    runtime.resolve_user_presence(Err(UserPresenceError::Unavailable))?;
    runtime.frame(1.0 / 60.0);
    assert!(
        runtime.user_presence().is_none(),
        "a refusal does not ask again by itself"
    );
    assert!(shows(&runtime, "phone.unlock") && !shows(&runtime, OPEN));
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
    runtime.resolve_user_presence(Ok(()))?;
    runtime.frame(1.0 / 60.0);
    assert!(shows(&runtime, OPEN) && !shows(&runtime, "phone.lock"));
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
    phone.press("phone.back")?;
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
    phone.runtime.key(KeyEvent {
        key: Key::Command('n'),
        mods: rune::Mods {
            cmd: true,
            ..rune::Mods::default()
        },
    });
    phone.frame();
    assert!(!fresh(&phone)?, "a locked shortcut cannot open New chat");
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
    assert!(shows(&runtime, OPEN), "a passed check opens");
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
fn going_away_draws_the_lock_before_the_switcher_takes_its_picture() -> Check {
    let mut runtime = unlocked()?;
    leave(&mut runtime);
    assert!(shows(&runtime, "phone.lock"));
    Ok(())
}

/// Dies with Face ID asked again or the lock drawn under a system prompt: paste permission or a
/// banner makes the app inactive for a moment, which is not leaving it.
#[test]
fn a_system_prompt_over_the_app_leaves_it_open() -> Check {
    let mut runtime = unlocked()?;
    runtime.window_focus(false);
    runtime.frame(TICK);
    assert!(!shows(&runtime, "phone.lock"), "covered under the prompt");
    runtime.window_focus(true);
    runtime.frame(TICK);
    assert!(runtime.user_presence().is_none(), "asked again");
    assert!(shows(&runtime, "new-chat.composer.input") && !shows(&runtime, "phone.lock"));
    Ok(())
}

/// Dies with the lock armed by a glance at another app, or left open after a long one: only a
/// background longer than the grace asks again.
#[test]
fn only_a_background_past_the_grace_asks_again() -> Check {
    let mut runtime = unlocked()?;
    leave(&mut runtime);
    runtime.set_live_visible(true);
    runtime.window_focus(true);
    runtime.frame(TICK);
    assert!(
        runtime.user_presence().is_none(),
        "a short background asked"
    );
    leave(&mut runtime);
    lock::age(&mut runtime.state, lock::GRACE);
    runtime.set_live_visible(true);
    runtime.window_focus(true);
    runtime.frame(TICK);
    assert!(
        runtime.user_presence().is_some(),
        "a long background did not ask"
    );
    Ok(())
}

#[test]
fn coming_back_asks_only_once_the_app_is_active_again() -> Check {
    let mut runtime = unlocked()?;
    leave(&mut runtime);
    lock::age(&mut runtime.state, lock::GRACE);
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
    assert!(shows(&runtime, OPEN), "the check that was up opens it");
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
    assert!(shows(&runtime, OPEN));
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
    assert!(shows(&runtime, OPEN), "the pass under the sheet opens");
    Ok(())
}

/// Dies with a held finger on a row doing nothing, or its menu naming keys: a long press is a
/// phone's way to the row's menu, whose pin is the Mac's own.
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
    phone.press("phone.back")?;
    hold(&mut phone, &format!("shell.thread.{THREAD}.sidebar-row"))?;
    phone.rect("window.context-menu.row.thread.pin")?;
    // Showed "⌘⇧P" on its rows and "Hold ⌥ for the system menu" under them: a phone has neither.
    let shown = phone.runtime.elements();
    let said = shown.iter().filter_map(|e| e.text.as_deref());
    let keyed: Vec<&str> = said.filter(|t| t.contains(['⌘', '⌥'])).collect();
    assert!(keyed.is_empty(), "keys a phone has none of: {keyed:?}");
    Ok(())
}

/// 0.8 s of frames at 60 a second: a hold Rune takes for a long press.
const HELD_FRAMES: usize = 48;

/// Holds a finger on `key` as long as a person does for a menu, then lifts it.
fn hold(phone: &mut Phone, key: &str) -> Check {
    // The list glides in from New chat's place: hold the row only once it has stopped moving.
    let mut at = phone.rect(key)?;
    for _ in 0..240 {
        phone.frame();
        let now = phone.rect(key)?;
        if now == at {
            break;
        }
        at = now;
    }
    let [x, y, w, h] = at;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    phone.runtime.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    // Incident: a wall-clock hold drew too few frames on a loaded machine, and Rune times a hold
    // by its frame clock, so the press lifted as a tap and opened the session (#3011).
    for _ in 0..HELD_FRAMES {
        phone.frame();
    }
    phone.runtime.touch(1, rune::TouchPhase::Ended, x, y, 0.8);
    phone.frame();
    Ok(())
}

/// Dies with a held project header doing nothing, or folding the project as a tap does: its menu
/// starts a chat in that folder, as the Mac's right-click on it does.
#[test]
fn a_long_press_on_a_project_header_opens_its_menu_and_does_not_fold_it() -> Check {
    let mut phone = Phone::start(ALLOWED)?;
    phone.until("the host answers", |model| {
        matches!(model.wire.link, yd_core::reduce::state::Link::Up { .. })
    })?;
    phone.press("phone.back")?;
    let place = thread_list::thing(Kind::Place, "$PROJECT").ok_or("no place")?;
    dispatch(
        &mut phone.runtime.state,
        Msg::Command(Route::Wire, Ran::new(NEW).on(place)),
    );
    phone.until("the session is listed", |model| {
        state(model, THREAD).is_some()
    })?;
    let shown = phone.runtime.elements();
    let header = shown.iter().filter_map(|e| e.key.clone());
    let header = header
        .into_iter()
        .find(|k| k.starts_with("shell.group.") && k.ends_with(".sidebar-label"));
    let header = header.ok_or("no project header")?;
    hold(&mut phone, &header)?;
    phone.rect("window.context-menu.row.thread.new")?;
    phone.rect(&format!("shell.thread.{THREAD}.sidebar-row"))?;
    Ok(())
}

/// Dies with the lock's words fading out over New chat, drawn at the new page's zoom so they
/// sit a third further down and right than they were: the lock goes the frame the check passes.
#[test]
fn the_lock_is_gone_the_frame_the_check_passes() -> Check {
    let mut runtime = Runtime::new(init(), view, SIZE, Env::new(true, 3.0));
    runtime.poll = Some(poll);
    runtime.set_safe_area(INSETS);
    let mut phone = Phone {
        runtime,
        heard: channel().1,
    };
    phone.answer(Ok(()))?;
    let shown = phone.runtime.elements();
    let left: Vec<_> = shown
        .iter()
        .filter(|e| {
            e.key.as_deref() == Some("phone.lock") || e.text.as_deref() == Some("Yi is locked")
        })
        .map(|e| (e.key.clone(), e.text.clone(), e.rect))
        .collect();
    assert_eq!(left, [], "the lock is still drawn");
    Ok(())
}

/// Dies with a paste that reaches nothing on a phone: the root took no paste, or the Allow Paste
/// prompt's moment of inactivity locked the app and took the shell's focus with it.
#[test]
fn a_paste_on_a_phone_is_typed_into_the_shell_shown() -> Check {
    let mut phone = Phone::start(ALLOWED)?;
    phone.until("the host answers", |model| {
        matches!(model.wire.link, yd_core::reduce::state::Link::Up { .. })
    })?;
    phone.press("narrow.bar.terminal")?;
    phone.frame();
    let shown = phone.runtime.elements();
    let screen = shown.iter().filter_map(|e| e.key.clone());
    let mut screen = screen.filter(|key| key.starts_with("terminal-") && key.contains(".screen."));
    let screen = screen.next().ok_or("no shell on screen")?;
    let typed: std::rc::Rc<std::cell::RefCell<Vec<Vec<u8>>>> = std::rc::Rc::default();
    let log = std::rc::Rc::clone(&typed);
    phone
        .runtime
        .state
        .hub
        .try_borrow_mut()?
        .set_sink(move |effect| {
            if let yd_core::msg::Effect::Source(_, yd_core::feed::SourceCmd::Input(bytes)) = effect
            {
                log.borrow_mut().push(bytes);
            }
        });
    phone.runtime.update(|_, tx| tx.focus(screen, false));
    phone.frame();
    // The system's Allow Paste prompt makes the app inactive while it is up.
    phone.runtime.window_focus(false);
    phone.frame();
    phone.runtime.window_focus(true);
    phone.frame();
    phone.runtime.paste("echo pasted".to_owned());
    phone.frame();
    let typed = typed.borrow().concat();
    assert!(
        String::from_utf8_lossy(&typed).contains("echo pasted"),
        "typed: {typed:?}"
    );
    Ok(())
}

/// Dies with a phone that has no passcode and no face locked out of Yi for good: a phone with no
/// security of its own has nothing for the lock to stand on, so Yi opens.
#[test]
fn a_phone_with_no_passcode_opens_yi() -> Check {
    let mut runtime = app(false).headless_runtime(SIZE, Env::new(true, 3.0));
    runtime.frame(TICK);
    runtime.resolve_user_presence(Err(UserPresenceError::NotEnrolled))?;
    runtime.frame(TICK);
    assert!(shows(&runtime, "new-chat.composer.input") && !shows(&runtime, "phone.lock"));
    Ok(())
}

/// Dies with a face check that has no passcode to fall back on, so a face the camera cannot read
/// leaves the person at a dead end.
#[test]
fn the_check_lets_the_passcode_stand_in_for_a_face() -> Check {
    let mut runtime = app(false).headless_runtime(SIZE, Env::new(true, 3.0));
    runtime.frame(TICK);
    let asked = runtime.user_presence().ok_or("no check asked")?;
    assert!(asked.allow_device_credential, "biometrics only");
    Ok(())
}

/// Dies with the lock asked for when Settings turned it off: a simulator, which can present no
/// face, starts with it off, and a phone whose owner turned it off opens straight in.
#[test]
fn a_lock_turned_off_in_settings_opens_straight_in() -> Check {
    let mut runtime = app(false).headless_runtime(SIZE, Env::new(true, 3.0));
    {
        let mut hub = runtime.state.hub.try_borrow_mut()?;
        let key = yd_core::ids::SettingKey::new(lock::KEY);
        let off = yd_core::settings::store::SettingsMsg::Set(
            key,
            Some(yd_core::settings::schema::SettingValue::Flag(false)),
        );
        yd_core::msg::step(&mut hub.model, Msg::Settings(off));
    }
    runtime.frame(TICK);
    runtime.frame(TICK);
    assert!(runtime.user_presence().is_none(), "asked anyway");
    assert!(shows(&runtime, "new-chat.composer.input") && !shows(&runtime, "phone.lock"));
    Ok(())
}

/// Dies with a timed-out face left at a dead end: coming back to Yi asks once more by itself,
/// and only once, so a phone left on the table does not ask over and over.
#[test]
fn a_failed_check_is_asked_again_once_on_coming_back() -> Check {
    let mut runtime = app(false).headless_runtime(SIZE, Env::new(true, 3.0));
    runtime.frame(TICK);
    let timed_out = || UserPresenceError::Failed("Authentication timed out.".to_owned());
    runtime.resolve_user_presence(Err(timed_out()))?;
    runtime.frame(TICK);
    assert!(shows(&runtime, "phone.unlock"), "no Unlock");
    leave(&mut runtime);
    runtime.set_live_visible(true);
    runtime.window_focus(true);
    runtime.frame(TICK);
    assert!(
        runtime.user_presence().is_some(),
        "coming back did not ask again"
    );
    runtime.resolve_user_presence(Err(timed_out()))?;
    runtime.frame(TICK);
    leave(&mut runtime);
    runtime.set_live_visible(true);
    runtime.window_focus(true);
    runtime.frame(TICK);
    assert!(
        runtime.user_presence().is_none(),
        "asked again a second time"
    );
    assert!(shows(&runtime, "phone.unlock"), "no Unlock");
    Ok(())
}

/// Whether a text field has the keyboard.
fn typing(runtime: &Runtime<Win>) -> bool {
    let edits = runtime.state.edits.values();
    edits.into_iter().any(|edit| edit.focused)
}

/// One finger's tap at a point of the glass, as UIKit hands it over.
fn finger(phone: &mut Phone, x: f32, y: f32, at: f64) {
    use rune::TouchPhase::{Ended, Started};
    phone.runtime.touch(1, Started, x, y, at);
    phone.frame();
    phone.runtime.touch(1, Ended, x, y, at + 0.05);
    phone.frame();
    phone.frame();
}

/// Dies with a keyboard that stays over the conversation: a tap on a message or beside one and
/// the box's own button each put it away.
#[test]
fn the_keyboard_goes_away_on_a_tap_or_its_button() -> Check {
    let mut phone = asked(ALLOWED, THREAD)?;
    phone.press(&format!(".{}", ALLOW.0))?;
    phone.until("the turn ends", |model| ended(model, THREAD))?;
    assert!(!shows(&phone.runtime, ".composer.hide"), "nothing to hide");
    phone.press(".composer.input")?;
    phone.runtime.set_keyboard_inset(336.0);
    phone.settle()?;
    let [x, y, w, h] = phone.rect(".conversation")?;
    let x = x + w / 2.0;
    for tenth in [0.05, 0.4, 0.6, 0.95] {
        phone.press(".composer.input")?;
        assert!(typing(&phone.runtime), "a press on the box brings it back");
        finger(&mut phone, x, y + h * tenth, f64::from(tenth) * 100.0);
        assert!(!typing(&phone.runtime), "a tap {tenth} down left it up");
    }
    phone.press(".composer.input")?;
    phone.frame();
    phone.press(".composer.hide")?;
    phone.frame();
    assert!(!typing(&phone.runtime), "its button left it up");
    assert!(!shows(&phone.runtime, ".composer.hide"));
    Ok(())
}

/// Dies with a keyboard that stays up over a conversation a finger drags: half of it is hidden from
/// the reader who went looking for a line.
#[test]
fn a_drag_of_the_conversation_puts_the_keyboard_away() -> Check {
    use rune::TouchPhase::{Ended, Moved, Started};
    let mut runtime = long()?;
    press(&mut runtime, ".composer.input")?;
    frames(&mut runtime, LOW);
    assert!(typing(&runtime), "a press on the box brings it");
    let [x, y, w, h] = place(&runtime, ".conversation")?;
    let (x, from) = (x + w / 2.0, y + h * 0.3);
    runtime.touch(1, Started, x, from, 10.0);
    for step in 1..10_u8 {
        let time = 10.0 + 0.016 * f64::from(step);
        runtime.touch(1, Moved, x, from + 10.0 * f32::from(step), time);
        runtime.frame(1.0 / 60.0);
    }
    runtime.touch(1, Ended, x, from + 90.0, 10.2);
    runtime.frame(1.0 / 60.0);
    assert!(!typing(&runtime), "the drag left it up");
    Ok(())
}

/// Dies with words typed while an earlier edit is still on its way left in an app iOS ends once
/// it is hidden.
#[test]
fn going_away_waits_for_the_words_typed_last() -> Check {
    words_typed_last_are_kept(|runtime| {
        leave(runtime);
        Ok(())
    })
}

/// Dies with iOS ending the app for the memory of chats no view shows, and with what was typed
/// last going with it; or with a chat's words gone from under its reader.
#[test]
fn a_memory_warning_keeps_the_words_typed_last_and_lets_go_of_chats_not_on_screen() -> Check {
    use yd_core::wire::event::WireEvent;
    words_typed_last_are_kept(|runtime| {
        let words = |runtime: &Runtime<Win>| -> Result<(bool, usize), Box<dyn std::error::Error>> {
            let hub = runtime.state.hub.try_borrow()?;
            let threads = || hub.model.wire.threads.values();
            let said = |t: &&yd_core::reduce::threads::Thread| !t.transcript.turns().is_empty();
            let shown = threads().filter(|t| t.views > 0).any(|t| said(&t));
            let over = threads().filter(|t| t.views == 0).filter(said).count();
            Ok((shown, over))
        };
        for id in ["on screen", "left"] {
            let entry = serde_json::json!({"type": "message", "id": "e1", "parentId": null,
                "seq": 1, "timestamp": 1, "message": {"role": "user", "timestamp": 1,
                    "content": [{"type": "text", "text": "hello"}]}});
            let replay = serde_json::json!({"sessionUpdate": "_yi/replay", "from": 0,
                "entries": [entry], "leaf": "e1"});
            let line = serde_json::json!({"jsonrpc": "2.0", "method": "session/update",
                "params": {"sessionId": id, "update": replay}});
            let line = WireEvent::Line(line.to_string());
            dispatch(&mut runtime.state, Msg::Wire(line));
        }
        if let Ok(mut hub) = runtime.state.hub.try_borrow_mut() {
            let shown = hub.model.wire.threads.get_mut(&ThreadId::new("on screen"));
            shown.ok_or("no chat to show")?.views = 1;
        }
        let (shown, over) = words(runtime)?;
        assert!(shown && over > 0, "a chat on screen and one not: {over}");
        let hook = app(false).on_memory_warning.ok_or("no one hears it")?;
        runtime.update(move |win, tx| {
            hook(win, tx);
        });
        assert_eq!(words(runtime)?, (true, 0));
        Ok(())
    })
}

/// Types into a file twice, the second time while the first is still on its way, and has `go`
/// take the app away: the server holds the last words when it is back.
fn words_typed_last_are_kept(go: impl FnOnce(&mut Runtime<Win>) -> Check) -> Check {
    use yd_core::ids::Millis;
    use yd_core::msg::Effect;
    use yd_core::reduce::drafts::{DraftAct, DraftId, DraftMsg};
    use yd_core::reduce::state::Link as State;
    use yd_core::wire::event::WireEvent;
    let mut runtime = unlocked()?;
    let (sender, inbox) = yd_core::inbox::inbox(|| {});
    let (hears, heard) = channel::<String>();
    // A server that takes a moment over each ask.
    std::thread::spawn(move || {
        let was = yi_types::draft::hash(b"fn limit() {}\n");
        while let Ok(line) = heard.recv() {
            std::thread::sleep(Duration::from_millis(30));
            let asked: Value = serde_json::from_str(&line).unwrap_or_default();
            let mut result = serde_json::json!({"path": "limit.rs", "base": was, "disk": was});
            match asked["params"]["do"].as_str() {
                Some("edit") => {
                    result["hash"] = asked["params"]["hash"].clone();
                    result["dirty"] = Value::Bool(true);
                }
                _ => {
                    result["hash"] = Value::from(was.clone());
                    result["text"] = Value::from("fn limit() {}\n");
                }
            }
            let line = serde_json::json!({"jsonrpc": "2.0", "id": asked["id"], "result": result});
            let line = Msg::Wire(WireEvent::Line(line.to_string()));
            if sender.send(line).is_err() {
                return;
            }
        }
    });
    {
        let mut hub = runtime.state.hub.try_borrow_mut()?;
        hub.set_inbox(inbox);
        hub.set_sink(move |effect| {
            if let Effect::Wire(request) = effect {
                hears.send(request.line).ok();
            }
        });
        hub.model.wire.link = State::Up {
            server: "1".to_owned(),
            since: Millis(1),
            latency: None,
        };
    }
    let id = DraftId {
        thread: ThreadId::new(THREAD),
        path: "/repo/limit.rs".to_owned(),
    };
    let act = |win: &mut Win, act| {
        dispatch(win, Msg::Draft(DraftMsg::Act(id.clone(), act)));
        dispatch(win, Msg::Draft(DraftMsg::Leave));
    };
    act(&mut runtime.state, DraftAct::Open);
    dispatch(&mut runtime.state, Msg::Draft(DraftMsg::Now(Millis(1))));
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(5) {
        drain(&mut runtime.state);
        let hub = runtime.state.hub.try_borrow()?;
        if hub.model.wire.drafts.get(&id).is_some_and(|d| d.writable()) {
            break;
        }
    }
    act(
        &mut runtime.state,
        DraftAct::Type("fn first() {}\n".to_owned()),
    );
    act(
        &mut runtime.state,
        DraftAct::Type("fn second() {}\n".to_owned()),
    );
    go(&mut runtime)?;
    let hub = runtime.state.hub.try_borrow()?;
    let draft = hub.model.wire.drafts.get(&id).ok_or("no draft")?;
    assert_eq!(draft.text, "fn second() {}\n");
    assert!(draft.safe(), "the server has the words typed last");
    Ok(())
}
