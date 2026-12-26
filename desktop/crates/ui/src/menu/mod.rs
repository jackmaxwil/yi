//! The command box and the right-click menu, both rows of the command tables, and Rune's
//! pop-up menus drawn in the window.

pub mod command_box;
pub mod context;
pub mod file;
pub mod popup;

use crate::grid_view::view::narrow;
use crate::win::Win;

/// Whether a menu, or a phone's list of chats, is open in this window: the letters typed then are
/// not for the text beside it.
pub fn open(win: &Win) -> bool {
    win.hub.try_borrow().is_ok_and(|hub| {
        let menus = hub.panes.get::<context::Menus>(None);
        let switching = narrow::of(&hub, win.window).is_some_and(|one| one.switching);
        switching || menus.is_some_and(|menus| menus.0.contains_key(&win.window))
    })
}

/// Closes what [`open`] says is open; false when nothing was.
pub fn shut(win: &mut Win) -> bool {
    let was = open(win);
    context::close(win);
    narrow::change(win, |one| one.switching = false);
    was
}
