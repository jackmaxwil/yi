//! A file's clashes in place of its text: both sides of each beside the other, what is saved
//! under them, and the keys that pick. A narrow pane shows one clash at a time.

use std::hash::Hash;

use rune::{Cursor, El, Key, KeyEvent, Tx, row, text};
use yd_core::ids::PaneId;
use yd_core::reduce::drafts::clashes::Side;
use yd_core::reduce::drafts::{Draft, DraftAct, SettleAct};
use yd_core::tokens::Tokens;
use yd_ui::code::doc::LineNo;
use yd_ui::code::edit;
use yd_ui::kit::button::{Button, WORDS, button};
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{META, colour};
use yd_ui::theme::scale::touch;
use yd_ui::win::{Hub, Win};

mod draw;

pub(super) use draw::view;

use super::bars::{bar, key_of};
use super::edit::{act, begin, draft_of, id_of, with};
use crate::chat::composer;

/// What a pane keeps of its clashes beside what the wire does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(super) struct Settling {
    /// The person types into the result, the whole file up as an editor.
    pub writing: bool,
    /// All are settled and the person goes over them again, one at a time.
    back: bool,
    /// Starting over waits for a second press.
    armed: bool,
}

/// A press took the keyboard with it, so the clashes ask for it back.
fn turn(win: &mut Win, pane: PaneId, change: SettleAct, tx: &mut Tx) {
    with(win, pane, |editor| editor.settle.armed = false);
    if change != SettleAct::Close {
        focus(pane, tx);
    }
    act(win, pane, DraftAct::Settle(change), tx);
}

/// Takes `side` for the clash shown; the person's own words are typed into the result.
fn pick(win: &mut Win, pane: PaneId, side: Side, tx: &mut Tx) {
    let own = side == Side::Own;
    let line = win.hub.try_borrow().ok().and_then(|hub| {
        let screen = draft_of(&hub, pane)?.settling()?.screen.as_ref()?;
        Some(screen.shown()?.lines.start)
    });
    turn(win, pane, SettleAct::Pick(side), tx);
    with(win, pane, |editor| editor.settle.back = false);
    if let Some(line) = line.filter(|_| own) {
        write(win, pane, line, tx);
    }
}

/// Settles the clash shown with no text at all.
fn neither(win: &mut Win, pane: PaneId, tx: &mut Tx) {
    turn(win, pane, SettleAct::Neither, tx);
    with(win, pane, |editor| editor.settle.back = false);
}

/// Puts the clash's texts in the thread's chat, unless words of the person's wait there.
fn ask(win: &mut Win, pane: PaneId, tx: &mut Tx) {
    let full = win.hub.try_borrow().ok().and_then(|hub| {
        let thread = id_of(&hub, pane)?.thread;
        Some(composer::holds(&hub, &thread))
    });
    let full = full.unwrap_or(false);
    turn(win, pane, SettleAct::Ask { full }, tx);
}

fn write(win: &mut Win, pane: PaneId, line: usize, tx: &mut Tx) {
    with(win, pane, |editor| editor.settle.writing = true);
    begin(win, pane, Some((LineNo::from_index(line), 0)), tx);
}

/// Back from the person's own words to the clashes; false when none were being typed.
pub(super) fn wrote(win: &mut Win, pane: PaneId, tx: &mut Tx) -> bool {
    let was = with(win, pane, |editor| {
        std::mem::take(&mut editor.settle.writing)
    });
    if was != Some(true) {
        return false;
    }
    turn(win, pane, SettleAct::Open, tx);
    true
}

pub(super) fn open(win: &mut Win, pane: PaneId, tx: &mut Tx) {
    super::past::leave(win, pane);
    with(win, pane, |editor| editor.settle = Settling::default());
    turn(win, pane, SettleAct::Open, tx);
}

fn close(win: &mut Win, pane: PaneId, tx: &mut Tx) {
    turn(win, pane, SettleAct::Close, tx);
    let reads = win.hub.try_borrow().ok();
    if reads.is_some_and(|hub| !touch(&hub.model.tokens)) {
        edit::focus(tx, &key_of(pane));
    }
}

fn focus(pane: PaneId, tx: &mut Tx) {
    tx.focus_when_shown(format!("{}.settle", key_of(pane)), false);
}

