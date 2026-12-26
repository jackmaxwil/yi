//! How typing begins in a file that is read: where a finger lands, or with a letter from a keyboard
//! nothing else listens to. What is typed too early to go into the text waits here for its place.

use std::time::Duration;

use rune::{Key, KeyEvent, Picked, Tx};
use yd_core::command::run::shown_path;
use yd_core::ids::{Millis, PaneId};
use yd_core::msg::Msg;
use yd_core::reduce::drafts::{Draft, DraftAct, DraftId, DraftMsg};
use yd_ui::code::doc::LineNo;
use yd_ui::grid_view::view::focused;
use yd_ui::pane::SCENE_PANE;
use yd_ui::theme::scale::touch;
use yd_ui::win::{Win, dispatch};

use super::bars::key_of;
use super::edit::{self, Editor, draft_of, id_of};
use super::pane::first;
use super::place;

/// Incident: a key that overtook the tap it came with was typed at the file's first letter. So
/// letters wait this long for a tap to say where they go.
const TAP: Millis = Millis(250);

/// What a person did over a file that is only read so far.
#[derive(Debug, Default)]
pub(super) struct Owed {
    /// The file it was done over: its path, and its draft where it has one.
    of: Option<(String, Option<DraftId>)>,
    at: Option<(LineNo, usize)>,
    words: String,
    /// A finger asked to type, or its wait is over: only the host's answer is still to come.
    asks: bool,
    /// Keys after the first letters, until the text has the keyboard to take them.
    keys: Option<Vec<KeyEvent>>,
    till: Option<Millis>,
}

impl Owed {
    fn waits(&self) -> bool {
        self.asks || self.keys.is_some() || !self.words.is_empty()
    }
}

/// The file `pane` shows, as [`Owed::of`] names it.
fn shown(win: &Win, pane: PaneId) -> Option<(String, Option<DraftId>)> {
    let hub = win.hub.try_borrow().ok()?;
    let path = shown_path(&hub.model, pane)?.to_owned();
    Some((path, id_of(&hub, pane)))
}

/// Whether the host has said how the shown file stands, or that it cannot be typed into.
fn answered(win: &Win, pane: PaneId) -> bool {
    let hub = win.hub.try_borrow().ok();
    let said = |draft: &Draft| draft.ready() || draft.refused.is_some();
    hub.is_some_and(|hub| draft_of(&hub, pane).is_some_and(said))
}

/// A key pressed while a file is read and no field has the keyboard, as one attached to an iPad
/// sends it: a letter begins typing. A window's key hook asks it last.
pub fn types(win: &mut Win, event: &KeyEvent, tx: &mut Tx) -> bool {
    let pane = win.hub.try_borrow().ok().and_then(|hub| {
        let window = win.window;
        let pane = match hub.model.grid.window(window) {
            None => SCENE_PANE,
            Some(_) => focused(&hub, window)?,
        };
        let here = tx.focused().is_none() || tx.focus_within(&key_of(pane));
        let read = here && edit::covering(&hub, pane).is_none();
        let middle = hub.panes.get::<Editor>(Some(pane))?.middle.get();
        read.then_some((pane, middle))
    });
    let Some((pane, [x, y])) = pane else {
        return false;
    };
    let waits = edit::with(win, pane, |editor| editor.owed.waits()) == Some(true);
    let letter = !event.mods.cmd && !event.mods.ctrl && matches!(event.key, Key::Text(_));
    // A space alone is a look at the thing pointed at, never the first letter of an edit.
    if !waits && (!letter || event.key == Key::Text(" ".to_owned())) {
        return false;
    }
    if waits {
        took(win, pane, event, tx);
        return true;
    }
    // Whatever stands over the text, a menu say, is what the person looks at and not the text.
    let event = event.clone();
    let free = move |win: &mut Win, over: Option<Picked>, tx: &mut Tx| {
        let text = format!("{}.code", key_of(pane));
        if over.is_some_and(|over| over.path().split('/').any(|part| part == text)) {
            took(win, pane, &event, tx);
        }
    };
    tx.element_at(x, y, free);
    true
}

/// Takes a key for the text of `pane`: a letter waits for a tap where a finger may still come to
/// say where, and any other key ends that wait and comes after the letters.
fn took(win: &mut Win, pane: PaneId, event: &KeyEvent, tx: &mut Tx) {
    left_behind(win, pane);
    let letters = match &event.key {
        Key::Text(words) if !event.mods.cmd && !event.mods.ctrl => Some(words),
        _ => None,
    };
    let shows = shown(win, pane);
    let hub = win.hub.try_borrow().ok();
    let waits = hub.is_some_and(|hub| touch(&hub.model.tokens));
    let begins = edit::with(win, pane, |editor| {
        let owed = &mut editor.owed;
        match (&mut owed.keys, letters) {
            (Some(keys), _) => {
                keys.push(event.clone());
                false
            }
            (None, Some(words)) => {
                owed.words.push_str(words);
                owed.of = shows;
                !waits
            }
            (None, None) => true,
        }
    });
    if begins == Some(true) {
        begin(win, pane, tx);
        if letters.is_none() {
            edit::with(win, pane, |editor| {
                editor.owed.keys.get_or_insert_default().push(event.clone());
            });
        }
    }
    tx.wake_after(Duration::ZERO);
}

