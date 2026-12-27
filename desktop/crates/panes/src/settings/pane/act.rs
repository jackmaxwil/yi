//! What a hand does to the pane: a change to a setting, the group and tab in front, and the
//! row being typed into.

use rune::{Key, KeyEvent, TextEdit, Tx};
use yd_core::command::table::{Route, Run};
use yd_core::ids::{PaneId, SettingKey, TabId};
use yd_core::model::Model;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::state::{Link, Wire};
use yd_core::reduce::step::commands::SETTINGS_READ;
use yd_core::settings::schema::{Control, Setting, SettingValue};
use yd_core::settings::store::value::{listed, shown, texts, typed};
use yd_core::settings::store::{self, SettingsMsg};
use yd_core::wire::frame::Refusal;
use yd_core::wire::request::RequestId;
use yd_ui::grid_view::picker::SHOW_SETTINGS;
use yd_ui::menu::command_box;
use yd_ui::win::{Win, dispatch, field as field_of};

use crate::settings::text;

use super::state::{Part, State, Tab, Words};
use super::{bind, file};

/// The pane's state, made on first use.
pub fn with_state(win: &Win, pane: PaneId, change: impl FnOnce(&mut State)) {
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(state) = hub.panes.get_mut::<State>(Some(pane))
    {
        change(state);
    }
}

/// One of the pane's text fields as the window holds it.
pub fn field(win: &mut Win, pane: PaneId, part: Part) -> &mut TextEdit {
    win.edits.entry(field_of(pane, part.name())).or_default()
}

/// What `part` holds when the window's field does not have the keyboard.
fn kept(win: &Win, pane: PaneId, part: Part) -> Option<String> {
    let hub = win.hub.try_borrow().ok()?;
    let state = hub.panes.get::<State>(Some(pane));
    match part {
        Part::Search => Some(state.map(|state| state.search.clone()).unwrap_or_default()),
        Part::Text => Some(text::shown(&hub.model, state)),
        Part::Row | Part::Add => None,
    }
}

/// The field a handler edits: the window's own, made to hold what the pane keeps unless it
/// has the keyboard.
pub fn edit(win: &mut Win, pane: PaneId, part: Part) -> &mut TextEdit {
    let words = kept(win, pane, part);
    let own = field(win, pane, part);
    if let Some(words) = words.filter(|words| !own.focused && own.text != *words) {
        *own = TextEdit::new(words);
    }
    own
}

/// Sets `key` (`None` puts the default back) from a control: the text view is written again
/// from the model.
pub fn set(win: &mut Win, pane: PaneId, key: &SettingKey, value: Option<SettingValue>) {
    with_state(win, pane, |state| {
        state.draft = None;
        state.heard = None;
    });
    apply(win, pane, key, value);
}

/// Sets `key` from a line of the text view, which keeps the text as it was typed.
pub fn set_from_text(win: &mut Win, pane: PaneId, key: &SettingKey, value: SettingValue) {
    apply(win, pane, key, Some(value));
}

/// Sets `key`, keeps it in the app's file when it is the app's own, and has the state it
/// shows follow it. Gives what went wrong with the file, if anything.
pub fn put(win: &mut Win, key: &SettingKey, value: Option<SettingValue>) -> Option<String> {
    dispatch(win, Msg::Settings(SettingsMsg::Set(key.clone(), value)));
    let failed = win
        .hub
        .try_borrow_mut()
        .ok()
        .and_then(|mut hub| file::keep(&mut hub, key).err());
    bind::apply(win, key.as_str());
    failed.map(|why| format!("{key} was not saved: {why}", key = key.as_str()))
}

fn apply(win: &mut Win, pane: PaneId, key: &SettingKey, value: Option<SettingValue>) {
    let problem = put(win, key, value);
    with_state(win, pane, |state| state.problem = problem);
}

fn clear_search(win: &mut Win, pane: PaneId) {
    field(win, pane, Part::Search).clear();
    with_state(win, pane, |state| state.search.clear());
}

/// The search words typed so far, kept with the pane.
pub fn searched(win: &mut Win, pane: PaneId) {
    let words = field(win, pane, Part::Search).text.clone();
    with_state(win, pane, |state| state.search = words);
}

/// Escape empties the box; the key is taken only then.
pub fn search_key(win: &mut Win, pane: PaneId, event: &KeyEvent) -> bool {
    let leave = event.key == Key::Escape && !field(win, pane, Part::Search).text.is_empty();
    if leave {
        clear_search(win, pane);
    }
    leave
}

