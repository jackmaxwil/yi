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
use yd_core::feed::SourceCmd;
use yd_core::findings::view::{Scope, findings};
use yd_core::ids::{CommandId, ThreadId};
use yd_core::kind::Kind;
use yd_core::msg::Effect;
use yd_core::reduce::step::commands::child_address;
use yd_core::wire::replay::play;
use yd_panes::findings::desc::OPEN_AGENT;
use yd_panes::trace::desc::OPEN_THREAD;
use yd_ui::menu::command_box::{self, Ran};
use yd_ui::menu::context;
use yd_ui::shown;
use yd_ui::win::Win;

type Fault = Box<dyn Error>;
type Check = Result<(), Fault>;

/// A child agent, `sleeper`, that runs until it is stopped: line 129 is before its stop.
const CHILD: &str = include_str!("../../../../fixtures/wire/child-turn.jsonl");
const RUNS: usize = 129;
/// One prompt that wrote two files, whole.
const EDITS: &str = include_str!("../../../../fixtures/wire/chat-edits.jsonl");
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
    let mut runtime = Runtime::new(win, app.view, app.size, Env::new(true, 1.0));
    runtime.poll = Some(app.poll);
    (app.ready)(&mut runtime)?;
    settle(&mut runtime);
    let sent = Sent::default();
    let log = Rc::clone(&sent);
    runtime.state.hub.try_borrow_mut()?.set_sink(move |effect| {
        if let Effect::Wire(request) = effect {
            log.borrow_mut().push(request.line);
        }
    });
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

/// A chat, a child and a line each lead to the turn that made them, in Trace.
pub fn the_rows_that_name_a_turn_open_it(app: &App) -> Check {
    let (mut runtime, _) = playing(app, CHILD, RUNS)?;
    let (thread, child) = {
        let hub = runtime.state.hub.try_borrow()?;
        let thread = hub.model.wire.threads.values().next().ok_or("no session")?;
        let agent = thread.agents.first().ok_or("no child")?;
        (thread.address()?, child_address(&thread.id, &agent.id)?)
    };
    menu(&mut runtime, &child);
    tap(&mut runtime, &row(AGENT_TRACE))?;
    assert!(says(&runtime, "sleeper"), "the child's step");
    ending(&runtime, ".pane-header")?;
    menu(&mut runtime, &thread);
    tap(&mut runtime, &row(THREAD_TRACE))?;
    let (mut runtime, _) = playing(app, EDITS, usize::MAX)?;
    let path = {
        let hub = runtime.state.hub.try_borrow()?;
        let thread = hub.model.wire.threads.values().next().ok_or("no session")?;
        let calls = thread.transcript.tools.values();
        let mut paths = calls.filter_map(|call| call.args["path"].as_str());
        paths.next().ok_or("no file was written")?.to_owned()
    };
    let lines = Address::new(Kind::Lines, path)?.part("L1");
    menu(&mut runtime, &lines);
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
    use yd_core::msg::Msg;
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
    assert!(says(&runtime, "The chat holds all it can"));
    Ok(())
}
