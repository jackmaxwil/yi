//! What the rows that ask, stop and go elsewhere do, in the app's own window over a real
//! server's recording. Desktop's tests and the phone's run it: a row does one thing on both.

use std::cell::RefCell;
use std::error::Error;
use std::rc::Rc;

use rune::{Cx, El, ElementInfo, Env, Key, KeyEvent, Mods, Runtime, Tx};
use yd_core::address::thing::Thing;
use yd_core::address::uri::Address;
use yd_core::command::by_kind::ATTACH;
use yd_core::command::by_kind::{
    AGENT_STOP, AGENT_TRACE, EXPLAIN, PUT_BACK, THREAD_STOP, THREAD_TRACE, WHICH_TURN,
};
use yd_core::command::table::{Run, Target};
use yd_core::feed::{CHANGES, FeedEvent, SourceCmd};
use yd_core::findings::view::{Scope, findings};
use yd_core::ids::{CommandId, ThreadId};
use yd_core::kind::Kind;
use yd_core::msg::{Effect, Msg};
use yd_core::pane::PaneKind;
use yd_core::reduce::step::commands::child_address;
use yd_core::row::Row;
use yd_core::wire::replay::play;
use yd_panes::agents::desc::STOP;
use yd_panes::chat::pane::child::OPEN;
use yd_panes::findings::desc::OPEN_AGENT;
use yd_panes::trace::desc::OPEN_THREAD;
use yd_ui::grid_view::picker;
use yd_ui::grid_view::view::focused;
use yd_ui::menu::command_box::{self, Ran};
use yd_ui::menu::context;
use yd_ui::shown;
use yd_ui::win::{Win, dispatch};

type Fault = Box<dyn Error>;
type Check = Result<(), Fault>;

/// A child agent, `sleeper`, that runs until it is stopped: line 129 is before its stop.
const CHILD: &str = include_str!("../../../../fixtures/wire/child-turn.jsonl");
const RUNS: usize = 129;
/// One prompt that wrote two files, whole.
const EDITS: &str = include_str!("../../../../fixtures/wire/chat-edits.jsonl");
/// Three prompts: one writes `größe.txt`, the next changes it with `edit`, the last reads it and
/// `README` and writes `sub/README`.
const TURNS: &str = include_str!("../../../../fixtures/wire/edit-turns.jsonl");
/// What was in the box before a row was pressed.
const TYPED: &str = "Erst die Größe prüfen ✓";

/// One app: its window before anything is drawn, its view and its size.
pub struct App {
    pub init: fn() -> Win,
    pub view: fn(&Win, &mut Cx<Win>) -> El,
    pub poll: fn(&mut Win, f64, &mut Tx) -> bool,
    /// Gets past what the app asks before it draws, as a phone's face check.
    pub ready: fn(&mut Runtime<Win>) -> Check,
    pub size: (f32, f32),
    /// Whether a finger presses it: a hold opens a menu, as a right-click does on a Mac.
    pub touch: bool,
    /// What the window does with a key nothing focused took.
    pub keys: fn(&mut Win, &rune::KeyEvent, &mut rune::Tx) -> bool,
}

pub type Sent = Rc<RefCell<Vec<String>>>;

/// The app over the recording's first `to` lines, its session shown, and what it sends.
pub fn playing(app: &App, recording: &str, to: usize) -> Result<(Runtime<Win>, Sent), Fault> {
    let mut win = (app.init)();
    let first = {
        let mut hub = win.hub.try_borrow_mut()?;
        let lines: Vec<&str> = recording.lines().take(to).collect();
        play(&mut hub.model, &lines.join("\n"))?;
        let first = hub.model.wire.threads.keys().next().cloned();
        first.ok_or("no session")?
    };
    shown::show(&mut win, first);
    begun(app, win)
}

pub fn begun(app: &App, win: Win) -> Result<(Runtime<Win>, Sent), Fault> {
    let sent = Sent::default();
    let log = Rc::clone(&sent);
    win.hub.try_borrow_mut()?.set_sink(move |effect| {
        if let Effect::Wire(request) = effect {
            log.borrow_mut().push(request.line);
        }
    });
    let mut runtime = Runtime::new(win, app.view, app.size, Env::new(true, 1.0));
    runtime.poll = Some(app.poll);
    (app.ready)(&mut runtime)?;
    settle(&mut runtime);
    Ok((runtime, sent))
}

pub fn settle(runtime: &mut Runtime<Win>) {
    runtime.update(|_, _| {});
    for _ in 0..120 {
        if !runtime.frame(1.0 / 60.0) {
            break;
        }
    }
}

