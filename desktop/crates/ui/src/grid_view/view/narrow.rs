//! A window too narrow for a grid: one pane drawn at a time, the fill following the keys, and
//! the two panels each session used last kept for the bar between Chat and All.

use std::collections::BTreeMap;

use yd_core::grid::step::GridMsg;
use yd_core::ids::{PaneId, ThreadId, WindowId};
use yd_core::msg::{Msg, step};
use yd_core::pane::PaneKind;

use super::focused;
use crate::win::{Hub, Win, dispatch};

/// The two slots between Chat and All. A panel used keeps the slot it has; a new one takes an
/// empty slot, else the slot used longest ago, in place, so the other never moves.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Bar {
    slots: [Option<(PaneKind, u64)>; 2],
    clock: u64,
}

impl Bar {
    /// A panel was put in front. Chat has the bar's first button and takes no slot.
    pub fn used(&mut self, kind: PaneKind) {
        if kind == PaneKind::Chat {
            return;
        }
        self.clock = self.clock.saturating_add(1);
        let held = |slot: &Option<(PaneKind, u64)>| slot.is_some_and(|(held, _)| held == kind);
        // An empty slot counts as used at zero, before any panel, and the first of equals wins.
        let stamp = |slot: &Option<(PaneKind, u64)>| slot.map_or(0, |(_, used)| used);
        let oldest = (0..).zip(&self.slots).min_by_key(|(_, slot)| stamp(slot));
        let at = self.slots.iter().position(held);
        let at = at.or(oldest.map(|(at, _)| at));
        if let Some(slot) = at.and_then(|at| self.slots.get_mut(at)) {
            *slot = Some((kind, self.clock));
        }
    }

    /// The panel in each slot, left to right.
    pub fn kinds(&self) -> [Option<PaneKind>; 2] {
        self.slots.map(|slot| slot.map(|(kind, _)| kind))
    }
}

/// What a narrow window draws between its top row and its bar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Screen {
    /// The pane the window is filled with.
    #[default]
    Pane,
    /// Every panel by name.
    All,
    /// The thread list, with no bar: the bar is one session's.
    Threads,
}

/// What one narrow window keeps between frames.
#[derive(Debug, Clone, Default)]
pub struct One {
    pub screen: Screen,
    bars: BTreeMap<Option<ThreadId>, Bar>,
    /// The safe area and keyboard a scene poses for a picture: top, right, bottom, left, then
    /// the keyboard, in window points. With none the host's own are read.
    pub insets: Option<([f32; 4], f32)>,
}

impl One {
    /// The bar of the session `thread`.
    pub fn bar(&self, thread: Option<&ThreadId>) -> Bar {
        let bar = self.bars.get(&thread.cloned());
        bar.copied().unwrap_or_default()
    }

    /// A panel of `kind` was put in front in the session `thread`: it is that bar's most
    /// recently used.
    pub fn used(&mut self, thread: Option<ThreadId>, kind: PaneKind) {
        self.bars.entry(thread).or_default().used(kind);
    }
}

/// Every narrow window. A window with no entry draws a grid.
#[derive(Debug, Default)]
pub struct Narrow(BTreeMap<WindowId, One>);

/// What `window` keeps while it is narrow; none for a window that draws a grid.
pub fn of(hub: &Hub, window: WindowId) -> Option<&One> {
    hub.panes.get::<Narrow>(None)?.0.get(&window)
}

fn session(hub: &Hub, window: WindowId) -> Option<ThreadId> {
    crate::shown::thread(hub, window).map(|thread| thread.id.clone())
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

/// The pane with the keys is the one a narrow window draws: the screen goes back to it and its
/// panel is the bar's most recently used. The window's next poll gives it the fill ([`keep`]).
pub(super) fn follow(win: &mut Win, pane: PaneId) {
    let window = win.window;
    let found = win.hub.try_borrow().ok().and_then(|hub| {
        of(&hub, window)?;
        Some((hub.model.grid.kind(pane)?, session(&hub, window)))
    });
    let Some((kind, thread)) = found else {
        return;
    };
    change(win, |one| {
        one.screen = Screen::Pane;
        one.used(thread, kind);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use yd_core::pane::PaneKind::{Agents, Changes, Chat, Files, Terminal, Trace};

    /// Each row: the panels opened in order, then the two slots the bar ends with.
    const SEQUENCES: &[(&[PaneKind], [Option<PaneKind>; 2])] = &[
        (&[], [None, None]),
        (&[Chat, Chat], [None, None]),
        (&[Files], [Some(Files), None]),
        (&[Files, Changes], [Some(Files), Some(Changes)]),
        (&[Files, Changes, Files], [Some(Files), Some(Changes)]),
        (&[Files, Changes, Trace], [Some(Trace), Some(Changes)]),
        (&[Files, Changes, Files, Trace], [Some(Files), Some(Trace)]),
        (&[Files, Changes, Chat, Trace], [Some(Trace), Some(Changes)]),
        (
            &[Files, Changes, Trace, Agents],
            [Some(Trace), Some(Agents)],
        ),
        (
            &[Files, Changes, Trace, Changes, Terminal],
            [Some(Terminal), Some(Changes)],
        ),
        (&[Files, Files, Files], [Some(Files), None]),
    ];

    /// Dies with Files moved to the second slot when a third panel shifts the bar along
    /// instead of taking the slot used longest ago.
    #[test]
    fn a_panel_keeps_its_slot_and_a_third_takes_the_one_used_longest_ago() {
        for (opened, slots) in SEQUENCES {
            let mut bar = Bar::default();
            opened.iter().for_each(|kind| bar.used(*kind));
            assert_eq!(bar.kinds(), *slots, "after {opened:?}");
        }
    }
}
