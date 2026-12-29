//! What the buttons and menu rows of every pane do, the same on a phone and on a Mac, and why
//! one cannot run just now. A window carries only what its own frame does, before this.

use rune::Tx;
use yd_core::address::attach::{ATTACH, AttachMsg};
use yd_core::address::thing::Thing;
use yd_core::address::uri::Address;
use yd_core::command::by_kind::{
    self, AGENT_STOP, AGENT_TRACE, BREAK_HERE, FRAME_OPEN, PUT_BACK, REFERENCES, THREAD_FORK,
    THREAD_STOP, THREAD_TRACE, TIMELINE, WHICH_TURN,
};
use yd_core::command::table::{Route, Run, Target};
use yd_core::command::tools::design::HAND;
use yd_core::ids::{CommandId, PaneId, ThreadId, WindowId};
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::step::commands::CANCEL;
use yd_core::reduce::threads::Thread;
use yd_ui::grid_view::view::{focused, narrow, open_file};
use yd_ui::pane::SCENE_PANE;
use yd_ui::shown;
use yd_ui::win::{Hub, Win, dispatch};

use crate::{
    agents, changes, chat, code_view, containers, daemons, debugger, design, files, findings, logs,
    lsp, notifications, plugin_kit, plugins, remote, search, settings, starts, thread_list, trace,
};

/// Brings a panel to the front as the window does: a phone fills with it, a Mac opens it beside.
pub type Show = fn(&mut Win, &mut Tx, PaneKind);

/// Why a row on another session's thing is off.
pub(crate) const ELSEWHERE: &str = "It is not in this session";

/// Carries out what no window has to: false for a command, or a thing, no pane knows.
pub fn carry(win: &mut Win, tx: &mut Tx, command: CommandId, target: &Target, show: Show) -> bool {
    asked(win, tx, command, target, show)
        // Before the file's last turn is looked for: a line of an open file has its own answer.
        || code_view::past::carry(win, tx, command, target)
        || files::pane::menu::carry(win, tx, command, target, show)
        || across(win, tx, command, target, show)
        || settings::pane::pane_word(win, tx, command, target)
        || thread_list::order::carry(win, command, target)
        || starts::carry(win, tx, command, show)
        || code_view::edit::carry(win, tx, command, target)
        || agents::pane::carry(win, tx, command, target, show)
        || chat::pane::child::carry(win, tx, command, target)
        || chat::pane::moves::carry(win, tx, command, target)
        || trace::pane::carry(win, tx, command, target, show)
        || logs::pane::carry(win, tx, command, target)
        || settings::pane::carry(win, tx, command, target)
        || findings::pane::carry(win, tx, command, target)
        || helped(win, tx, command, target, show)
        || search::pane::carry(win, tx, command, show)
        || code_view::refs::carry(win, tx, command, target)
        || debugger::pane::carry(win, tx, command, target, show)
        || lsp::pane::carry(win, tx, command, target)
        || plugins::pane::carry(win, tx, command, target)
        || plugin_kit::pane::carry(win, tx, command, target)
        || containers::feed::carry(win, tx, command, target)
        || daemons::feed::carry(win, tx, command, target)
        || design::pane::carry(win, tx, command, target)
        || remote::pane::carry(win, tx, command, target)
        || chat::pane::carry(win, tx, command, target)
        || chat::approval::carry(win, tx, command, target, show)
}

/// The pane a [`Show`] just brought to the front.
pub(crate) fn front(win: &Win) -> PaneId {
    let hub = win.hub.try_borrow().ok();
    let front = hub.and_then(|hub| focused(&hub, win.window));
    front.unwrap_or(SCENE_PANE)
}

/// Brings a panel of the session `thread` to the front.
pub(crate) fn show_of(win: &mut Win, tx: &mut Tx, thread: &ThreadId, kind: PaneKind, show: Show) {
    shown::show(win, thread.clone());
    // Incident: the window's panels changed with its session on the next poll, which took away the
    // panel opened here, and "Show its trace" of another chat showed the chat alone.
    crate::has::tell(win, tx);
    show(win, tx, kind);
}

