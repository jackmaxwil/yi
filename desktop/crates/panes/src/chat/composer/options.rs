//! The model and effort keys, as the terminal binds them: Ctrl-P and Ctrl-Shift-P step through
//! the models this app's threads answered with, Shift-Tab and Option-Tab raise and lower the
//! effort, and Option-M opens the model picker.

use rune::{Chord, ChordKey, ChordMod, KeyEvent, Tx};
use yd_core::command::table::{Route, Run};
use yd_core::ids::{PaneId, WindowId};
use yd_core::msg::Msg;
use yd_core::reduce::step::commands::SET_OPTION;
use yd_ui::win::{Hub, Win, dispatch};

use super::Send;
use crate::chat::pane::shown;

const MODEL: &str = "model";
const EFFORT: &str = "thought_level";

/// What a key asks of the thread's options.
enum Ask {
    /// Step the model forward (true) or back.
    Model(bool),
    /// Raise the effort (true) or lower it.
    Effort(bool),
    Picker,
}

fn asked(event: &KeyEvent, tx: &Tx) -> Option<Ask> {
    let p = Chord::new(ChordKey::Char('p')).with(ChordMod::Ctrl);
    let tab = Chord::new(ChordKey::Tab);
    let m = Chord::new(ChordKey::Char('m')).with(ChordMod::Alt);
    let found = [
        (p, Ask::Model(true)),
        (p.with(ChordMod::Shift), Ask::Model(false)),
        (tab.with(ChordMod::Shift), Ask::Effort(true)),
        (tab.with(ChordMod::Alt), Ask::Effort(false)),
        (m, Ask::Picker),
    ];
    let mut found = found.into_iter();
    found
        .find(|(chord, _)| chord.matches_tx(event, tx))
        .map(|(_, ask)| ask)
}

/// What an ask does to the thread's options: none without the option, else the
/// `<option>=<value>` to set, none at either end of the effort or with no second model to
/// step to. A model steps round the models some thread answered with.
fn next(
    hub: &Hub,
    window: WindowId,
    pane: PaneId,
    fresh: bool,
    ask: &Ask,
) -> Option<Option<String>> {
    let (thread, starting) = match fresh {
        true => (
            yd_ui::shown::thread(hub, window),
            hub.model.wire.starting.as_slice(),
        ),
        false => (shown(hub, pane), &[][..]),
    };
    let thread = thread?;
    let (id, forward) = match ask {
        Ask::Model(forward) => (MODEL, *forward),
        Ask::Effort(up) => (EFFORT, *up),
        Ask::Picker => return thread.option(MODEL).map(|_| None),
    };
    let option = thread.option(id)?;
    let now = super::value(thread, id, starting);
    let mut choices: Vec<&str> = option.options.iter().map(|c| c.value.as_str()).collect();
    if id == MODEL {
        let said = hub.model.wire.threads.values();
        let said = said.flat_map(|t| t.transcript.messages.iter());
        let used: Vec<String> = said.filter_map(super::said_model).collect();
        choices.retain(|c| used.iter().any(|u| u == c) || Some(*c) == now);
    }
    let at = choices.iter().position(|c| Some(*c) == now);
    let last = choices.len().checked_sub(1)?;
    let to = match (id == MODEL, at) {
        (true, _) if last == 0 => None,
        (true, Some(at)) if forward => Some(if at == last { 0 } else { at.saturating_add(1) }),
        (true, Some(at)) => Some(at.checked_sub(1).unwrap_or(last)),
        (false, Some(at)) if forward => Some(at.saturating_add(1)).filter(|to| *to <= last),
        (false, Some(at)) => at.checked_sub(1),
        (_, None) => Some(0),
    };
    let value = to.and_then(|to| choices.get(to));
    Some(value.map(|value| format!("{id}={value}")))
}

/// The model and effort keys in a thread's composer or New chat's; true when one was used.
pub(super) fn key(
    win: &mut Win,
    tx: &mut Tx,
    pane: PaneId,
    key: &str,
    event: &KeyEvent,
    to: &Send,
) -> bool {
    let Some(ask) = asked(event, tx) else {
        return false;
    };
    let fresh = match to {
        Send::Prompt => false,
        Send::New(_) => true,
        Send::Answer(_) => return false,
    };
    let set = {
        let Ok(hub) = win.hub.try_borrow() else {
            return false;
        };
        next(&hub, win.window, pane, fresh, &ask)
    };
    let Some(set) = set else {
        // Without the option the key is the field's: Shift-Tab still moves the focus back.
        return false;
    };
    match set {
        Some(text) => {
            let run = match fresh {
                true => Some(Run {
                    text: Some(text),
                    ..Run::new(SET_OPTION)
                }),
                false => super::thread_run(win, pane, SET_OPTION, Some(text)),
            };
            if let Some(run) = run {
                dispatch(win, Msg::Command(Route::Wire, run));
            }
        }
        // The picker, or a model key with no second model to step to: the picker lists them all.
        None if matches!(ask, Ask::Picker | Ask::Model(_)) => {
            let anchor = format!("{key}.composer.model");
            super::picker(win, tx, pane, super::MODEL, anchor, fresh);
        }
        None => {}
    }
    true
}
