//! Language help where the file is read and typed: what it is told, what a person asks of it, and
//! where an answer takes them. What it draws is in [`view`].

use std::time::Duration;

use rune::{Key, KeyEvent, TextEdit, Tx};
use yd_core::address::{thing::lines, uri::Address};
use yd_core::command::by_kind;
use yd_core::command::run::shown_path;
use yd_core::command::table::{Command, Route, Target};
use yd_core::command::tools::lsp;
use yd_core::ids::{CommandId, Millis, PaneId, WindowId};
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::reduce::drafts::DraftId;
use yd_core::reduce::langs::{Ask, Help, Item, LangAct, LangMsg, rows, word};
use yd_core::reduce::state::Link;
use yd_core::row::Value;
use yd_ui::code::edit::{focus, reveal_mark};
use yd_ui::code::pointer::{Delays, Effect, Hover, Input};
use yd_ui::grid_view::view::{focused, open_here};
use yd_ui::win::{Field, Hub, Win, dispatch, field};

use super::bars::key_of;
use super::edit::{
    NO_CARET, draft_of, held, id_of, panes, panes_in, put, read, text_of, typed, types_in,
};
use super::{find, refs};

mod change;
pub(super) mod scenes;
#[cfg(test)]
mod tests;
pub(super) mod view;

const fn command(
    id: CommandId,
    title: &'static str,
    key: Option<&'static str>,
    kinds: &'static [Kind],
) -> Command {
    Command {
        id,
        title,
        key,
        menu: Some("Edit"),
        kinds,
        route: Route::Model,
    }
}

/// What a person asks of the file they are in, from its menu, the command box or a key.
pub const COMMANDS: [Command; 9] = [
    command(lsp::COMPLETE, "Show Completions", Some("ctrl+space"), &[]),
    command(lsp::EXPLAIN, "Show What It Is", Some("ctrl+cmd+i"), &[]),
    command(lsp::DEFINITION, "Go to Definition", Some("ctrl+cmd+j"), &[]),
    command(lsp::RENAME, "Rename…", Some("ctrl+cmd+e"), &[]),
    command(lsp::QUICK_FIX, "Quick Fix…", Some("cmd+."), &[]),
    command(lsp::OUTLINE, "Outline of the File", Some("ctrl+6"), &[]),
    command(lsp::SYMBOLS, "Go to Symbol…", Some("cmd+shift+o"), &[]),
    command(lsp::FORMAT, "Format", Some("ctrl+alt+f"), &[]),
    command(lsp::PROBLEMS, "Problems in the File", None, &[]),
];

/// The rows the menu of the text typed into has besides Copy and Paste.
const MENU: [(CommandId, &str); 6] = [
    (lsp::EXPLAIN, "Show what it is"),
    (lsp::DEFINITION, "Go to definition"),
    (lsp::REFERENCES, "Find references"),
    (lsp::RENAME, "Rename…"),
    (lsp::QUICK_FIX, "Quick fix…"),
    (lsp::FORMAT, "Format"),
];

/// A field a person fills before the question goes out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fill {
    /// The new name of what is at this byte.
    Rename(usize),
    Symbols,
}

/// What a pane keeps of the help it shows.
#[derive(Default)]
pub(super) struct Shows {
    pub(super) fill: Option<Fill>,
    /// The row of the list that the keys are on.
    pub(super) at: usize,
    /// The list has been given the keyboard.
    listed: bool,
    /// The word under the pointer, by its first byte.
    hover: Hover<usize>,
    /// A card asked for by hand stays until the person goes on.
    card: Option<usize>,
    /// The byte a person was taken to.
    to: Option<usize>,
    /// The text has more than one caret, as of the last poll.
    many: bool,
    /// The file a person asked something about: a server that starts says so over it.
    pub(super) asked: Option<DraftId>,
    /// Where else the person typed when they asked, if anywhere.
    from: Option<Elsewhere>,
    /// The file it was about at the last poll.
    of: Option<DraftId>,
}

/// A field that is not the text and has the keyboard, or another pane that is in front; with how
/// much is typed there.
type Elsewhere = (Field, usize);

