//! A window too narrow for a grid: one pane drawn at a time, the fill following the keys.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use yd_core::grid::step::GridMsg;
use yd_core::ids::{PaneId, ThreadId, WindowId};
use yd_core::msg::{Msg, step};

use super::focused;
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
    /// The safe area and keyboard a scene poses for a picture: top, right, bottom, left, then
    /// the keyboard, in window points. With none the host's own are read.
    pub insets: Option<([f32; 4], f32)>,
    /// Where the window was before each move, newest last: back goes to the last.
    pub trail: Vec<Stop>,
    /// How far the thread list was scrolled, and whether its next layout scrolls back there.
    pub list_at: (Rc<Cell<f32>>, Rc<Cell<bool>>),
}

/// A place a narrow window showed: its screen, the pane that filled it, and the session, none
/// for New chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stop {
    pub screen: Screen,
    pub pane: Option<PaneId>,
    pub thread: Option<ThreadId>,
}

/// Invariant: the trail keeps this many places, the oldest let go first.
const TRAIL: usize = 64;

/// Where `window` is now; none for a window that draws a grid.
pub fn here(hub: &Hub, window: WindowId) -> Option<Stop> {
    let one = of(hub, window)?;
    let fresh = crate::shown::fresh(hub, window);
    let thread = crate::shown::thread(hub, window).filter(|_| !fresh);
    Some(Stop {
        screen: one.screen,
        pane: hub.model.grid.fills(window),
        thread: thread.map(|thread| thread.id.clone()),
    })
}

/// Keeps where the window is before it moves, for back.
pub fn visit(win: &mut Win) {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    let Some(stop) = here(&hub, win.window) else {
        return;
    };
    edit(&mut hub, win.window, |one| {
        if one.trail.last() != Some(&stop) {
            one.trail.push(stop);
        }
        if one.trail.len() > TRAIL {
            one.trail.remove(0);
        }
    });
}

/// The last place kept that is not where the window is, taken off the trail; none when it is
/// spent.
pub fn back_to(win: &mut Win) -> Option<Stop> {
    let mut hub = win.hub.try_borrow_mut().ok()?;
    let now = here(&hub, win.window)?;
    let mut to = None;
    edit(&mut hub, win.window, |one| {
        while let Some(stop) = one.trail.pop() {
            if stop != now {
                to = Some(stop);
                break;
            }
        }
    });
    to
}

/// Every narrow window. A window with no entry draws a grid.
#[derive(Debug, Default)]
pub struct Narrow(BTreeMap<WindowId, One>);

/// What `window` keeps while it is narrow; none for a window that draws a grid.
pub fn of(hub: &Hub, window: WindowId) -> Option<&One> {
    hub.panes.get::<Narrow>(None)?.0.get(&window)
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
        super::grip(win, |grip| grip.focus = None);
        change(win, |one| one.screen = Screen::Pane);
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