pub fn ending(runtime: &Runtime<Win>, end: &str) -> Result<ElementInfo, Fault> {
    let all = runtime.elements();
    let mut live = all.into_iter().filter(|element| !element.exiting);
    let found = live.find(|e| e.key.as_deref().is_some_and(|key| key.ends_with(end)));
    found.ok_or_else(|| format!("nothing drawn ends {end}").into())
}

pub fn tap(runtime: &mut Runtime<Win>, end: &str) -> Check {
    let [x, y, w, h] = ending(runtime, end)?.rect;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(runtime);
    Ok(())
}

/// Opens the menu on the thing at `address`, as a right-click or a held finger does.
pub fn menu(runtime: &mut Runtime<Win>, address: &Address) {
    let address = address.clone();
    runtime.update(move |win, _| {
        let window = win.window;
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            let thing = Thing::at(&hub.model, address.clone());
            context::open_in(&mut hub, window, [20.0, 80.0], thing);
        }
    });
    settle(runtime);
}

/// Opens the menu on what is drawn under a key ending `end`, by the press a person makes.
pub fn hold(app: &App, runtime: &mut Runtime<Win>, end: &str) -> Check {
    let key = ending(runtime, end)?.key.ok_or("no key")?;
    runtime.update(move |_, tx| tx.scroll_key_to(key, 60.0));
    settle(runtime);
    let [x, y, w, h] = ending(runtime, end)?.rect;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    if app.touch {
        runtime.touch(1, rune::TouchPhase::Started, x, y, 0.0);
        // Rune times a hold by its frame clock: 48 frames are 0.8 s.
        for _ in 0..48 {
            runtime.frame(1.0 / 60.0);
        }
        runtime.touch(1, rune::TouchPhase::Ended, x, y, 0.8);
    } else {
        runtime.secondary_down(x, y);
        runtime.secondary_up(x, y);
    }
    settle(runtime);
    Ok(())
}

/// Brings a panel to the front, as its row of the command box does.
pub fn panel(runtime: &mut Runtime<Win>, kind: PaneKind) -> Check {
    let command = picker::show(kind).ok_or("no command shows it")?;
    runtime.update(move |win, tx| {
        command_box::run(win, tx, Run::new(command));
    });
    settle(runtime);
    Ok(())
}

/// The middle of the one of the elements reading `words` that is `nth` from the top.
fn reading(runtime: &Runtime<Win>, words: &str, nth: usize) -> Result<(f32, f32), Fault> {
    let all = runtime.elements();
    let live = all.iter().filter(|element| !element.exiting);
    let mut found = live.filter(|e| e.text.as_deref() == Some(words));
    let found = found.nth(nth);
    let [x, y, w, h] = found.ok_or_else(|| format!("nothing reads {words}"))?.rect;
    Ok((x + w / 2.0, y + h / 2.0))
}

fn press_at(runtime: &mut Runtime<Win>, (x, y): (f32, f32)) {
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(runtime);
}

/// Presses what reads `words`.
fn press_words(runtime: &mut Runtime<Win>, words: &str) -> Check {
    let at = reading(runtime, words, 0)?;
    press_at(runtime, at);
    Ok(())
}

pub fn row(command: CommandId) -> String {
    format!("{}.row.{}", context::KEY, command.0)
}

/// Every word on screen, for a line a person would read.
pub fn says(runtime: &Runtime<Win>, words: &str) -> bool {
    let all = runtime.elements();
    let live = all.iter().filter(|element| !element.exiting);
    let said = live.filter_map(|element| element.text.as_deref());
    said.collect::<Vec<_>>().join(" ").contains(words)
}

/// Types into the box, asks from the menu, and reads the box again.
fn question(mut runtime: Runtime<Win>, sent: &Sent) -> Check {
    tap(&mut runtime, ".composer.input")?;
    runtime.key(KeyEvent {
        key: Key::Text(TYPED.into()),
        mods: Mods::default(),
    });
    settle(&mut runtime);
    let lines = Address::new(Kind::Lines, "src/größe/Maß.rs")?.part("L3");
    menu(&mut runtime, &lines);
    tap(&mut runtime, &format!("{}.ask.{}", context::KEY, EXPLAIN.0))?;
    let boxed = ending(&runtime, ".composer.input")?.text;
    assert_eq!(boxed, Some(format!("{TYPED}\nExplain")));
    let hub = runtime.state.hub.try_borrow()?;
    let held = hub.model.attached.things.iter().map(|thing| &thing.address);
    assert_eq!(held.collect::<Vec<_>>(), [&lines], "what it asks about");
    let sent = sent.borrow();
    let prompts: Vec<&String> = sent
        .iter()
        .filter(|l| l.contains("session/prompt"))
        .collect();
    assert!(prompts.is_empty(), "sent by itself: {prompts:?}");
    Ok(())
}