impl Shows {
    /// The byte whose card shows, when it has one.
    pub(super) fn card(&self) -> Option<usize> {
        self.card.or_else(|| self.hover.shown().copied())
    }
}

pub(super) const fn filled(pane: PaneId) -> Field {
    field(pane, "help")
}

fn with<R>(win: &Win, pane: PaneId, change: impl FnOnce(&mut Shows) -> R) -> Option<R> {
    let mut hub = win.hub.try_borrow_mut().ok()?;
    hub.panes.get_mut::<Shows>(Some(pane)).map(change)
}

/// The language help on the file `pane` shows.
pub fn help_of(hub: &Hub, pane: PaneId) -> Option<&Help> {
    hub.model.wire.langs.get(&id_of(hub, pane)?)
}

/// Tells language help what a person did in the file `pane` shows.
pub(super) fn tell(win: &mut Win, pane: PaneId, act: LangAct, tx: &mut Tx) {
    let id = win.hub.try_borrow().ok().and_then(|hub| id_of(&hub, pane));
    if let Some(id) = id {
        dispatch(win, Msg::Lang(LangMsg::Act(id, act)));
        tx.wake_after(Duration::ZERO);
        hand(win, pane, tx);
    }
}

/// Puts a text help made into the editor. Invariant: this comes before the next key, which would
/// else go into the old text and be lost with it.
pub(super) fn hand(win: &mut Win, pane: PaneId, tx: &mut Tx) -> bool {
    let put_in = win.hub.try_borrow_mut().ok().and_then(|mut hub| {
        let id = held(&hub, pane)?.draft.clone()?;
        hub.model.wire.lang_put(&id)
    });
    let Some(((text, caret), edit)) = put_in.zip(win.edits.get_mut(&text_of(pane))) else {
        return false;
    };
    put(edit, &text);
    edit.set_caret(caret);
    typed(win, pane, tx);
    true
}

fn elsewhere(win: &Win, pane: PaneId) -> Option<Elsewhere> {
    let hub = win.hub.try_borrow().ok()?;
    let front = focused(&hub, win.window).filter(|front| *front != pane);
    if let Some(front) = front {
        let there = win.edits.iter().filter(|((of, _), _)| *of == Some(front));
        return Some((
            field(front, ""),
            there.map(|(_, edit)| edit.text.len()).sum(),
        ));
    }
    let ours = [text_of(pane), filled(pane)];
    let mut others = win.edits.iter().filter(|(field, _)| !ours.contains(field));
    let (field, edit) = others.find(|(_, edit)| edit.focused)?;
    Some((*field, edit.text.len()))
}

/// Tells language help the text the pane shows, and the caret in it, where either moved.
pub(super) fn look(win: &mut Win, pane: PaneId, tx: &mut Tx) {
    look_at(win, pane, false, tx);
}

/// [`look`], where a person `asks` also of an editor whose menu has the keyboard: the caret its
/// press put down would else be told after the question, as a move away from it.
fn look_at(win: &mut Win, pane: PaneId, asks: bool, tx: &mut Tx) {
    let act = win.hub.try_borrow().ok().and_then(|hub| {
        if !matches!(hub.model.wire.link, Link::Up { .. }) {
            return None;
        }
        let help = help_of(&hub, pane);
        let told = help.map(|help| (help.text(), help.caret()));
        let edit = win.edits.get(&text_of(pane));
        let types = |edit: &&TextEdit| (edit.focused || asks) && held(&hub, pane).is_some();
        if let Some(edit) = edit.filter(types) {
            let now = (edit.text.as_str(), edit.focus);
            return (told != Some(now)).then(|| LangAct::Typed(edit.text.clone(), edit.focus));
        }
        let text = match draft_of(&hub, pane).filter(|draft| draft.ready()) {
            Some(draft) => draft.text.as_str(),
            None => {
                let row = read(&hub, shown_path(&hub.model, pane)?)?;
                // The server reads the whole file, so its places are not this part's.
                let cut = row.get("truncated") == Some(&Value::Flag(true));
                row.words("text").filter(|_| !cut)?
            }
        };
        (told.map(|(told, _)| told) != Some(text)).then(|| LangAct::Look(text.to_owned()))
    });
    if let Some(act) = act {
        // What hung from a word does not follow the caret away from it.
        with(win, pane, |shows| {
            (shows.card, shows.to) = (None, None);
            shows.hover = Hover::Idle;
        });
        tell(win, pane, act, tx);
        // Invariant: a completion replaces words at one caret, so none is offered at two.
        if many_carets(win, pane) {
            tell(win, pane, LangAct::Close, tx);
        }
    }
}

