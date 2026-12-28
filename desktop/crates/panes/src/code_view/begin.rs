//! How typing begins in a file that is read: where a finger lands, or with a letter from a keyboard
//! nothing else listens to. What is typed too early to go into the text waits here for its place.

use std::time::Duration;

use rune::{Key, KeyEvent, Mods, Picked, Tx};
use yd_core::command::run::shown_path;
use yd_core::ids::{Millis, PaneId};
use yd_core::msg::Msg;
use yd_core::reduce::drafts::{Draft, DraftAct, DraftId, DraftMsg};
use yd_ui::chrome::tabs;
use yd_ui::code::doc::LineNo;
use yd_ui::grid_view::view::{self, narrow};
use yd_ui::menu;
use yd_ui::pane::SCENE_PANE;
use yd_ui::theme::scale::touch;
use yd_ui::win::{Win, dispatch};

use super::bars::key_of;
use super::edit::{self, Editor, draft_of, id_of};
use super::pane::{self, first};
use super::place;
use crate::compact;

/// Incident: a key that overtook the tap it came with was typed at the file's first letter. So
/// letters wait this long for a tap to say where they go.
const TAP: Millis = Millis(250);

/// How long a host that is there may take to open a file before the pane says that it waits.
const SLOW: Millis = Millis(1_000);

/// What a person did over a file that is only read so far.
#[derive(Debug, Default)]
pub(super) struct Owed {
    /// The file it was done over: its path, and its draft where it has one.
    of: Option<(String, Option<DraftId>)>,
    at: Option<(LineNo, usize)>,
    words: String,
    /// A finger asked to type, or its wait is over: only the host's answer is still to come.
    asks: bool,
    /// That answer has been a while.
    late: bool,
    /// Keys after the first letters, until the text has the keyboard to take them.
    keys: Option<Vec<KeyEvent>>,
    till: Option<Millis>,
}

impl Owed {
    fn waits(&self) -> bool {
        self.asks || self.keys.is_some() || !self.words.is_empty()
    }