/// A question goes after the words in the box, with its thing attached, and waits there.
pub fn a_question_keeps_what_was_typed_and_sends_nothing(app: &App) -> Check {
    let (runtime, sent) = playing(app, EDITS, usize::MAX)?;
    question(runtime, &sent)?;
    let (runtime, sent) = begun(app, (app.init)())?;
    question(runtime, &sent)
}

/// Stop on a child asks once, since its work is lost; Stop on a chat ends its turn at once.
pub fn stop_ends_what_it_names(app: &App) -> Check {
    let (mut runtime, sent) = playing(app, CHILD, RUNS)?;
    let (thread, child) = {
        let hub = runtime.state.hub.try_borrow()?;
        let thread = hub.model.wire.threads.values().next().ok_or("no session")?;
        let agent = thread.agents.first().ok_or("no child")?;
        (thread.address()?, child_address(&thread.id, &agent.id)?)
    };
    menu(&mut runtime, &child);
    tap(&mut runtime, &row(AGENT_STOP))?;
    let stops = |method: &str| sent.borrow().iter().filter(|l| l.contains(method)).count();
    assert_eq!(stops("_yi/child_abort"), 0, "stopped with no question");
    assert!(says(
        &runtime,
        "What it has not finished is lost. Press again to stop it."
    ));
    tap(&mut runtime, &row(AGENT_STOP))?;
    assert_eq!(stops("_yi/child_abort"), 1);
    menu(&mut runtime, &thread);
    tap(&mut runtime, &row(THREAD_STOP))?;
    assert_eq!(stops("session/cancel"), 1);
    Ok(())
}

/// Every Stop of a child asks before the work is lost, in the chat's own row, in the child's chat
/// and in the Agents panel; the chat's own turn ends at the first press.
pub fn every_stop_of_a_child_asks_once(app: &App) -> Check {
    let (mut runtime, sent) = playing(app, CHILD, RUNS)?;
    let (id, child) = {
        let hub = runtime.state.hub.try_borrow()?;
        let thread = hub.model.wire.threads.values().next().ok_or("no session")?;
        let agent = thread.agents.first().ok_or("no child")?;
        let at = child_address(&thread.id, &agent.id)?;
        (agent.id.clone(), at)
    };
    let stops = |method: &str| sent.borrow().iter().filter(|l| l.contains(method)).count();
    let asks = |runtime: &mut Runtime<Win>, stop: &str, before: usize| -> Check {
        assert!(!says(runtime, context::LOST), "{stop}: said unasked");
        tap(runtime, stop)?;
        assert_eq!(stops("_yi/child_abort"), before, "{stop}: no question");
        assert!(says(runtime, context::LOST), "{stop}: no reason");
        tap(runtime, stop)?;
        assert_eq!(stops("_yi/child_abort"), before + 1, "{stop}");
        Ok(())
    };
    asks(&mut runtime, &format!(".spawned.{}.stop", id.as_str()), 0)?;
    panel(&mut runtime, PaneKind::Agents)?;
    // On a phone a child's row opens its chat, whose Stop is pressed last.
    let before = if app.touch {
        1
    } else {
        tap(&mut runtime, &format!(".row.{}", id.as_str()))?;
        asks(&mut runtime, &format!(".{}", STOP.0), 1)?;
        tap(&mut runtime, &format!(".row.{}", id.as_str()))?;
        2
    };
    let all = runtime.elements();
    let mut keys = all.iter().filter_map(|e| e.key.as_deref());
    let own = keys
        .find(|key| key.contains(".row.thread:"))
        .ok_or("no first row")?;
    tap(&mut runtime, own)?;
    tap(&mut runtime, &format!(".{}", STOP.0))?;
    assert_eq!(stops("session/cancel"), 1, "the chat's turn ends at once");
    runtime.update(move |win, tx| {
        command_box::run(win, tx, Run::new(OPEN).on(Target::Thing(child.clone())));
    });
    settle(&mut runtime);
    let all = runtime.elements();
    let live = all
        .iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.key.as_deref());
    let mut stop = live.filter(|k| k.starts_with("chat-") && k.ends_with(".stop"));
    let stop = stop.find(|key| !key.contains(".spawned."));
    let stop = stop.ok_or("no Stop over the child's chat")?.to_owned();
    asks(&mut runtime, &stop, before)
}