fn many_carets(win: &Win, pane: PaneId) -> bool {
    let edit = win.edits.get(&text_of(pane));
    edit.is_some_and(TextEdit::has_extra_carets)
}

/// Takes what help has for the pane: a text it made, a place to go to, a list to pick from.
/// Called from the window's poll; true when what shows changed.
pub(super) fn follow(win: &mut Win, pane: PaneId, tx: &mut Tx) -> bool {
    let rested = rest(win, pane, tx);
    let many = many_carets(win, pane);
    with(win, pane, |shows| shows.many = many);
    if hand(win, pane, tx) {
        return true;
    }
    look(win, pane, tx);
    let now = elsewhere(win, pane);
    let id = win.hub.try_borrow().ok().and_then(|hub| id_of(&hub, pane));
    let away = with(win, pane, |shows| {
        let came = std::mem::replace(&mut shows.of, id.clone()) != id;
        came || (now.is_some() && now != shows.from)
    });
    let away = away == Some(true);
    let found = win.hub.try_borrow().ok().and_then(|hub| {
        let help = help_of(&hub, pane)?;
        if help.change().is_some() {
            return Some((None, None));
        }
        let found = help.finding()?;
        let one = match (&found.ask, found.items.as_slice()) {
            (Ask::Definition, [one]) => Some(one.clone()),
            _ => None,
        };
        Some((one, Some(found.ask.clone())))
    });
    let listed = with(win, pane, |shows| {
        std::mem::replace(&mut shows.listed, found.is_some())
    });
    match found {
        // They type somewhere else by now: nothing opens, and no caret moves.
        Some((_, Some(ask))) if away && listed == Some(false) && opens(&ask) => {
            tell(win, pane, LangAct::Close, tx);
            true
        }
        Some((Some(place), _)) => {
            tell(win, pane, LangAct::Close, tx);
            go(win, pane, &place, tx);
            true
        }
        Some((None, ask)) if listed == Some(false) => {
            with(win, pane, |shows| shows.at = 0);
            // The field above it keeps the keyboard, and hands the list its arrows.
            if !away && !matches!(ask, Some(Ask::Symbols(_))) {
                tx.focus_when_shown(view::list_key(&key_of(pane)), false);
            }
            true
        }
        _ => rested,
    }
}

/// Whether the answer to `ask` is of no use to one who went on: a change they asked for still is.
const fn opens(ask: &Ask) -> bool {
    matches!(
        ask,
        Ask::Definition | Ask::References | Ask::Outline | Ask::Fixes
    )
}

/// Steps the pointer's rest on a word; true when a card starts or ends.
fn rest(win: &mut Win, pane: PaneId, tx: &mut Tx) -> bool {
    let effects = with(win, pane, |shows| {
        shows.hover.step(Input::Tick, tx.clock(), Delays::DEFAULT)
    });
    let mut changed = false;
    for effect in effects.into_iter().flatten() {
        match effect {
            Effect::WakeAt(due) => tx.wake_at(due),
            Effect::Leave(_) => changed = true,
            Effect::Enter(at) => {
                changed = true;
                with(win, pane, |shows| shows.card = None);
                tell(win, pane, LangAct::Ask(Ask::Point, at), tx);
            }
        }
    }
    changed
}

/// The pointer is over this byte of the text typed into, or over none.
pub(super) fn point(win: &mut Win, pane: PaneId, at: Option<usize>, tx: &mut Tx) {
    let edit = win.edits.get(&text_of(pane));
    let over = at.zip(edit).map(|(at, edit)| word(&edit.text, at));
    let over = over.filter(|word| !word.is_empty()).map(|word| word.start);
    hold(win, pane, over, tx);
}