/// Leaves what is in front: a question asked there, what was said there and a key pasted there
/// are gone with it. Words typed for a list or a table stay.
fn leave(win: &mut Win, pane: PaneId, to: impl FnOnce(&mut State)) {
    clear_search(win, pane);
    field(win, pane, Part::Add).clear();
    with_state(win, pane, |state| {
        (state.confirm, state.problem) = (None, None);
        to(state);
    });
    let refused = win.hub.try_borrow().ok();
    let refused = refused.is_some_and(|hub| hub.model.wire.settings_refused.is_some());
    // Why Yi refused the last change goes with the next ask.
    if refused {
        dispatch(win, Msg::Command(Route::Wire, Run::new(SETTINGS_READ)));
    }
}

pub fn group(win: &mut Win, pane: PaneId, name: &str) {
    leave(win, pane, |state| {
        state.group = Some(name.to_owned());
        state.tab = Tab::Group;
    });
}

pub fn tab(win: &mut Win, pane: PaneId, which: TabId) {
    if let Some(tab) = Tab::of(which) {
        leave(win, pane, |state| state.tab = tab);
    }
}

/// Back to the list of groups, where the pane is one column.
pub fn groups(win: &mut Win, pane: PaneId) {
    leave(win, pane, |state| {
        (state.group, state.tab) = (None, Tab::Group);
    });
}

/// Settings with `tab` in front, in the window Settings opens in.
pub fn show(win: &mut Win, tx: &mut Tx, tab: Tab) {
    command_box::run(win, tx, Run::new(SHOW_SETTINGS));
    let pane = win.hub.try_borrow().ok().and_then(|hub| {
        let mut panes = hub.model.grid.panes.iter();
        let pane = panes.find(|pane| pane.kind == PaneKind::Settings);
        pane.map(|pane| pane.id)
    });
    if let Some(pane) = pane {
        self::tab(win, pane, tab.id());
    }
}

/// Puts the default back on every setting in `keys` that differs from it.
pub fn reset(win: &mut Win, pane: PaneId, keys: Vec<SettingKey>) {
    keys.iter().for_each(|key| set(win, pane, key, None));
}

/// The press on "Reset these" waiting for its second.
pub const RESET: &str = "reset";

/// [`reset`] once the button was pressed twice: it takes back everything listed.
pub fn reset_these(win: &mut Win, pane: PaneId, keys: Vec<SettingKey>) {
    let sure = win.hub.try_borrow().ok().is_some_and(|hub| {
        let state = hub.panes.get::<State>(Some(pane));
        state.is_some_and(|state| state.confirm.as_deref() == Some(RESET))
    });
    with_state(win, pane, |state| {
        state.confirm = (!sure).then(|| RESET.to_owned());
    });
    if sure {
        reset(win, pane, keys);
    }
}

/// The open list's or table's words that are not saved; none for a field left as it opened.
fn unsaved(win: &mut Win, pane: PaneId) -> Option<Words> {
    let typed = field(win, pane, Part::Row).text.clone();
    let hub = win.hub.try_borrow().ok()?;
    let state = hub.panes.get::<State>(Some(pane))?;
    let opened = state.opened.as_ref()?;
    let changed = !typed.trim().is_empty() && *opened != typed;
    let (key, base) = (state.editing.clone()?, state.base.clone());
    changed.then_some(Words { key, typed, base })
}

/// Puts `words` in the open row's field, which keeps the keyboard if it has it.
fn fill(win: &mut Win, pane: PaneId, words: String) {
    let field = field(win, pane, Part::Row);
    let focused = field.focused;
    *field = TextEdit::new(words);
    field.focused = focused;
}

/// Opens the row `key` on `words`; what another row's field held unsaved is kept for it.
pub fn open(win: &mut Win, pane: PaneId, key: &SettingKey, words: String) {
    let unsaved = unsaved(win, pane);
    fill(win, pane, words);
    with_state(win, pane, |state| {
        state.kept.extend(unsaved);
        (state.editing, state.problem) = (Some(key.clone()), None);
        (state.opened, state.base) = (None, None);
    });
}