/// Dies with an open menu still asking to stop an agent that ended by itself meanwhile.
pub fn a_menus_question_goes_with_its_agent(app: &App) -> Check {
    let (mut runtime, _) = playing(app, CHILD, RUNS)?;
    let child = {
        let hub = runtime.state.hub.try_borrow()?;
        let thread = hub.model.wire.threads.values().next().ok_or("no session")?;
        child_address(&thread.id, &thread.agents.first().ok_or("no child")?.id)?
    };
    menu(&mut runtime, &child);
    tap(&mut runtime, &row(AGENT_STOP))?;
    assert!(says(&runtime, context::LOST), "it asks");
    let rest: Vec<&str> = CHILD.lines().skip(RUNS).collect();
    let rest = rest.join("\n");
    play(&mut runtime.state.hub.try_borrow_mut()?.model, &rest)?;
    settle(&mut runtime);
    assert!(ending(&runtime, &row(AGENT_STOP))?.disabled, "it ended");
    assert!(!says(&runtime, context::LOST), "it asks on");
    Ok(())
}

/// With no turn running, Stop is off and says so; a press on it does nothing.
pub fn stop_says_when_nothing_is_running(app: &App) -> Check {
    let (mut runtime, sent) = playing(app, EDITS, usize::MAX)?;
    let id: ThreadId = {
        let hub = runtime.state.hub.try_borrow()?;
        let first = hub.model.wire.threads.keys().next();
        first.ok_or("no session")?.clone()
    };
    let thread = Address::new(Kind::Thread, id.as_str())?;
    menu(&mut runtime, &thread);
    let stop = ending(&runtime, &row(THREAD_STOP))?;
    assert!(stop.disabled, "{stop:?}");
    assert!(says(&runtime, "Nothing is running"));
    tap(&mut runtime, &row(THREAD_STOP))?;
    let sent = sent.borrow();
    assert!(
        !sent.iter().any(|l| l.contains("session/cancel")),
        "{sent:?}"
    );
    Ok(())
}

/// A chat, a child and a line each lead to the turn that made them, in Trace: of their own chat,
/// though the window shows another.
pub fn the_rows_that_name_a_turn_open_it(app: &App) -> Check {
    let (mut runtime, _) = playing(app, CHILD, RUNS)?;
    play(&mut runtime.state.hub.try_borrow_mut()?.model, EDITS)?;
    let (thread, child) = {
        let hub = runtime.state.hub.try_borrow()?;
        let thread = hub.model.wire.threads.values().next().ok_or("no session")?;
        let agent = thread.agents.first().ok_or("no child")?;
        (thread.address()?, child_address(&thread.id, &agent.id)?)
    };
    let other = {
        let hub = runtime.state.hub.try_borrow()?;
        let mut ids = hub.model.wire.threads.keys();
        let other = ids.find(|id| id.as_str() != thread.id()).cloned();
        other.ok_or("no other chat")?
    };
    shown::show(&mut runtime.state, other.clone());
    settle(&mut runtime);
    menu(&mut runtime, &child);
    tap(&mut runtime, &row(AGENT_TRACE))?;
    {
        let hub = runtime.state.hub.try_borrow()?;
        let shows = shown::thread(&hub, runtime.state.window).map(|t| t.id.as_str());
        assert_eq!(shows, Some(thread.id()), "the trace of another chat");
    }
    assert!(says(&runtime, "sleeper"), "the child's step");
    ending(&runtime, ".pane-header")?;
    shown::show(&mut runtime.state, other);
    settle(&mut runtime);
    menu(&mut runtime, &thread);
    tap(&mut runtime, &row(THREAD_TRACE))?;
    ending(&runtime, ".pane-header")?;
    let (mut runtime, _) = playing(app, TURNS, usize::MAX)?;
    // The file was written, changed by `edit`, then read; README was only read, and the file of
    // that name in a folder is another.
    for (path, turn) in [
        ("größe.txt", Some(2)),
        ("sub/README", Some(3)),
        ("README", None),
    ] {
        let lines = Address::new(Kind::Lines, path)?.part("L1");
        menu(&mut runtime, &lines);
        let found = ending(&runtime, &row(WHICH_TURN))?;
        assert_eq!(found.disabled, turn.is_none(), "{path}");
        let said = turn.map_or("No turn here wrote it".to_owned(), |n| format!("turn {n}"));
        assert!(says(&runtime, &said), "{path}: not {said}");
    }
    let lines = Address::new(Kind::Lines, "größe.txt")?.part("L1");
    // In the file's own text each line is asked about: the file's last turn may not be its.
    let line = lines.clone();
    runtime.update(move |win, _| {
        let thing = win.hub.try_borrow().map(|hub| Thing::at(&hub.model, line));
        context::secondary(win, [20.0, 80.0], "code-0.line.0", thing.ok());
    });
    settle(&mut runtime);
    assert!(!says(&runtime, "turn 2"));
    menu(&mut runtime, &lines);
    assert!(says(&runtime, "turn 2"));
    tap(&mut runtime, &row(WHICH_TURN))?;
    assert!(
        ending(&runtime, ".pane-header")?
            .key
            .is_some_and(|key| key.contains("trace-"))
    );
    Ok(())
}