/// The pointer is on the word at `over`, or on the card that hangs from it.
fn hold(win: &mut Win, pane: PaneId, over: Option<usize>, tx: &mut Tx) {
    let effects = with(win, pane, |shows| {
        shows
            .hover
            .step(Input::Over(over), tx.clock(), Delays::DEFAULT)
    });
    for effect in effects.into_iter().flatten() {
        // Only the poll steps the clock, so a pointer that moves never runs the whole view.
        if let Effect::WakeAt(due) = effect {
            tx.wake_at(due);
        }
    }
}

/// A press with ⌘ held on a name goes to where it is defined.
pub(super) fn press(win: &mut Win, pane: PaneId, at: usize, tx: &mut Tx) -> bool {
    ask(win, pane, lsp::DEFINITION, at..at, tx)
}

pub(super) fn menu(win: &Win, pane: PaneId) -> Vec<(&'static str, &'static str)> {
    let hub = win.hub.try_borrow().ok();
    let ready = hub.is_some_and(|hub| help_of(&hub, pane).is_some_and(Help::ready));
    let rows = MENU.into_iter().filter(|_| ready);
    rows.map(|(command, words)| (command.0, words)).collect()
}

pub(super) fn pick(win: &mut Win, pane: PaneId, id: &str, at: usize, tx: &mut Tx) {
    let Some((command, _)) = MENU.iter().find(|(command, _)| command.0 == id) else {
        return;
    };
    let edit = win.edits.get(&text_of(pane));
    let picked = edit.map(|edit| edit.anchor.min(edit.focus)..edit.anchor.max(edit.focus));
    let on = picked.filter(|on| *command == lsp::FORMAT && !on.is_empty());
    ask(win, pane, *command, on.unwrap_or(at..at), tx);
}

/// Carries `command` out on the bytes `on` of the file `pane` shows; false when there is no help
/// for it, or it is none of ours.
fn ask(
    win: &mut Win,
    pane: PaneId,
    command: CommandId,
    on: std::ops::Range<usize>,
    tx: &mut Tx,
) -> bool {
    look_at(win, pane, true, tx);
    let hub = win.hub.try_borrow().ok();
    let named = hub.as_ref().and_then(|hub| {
        let help = help_of(hub, pane)?;
        let at = word(help.text(), on.start);
        let shut = hub.model.wire.lang_shut(&id_of(hub, pane)?).is_some();
        Some((at.start, help.text().get(at)?.to_owned(), shut))
    });
    drop(hub);
    let file = win.hub.try_borrow().ok().and_then(|hub| id_of(&hub, pane));
    with(win, pane, |shows| shows.asked = file);
    let refused = command == lsp::COMPLETE && many_carets(win, pane);
    let Some((at, name, shut)) = named.filter(|_| !refused) else {
        return false;
    };
    let does = match command {
        lsp::COMPLETE => Ask::Complete(None),
        lsp::EXPLAIN => Ask::Hover,
        lsp::DEFINITION => Ask::Definition,
        lsp::REFERENCES | by_kind::REFERENCES => Ask::References,
        lsp::QUICK_FIX => Ask::Fixes,
        lsp::OUTLINE => Ask::Outline,
        lsp::PROBLEMS => Ask::Problems,
        lsp::FORMAT => Ask::Format((!on.is_empty()).then_some(on.end)),
        // Asked with the name it has, it says why there is no field for a new one.
        lsp::RENAME if shut => Ask::Rename(name),
        lsp::RENAME if name.is_empty() => {
            with(win, pane, |shows| (shows.fill, shows.card) = (None, None));
            tell(win, pane, LangAct::Renames(at), tx);
            return true;
        }
        lsp::RENAME | lsp::SYMBOLS => {
            let (fill, words) = match command {
                lsp::RENAME => (Fill::Rename(at), name),
                _ => (Fill::Symbols, String::new()),
            };
            let mut edit = TextEdit::new(&words);
            edit.set_selection(0, words.len());
            win.edits.insert(filled(pane), edit);
            with(win, pane, |shows| shows.fill = Some(fill));
            tell(win, pane, LangAct::Close, tx);
            if command == lsp::RENAME {
                tell(win, pane, LangAct::Renames(at), tx);
            }
            tx.focus_when_shown(view::field_key(&key_of(pane)), false);
            return true;
        }
        _ => return false,
    };
    let at = match does {
        // A completion is about the caret, a fix about all that is picked.
        Ask::Complete(_) | Ask::Fixes | Ask::Format(_) => on.start,
        _ => at,
    };
    let from = elsewhere(win, pane);
    with(win, pane, |shows| {
        (shows.fill, shows.from) = (None, from);
        shows.card = (does == Ask::Hover).then_some(at);
    });
    tell(win, pane, LangAct::Ask(does, at), tx);
    true
}

