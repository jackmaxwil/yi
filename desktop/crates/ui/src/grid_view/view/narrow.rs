//! A window too narrow for a grid: one pane drawn at a time, the fill following the keys.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use yd_core::command::by_kind::items;
use yd_core::command::run::shown_path;
use yd_core::command::table::FLIP_CHAT;
use yd_core::grid::step::GridMsg;
use yd_core::ids::{CommandId, PaneId, ThreadId, WindowId};
use yd_core::kind::Kind;
use yd_core::msg::{Msg, step};
use yd_core::pane::PaneKind;

use super::{commands, focused};
use crate::chrome::tabs;
use crate::grid_view::picker;
use crate::shown;
use crate::win::{Hub, Win, dispatch};

/// What a narrow window draws between its top row and its bar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Screen {
    /// The pane the window is filled with.
    #[default]
    Pane,
    /// Every panel by name.
    All,
    /// The thread list, under the same bar.
    Threads,
}

/// What one narrow window keeps between frames.
#[derive(Debug, Clone, Default)]
pub struct One {
    pub screen: Screen,
    /// The recent sessions are listed under the top row, to switch to one in place.
    pub switching: bool,
    /// The thread list's search field is open.
    pub finding: bool,
    /// The safe area and keyboard a scene poses for a picture: top, right, bottom, left, then
    /// the keyboard, in window points. With none the host's own are read.
    pub insets: Option<([f32; 4], f32)>,
    /// The panel that fills was opened from All, which is then its back; from the bar it has none.
    pub from_all: bool,
    /// What presses opened what fills from, the last at the end: its back, before All is.
    pub trail: Vec<Step>,
    /// The session whose chat a panel or All took the place of: that chat opens where it was read.
    pub left: Option<ThreadId>,
    /// How far the thread list was scrolled, and whether its next layout scrolls back there.
    pub list_at: (Rc<Cell<f32>>, Rc<Cell<bool>>),
}

/// A place a phone's back returns to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub pane: PaneId,
    /// The path of the file a code pane showed.
    pub file: Option<String>,
}

/// Every narrow window. A window with no entry draws a grid.
#[derive(Debug, Default)]
pub struct Narrow(BTreeMap<WindowId, One>);

/// What `window` keeps while it is narrow; none for a window that draws a grid.
pub fn of(hub: &Hub, window: WindowId) -> Option<&One> {
    hub.panes.get::<Narrow>(None)?.0.get(&window)
}

/// The pane `window` draws while it is narrow, and the file in it.
pub fn here(hub: &Hub, window: WindowId) -> Option<Step> {
    let one = of(hub, window)?;
    let grid = &hub.model.grid;
    let pane = grid.fills(window).filter(|_| one.screen == Screen::Pane)?;
    let code = grid.kind(pane) == Some(PaneKind::Code);
    let file = code.then(|| shown_path(&hub.model, pane)).flatten();
    let file = file.map(str::to_owned);
    Some(Step { pane, file })
}

/// The session whose chat `window` draws, none under All, the list or another panel.
pub fn read(hub: &Hub, window: WindowId) -> Option<ThreadId> {
    of(hub, window).filter(|one| one.screen == Screen::Pane)?;
    let front = hub.model.grid.kind(hub.model.grid.fills(window)?);
    let shown = shown::thread(hub, window).map(|thread| thread.id.clone());
    shown.filter(|_| front == Some(PaneKind::Chat))
}

/// Keeps which session's chat goes off the screen, if one does.
pub fn leaving(win: &mut Win) {
    let left = (win.hub.try_borrow().ok()).and_then(|hub| read(&hub, win.window));
    if left.is_some() {
        change(win, |one| one.left = left);
    }
}

/// Another session is picked: what the last one's panels were opened from is no place to go back
/// to in this one. The window's own chat still is, as it shows the new session's.
pub(crate) fn repicked(hub: &mut Hub, window: WindowId) {
    let grid = &hub.model.grid;
    let chats = grid.listed(window).into_iter();
    let chats = chats.filter(|e| e.kind == PaneKind::Chat && grid.thing(e.pane).is_none());
    let chats: Vec<PaneId> = chats.map(|entry| entry.pane).collect();
    edit(hub, window, |one| {
        one.trail.retain(|step| chats.contains(&step.pane))
    });
}

/// A panel opens over what the window shows, which becomes its back: that panel, else the page of
/// every panel. The list of chats is no place a panel goes back to.
pub fn under(win: &mut Win) {
    leaving(win);
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    let from = here(&hub, win.window);
    edit(&mut hub, win.window, |one| match from {
        Some(from) => {
            one.trail.retain(|step| *step != from);
            one.trail.push(from);
        }
        None => (one.from_all, one.trail) = (one.screen == Screen::All, Vec::new()),
    });
}

/// The panel opened after [`under`] is drawn in this commit, so a row of it can be scrolled to at
/// once. One that showed already is no way back to itself.
pub fn arrived(win: &mut Win) {
    keep(win);
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    let now = here(&hub, win.window);
    edit(&mut hub, win.window, |one| {
        one.trail.pop_if(|step| Some(&*step) == now.as_ref());
    });
}