/// Opens the row's own field on what it holds now, or on the words left in it. A list's adds an
/// entry, so it opens empty; Yi is asked for the rows again, since another app may change them.
pub fn begin(win: &mut Win, pane: PaneId, setting: &Setting) {
    let words = match setting.control {
        Control::List => String::new(),
        Control::Json if setting.effective().is_none() => String::new(),
        _ => shown(setting),
    };
    open(win, pane, &setting.key, words.clone());
    if !matches!(setting.control, Control::List | Control::Json) {
        return;
    }
    let mut left = None;
    with_state(win, pane, |state| {
        let at = state.kept.iter().rposition(|kept| kept.key == setting.key);
        left = at.map(|at| state.kept.remove(at));
        let base = left.as_ref().map(|left| left.base.clone());
        (state.opened, state.base) = (Some(words), base.unwrap_or(setting.value.clone()));
    });
    if let Some(left) = left {
        fill(win, pane, left.typed);
    }
    dispatch(win, Msg::Command(Route::Wire, Run::new(SETTINGS_READ)));
}

/// Shuts the open row. Words typed for a list or a table are kept for when it is opened again.
pub fn cancel(win: &mut Win, pane: PaneId) {
    let unsaved = unsaved(win, pane);
    with_state(win, pane, |state| {
        state.kept.extend(unsaved);
        (state.editing, state.opened, state.base) = (None, None, None);
        state.problem = None;
    });
}

/// Saves what is typed, then shuts the row; words the row cannot take keep it open.
pub fn done(win: &mut Win, pane: PaneId, key: &SettingKey) {
    if unsaved(win, pane).is_some() {
        commit(win, pane, key);
        let hub = win.hub.try_borrow().ok();
        let state = hub
            .as_ref()
            .and_then(|hub| hub.panes.get::<State>(Some(pane)));
        if state.is_some_and(|state| state.problem.is_some()) {
            return;
        }
    }
    cancel(win, pane);
}

/// A press on a row that opens: it opens, or shuts when it is `open`.
pub fn turn(win: &mut Win, pane: PaneId, setting: &Setting, open: bool) {
    match open {
        true => cancel(win, pane),
        false => begin(win, pane, setting),
    }
}

/// An entry of a list as it was drawn: where it stands and what it says.
pub type Entry = (usize, String);

/// The setting `key` as it stands now, with a change still on its way to Yi in it.
fn now(win: &Win, key: &SettingKey) -> Option<Setting> {
    let hub = win.hub.try_borrow().ok()?;
    let mut rows = store::all(&hub.model).into_iter();
    rows.find(|row| &row.key == key)
}

/// Changes the list `key` holds and sends it whole. The last entry gone puts the default back, as
/// an empty list does in the terminal.
fn relist(
    win: &mut Win,
    pane: PaneId,
    key: &SettingKey,
    change: impl FnOnce(&mut Vec<String>) -> bool,
) {
    let Some(row) = now(win, key) else {
        return;
    };
    let mut list = listed(&row).unwrap_or_default();
    if change(&mut list) {
        let value = (!list.is_empty()).then(|| texts(&list));
        set(win, pane, key, value);
    }
}

/// Takes `at` out of the list; a list that changed meanwhile keeps what now stands there.
pub fn remove(win: &mut Win, pane: PaneId, key: &SettingKey, at: &Entry) {
    relist(win, pane, key, |list| {
        let there = list.get(at.0) == Some(&at.1);
        if there {
            list.remove(at.0);
        }
        there
    });
}

pub fn raise(win: &mut Win, pane: PaneId, key: &SettingKey, at: &Entry) {
    relist(win, pane, key, |list| {
        let over = at.0.checked_sub(1);
        let there = over.filter(|_| list.get(at.0) == Some(&at.1));
        if let Some(over) = there {
            list.swap(over, at.0);
        }
        there.is_some()
    });
}

fn say(win: &Win, pane: PaneId, why: String) {
    with_state(win, pane, |state| state.problem = Some(why));
}

/// Empties the field and holds what was in it, and the value it was written over, until Yi has
/// taken it.
fn sent(win: &mut Win, pane: PaneId, row: &Setting) {
    let field = field(win, pane, Part::Row);
    let typed = std::mem::take(&mut field.text);
    field.clear();
    let ticket = win.hub.try_borrow().ok().map(|hub| hub.model.wire.ticket());
    with_state(win, pane, |state| {
        let (key, base) = (row.key.clone(), row.value.clone());
        let words = Words { key, typed, base };
        state.sent.extend(ticket.map(|ticket| (ticket, words)));
    });
}

/// Adds the field's words to the list as one entry and empties the field for the next.
fn add(win: &mut Win, pane: PaneId, row: &Setting, words: &str) {
    let words = words.trim();
    if words.is_empty() {
        return say(win, pane, "Type an entry first, then Add".to_owned());
    }
    // A program's arguments may say the same thing twice; any other list holds it once.
    let program = row.key.as_str() == "lanes.land" || row.key.as_str().ends_with(".args");
    let held = listed(row).filter(|_| !program).unwrap_or_default();
    if held.iter().any(|entry| entry == words) {
        return say(win, pane, format!("“{words}” is in the list already"));
    }
    sent(win, pane, row);
    relist(win, pane, &row.key, |list| {
        list.push(words.to_owned());
        true
    });
}