/// What a person asked from a menu, the command box or a key, about the file they are in.
pub fn carry(win: &mut Win, tx: &mut Tx, command: CommandId, target: &Target) -> bool {
    let ours = asks(command);
    let refers = matches!(command, lsp::REFERENCES | by_kind::REFERENCES);
    let Some(pane) = panes(win).first().copied().filter(|_| ours || refers) else {
        return false;
    };
    let aim = win.hub.try_borrow().ok().and_then(|hub| {
        let help = help_of(&hub, pane)?;
        let edit = win.edits.get(&text_of(pane));
        let edit = edit.filter(|_| held(&hub, pane).is_some());
        match (target, edit) {
            (Target::Thing(lines), _) if lines.kind() == Kind::Lines => {
                aimed(&hub, pane, help, lines)
            }
            (_, Some(edit)) => Some(edit.anchor.min(edit.focus)..edit.anchor.max(edit.focus)),
            _ => Some(0..0),
        }
        // Where the file is only read, its references open under their own line.
        .filter(|_| ours || edit.is_some())
    });
    aim.is_some_and(|on| ask(win, pane, command, on, tx))
}

/// Whether `command` is one of [`COMMANDS`].
pub(crate) fn asks(command: CommandId) -> bool {
    COMMANDS.iter().any(|ours| ours.id == command)
}

/// Why one of [`COMMANDS`] has nothing to act on in `window`. What a server lacks or a file
/// refuses is said in the pane once it is asked.
pub(crate) fn why(
    hub: &Hub,
    window: WindowId,
    command: CommandId,
    target: &Target,
) -> Option<&'static str> {
    let pane = panes_in(hub, window).first().copied();
    let Some(pane) = pane.filter(|pane| shown_path(&hub.model, *pane).is_some()) else {
        return Some("No file is open");
    };
    if help_of(hub, pane).is_none() {
        return Some("No language help here");
    }
    let named = [lsp::EXPLAIN, lsp::DEFINITION, lsp::RENAME].contains(&command);
    if let Target::Thing(lines) = target {
        if hub.model.wire.langs.id_of(lines.id()) != id_of(hub, pane) {
            return Some("Open the file first");
        }
        let on = refs::pressed(hub, pane).filter(|(at, _)| Some(*at) == refs::line_of(lines));
        return (named && on.is_none()).then_some(refs::NO_NAME);
    }
    let typed = types_in(hub, window, pane);
    let place = named || [lsp::COMPLETE, lsp::QUICK_FIX].contains(&command);
    let many = hub.panes.get::<Shows>(Some(pane));
    match command {
        _ if place && !typed => Some(NO_CARET),
        lsp::COMPLETE if many.is_some_and(|shows| shows.many) => {
            Some("There is more than one caret")
        }
        _ => None,
    }
}

/// The bytes of the lines `address` names: the name right-clicked there, else all of them.
fn aimed(
    hub: &Hub,
    pane: PaneId,
    help: &Help,
    address: &Address,
) -> Option<std::ops::Range<usize>> {
    let (first, last) = lines(address.part_text()?)?;
    let start = help.byte(first, 1);
    if first != last {
        return Some(start..help.byte(last.saturating_add(1), 1));
    }
    let pressed = refs::pressed(hub, pane).filter(|(line, _)| line.get() == first);
    let col = pressed.and_then(|(_, cols)| usize::try_from(cols.start()).ok());
    let at = start.saturating_add(col.unwrap_or(0));
    Some(at..at)
}