/// Put back asks in Changes, on the lines the menu was opened on; nothing is put back unasked.
pub fn lines_are_put_back_only_after_a_question(app: &App) -> Check {
    let win = (app.init)();
    let scene = yd_panes::registry::scenes().find(|scene| scene.name == "changes/mockup");
    (scene.ok_or("no scene")?.setup)(&mut *win.hub.try_borrow_mut()?);
    let (mut runtime, _) = begun(app, win)?;
    let asks = Rc::new(RefCell::new(0));
    let heard = Rc::clone(&asks);
    let hub = Rc::clone(&runtime.state.hub);
    hub.try_borrow_mut()?.set_sink(move |effect| {
        if matches!(effect, Effect::Source(_, SourceCmd::Revert { .. })) {
            *heard.borrow_mut() += 1;
        }
    });
    let changed = Address::new(Kind::Lines, "src/routes/upload.rs")?;
    let row = row(PUT_BACK);
    let lines = (1..60).map(|n| changed.clone().part(format!("L{n}")));
    for line in lines {
        menu(&mut runtime, &line);
        if !ending(&runtime, &row)?.disabled {
            tap(&mut runtime, &row)?;
            assert!(says(&runtime, "Put these lines back as they were?"));
            assert_eq!(*asks.borrow(), 0, "put back with no question");
            return Ok(());
        }
    }
    Err("no line of the file is offered to be put back".into())
}

/// An uncommitted change that drops lines 12 to 21, and one after it that adds a new line 20.
const SHIFTED: &str = "--- a/notes.txt\n+++ b/notes.txt\n\
    @@ -9,16 +9,6 @@\n 9\n 10\n 11\n-12\n-13\n-14\n-15\n-16\n-17\n-18\n-19\n-20\n-21\n 22\n 23\n 24\n\
    @@ -27,6 +17,7 @@\n 27\n 28\n 29\n+neu ✓\n 30\n 31\n 32\n";

/// Lists `notes.txt` as changed by `patch`, as the source says it, with no frame drawn.
fn feed_change(runtime: &mut Runtime<Win>, patch: &str) {
    let change = Row::new("change:notes.txt").text("status", "M");
    let change = change.text("patch", patch.to_owned());
    let change = change.text("added", "1").text("removed", "10");
    let reset = Msg::Feed(CHANGES, FeedEvent::Reset(vec![change]));
    runtime.update(move |win, _| dispatch(win, reset.clone()));
}

/// Three uncommitted changes of one file, by their added words.
const THREE: [&str; 3] = ["oben", "Mitte ✓", "unten"];

/// The patch of those of [`THREE`] still there.
fn patch_of(left: &[usize]) -> String {
    let hunk = |(before, n): (usize, &usize)| {
        let old = n * 10 + 1;
        let new = old + before;
        let words = THREE.get(*n).copied().unwrap_or_default();
        format!("@@ -{old},2 +{new},3 @@\n {old}\n+{words}\n {}\n", old + 1)
    };
    let hunks: String = left.iter().enumerate().map(hunk).collect();
    format!("--- a/notes.txt\n+++ b/notes.txt\n{hunks}")
}