/// The file at `to` opens over what the window shows, which becomes its back.
/// Invariant: a file is in the trail once, so going back never comes by it twice.
pub(super) fn onto(win: &mut Win, to: &str) {
    leaving(win);
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    let Some(from) = here(&hub, win.window) else {
        return;
    };
    let tree = hub.model.grid.kind(from.pane) == Some(PaneKind::Files);
    // A code panel that had no file has this one now, so it is no place to go back to.
    let code = hub.model.grid.listed(win.window);
    let code = code.iter().filter(|entry| entry.kind == PaneKind::Code);
    let code: Vec<PaneId> = code.map(|entry| entry.pane).collect();
    edit(&mut hub, win.window, |one| {
        let opens = |step: &Step| step.file.as_deref() == Some(to);
        // The tree over a file is the way to the next one and no place of its own.
        let way = tree && one.trail.last().is_some_and(|step| step.file.is_some());
        if !way && !opens(&from) {
            one.trail.retain(|step| *step != from);
            one.trail.push(from);
        }
        let empty = |step: &Step| step.file.is_none() && code.contains(&step.pane);
        one.trail.retain(|step| !empty(step));
        if let Some(at) = one.trail.iter().position(opens) {
            one.trail.truncate(at);
        }
    });
}

/// Whether all `command` does is arrange or keep panes in a grid, which a narrow `window` does
/// not draw: it offers none of them. What closes, turns or shows a pane changes the one it draws.
pub fn lacks(hub: &Hub, window: WindowId, command: CommandId) -> bool {
    let shows = [
        tabs::CLOSE_TAB,
        tabs::PREVIOUS_TAB,
        tabs::NEXT_TAB,
        tabs::CLOSE,
    ];
    let shows = shows.contains(&command) || picker::pane_of(command).is_some();
    let bars = || items(Kind::Pane).iter().any(|item| item.command == command);
    let grids = || command == FLIP_CHAT || commands().any(|each| each.id == command);
    of(hub, window).is_some() && !shows && (bars() || grids())
}

/// The pane a narrow window should be filled with and is not: the one with the keys.
/// Invariant: `Fill` toggles, so it is never said of the pane that already fills.
fn unfilled(hub: &Hub, window: WindowId) -> Option<PaneId> {
    of(hub, window)?;
    let grid = &hub.model.grid;
    let pane = focused(hub, window)?;
    let front = grid.window(window)?.layout.front(pane);
    (front == Some(pane) && grid.fills(window) != front).then_some(pane)
}

/// Makes `window` narrow, filled with the pane that has the keys, or gives its grid back.
pub fn set(hub: &mut Hub, window: WindowId, narrow: bool) {
    let was = of(hub, window).is_some();
    let Some(all) = hub.panes.get_mut::<Narrow>(None) else {
        return;
    };
    if narrow {
        all.0.entry(window).or_default();
    } else {
        all.0.remove(&window);
    }
    let pane = match narrow {
        true => unfilled(hub, window),
        false => hub.model.grid.fills(window).filter(|_| was),
    };
    if let Some(pane) = pane {
        step(&mut hub.model, Msg::Grid(GridMsg::Fill(pane)));
    }
}

/// Changes what `window` keeps, if it is narrow.
pub fn edit(hub: &mut Hub, window: WindowId, edit: impl FnOnce(&mut One)) {
    let all = hub.panes.get_mut::<Narrow>(None);
    if let Some(one) = all.and_then(|all| all.0.get_mut(&window)) {
        edit(one);
    }
}

/// [`edit`] from a handler, for its own window.
pub fn change(win: &mut Win, change: impl FnOnce(&mut One)) {
    if let Ok(mut hub) = win.hub.try_borrow_mut() {
        edit(&mut hub, win.window, change);
    }
}

/// Fills a narrow window with the pane that has the keys when another fills it or none does: a
/// panel was picked, or a change of layout took the fill. A window's poll calls it; true if it did.
pub fn keep(win: &mut Win) -> bool {
    let window = win.window;
    let pane = win.hub.try_borrow().ok();
    let pane = pane.and_then(|hub| unfilled(&hub, window));
    pane.map(|pane| dispatch(win, Msg::Grid(GridMsg::Fill(pane))))
        .is_some()
}

/// A thread was picked from the list: a narrow window goes to that session's own chat.
/// Incident: this took the keys from the focused pane of every window, a Mac's grid too.
pub fn opened(win: &mut Win) {
    let narrow = win.hub.try_borrow().ok();
    if narrow.is_some_and(|hub| of(&hub, win.window).is_some()) {
        super::grip(win, |grip| (grip.focus, grip.went) = (None, None));
        change(win, |one| {
            one.screen = Screen::Pane;
            one.trail.clear();
        });
    }
}

/// Whether `Fill` said of `pane` would give a narrow window its grid back: it fills already.
pub(super) fn fills(win: &Win, pane: PaneId) -> bool {
    let hub = win.hub.try_borrow().ok();
    hub.is_some_and(|hub| {
        let grid = &hub.model.grid;
        let front = grid
            .window(win.window)
            .and_then(|found| found.layout.front(pane));
        of(&hub, win.window).is_some() && front.is_some() && grid.fills(win.window) == front
    })
}

/// The pane with the keys is the one a narrow window draws: the screen goes back to it. The
/// window's next poll gives it the fill ([`keep`]).
pub(super) fn follow(win: &mut Win, pane: PaneId) {
    let narrow = win.hub.try_borrow().ok();
    let known = |hub: &Hub| hub.model.grid.kind(pane).is_some();
    if narrow.is_some_and(|hub| of(&hub, win.window).is_some() && known(&hub)) {
        change(win, |one| one.screen = Screen::Pane);
    }
}