fn keys(win: &mut Win, pane: PaneId, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    if mods.cmd || mods.ctrl || mods.alt {
        return false;
    }
    match &event.key {
        Key::Escape => close(win, pane, tx),
        Key::Text(typed) => match typed.as_str() {
            "1" => pick(win, pane, Side::Yours, tx),
            "2" => pick(win, pane, Side::Theirs, tx),
            "3" => pick(win, pane, Side::Both, tx),
            "e" | "E" => pick(win, pane, Side::Own, tx),
            "4" => neither(win, pane, tx),
            "a" | "A" => ask(win, pane, tx),
            "n" => turn(win, pane, SettleAct::Step(1), tx),
            "N" => turn(win, pane, SettleAct::Step(-1), tx),
            _ => return false,
        },
        _ => return false,
    }
    true
}

/// Whether the clashes stand where the text does.
pub(super) fn shows(pane: &PaneCx<'_>) -> bool {
    over(pane.hub, pane.pane)
}

pub(super) fn over(hub: &Hub, pane: PaneId) -> bool {
    let writing = hub.panes.get::<super::edit::Editor>(Some(pane));
    let writing = writing.is_some_and(|editor| editor.settle.writing);
    let draft = draft_of(hub, pane);
    !writing && draft.is_some_and(|draft| draft.settling().is_some())
}

/// The right of the row over the clashes: how many are settled, Ask Yi and Save.
pub(super) fn standing_part(pane: &PaneCx<'_>, key: &str, draft: &Draft) -> Vec<El> {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let Some(screen) = draft.settling().and_then(|c| c.screen.as_ref()) else {
        return Vec::new();
    };
    let said = text(screen.standing())
        .key(format!("{key}.standing"))
        .font(META)
        .color(colour(tokens.faint));
    let mut part = vec![said];
    // Under an open timeline neither would be seen to do a thing.
    if !touch(tokens) && !super::past::shows(pane) {
        part.push(
            button(tokens, Button::Ghost, "Back to the text", Some("esc"))
                .key(format!("{key}.settle-close"))
                .on_press(move |win: &mut Win, tx: &mut Tx| close(win, id, tx)),
        );
        part.extend(
            (screen.whole().is_none() && screen.left() > 0).then(|| ask_yi(tokens, key, id)),
        );
    }
    if draft.merging().is_none() {
        part.push(save(tokens, key, id, screen.left() == 0));
    }
    part
}

fn save(tokens: &Tokens, key: &str, id: PaneId, ready: bool) -> El {
    let kind = if ready {
        Button::Primary
    } else {
        Button::Plain
    };
    let save = button(tokens, kind, "Save", (!touch(tokens)).then_some("⌘S"));
    let save = save.key(format!("{key}.save"));
    match ready {
        true => save.on_press(move |win: &mut Win, tx: &mut Tx| act(win, id, DraftAct::Save, tx)),
        false => save
            .opacity(0.4)
            .cursor(Cursor::Default)
            .help("Settle every clash first"),
    }
}

fn ask_yi(tokens: &Tokens, key: &str, id: PaneId) -> El {
    let kind = if touch(tokens) {
        Button::Ghost
    } else {
        Button::Plain
    };
    button(tokens, kind, "Ask Yi", None)
        .key(format!("{key}.ask-yi"))
        .on_press(move |win: &mut Win, tx: &mut Tx| ask(win, id, tx))
}

/// Over the text while the person types their own words for a clash.
pub(super) fn writing(pane: &PaneCx<'_>, key: &str) -> Option<El> {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let draft = draft_of(pane.hub, id)?;
    draft.settling().filter(|_| !shows(pane))?;
    let said = text("This is the result. What you type here is what gets saved.");
    let back = button(tokens, Button::Primary, "Back to the clashes", Some("esc"))
        .key(format!("{key}.settle-back"))
        .on_press(move |win: &mut Win, tx: &mut Tx| _ = wrote(win, id, tx));
    let said = said.font(WORDS).color(colour(tokens.fg)).wrap().min_w(0.0);
    let said = row().grow(1.0).min_w(220.0).child(said.shrink());
    Some(
        bar(tokens, format!("{key}.writing"))
            .child(said)
            .child(back),
    )
}
