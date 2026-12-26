//! What a hand does to the pane: a change to a setting, the group and tab in front, and the
//! row being typed into.

use rune::{Key, KeyEvent, TextEdit, Tx};
use yd_core::command::table::{Route, Run};
use yd_core::ids::{PaneId, SettingKey, TabId};
use yd_core::model::Model;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::step::commands::SETTINGS_READ;
use yd_core::settings::schema::{Control, Setting, SettingValue};
use yd_core::settings::store::value::{listed, shown, texts, typed};
use yd_core::settings::store::{self, SettingsMsg};
use yd_ui::grid_view::picker::SHOW_SETTINGS;
use yd_ui::menu::command_box;
use yd_ui::win::{Win, dispatch, field as field_of};

use crate::settings::text;

use super::state::{Part, State, Tab};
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

pub fn group(win: &mut Win, pane: PaneId, name: &str) {
    clear_search(win, pane);
    with_state(win, pane, |state| {
        state.group = Some(name.to_owned());
        state.tab = Tab::Group;
    });
}

pub fn tab(win: &mut Win, pane: PaneId, which: TabId) {
    if let Some(tab) = Tab::of(which) {
        clear_search(win, pane);
        field(win, pane, Part::Add).clear();
        with_state(win, pane, |state| {
            state.tab = tab;
            state.confirm = None;
        });
    }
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

/// Opens the row's own field on what it holds now. A list's adds an entry, so it opens empty;
/// Yi is asked for the list again, since another app may have changed it.
pub fn begin(win: &mut Win, pane: PaneId, setting: &Setting) {
    let words = match setting.control {
        Control::List => String::new(),
        Control::Json if setting.effective().is_none() => String::new(),
        _ => shown(setting),
    };
    *field(win, pane, Part::Row) = TextEdit::new(words);
    with_state(win, pane, |state| {
        (state.editing, state.list) = (Some(setting.key.clone()), None);
        state.problem = None;
    });
    if setting.control == Control::List {
        dispatch(win, Msg::Command(Route::Wire, Run::new(SETTINGS_READ)));
    }
}

pub fn cancel(win: &mut Win, pane: PaneId) {
    with_state(win, pane, |state| {
        (state.editing, state.list) = (None, None);
        state.problem = None;
    });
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

/// The setting `key` as the pane draws it: with the entries last sent while Yi has not answered.
pub fn drawn(model: &Model, state: Option<&State>, mut setting: Setting) -> Setting {
    let sent = state.and_then(|state| state.list.as_ref());
    if let Some((key, list)) = sent.filter(|_| model.wire.setting())
        && *key == setting.key
    {
        setting.value = Some(texts(list));
    }
    setting
}

/// Changes the list `key` holds and sends it whole. The last entry gone puts the default back, as
/// an empty list does in the terminal.
fn relist(
    win: &mut Win,
    pane: PaneId,
    key: &SettingKey,
    change: impl FnOnce(&mut Vec<String>) -> bool,
) {
    let Some(mut list) = held(win, pane, key) else {
        return;
    };
    if !change(&mut list) {
        return;
    }
    let value = (!list.is_empty()).then(|| texts(&list));
    set(win, pane, key, value);
    with_state(win, pane, |state| state.list = Some((key.clone(), list)));
}

fn held(win: &Win, pane: PaneId, key: &SettingKey) -> Option<Vec<String>> {
    let hub = win.hub.try_borrow().ok()?;
    let mut rows = store::all(&hub.model).into_iter();
    let row = rows.find(|row| &row.key == key)?;
    let row = drawn(&hub.model, hub.panes.get::<State>(Some(pane)), row);
    Some(listed(&row).unwrap_or_default())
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

/// Adds the field's words to the list as one entry and empties the field for the next.
fn add(win: &mut Win, pane: PaneId, key: &SettingKey, words: &str) {
    if words.trim().is_empty() {
        let why = "Type an entry first, then Add".to_owned();
        return with_state(win, pane, |state| state.problem = Some(why));
    }
    field(win, pane, Part::Row).clear();
    relist(win, pane, key, |list| {
        list.push(words.trim().to_owned());
        true
    });
}

/// Sets the row from its field; a word its control refuses is said and the field stays open.
pub fn commit(win: &mut Win, pane: PaneId, key: &SettingKey) {
    let words = field(win, pane, Part::Row).text.clone();
    if let Some(engine) = yd_core::local_engine_of(key.as_str()) {
        let model = words.trim();
        if model.is_empty() || model.contains(char::is_whitespace) {
            let why = "a model is one word: owner/repo[:variant] or a path".to_owned();
            return with_state(win, pane, |state| state.problem = Some(why));
        }
        cancel(win, pane);
        return super::rows::local(win, format!("model {engine} {model}"));
    }
    let Ok(hub) = win.hub.try_borrow() else {
        return;
    };
    let row = store::all(&hub.model)
        .into_iter()
        .find(|row| &row.key == key);
    drop(hub);
    let Some(row) = row else {
        return cancel(win, pane);
    };
    if row.control == Control::List {
        return add(win, pane, key, &words);
    }
    if row.control == Control::Json && words.trim().is_empty() {
        cancel(win, pane);
        return set(win, pane, key, None);
    }
    match typed(&row, &words) {
        Ok(value) => {
            cancel(win, pane);
            set(win, pane, key, Some(value));
        }
        Err(why) => with_state(win, pane, |state| state.problem = Some(why.to_string())),
    }
}
