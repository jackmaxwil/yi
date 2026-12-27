//! The next prompt Yi offers after a turn, greyed in the empty composer as the terminal draws
//! it (`crates/tui/src/suggest.rs`): Return sends it, Space edits it, Esc or Backspace drops it.

use rune::{El, Key, KeyEvent, Tx};
use yd_core::command::table::{Route, Run, Target};
use yd_core::ids::PaneId;
use yd_core::msg::Msg;
use yd_core::reduce::step::commands::SUGGEST_DROP;
use yd_core::reduce::threads::{Suggestion, Thread};
use yd_ui::win::{Win, ask, dispatch};

use super::Send;
use crate::chat::pane::shown;

/// The line to grey in the composer of `to`: only while the box is empty.
pub(super) fn line<'a>(thread: Option<&'a Thread>, to: &Send, draft: &str) -> Option<&'a str> {
    match &thread?.suggestion {
        Suggestion::Showing(text) if *to == Send::Prompt && draft.is_empty() => Some(text),
        Suggestion::Quiet | Suggestion::Armed(_) | Suggestion::Asking | Suggestion::Showing(_) => {
            None
        }
    }
}

/// A box that already holds words when a turn ends wants no suggestion: the pause is dropped.
pub(super) fn held(key: &str, thread: Option<&Thread>, draft: &str) -> Option<El> {
    let thread = thread?;
    let waits = matches!(thread.suggestion, Suggestion::Armed(_) | Suggestion::Asking)
        || thread.recap_due.is_some();
    if !waits || draft.trim().is_empty() {
        return None;
    }
    let run = Run::new(SUGGEST_DROP).on(Target::Thing(thread.address().ok()?));
    let msg = Msg::Command(Route::Wire, run);
    Some(ask(format!("{key}.composer.suggest-held"), msg))
}

fn drop(win: &mut Win, pane: PaneId) {
    if let Some(run) = super::thread_run(win, pane, SUGGEST_DROP, None) {
        dispatch(win, Msg::Command(Route::Wire, run));
    }
}

/// Takes the keys that answer a shown line; a key while one is still to come drops it, since
/// the person is writing. Returns whether the key was the suggestion's own.
pub(super) fn key(win: &mut Win, tx: &mut Tx, pane: PaneId, key: &str, event: &KeyEvent) -> bool {
    let (state, recaps) = {
        let Ok(hub) = win.hub.try_borrow() else {
            return false;
        };
        let Some(thread) = shown(&hub, pane) else {
            return false;
        };
        (thread.suggestion.clone(), thread.recap_due.is_some())
    };
    let empty = super::edit(win, pane).text.is_empty();
    let text = match state {
        Suggestion::Quiet => {
            if recaps {
                drop(win, pane);
            }
            return false;
        }
        Suggestion::Showing(text) if empty => text,
        Suggestion::Armed(_) | Suggestion::Asking | Suggestion::Showing(_) => {
            drop(win, pane);
            return false;
        }
    };
    let mods = event.mods;
    let bare = !(mods.shift || mods.alt || mods.ctrl || mods.cmd || mods.logo);
    drop(win, pane);
    match &event.key {
        Key::Enter if bare => {
            super::put(win, pane, text);
            super::submit(win, tx, pane, key, &Send::Prompt);
            true
        }
        Key::Text(typed) if bare && typed == " " => {
            super::put(win, pane, format!("{} ", text.trim_end_matches('.')));
            true
        }
        Key::Backspace | Key::Escape if bare => true,
        _ => false,
    }
}
