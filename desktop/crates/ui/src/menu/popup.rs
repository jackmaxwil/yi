//! Rune's pop-up menus drawn in the window, where the platform shows none of its own: iOS
//! answers [`rune::Tx::popup_menu`] with nothing at once, so a chip's picker never opened there.

use rune::{App, El, PopupMenuRequest, Tx};
use rune_kit::{Menu, PopupRowMetrics};

use crate::theme::look::{colour, kit};
use crate::theme::scale::{HIT, LINE_QUIET, MENU};
use crate::win::{Hub, Win};

const KEY: &str = "window.popup";
/// The element a narrow window draws over its safe area, which the menu stays inside: on a
/// phone the menu opened under the status bar and the Dynamic Island hid its first row.
pub const SAFE: &str = "narrow.safe";

/// The request the window draws, until a pick or a press outside answers it.
#[derive(Default)]
struct Open(Option<PopupMenuRequest>);

/// Draws `app`'s pop-up menus in its window. The switch and the hook go together: either alone
/// leaves every pop-up unseen.
pub fn install(app: App<Win>) -> App<Win> {
    app.in_window_popup_menus(true).on_popup_menu(open)
}

/// The app's `on_popup_menu` hook: the request is kept for [`layer`] to draw.
fn open(win: &mut Win, request: PopupMenuRequest, _: &mut Tx) {
    if let Some(open) = win.local.get_mut::<Open>(None) {
        open.0 = Some(request);
    }
}

/// Whether the window draws a pop-up menu now.
pub(super) fn shows(win: &Win) -> bool {
    let open = win.local.get::<Open>(None);
    open.is_some_and(|open| open.0.is_some())
}

/// The open menu over the window on the right-click menu's fill; a finger's theme gets rows a
/// finger's height.
pub fn layer(win: &Win, hub: &Hub, layer: &mut Vec<El>) {
    let Some(request) = win.local.get::<Open>(None).and_then(|open| open.0.as_ref()) else {
        return;
    };
    let tokens = &hub.model.tokens;
    let menu = Menu::from_popup_menu(KEY, request, |win: &mut Win, picked, tx: &mut Tx| {
        if let Some(open) = win.local.get_mut::<Open>(None) {
            open.0 = None;
        }
        tx.resolve_popup_menu(picked);
    });
    let mut look = kit(tokens);
    let hit = HIT.of(tokens);
    if hit > 0.0 {
        let row = PopupRowMetrics::kit(&look);
        look.metrics.popup_row = Some(PopupRowMetrics { height: hit, ..row });
    }
    // Invariant: opaque, edged in a line, so nothing under the menu reads through it.
    look.c.std_border = colour(LINE_QUIET.of(tokens));
    let menu = menu
        .surface_fill(colour(MENU.of(tokens).alpha(1.0)))
        .boundary(SAFE);
    menu.inner_border(1.0).build_overlay(&look, layer);
}