/// Takes the person to where `item` is: in the file they type into, or in the viewer.
pub(super) fn go(win: &mut Win, pane: PaneId, item: &Item, tx: &mut Tx) {
    let Some(at) = item.at else {
        return;
    };
    let here = win.hub.try_borrow().ok().and_then(|hub| {
        let help = help_of(&hub, pane).filter(|help| help.path() == item.path)?;
        held(&hub, pane)?;
        Some(help.byte(at.line, at.col))
    });
    if let Some((byte, edit)) = here.zip(win.edits.get_mut(&text_of(pane))) {
        edit.set_caret(byte);
        look(win, pane, tx);
        with(win, pane, |shows| shows.to = Some(byte));
        reveal_mark(tx, &key_of(pane));
        focus(tx, &key_of(pane));
        return;
    }
    if let Ok(file) = Address::new(Kind::Lines, &item.path) {
        open_here(win, tx, file.part(format!("L{}", at.line)));
    }
}

/// Closes what help shows in the pane; false when nothing was open.
pub(super) fn close(win: &mut Win, pane: PaneId, tx: &mut Tx) -> bool {
    let shut = with(win, pane, |shows| {
        let card = shows.card.take().is_some() || shows.hover.shown().is_some();
        shows.hover = Hover::Idle;
        shows.fill.take().is_some() || card
    });
    let shut = shut == Some(true);
    let hub = win.hub.try_borrow().ok();
    let open = hub.as_ref().and_then(|hub| help_of(hub, pane));
    let open = open.is_some_and(|help| {
        help.offer().is_some()
            || help.finding().is_some()
            || help.change().is_some()
            || help.signature().is_some()
            || help.awaited()
    });
    drop(hub);
    // What was still asked for the field must not open once it is gone.
    if open || shut {
        tell(win, pane, LangAct::Close, tx);
    }
    open || shut
}

/// The keys help takes before the editor does. Invariant: Enter and Tab are the editor's until a
/// completion was chosen.
pub(super) fn keys(win: &mut Win, pane: PaneId, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Escape {
        return close(win, pane, tx);
    }
    let mods = event.mods;
    if mods.cmd || mods.ctrl || mods.alt || mods.shift {
        return false;
    }
    look(win, pane, tx);
    let hub = win.hub.try_borrow().ok();
    let offer = hub.as_ref().and_then(|hub| help_of(hub, pane)?.offer());
    let Some(chosen) = offer.map(|offer| offer.chosen.is_some()) else {
        return false;
    };
    drop(hub);
    let act = match event.key {
        Key::Down => LangAct::Choose { back: false },
        Key::Up => LangAct::Choose { back: true },
        Key::Enter | Key::Tab if chosen => LangAct::Take(None),
        _ => return false,
    };
    tell(win, pane, act, tx);
    let hub = win.hub.try_borrow().ok();
    let offer = hub.as_ref().and_then(|hub| help_of(hub, pane)?.offer());
    if let Some(row) = offer.and_then(|offer| offer.chosen) {
        view::reveal(tx, &key_of(pane), row);
    }
    true
}

