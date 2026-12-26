//! Where a screen's back goes on a phone, and the panels opened from another.

use super::*;

/// Where a screen's back goes: its fixed parent, as an iPhone's does, or the pane a press in it
/// opened it from. Tabs are not moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Up {
    /// A chat's: the session list.
    List,
    /// A panel opened from All.
    All,
    /// A panel opened from another: that one, as it was.
    Under(PaneId),
    /// A child agent's conversation: its parent's chat.
    Chat,
    /// An open Settings group: its list.
    Group,
}

/// The parent of what `window` shows; none for a top level: the list, All and the bar's tabs.
pub(super) fn parent(hub: &Hub, window: WindowId) -> Option<Up> {
    if crate::settings::pane::open_group(hub, window).is_some() {
        return Some(Up::Group);
    }
    let one = narrow::of(hub, window)?;
    let grid = &hub.model.grid;
    let pane = grid.fills(window).filter(|_| one.screen == Screen::Pane)?;
    match grid.kind(pane)? {
        PaneKind::Chat if of_child(hub, pane) => Some(Up::Chat),
        PaneKind::Chat => Some(Up::List),
        _ if one
            .under
            .is_some_and(|under| under != pane && grid.kind(under).is_some()) =>
        {
            one.under.map(Up::Under)
        }
        _ if one.from_all => Some(Up::All),
        _ => None,
    }
}

/// Goes to the parent of what the window shows, if it has one.
pub(super) fn back(win: &mut Win, tx: &mut Tx) {
    let up = win
        .hub
        .try_borrow()
        .ok()
        .and_then(|hub| parent(&hub, win.window));
    match up {
        Some(Up::Group) => {
            crate::settings::pane::close_group(win);
        }
        Some(Up::List) => screen(win, Screen::Threads),
        Some(Up::All) => screen(win, Screen::All),
        Some(Up::Under(pane)) => {
            dispatch(win, Msg::Grid(GridMsg::Front(pane)));
            act(win, tx, Act::Focus(pane));
            screen(win, Screen::Pane);
            // Drawn in this commit: a scroller drawn again begins at its top.
            narrow::keep(win);
            crate::code_view::edit::placed(win, pane, tx);
        }
        Some(Up::Chat) => go(win, tx, PaneKind::Chat),
        None => {}
    }
}

/// Runs `open`, which brings another panel to the front, and makes the pane it was opened from its
/// back. A window that draws a grid only runs it.
pub fn over(win: &mut Win, tx: &mut Tx, open: impl FnOnce(&mut Win, &mut Tx)) {
    let from = win.hub.try_borrow().ok().and_then(|hub| {
        let one = narrow::of(&hub, win.window)?;
        Some((one.from_all, hub.model.grid.fills(win.window)))
    });
    open(win, tx);
    if let Some(from) = from {
        narrow::change(win, |one| (one.from_all, one.under) = from);
        // Drawn in this commit, so a row of the panel can be scrolled to at once.
        narrow::keep(win);
    }
}