/// Whether Yi refused words that are not given back yet, once it has said what the row holds now:
/// words a lost link left with no answer wait for the next one.
pub(super) fn owes(wire: &Wire, state: &State) -> bool {
    let unknown = |ticket: &RequestId| wire.failed(ticket).is_some_and(|fail| fail.why.unknown());
    let down = !matches!(wire.link, Link::Up { .. });
    let waits = down && state.sent.iter().any(|(ticket, _)| unknown(ticket));
    !wire.setting() && !state.sent.is_empty() && !waits
}

/// Whether Yi's rows hold what was typed.
fn saved(model: &Model, words: &Words) -> bool {
    let rows = store::all(model);
    let row = rows.iter().find(|row| row.key == words.key);
    row.is_some_and(|row| match row.control {
        Control::List => {
            listed(row).is_some_and(|list| list.iter().any(|entry| entry == words.typed.trim()))
        }
        // An emptied table is one put back to nothing, as `commit` sends it.
        Control::Json if words.typed.trim().is_empty() => row.value.is_none(),
        _ => typed(row, &words.typed).is_ok_and(|value| Some(value) == row.value),
    })
}

/// Gives back the words Yi did not take, in the row they were typed in, and says which.
pub(super) fn give_back(win: &mut Win, pane: PaneId) {
    let mut sent = Vec::new();
    with_state(win, pane, |state| sent = std::mem::take(&mut state.sent));
    let mut why = None;
    if let Ok(hub) = win.hub.try_borrow() {
        sent.retain(|(ticket, words)| {
            let Some(fail) = hub.model.wire.failed(ticket) else {
                return false;
            };
            match &fail.why {
                unknown if unknown.unknown() => return !saved(&hub.model, words),
                Refusal::Server { message, .. } => why = Some(message.clone()),
                other => why = Some(other.to_string()),
            }
            true
        });
    }
    let Some((_, first)) = sent.first().cloned() else {
        return;
    };
    let typed: Vec<&str> = sent.iter().map(|(_, words)| words.typed.trim()).collect();
    let typed = typed.join(", ");
    let why = match why {
        Some(why) => format!("{why}. Not saved: {typed}"),
        None => format!("No answer came, and Settings do not show it saved: {typed}"),
    };
    let mut busy = true;
    with_state(win, pane, |state| {
        busy = state.editing.as_ref().is_some_and(|key| *key != first.key);
    });
    let busy = busy || unsaved(win, pane).is_some();
    let row = now(win, &first.key).filter(|_| !busy);
    // The last kept is the one a row opens with.
    let words = sent.into_iter().rev().map(|(_, words)| words);
    with_state(win, pane, |state| state.kept.extend(words));
    if let Some(row) = row {
        begin(win, pane, &row);
    }
    say(win, pane, why);
}

/// Sets the row from its field; a word its control refuses is said and the field stays open.
pub fn commit(win: &mut Win, pane: PaneId, key: &SettingKey) {
    let words = field(win, pane, Part::Row).text.clone();
    if let Some(engine) = yd_core::local_engine_of(key.as_str()) {
        let model = words.trim();
        if model.is_empty() || model.contains(char::is_whitespace) {
            let why = "a model is one word: owner/repo[:variant] or a path";
            return say(win, pane, why.to_owned());
        }
        cancel(win, pane);
        return super::rows::local(win, format!("model {engine} {model}"));
    }
    let Some(row) = now(win, key) else {
        return cancel(win, pane);
    };
    if row.control == Control::List {
        return add(win, pane, &row, &words);
    }
    let value = match row.control == Control::Json && words.trim().is_empty() {
        true => Ok(None),
        false => typed(&row, &words).map(Some),
    };
    let value = match value {
        Ok(value) => value,
        Err(why) => return say(win, pane, why.to_string()),
    };
    if row.control == Control::Json {
        let mut stale = false;
        with_state(win, pane, |state| {
            stale = state.base != row.value;
            state.base.clone_from(&row.value);
        });
        if stale {
            let why = "This was changed elsewhere since you opened it. Press Save again to put yours in its place.";
            return say(win, pane, why.to_owned());
        }
        sent(win, pane, &row);
    }
    cancel(win, pane);
    set(win, pane, key, value);
}