/// The keys of the list help found, in its own hands or its field's.
pub(super) fn list_keys(win: &mut Win, pane: PaneId, event: &KeyEvent, tx: &mut Tx) -> bool {
    let hub = win.hub.try_borrow().ok();
    let help = hub.as_ref().and_then(|hub| help_of(hub, pane));
    let change = help
        .and_then(Help::change)
        .map(|change| rows(change).count());
    let found = help.and_then(Help::finding);
    let found = found.map_or(0, |found| found.items.len().min(view::MOST));
    let last = change.unwrap_or(found).checked_sub(1);
    drop(hub);
    let at = with(win, pane, |shows| shows.at).unwrap_or_default();
    let to = match &event.key {
        Key::Escape => {
            close(win, pane, tx);
            focus(tx, &key_of(pane));
            return true;
        }
        Key::Enter if change.is_some() => {
            // The Enter that chose the fix may still be down as the files it reaches are shown.
            if !tx.key_repeat() {
                tell(win, pane, LangAct::Make { back: false }, tx);
            }
            return true;
        }
        Key::Text(typed) if typed == " " && change.is_some() => {
            tell(win, pane, LangAct::Tick(at), tx);
            return true;
        }
        Key::Enter if last.is_some() => {
            take(win, pane, at, tx);
            return true;
        }
        Key::Down => at.saturating_add(1),
        Key::Up => at.saturating_sub(1),
        _ => return false,
    };
    let to = to.min(last.unwrap_or_default());
    with(win, pane, |shows| shows.at = to);
    view::reveal(tx, &key_of(pane), to);
    true
}

/// Takes row `row` of the list: goes to its place, or makes its fix.
pub(super) fn take(win: &mut Win, pane: PaneId, row: usize, tx: &mut Tx) {
    let item = win.hub.try_borrow().ok().and_then(|hub| {
        let found = help_of(&hub, pane)?.finding()?;
        let fixes = found.ask == Ask::Fixes;
        Some((fixes, found.items.get(row)?.clone()))
    });
    match item {
        Some((true, _)) => {
            tell(win, pane, LangAct::Pick(row), tx);
            focus(tx, &key_of(pane));
            // The files it reaches are a list of their own, which takes the keyboard.
            with(win, pane, |shows| shows.listed = false);
        }
        Some((false, place)) => {
            close(win, pane, tx);
            go(win, pane, &place, tx);
        }
        None => {}
    }
}

/// Puts in the completion `word` that was pressed on row `row`. Invariant: letters still being
/// composed are typed first, so the word replaces them; the list may be in another order then.
pub(super) fn take_row(win: &mut Win, pane: PaneId, (row, word): (usize, &str), tx: &mut Tx) {
    let edit = win.edits.get_mut(&text_of(pane));
    if edit.is_some_and(TextEdit::finish_composition) {
        typed(win, pane, tx);
        look(win, pane, tx);
    }
    let row = win.hub.try_borrow().ok().and_then(|hub| {
        let rows: Vec<_> = help_of(&hub, pane)?.offer()?.rows().collect();
        let is = |row: &usize| rows.get(*row).is_some_and(|item| item.text == word);
        Some(row).filter(is).or_else(|| (0..rows.len()).find(is))
    });
    if row.is_some() {
        tell(win, pane, LangAct::Take(row), tx);
    }
}

/// Asks what the open field says.
pub(super) fn fill(win: &mut Win, pane: PaneId, tx: &mut Tx) {
    // Another chat or file may have come since the field was drawn.
    if find::leave(win, pane) {
        return;
    }
    let words = win
        .edits
        .get(&filled(pane))
        .map(|edit| edit.text.trim().to_owned());
    let fill = with(win, pane, |shows| shows.fill).flatten();
    match (fill, words) {
        (Some(Fill::Rename(at)), Some(name)) if !name.is_empty() => {
            with(win, pane, |shows| shows.fill = None);
            tell(win, pane, LangAct::Ask(Ask::Rename(name), at), tx);
            focus(tx, &key_of(pane));
        }
        (Some(Fill::Symbols), Some(words)) => {
            with(win, pane, |shows| shows.at = 0);
            tell(win, pane, LangAct::Ask(Ask::Symbols(words), 0), tx);
        }
        _ => {}
    }
}

/// Sends what language help has to ask by `now`; true when it did.
pub(super) fn send(win: &mut Win, tx: &mut Tx, now: Millis) -> bool {
    let due = win.hub.try_borrow_mut().ok().and_then(|mut hub| {
        hub.model.wire.langs.now = now;
        hub.model.wire.langs_due(now)
    });
    match due {
        Some(Millis(0)) => {
            dispatch(win, Msg::Lang(LangMsg::Now(now)));
            true
        }
        Some(wait) => {
            tx.wake_after(Duration::from_millis(wait.0));
            false
        }
        None => false,
    }
}