/// A finger on the text at `at`: typing begins there, with the letters that came before it.
pub(super) fn tapped(win: &mut Win, pane: PaneId, at: (LineNo, usize), tx: &mut Tx) {
    left_behind(win, pane);
    let of = shown(win, pane);
    edit::with(win, pane, |editor| {
        (editor.owed.of, editor.owed.at) = (of, Some(at));
        editor.owed.till = None;
    });
    begin(win, pane, tx);
}

/// Typing begins with what waits, at the place tapped, else where the caret was, else in the lines
/// in view. Before the host has said how the file stands it goes on waiting.
fn begin(win: &mut Win, pane: PaneId, tx: &mut Tx) {
    let owed = edit::with(win, pane, |editor| std::mem::take(&mut editor.owed));
    let owed = owed.unwrap_or_default();
    let at = owed.at.or_else(|| first(win, pane));
    if edit::begin(win, pane, at, tx) {
        if !owed.words.is_empty() {
            edit::insert(win, pane, &owed.words, tx);
        }
        let keys = Some(owed.keys.unwrap_or_default());
        edit::with(win, pane, |editor| {
            editor.owed = Owed {
                of: owed.of,
                keys,
                ..Owed::default()
            };
        });
        tx.wake_after(Duration::ZERO);
        return;
    }
    if !answered(win, pane) {
        edit::with(win, pane, |editor| {
            editor.owed = Owed { asks: true, ..owed }
        });
    }
}

/// The text of `pane` has the keyboard, and `event` came to it: what waits goes in first. True
/// when the key comes to it again, behind the ones it was behind.
pub(super) fn after(win: &mut Win, pane: PaneId, event: &KeyEvent, tx: &mut Tx) -> bool {
    let owed = edit::with(win, pane, |editor| std::mem::take(&mut editor.owed));
    let owed = owed.unwrap_or_default();
    if !owed.words.is_empty() {
        edit::insert(win, pane, &owed.words, tx);
    }
    let keys = owed.keys.filter(|keys| !keys.is_empty());
    let any = keys.is_some();
    let all = keys.into_iter().flatten().chain([event.clone()]);
    all.filter(|_| any).for_each(|key| tx.send_key(key));
    any
}

/// Goes on with what waits: the keys once the text has the keyboard, the letters no tap came for,
/// and the typing asked for before the host's answer.
pub(super) fn owed(win: &mut Win, pane: PaneId, tx: &mut Tx, now: Millis) -> bool {
    left_behind(win, pane);
    let answered = answered(win, pane);
    let typing = edit::has_keys(pane, tx);
    let next = edit::with(win, pane, |editor| {
        let owed = &mut editor.owed;
        if !owed.waits() || (owed.asks && !answered) {
            return None;
        }
        let till = *owed.till.get_or_insert(Millis(now.0.saturating_add(TAP.0)));
        let over = now >= till;
        // Typing over a text that is open already, a finger put the caret and brought the keyboard.
        if owed.asks || typing || over {
            let keys = owed.keys.take_if(|_| !owed.asks);
            if keys.is_some() {
                *owed = Owed::default();
            }
            return Some(keys);
        }
        tx.wake_after(Duration::from_millis(till.0.saturating_sub(now.0).min(16)));
        None
    });
    match next.flatten() {
        None => false,
        Some(Some(keys)) => {
            keys.into_iter().for_each(|key| tx.send_key(key));
            false
        }
        Some(None) => {
            begin(win, pane, tx);
            true
        }
    }
}

/// Letters typed over a file the pane no longer shows go into that file, never into the next.
fn left_behind(win: &mut Win, pane: PaneId) {
    let shows = shown(win, pane);
    let owed = edit::with(win, pane, |editor| {
        let other = editor.owed.waits() && editor.owed.of != shows;
        other.then(|| std::mem::take(&mut editor.owed))
    });
    let Some(owed) = owed.flatten().filter(|owed| !owed.words.is_empty()) else {
        return;
    };
    let Some((path, Some(id))) = owed.of else {
        return;
    };
    let at = (Some(id.thread.clone()), path);
    let text = win.hub.try_borrow().ok().and_then(|hub| {
        let draft = hub
            .model
            .wire
            .drafts
            .get(&id)
            .filter(|draft| draft.writable())?;
        Some((draft.text.clone(), place::first_of(&hub, pane, &at)))
    });
    if let Some((mut text, line)) = text {
        let at = edit::caret_left(win, pane, &id);
        let at = at.unwrap_or_else(|| edit::byte_at(&text, line, 0));
        if text.is_char_boundary(at) {
            text.insert_str(at, &owed.words);
            dispatch(win, Msg::Draft(DraftMsg::Act(id, DraftAct::Type(text))));
        }
    }
}