    /// What holds up a file somebody typed at, to say in its bar: `up` is whether the host is there.
    pub(super) fn unopened(&self, up: bool) -> Option<&'static str> {
        match (self.asks, up) {
            (true, false) => Some("Not open yet: no connection"),
            (true, true) if self.late => Some("Not open yet: waiting for an answer"),
            _ => None,
        }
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

/// Whether the window is one for fingers, where a press may be a scroll.
fn by_finger(win: &Win) -> bool {
    let hub = win.hub.try_borrow();
    hub.is_ok_and(|hub| touch(&hub.model.tokens))
}

/// The pane a letter with no field to go to is for: where the person's last press or step was. The
/// keyboard gone elsewhere is such a step too, so a window's `poll` asks each frame.
pub(super) fn went(win: &mut Win, tx: &mut Tx) -> Option<PaneId> {
    // A button of the phone's own rows is over or under the panel, and in no other.
    let holds = tx.focused().filter(|_| !compact::pressed(tx));
    let holds = holds.map(str::to_owned);
    let here = holds.as_deref().and_then(|holds| {
        let hub = win.hub.try_borrow().ok()?;
        let has = |pane: &PaneId| {
            let key = key_of(*pane);
            // The tab of the file on show, not one that only waits beside it.
            let tab = pane::front_tab(&hub, *pane).map(|tab| tabs::key_in(&key, tab));
            tx.focus_within(&key) || tab.is_some_and(|tab| tab == holds)
        };
        edit::panes(win).into_iter().find(has)
    });
    // An open menu is of what it was opened from.
    let moved = view::moved(win, holds.as_deref());
    if holds.is_some() && !menu::open(win) {
        if moved {
            view::goes(win, here);
        } else if here.is_some() && view::went(win) != here && !by_finger(win) {
            // Incident: a press in the chat took no keyboard, so letters went on into the file.
            tx.blur();
            return None;
        }
    }
    let panes = edit::panes(win);
    match holds {
        Some(_) => here,
        None if panes == [SCENE_PANE] => Some(SCENE_PANE),
        None => view::went(win).filter(|pane| panes.contains(pane)),
    }
}

/// Whether `event` is a file's, behind its first letters or a Return it has no use for: a window's
/// key hook asks it first. Incident: Return is the window's Allow too, and allowed a command.
pub fn follows(win: &mut Win, event: &KeyEvent, tx: &mut Tx) -> bool {
    let waits = |pane| edit::with(win, pane, |editor| editor.owed.waits()) == Some(true);
    let behind = edit::panes(win).into_iter().any(waits);
    let plain = !event.mods.cmd && !event.mods.ctrl && !menu::open(win);
    let taken = plain && behind && types(win, event, tx);
    taken || (plain && event.key == Key::Enter && refused(win, tx))
}

/// Whether a Return is for the file the person is in, which takes none: it refused what was typed,
/// or it fills a narrow window, with nothing beside it that a Return could be for.
fn refused(win: &mut Win, tx: &mut Tx) -> bool {
    let Some(pane) = went(win, tx) else {
        return false;
    };
    let Ok(hub) = win.hub.try_borrow() else {
        return false;
    };
    let narrow = narrow::of(&hub, win.window).is_some();
    let only = {
        let asked = hub
            .panes
            .get::<Editor>(Some(pane))
            .is_some_and(|editor| editor.asked);
        asked && !draft_of(&hub, pane).is_some_and(Draft::writable)
    };
    only || narrow
}

/// A key pressed while a file is read and nothing else has the keyboard, as one attached to an iPad
/// sends it: a letter begins typing. A window's key hook asks it last.
pub fn types(win: &mut Win, event: &KeyEvent, tx: &mut Tx) -> bool {
    let pane = went(win, tx).and_then(|pane| {
        let hub = win.hub.try_borrow().ok()?;
        let read = edit::covering(&hub, pane).is_none();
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
    if menu::open(win) {
        return true;
    }
    // Whatever stands over the text is what the person looks at.
    let event = event.clone();
    let free = move |win: &mut Win, over: Vec<Picked>, tx: &mut Tx| {
        if view::on_top(&over, &format!("{}.code", key_of(pane))) {
            tx.blur();
            took(win, pane, &event, tx);
        }
    };
    tx.elements_at(x, y, free);
    true
}

/// A paste no field took is a terminal's, or begins typing in a file as a letter does. It is a
/// window's paste hook.
pub fn pasted(win: &mut Win, words: &str, tx: &mut Tx) {
    yd_ui::term::view::paste(win, words, tx);
    // Incident: a paste from a Windows page left its line ends among the file's. A text holds `\n`,
    // whatever its file ends lines with, and an open one drops them by itself.
    let (key, mods) = (Key::Text(words.replace("\r\n", "\n")), Mods::default());
    types(win, &KeyEvent { key, mods }, tx);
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
    menu::shut(win);
    left_behind(win, pane);
    let of = shown(win, pane);
    edit::with(win, pane, |editor| {
        (editor.owed.of, editor.owed.at) = (of, Some(at));
        editor.owed.till.take_if(|_| !editor.owed.asks);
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
        // A field that kept the keyboard would look as if the person had gone back to it.
        tx.blur();
        // The wait for the host goes on from the first ask; a tap's wait is another.
        let till = owed.till.filter(|_| owed.asks);
        let owed = Owed {
            asks: true,
            till,
            ..owed
        };
        edit::with(win, pane, |editor| editor.owed = owed);
    }
}

/// The text of `pane` has the keyboard, and `event` came to it: what waits goes in first. True
/// when the key comes to it again, behind the ones it was behind, or is an open menu's.
pub(super) fn after(win: &mut Win, pane: PaneId, event: &KeyEvent, tx: &mut Tx) -> bool {
    if menu::open(win) && !event.mods.cmd && !event.mods.ctrl {
        if event.key == Key::Escape {
            menu::shut(win);
        }
        return true;
    }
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
    let elsewhere = !typing && tx.focused().is_some();
    let mut turned = false;
    let next = edit::with(win, pane, |editor| {
        let owed = &mut editor.owed;
        // The person went to type in another field, and the answer must not take them out of it.
        if owed.asks && elsewhere {
            *owed = Owed::default();
        }
        if !owed.waits() {
            return None;
        }
        if owed.asks && !answered {
            let till = *owed
                .till
                .get_or_insert(Millis(now.0.saturating_add(SLOW.0)));
            turned = !owed.late && now >= till;
            owed.late |= turned;
            if !owed.late {
                tx.wake_after(Duration::from_millis(till.0.saturating_sub(now.0)));
            }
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
        None => turned,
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