/// Dies with a question about one change becoming a question about its neighbour, once a change
/// of the same file is put back elsewhere: by the row of the menu, and by the change's Revert.
pub fn a_question_never_moves_to_another_change(app: &App) -> Check {
    const ASKS: &str = "Put these lines back as they were?";
    let (mut runtime, _) = playing(app, EDITS, usize::MAX)?;
    let sent = Rc::new(RefCell::new(Vec::new()));
    let heard = Rc::clone(&sent);
    runtime.state.hub.try_borrow_mut()?.set_sink(move |effect| {
        if let Effect::Source(_, SourceCmd::Revert { hunk, .. }) = effect {
            heard.borrow_mut().push(hunk);
        }
    });
    panel(&mut runtime, PaneKind::Changes)?;
    let ask = |runtime: &mut Runtime<Win>, by_menu: bool| -> Check {
        feed_change(runtime, &patch_of(&[0, 1, 2]));
        settle(runtime);
        if by_menu {
            hold(app, runtime, ".row.notes.txt:1:1.L13")?;
            tap(runtime, &row(PUT_BACK))?;
        } else {
            let at = reading(runtime, "Revert", 1)?;
            press_at(runtime, at);
        }
        ending(runtime, ".ask.notes.txt:1").map(drop)
    };
    for by_menu in [true, false] {
        for left in [&[1, 2][..], &[0, 2]] {
            ask(&mut runtime, by_menu)?;
            feed_change(&mut runtime, &patch_of(left));
            settle(&mut runtime);
            assert!(!says(&runtime, ASKS), "{left:?} left: it asks on");
            // The list changes between the drawing and the press.
            ask(&mut runtime, by_menu)?;
            let yes = reading(&runtime, "Put back", 0)?;
            feed_change(&mut runtime, &patch_of(left));
            press_at(&mut runtime, yes);
            assert_eq!(*sent.borrow(), Vec::<String>::new(), "{left:?} left");
        }
        // The list read again with the change still in its place: the question stands.
        ask(&mut runtime, by_menu)?;
        feed_change(&mut runtime, &patch_of(&[0, 1]));
        settle(&mut runtime);
        press_words(&mut runtime, "Put back")?;
        let one = sent.borrow_mut().pop().ok_or("nothing was put back")?;
        assert_eq!(one, " 11\n+Mitte ✓\n 12");
    }
    Ok(())
}

/// The change put back is the one the pressed line is in, though another holds its number; a line
/// that did not change, or is of an edit since written over, puts none back.
pub fn the_change_put_back_is_the_one_pressed(app: &App) -> Check {
    let (mut runtime, _) = playing(app, EDITS, usize::MAX)?;
    let asked = Rc::new(RefCell::new(Vec::new()));
    let heard = Rc::clone(&asked);
    runtime.state.hub.try_borrow_mut()?.set_sink(move |effect| {
        if let Effect::Source(_, SourceCmd::Revert { hunk, .. }) = effect {
            heard.borrow_mut().push(hunk);
        }
    });
    feed_change(&mut runtime, SHIFTED);
    let put = row(PUT_BACK);
    let at = |line: u32| Address::new(Kind::Lines, "notes.txt").map(|a| a.part(format!("L{line}")));
    for (pressed, hunk) in [
        (Some(".row.notes.txt:1:3.L20"), 1),
        (Some(".row.notes.txt:0:11.L20"), 0),
        // The open file's own menu names the line as it is now.
        (None, 1),
    ] {
        panel(&mut runtime, PaneKind::Changes)?;
        match pressed {
            Some(end) => hold(app, &mut runtime, end)?,
            None => menu(&mut runtime, &at(20)?),
        }
        tap(&mut runtime, &put)?;
        ending(&runtime, &format!(".ask.notes.txt:{hunk}"))
            .map_err(|e| format!("{pressed:?}: {e}"))?;
        press_words(&mut runtime, "Put back")?;
        let text = asked.borrow_mut().pop().ok_or("nothing was put back")?;
        assert_eq!(text.contains("+neu ✓"), hunk == 1, "{pressed:?}: {text}");
    }
    // The press on Changes is over once its row ran: the command box names the line as it is now.
    hold(app, &mut runtime, ".row.notes.txt:0:11.L20")?;
    context::close(&mut runtime.state);
    let line = at(20)?;
    runtime.update(move |win, tx| {
        command_box::run(win, tx, Run::new(PUT_BACK).on(Target::Thing(line.clone())));
    });
    settle(&mut runtime);
    ending(&runtime, ".ask.notes.txt:1")?;
    for (pressed, why) in [
        (Some(".row.notes.txt:1:4.L21"), "Nothing here changed"),
        (
            Some(".row.edit:notes.txt:0:0.L1"),
            "It is of an earlier version",
        ),
        (None, "Nothing here changed"),
    ] {
        match pressed {
            Some(end) => hold(app, &mut runtime, end)?,
            None => menu(&mut runtime, &at(21)?),
        }
        assert!(ending(&runtime, &put)?.disabled, "{pressed:?}");
        assert!(says(&runtime, why), "{pressed:?}: not {why}");
        context::close(&mut runtime.state);
        settle(&mut runtime);
    }
    Ok(())
}

