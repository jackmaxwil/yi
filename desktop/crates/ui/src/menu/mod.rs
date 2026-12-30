//! The command box and the right-click menu, both rows of the command tables, and Rune's
//! pop-up menus drawn in the window.

pub mod command_box;
pub mod context;
pub mod file;
pub mod popup;

use rune::{El, Key, KeyEvent, Tx};

use crate::grid_view::view::{self, narrow};
use crate::overlay::peek;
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

/// Whether a menu, a panel or a sheet lies over this window's panes, so that a key nothing took is
/// for that and not for the chat under it.
pub fn covered(win: &Win) -> bool {
    let panes = win.hub.try_borrow().is_ok_and(|hub| {
        let kept = hub.panes.get::<command_box::WindowCommands>(None);
        let over = kept.and_then(|kept| kept.over);
        command_box::opened(&hub, win.window).is_some()
            || peek::open(&hub, win.window).is_some()
            || over.is_some_and(|over| over(&hub, win.window))
    });
    panes || open(win) || popup::shows(win) || view::read(win).picking
}

/// Draws `base`, all that the menus lie over. Incident: the Allow button had the keyboard, a menu was
/// opened, and Return for the menu allowed the command.
pub fn under(base: El) -> El {
    base.on_key_preview(|win: &mut Win, event: &KeyEvent, tx: &mut Tx| {
        let space = matches!(&event.key, Key::Text(typed) if typed == " ") && !tx.text_focused();
        // A phone's list of chats, and what opens it, are drawn in `base`.
        let own = |key: &str| key.starts_with("narrow.session");
        (space || event.key == Key::Enter) && open(win) && !tx.focused().is_some_and(own)
    })
}

/// Closes what [`open`] says is open; false when nothing was.
pub fn shut(win: &mut Win) -> bool {
    let was = open(win);
    context::close(win);
    narrow::change(win, |one| one.switching = false);
    was
}