/// The thread a `thread` address names.
fn thread<'a>(hub: &'a Hub, address: &Address) -> Option<&'a Thread> {
    let named = ThreadId::new(address.id());
    hub.model.wire.threads.get(&named)
}

/// Begins a question about the thing in the chat: the thing is attached and the words are put
/// after what the box already holds. Nothing is sent; the person does that.
fn asked(win: &mut Win, tx: &mut Tx, command: CommandId, target: &Target, show: Show) -> bool {
    let (Some(words), Target::Thing(address)) = (by_kind::question(command), target) else {
        return false;
    };
    let read = win.hub.try_borrow().ok().map(|hub| {
        let known = hub.model.attached.number(address).is_some();
        let thing = (!known).then(|| Thing::at(&hub.model, address.clone()));
        (thing, shown::fresh(&hub, win.window))
    });
    let Some((thing, fresh)) = read else {
        return false;
    };
    if let Some(thing) = thing {
        dispatch(win, Msg::Attach(AttachMsg::Toggle(thing)));
    }
    if fresh {
        chat::composer::add(win, tx, SCENE_PANE, "new-chat", words);
        return true;
    }
    show(win, tx, PaneKind::Chat);
    let pane = starts::chat(win).unwrap_or(SCENE_PANE);
    let key = format!("{}-{}", PaneKind::Chat.slug(), pane.0);
    chat::composer::add(win, tx, pane, &key, words);
    true
}

/// Asks language help. A row of another panel's menu brings the file forward, where the answer is.
fn helped(win: &mut Win, tx: &mut Tx, command: CommandId, target: &Target, show: Show) -> bool {
    let done = code_view::help::carry(win, tx, command, target);
    let hub = win.hub.try_borrow().ok();
    let away = hub.is_some_and(|hub| {
        let front = focused(&hub, win.window).and_then(|pane| hub.model.grid.kind(pane));
        front.is_some_and(|kind| kind != PaneKind::Code)
    });
    if done && away && matches!(target, Target::Thing(_)) {
        show(win, tx, PaneKind::Code);
    }
    done
}

/// The rows that go from one pane to another, or act on a thread as a whole.
fn across(win: &mut Win, tx: &mut Tx, command: CommandId, target: &Target, show: Show) -> bool {
    let Target::Thing(address) = target else {
        return false;
    };
    match (command, address.kind()) {
        (THREAD_STOP, Kind::Thread) => {
            dispatch(
                win,
                Msg::Command(Route::Wire, Run::new(CANCEL).on(target.clone())),
            );
            true
        }
        (THREAD_TRACE, Kind::Thread) => {
            let thread = ThreadId::new(address.id());
            show_of(win, tx, &thread, PaneKind::Trace, show);
            true
        }
        (THREAD_FORK, Kind::Thread) => {
            let hub = win.hub.try_borrow().ok();
            let last = hub.and_then(|hub| chat::pane::acts::last(thread(&hub, address)?));
            last.map(|last| {
                chat::composer::back::fork(win, starts::chat(win).unwrap_or(SCENE_PANE), last, true)
            })
            .is_some()
        }
        (WHICH_TURN, Kind::Lines) => {
            let hub = win.hub.try_borrow().ok();
            let turn = hub.and_then(|hub| {
                let thread = shown::thread(&hub, win.window)?;
                Some((thread.id.clone(), by_kind::turn_of(thread, address.id())?))
            });
            turn.map(|(thread, number)| {
                show(win, tx, PaneKind::Trace);
                trace::pane::pick(win, &thread, number);
            })
            .is_some()
        }
        (PUT_BACK, Kind::Lines) => {
            let hub = win.hub.try_borrow().ok();
            let hunk = hub.and_then(|hub| changes::pane::hunk_at(&hub, win.window, address).ok());
            hunk.map(|back| {
                show(win, tx, PaneKind::Changes);
                changes::pane::offer(win, tx, back);
            })
            .is_some()
        }
        (FRAME_OPEN, Kind::StackFrame) => {
            let line = win
                .hub
                .try_borrow()
                .ok()
                .and_then(|hub| debugger::pane::line_of(&hub, win.window, address));
            line.map(|line| open_file(win, tx, line)).is_some()
        }
        _ => false,
    }
}

