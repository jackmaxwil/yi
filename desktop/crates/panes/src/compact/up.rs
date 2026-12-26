//! Where a screen's back goes on a phone, and the panels opened from another.

use yd_core::address::uri::Address;
use yd_core::command::run::PREVIEW;
use yd_core::command::table::{OPEN_FILE, Route, Target};
use yd_ui::grid_view::view::narrow::Step;

use super::*;

/// Where a screen's back goes: its fixed parent, as an iPhone's does, or the place a press in it
/// opened it from. Tabs are not moves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Up {
    /// A chat's: the session list.
    List,
    /// A panel opened from All.
    All,
    /// A panel or a file opened from another: that one, as it was.
    Under(Step),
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
        _ => {
            let shown = narrow::here(hub, window);
            let mut steps = one.trail.iter().rev();
            let up =
                steps.find(|step| Some(*step) != shown.as_ref() && grid.kind(step.pane).is_some());
            let all = one.from_all.then_some(Up::All);
            up.cloned().map(Up::Under).or(all)
        }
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
        Some(Up::Under(Step { pane, file })) => {
            let grid = |hub: &Hub| hub.model.grid.kind(pane);
            if (win.hub.try_borrow()).is_ok_and(|hub| grid(&hub) == Some(PaneKind::Chat)) {
                returned(win);
            }
            dispatch(win, Msg::Grid(GridMsg::Front(pane)));
            act(win, tx, Act::Focus(pane));
            screen(win, Screen::Pane);
            narrow::change(win, |one| {
                let to = |step: &Step| step.pane == pane && step.file == file;
                let at = one.trail.iter().rposition(to).unwrap_or_default();
                one.trail.truncate(at);
            });
            let file = file.and_then(|path| Address::new(Kind::File, path).ok());
            if let Some(file) = file {
                let run = Run {
                    text: Some(PREVIEW.to_owned()),
                    ..Run::new(OPEN_FILE).on(Target::Thing(file))
                };
                dispatch(win, Msg::Command(Route::Model, run));
            }
            // The keys' pane fills in this commit, or the one left would be drawn once more.
            narrow::keep(win);
        }
        Some(Up::Chat) => go(win, tx, PaneKind::Chat),
        None => {}
    }
}

/// Runs `open`, which brings another panel to the front, and makes what it was opened from its
/// back. A window that draws a grid only runs it.
pub fn over(win: &mut Win, tx: &mut Tx, open: impl FnOnce(&mut Win, &mut Tx)) {
    let from = win.hub.try_borrow().ok().and_then(|hub| {
        let one = narrow::of(&hub, win.window)?;
        let here = narrow::here(&hub, win.window);
        let mut trail = one.trail.clone();
        trail.retain(|step| Some(step) != here.as_ref());
        trail.extend(here);
        Some((one.from_all, trail))
    });
    open(win, tx);
    if let Some(from) = from {
        narrow::change(win, |one| (one.from_all, one.trail) = from);
        // Drawn in this commit, so a row of the panel can be scrolled to at once.
        narrow::keep(win);
    }
}