/// A step that started a child, and a finding a child works on, each open that child's chat.
pub fn a_step_and_a_finding_open_their_agent(app: &App) -> Check {
    let (mut runtime, _) = playing(app, CHILD, RUNS)?;
    // The recording's own todo, as the server says it once the child runs it.
    let mut todos = CHILD.lines().filter(|line| line.contains("_yi/todo\""));
    let todo = todos.next().ok_or("no todo")?;
    let todo = todo.replace(r#""by":"main""#, r#""by":"sleeper""#);
    play(&mut runtime.state.hub.try_borrow_mut()?.model, &todo)?;
    let (thread, agent, owned) = {
        let hub = runtime.state.hub.try_borrow()?;
        let thread = hub.model.wire.threads.values().next().ok_or("no session")?;
        let agent = thread.agents.first().ok_or("no child")?.id.clone();
        let all = findings(&hub.model, &thread.id, Scope::Project);
        let owned = all.iter().find(|finding| finding.owner.is_some());
        let owned = owned.ok_or_else(|| format!("{all:?}"))?.address();
        (thread.id.clone(), agent, owned?)
    };
    let step = Address::new(
        Kind::Span,
        format!("child-{}", agent.as_str().replace('/', ":")),
    )?;
    for (command, on) in [(OPEN_THREAD, step), (OPEN_AGENT, owned)] {
        shown::show(&mut runtime.state, thread.clone());
        settle(&mut runtime);
        let ran = Rc::new(RefCell::new(None));
        let heard = Rc::clone(&ran);
        runtime.update(move |win, tx| {
            let run = Run::new(command).on(Target::Thing(on.clone()));
            *heard.borrow_mut() = Some(command_box::run(win, tx, run));
        });
        settle(&mut runtime);
        assert_eq!(*ran.borrow(), Some(Ran::Done), "{command:?}");
        assert!(says(&runtime, "sleeper"), "{command:?}");
    }
    Ok(())
}

/// Every row and question of the menu is between `least` and `most` points tall on the glass: a finger's height on a
/// phone, a pointer's on a Mac. The row that puts lines back reads `put_back`.
pub fn the_menus_rows_fit_the_hand(app: &App, least: f32, most: f32, put_back: &str) -> Check {
    let (mut runtime, _) = playing(app, EDITS, usize::MAX)?;
    let lines = Address::new(Kind::Lines, "src/größe/Maß.rs")?.part("L3");
    menu(&mut runtime, &lines);
    let all = runtime.elements();
    let starts = [".row.", ".ask."].map(|part| format!("{}{part}", context::KEY));
    let pressed = |e: &&ElementInfo| {
        let key = e.key.as_deref().unwrap_or_default();
        starts.iter().any(|start| key.starts_with(start))
    };
    // A phone's view is zoomed: its points are the glass's over the zoom.
    let zoom = runtime.zoom();
    let tall: Vec<_> = all
        .iter()
        .filter(pressed)
        .map(|e| (&e.key, e.rect[3] * zoom))
        .collect();
    assert!(tall.len() > 8, "{tall:?}");
    let off = tall
        .iter()
        .filter(|(_, tall)| *tall < least || *tall > most);
    assert_eq!(
        off.collect::<Vec<_>>(),
        Vec::<&(&Option<String>, f32)>::new()
    );
    assert!(says(&runtime, put_back), "{put_back}");
    Ok(())
}

/// The box is full: every row that would put one more thing in it says so and is off.
pub fn a_full_box_says_so_in_the_rows_that_fill_it(app: &App) -> Check {
    use yd_core::address::attach::AttachMsg;
    let (mut runtime, _) = playing(app, EDITS, usize::MAX)?;
    runtime.update(|win, _| {
        for n in 0..200 {
            let full = win
                .hub
                .try_borrow()
                .is_ok_and(|hub| hub.model.attached.is_full());
            let Ok(address) = Address::new(Kind::File, format!("src/größe-{n}.rs")) else {
                continue;
            };
            let thing = win
                .hub
                .try_borrow()
                .ok()
                .map(|hub| Thing::at(&hub.model, address));
            if let Some(thing) = thing.filter(|_| !full) {
                yd_ui::win::dispatch(win, Msg::Attach(AttachMsg::Toggle(thing)));
            }
        }
    });
    menu(
        &mut runtime,
        &Address::new(Kind::Lines, "src/lib.rs")?.part("L3"),
    );
    assert!(ending(&runtime, &row(ATTACH))?.disabled);
    let chip = format!("{}.ask.{}", context::KEY, EXPLAIN.0);
    assert!(ending(&runtime, &chip)?.disabled, "words with no thing");
    assert!(says(&runtime, "The chat holds all it can"));
    Ok(())
}

/// A window's size and what its bars take of it: top, right, bottom, left, in glass points.
pub type Room = ((f32, f32), [f32; 4]);

/// Dies with a menu that runs off the window or under a phone's bars, wherever it is opened and
/// with a question under its rows; one too tall for the room has to scroll to its last row.
pub fn a_menu_stays_in_its_room(app: &App, rooms: &[Room]) -> Check {
    let (mut off, mut scrolled) = (0, 0);
    for (size, bars) in rooms {
        let (mut runtime, _) = playing(
            &App {
                size: *size,
                ..*app
            },
            EDITS,
            usize::MAX,
        )?;
        runtime.set_safe_area(*bars);
        settle(&mut runtime);
        let k = runtime.zoom();
        let [top, right, bottom, left] = *bars;
        let room = [left, top, size.0 - right, size.1 - bottom].map(|edge| edge / k);
        let [x0, y0, x1, y1] = room;
        let places = [
            [(x0 + x1) / 2.0, y1 - 40.0],
            [x0, y0],
            [x1, y0],
            [x0, y1],
            [x1, y1],
        ];
        for kind in Kind::ALL {
            let address = match kind {
                Kind::Lines => Address::new(*kind, "src/größe/Maß.rs")?.part("L3"),
                Kind::Pane => {
                    let hub = runtime.state.hub.try_borrow()?;
                    let pane = focused(&hub, runtime.state.window).ok_or("no pane")?;
                    Address::new(*kind, pane.0.to_string())?
                }
                _ => Address::new(*kind, "größe")?,
            };
            // A menu that closes fades out, and one opened meanwhile grows out of it.
            context::close(&mut runtime.state);
            frames(&mut runtime, 20);
            for at in places {
                let place = format!("{kind:?} at {at:?} in {size:?}");
                let first = open_at(&mut runtime, &address, at)?;
                off += usize::from(runtime.elements().iter().any(|e| {
                    let row = |key: &str| key.starts_with(context::KEY) && key.contains(".row.");
                    e.disabled && e.key.as_deref().is_some_and(row)
                }));
                frames(&mut runtime, 1);
                let [x, y, w, h] = ending(&runtime, context::KEY)?.rect;
                assert_eq!(first, [x, y, w, h], "{place}: it jumped");
                let inside = x >= x0 + 3.0 && y >= y0 + 3.0 && x + w <= x1 - 3.0;
                assert!(
                    inside && y + h <= y1 - 3.0,
                    "{place}: {first:?} is out of {room:?}"
                );
                assert!((w - 244.0).abs() < 0.1, "{place}: {w} wide");
                let under = |runtime: &Runtime<Win>| -> Result<bool, Fault> {
                    let [_, top, _, tall] =
                        ending(runtime, &format!("{}.said", context::KEY))?.rect;
                    Ok(top + tall > y + h + 0.5)
                };
                if under(&runtime)? {
                    scrolled += 1;
                    let at = (x + w / 2.0, y + h / 2.0);
                    runtime.pointer_move(at.0, at.1);
                    runtime.wheel_event(rune::WheelEvent::new(0.0, -2000.0).at(at.0, at.1));
                    frames(&mut runtime, 3);
                    assert!(!under(&runtime)?, "{place}: its last row is out of reach");
                }
            }
        }
    }
    assert!(off > 0 && scrolled > 0, "{off} off, {scrolled} scrolled");
    Ok(())
}

/// A few frames of a window that never rests.
fn frames(runtime: &mut Runtime<Win>, count: usize) {
    runtime.update(|_, _| {});
    for _ in 0..count {
        runtime.frame(1.0 / 60.0);
    }
}

/// Where the menu stands in the first frame it is drawn at `at`, asking a question.
fn open_at(runtime: &mut Runtime<Win>, address: &Address, at: [f32; 2]) -> Result<[f32; 4], Fault> {
    let address = address.clone();
    runtime.update(move |win, _| {
        let window = win.window;
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            let thing = Thing::at(&hub.model, address.clone());
            context::open_in(&mut hub, window, at, thing);
            let menus = hub.panes.get_mut::<context::Menus>(None);
            if let Some(open) = menus.and_then(|menus| menus.0.get_mut(&window)) {
                open.said = Some(context::LOST.to_owned());
            }
        }
    });
    runtime.frame(1.0 / 60.0);
    Ok(ending(runtime, context::KEY)?.rect)
}
