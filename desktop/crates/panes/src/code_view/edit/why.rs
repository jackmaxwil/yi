//! Why a command on the open file has nothing to act on.

use yd_core::command::run::shown_path;
use yd_core::ids::{CommandId, PaneId, WindowId};
use yd_core::reduce::drafts::Draft;
use yd_core::reduce::drafts::clashes::Screen;
use yd_ui::win::Hub;

#[cfg(doc)]
use super::caret;
use super::{CARET, SAVE, covering, draft_of, held, panes_in};
use crate::code_view::pane;
use crate::debugger::fields;

pub(crate) const NO_CARET: &str = "Put the caret in a line first";

/// Why Save, Find, a second caret or "Which turn wrote this" has nothing to act on in `window`.
pub(crate) fn why(hub: &Hub, window: WindowId, command: CommandId) -> Option<&'static str> {
    let pane = panes_in(hub, window).first().copied();
    let file = pane.filter(|pane| shown_path(&hub.model, *pane).is_some());
    let Some(pane) = file else {
        return Some("No file is open");
    };
    if [super::past::WHO, CARET].contains(&command) {
        return (!types_in(hub, window, pane)).then_some(NO_CARET);
    }
    if command != SAVE {
        return None;
    }
    let draft = draft_of(hub, pane);
    let clashes = draft.and_then(|draft| draft.settling()?.screen.as_ref());
    match clashes.map(Screen::left) {
        Some(0) => None,
        Some(_) => Some("Settle every clash first"),
        None => (!draft.is_some_and(Draft::dirty)).then_some("Nothing here is unsaved"),
    }
}

/// Whether `window` has the caret in the file `pane` shows.
pub(crate) fn types_in(hub: &Hub, window: WindowId, pane: PaneId) -> bool {
    held(hub, pane).is_some_and(|on| on.window == window)
}

/// Why [`caret`] finds no line in `window`. Where the text is covered a press says it in the pane.
pub(crate) fn no_caret(hub: &Hub, window: WindowId) -> Option<&'static str> {
    let pane = panes_in(hub, window).first().copied();
    let Some(pane) = pane.filter(|pane| shown_path(&hub.model, *pane).is_some()) else {
        return Some("No file is open");
    };
    if fields::beside(hub, pane).is_none() {
        return Some(crate::debugger::pane::ANOTHER_COPY);
    }
    let on = held(hub, pane).is_some() || pane::selected(hub, pane).is_some();
    (!on && covering(hub, pane).is_none()).then_some(NO_CARET)
}