/// The window that draws the bell's panel.
const MAIN: WindowId = WindowId(0);

/// Whether the bell's panel or a commit sheet lies over what else the window shows. A wide window
/// draws no such sheet, though one was open as it was made wide.
pub fn over(hub: &Hub, window: WindowId) -> bool {
    let drawn = narrow::here(hub, window);
    let up = drawn.is_some_and(|step| changes::pane::foot::up(hub, step.pane));
    up || (window == MAIN && notifications::view::open(hub))
}

/// Why `command` cannot run on `target` just now, said in its row in place of a press.
pub fn why(
    hub: &Hub,
    window: WindowId,
    command: CommandId,
    target: &Target,
) -> Option<&'static str> {
    match target {
        Target::Thing(address) => thing(hub, window, command, address),
        Target::App | Target::Pane(_) => whole(hub, window, command),
    }
}

/// Why a command aimed at the app itself has nothing to do.
fn whole(hub: &Hub, window: WindowId, command: CommandId) -> Option<&'static str> {
    match command {
        HAND => design::pane::why(hub),
        code_view::edit::SAVE
        | code_view::edit::FIND
        | code_view::edit::CARET
        | code_view::past::WHO => code_view::edit::why(hub, window, command),
        _ if code_view::help::asks(command) => {
            code_view::help::why(hub, window, command, &Target::App)
        }
        findings::desc::ACCEPT_ALL => findings::pane::why_all(hub, window),
        _ => debugger::pane::why(hub, window, command, &Target::App),
    }
}

fn thing(
    hub: &Hub,
    window: WindowId,
    command: CommandId,
    address: &Address,
) -> Option<&'static str> {
    let attached = &hub.model.attached;
    let carries =
        [ATTACH, by_kind::ATTACH].contains(&command) || by_kind::question(command).is_some();
    if carries && attached.is_full() && attached.number(address).is_none() {
        return Some("The chat holds all it can");
    }
    let named = || thread(hub, address);
    match (command, address.kind()) {
        (THREAD_STOP, Kind::Thread) => {
            let (wire, thread) = (&hub.model.wire, ThreadId::new(address.id()));
            (!wire.busy(&thread) && !wire.advising(&thread)).then_some("Nothing is running")
        }
        (THREAD_FORK, Kind::Thread) => {
            let last = named().and_then(chat::pane::acts::last);
            last.is_none().then_some("Open it first")
        }
        (TIMELINE, Kind::File) => code_view::past::why(hub, window, address),
        (WHICH_TURN, Kind::Lines) if code_view::past::tells(hub, window, address) => None,
        (WHICH_TURN, Kind::Lines) => {
            let turn = shown::thread(hub, window).and_then(|t| by_kind::turn_of(t, address.id()));
            turn.is_none().then_some("No turn here wrote it")
        }
        (FRAME_OPEN, Kind::StackFrame) => {
            let line = debugger::pane::line_of(hub, window, address);
            line.is_none().then_some("No line is known for it")
        }
        (BREAK_HERE, Kind::Lines) => {
            let on = Target::Thing(address.clone());
            debugger::pane::why(hub, window, command, &on)
        }
        (PUT_BACK, Kind::Lines) => changes::pane::hunk_at(hub, window, address).err(),
        (_, Kind::Lines) if code_view::help::asks(command) => {
            let on = Target::Thing(address.clone());
            code_view::help::why(hub, window, command, &on)
        }
        (REFERENCES, Kind::Lines) => code_view::refs::why(hub, window, address),
        (_, Kind::Place) => thread_list::order::why(hub, window, command, address),
        (_, Kind::Finding) => findings::pane::why(hub, window, command, address),
        (AGENT_STOP | AGENT_TRACE, Kind::Agent) => agents::pane::why(hub, window, command, address),
        (_, Kind::Plugin | Kind::Number) => plugins::pane::why(hub, command, address),
        (_, Kind::Span) => trace::pane::why(hub, window, command, address.id()),
        _ => None,
    }
}
