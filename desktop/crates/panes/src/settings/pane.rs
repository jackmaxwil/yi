//! Settings pane: groups, setting rows and search.

pub mod act;
pub mod bind;
mod controls;
pub mod fields;
pub mod file;
mod groups;
mod list;
mod manage;
mod rows;
mod scenes;
pub mod state;
#[cfg(test)]
mod tests;
mod update;

use std::io::Write as _;

use rune::{Cx, El, Tx, col, el, row};
use yd_core::address::thing::Thing;
use yd_core::address::uri::Address;
use yd_core::command::by_kind::{self, PANE_ALWAYS, SETTING_COPY, SETTING_RESET};
use yd_core::command::table::{Route, Run, Target};
use yd_core::grid::step::GridMsg;
use yd_core::ids::{CommandId, PaneId, SettingKey, WindowId};
use yd_core::kind::Kind;
use yd_core::model::Model;
use yd_core::msg::{Msg, step};
use yd_core::pane::{Opens, PaneKind};
use yd_core::reduce::state::Link;
use yd_core::reduce::step::commands::{MANAGE_READ, SETTINGS_READ};
use yd_core::settings::store;
use yd_core::wire::frame::Kept;
use yd_ui::chrome::tabs::{Tab, Tabs};
use yd_ui::grid_view::picker;
use yd_ui::menu::command_box;
use yd_ui::overlay::pick::Finder;
use yd_ui::pane::{PaneCx, PaneDef};
use yd_ui::theme::look::colour;
use yd_ui::win::{Hub, Win, dispatch};

use self::state::{Part, State, Tab as Which};
use yd_ui::states::status::bar;

use super::states::WORDS;
use crate::copy::empty::{SERVER, down};

pub const DEF: PaneDef = PaneDef {
    kind: PaneKind::Settings,
    view,
    scenes: scenes::SCENES,
    commands: &[],
    settings: &[],
    tabs: Some(tabs),
    on_tab: Some(|_, _, _| {}),
    finder: Some(Finder::Keyed(thing_at)),
};

/// A row's setting: `<pane key>.row.<setting key>`.
fn thing_at(hub: &Hub, _: PaneId, key: &str) -> Option<Thing> {
    let (_, setting) = key.split_once(".row.")?;
    Some(Thing::at(
        &hub.model,
        Address::new(Kind::Setting, setting).ok()?,
    ))
}

/// Carries out a setting's right-click rows: its key to the clipboard, its default back.
pub fn carry(win: &mut Win, tx: &mut Tx, command: CommandId, target: &Target) -> bool {
    let Target::Thing(setting) = target else {
        return false;
    };
    if setting.kind() != Kind::Setting {
        return false;
    }
    match command {
        SETTING_COPY => tx.copy(setting.id().to_owned()),
        SETTING_RESET => {
            act::put(win, &SettingKey::new(setting.id()), None);
        }
        _ => return false,
    }
    true
}

/// "Always open here" on a pane or its tab: the word is written to the settings file, or taken
/// back when it was the one in force. True for that command.
pub fn pane_word(win: &mut Win, _: &mut Tx, command: CommandId, target: &Target) -> bool {
    if command != PANE_ALWAYS {
        return false;
    }
    let (Target::Thing(address), Ok(mut hub)) = (target, win.hub.try_borrow_mut()) else {
        return true;
    };
    let Some((pane, kind, word)) = by_kind::word(&hub.model.grid, command, address) else {
        return true;
    };
    let settings = &hub.model.settings;
    let word = Some(word).filter(|word| settings.opens().get(&kind) != Some(word));
    let key = SettingKey::fixed(store::OPENS);
    let set = store::SettingsMsg::Set(key.clone(), Some(settings.with_opens(kind, word)));
    step(&mut hub.model, Msg::Settings(set));
    if let Err(why) = file::keep(&mut hub, &key) {
        let _ = writeln!(
            std::io::stderr(),
            "yi-desktop: the word was not kept: {why}"
        );
    }
    if matches!(word, Some(Opens::Always(_))) {
        step(
            &mut hub.model,
            Msg::Grid(GridMsg::Across { pane, on: true }),
        );
    }
    true
}

/// Its one tab, kept so that Close Tab closes the pane: one that keeps no tabs hears nothing.
fn tabs(_: &PaneCx<'_>) -> Tabs {
    let mut tab = Tab::of(PaneKind::Settings);
    tab.fixed = true;
    Tabs {
        tabs: vec![tab],
        ..Tabs::default()
    }
}

/// The groups a reader meets first, in this order; the rest follow as they were declared.
const FIRST: [&str; 3] = ["Appearance", "Layout", "Motion"];

/// Read from config.json and on no page: limits nobody sets by hand, and switches that newer
/// settings replaced.
const FILE_ONLY: [&str; 12] = [
    "classifier.allowAt",
    "classifier.allowDestructiveAt",
    "classifier.askAt",
    "classifier.askTimeoutSecs",
    "classifier.screenAt",
    "classifier.screenMaxChars",
    "classifier.timeoutMs",
    "classifier.url",
    "lsp.maxServers",
    "lsp.multiServer",
    "classifier.approve",
    "theme.toolColor",
];

/// Every setting a page shows, each group's rows together. Incident: in declaration order the
/// list opened on a pane's own setting and split Appearance in two round the server's.
pub fn listed(model: &yd_core::model::Model) -> Vec<yd_core::settings::schema::Setting> {
    let mut rows = store::all(model);
    rows.retain(|row| !FILE_ONLY.contains(&row.key.as_str()));
    let mut seen: Vec<String> = FIRST.iter().map(|name| (*name).to_owned()).collect();
    for row in &rows {
        if !seen.iter().any(|name| *name == row.group) {
            seen.push(row.group.to_string());
        }
    }
    rows.sort_by_key(|row| seen.iter().position(|name| *name == row.group));
    rows
}

/// Asks Yi for the Plugins and MCP rows when one of those pages is in front and none came.
fn read_manage(model: &Model, key: &str, shown: bool) -> Option<El> {
    let Link::Up { since, .. } = &model.wire.link else {
        return None;
    };
    let read = |win: &mut Win, _: [f32; 4], _: &mut Tx| {
        dispatch(win, Msg::Command(Route::Wire, Run::new(MANAGE_READ)));
    };
    let key = format!("{key}.read-manage.{}", since.0);
    (shown && model.wire.manage.is_empty()).then(|| el().key(key).on_layout_tx(read))
}

/// Asks Yi for its rows once a link is up and none came: zero size, keyed by when it came up.
fn read_yi(model: &Model, key: &str) -> Option<El> {
    let Link::Up { since, .. } = &model.wire.link else {
        return None;
    };
    let read = |win: &mut Win, _: [f32; 4], _: &mut Tx| {
        dispatch(win, Msg::Command(Route::Wire, Run::new(SETTINGS_READ)));
    };
    let key = format!("{key}.read-yi.{}", since.0);
    model
        .wire
        .settings
        .is_empty()
        .then(|| el().key(key).on_layout_tx(read))
}

/// Asks Yi for its local engines once a link is up and none came, the same way as its rows.
fn read_local(model: &Model, key: &str) -> Option<El> {
    let Link::Up { since, .. } = &model.wire.link else {
        return None;
    };
    let read = |win: &mut Win, _: [f32; 4], _: &mut Tx| rows::local(win, "status".to_owned());
    let key = format!("{key}.read-local.{}", since.0);
    model
        .wire
        .local
        .is_empty()
        .then(|| el().key(key).on_layout_tx(read))
}

/// The least the rows keep beside the groups; a narrower pane draws one column.
const ROWS: f32 = 630.0;

fn view(pane: &PaneCx<'_>, cx: &mut Cx<Win>) -> El {
    let key = pane.key(PaneKind::Settings);
    let columns = groups::WIDTH + ROWS;
    let slim = cx.window_layout_with(&key, move |at| at[2] < columns);
    let phone = narrow(pane);
    let slim = phone || slim == Some(true);
    let (tokens, model) = (pane.tokens(), pane.model());
    let rows = listed(model);
    let fresh = State::default();
    let state = pane.state::<State>().unwrap_or(&fresh);
    let shown: Vec<_> = state.shown(&rows).into_iter().cloned().collect();
    let owes = act::owes(&model.wire, state).then(|| {
        let id = pane.pane;
        let give = move |win: &mut Win, _: [f32; 4], _: &mut Tx| act::give_back(win, id);
        let key = format!("{key}.owes.{:?}", model.wire.ticket());
        el().key(key).on_layout_tx(give)
    });
    let search = fields::drawn(pane, Part::Search, &state.search);
    let disk = pane.hub.panes.get::<file::Disk>(None);
    let refused = disk.and_then(|disk| disk.refused.first());
    let keys = command_box::keymap(pane.hub);
    let problem = state
        .problem
        .clone()
        .or_else(|| refused.map(|why| format!("{why}; its default stays")))
        .or_else(|| keys.problems.first().map(ToString::to_string));
    let problem = problem.or_else(|| model.wire.settings_refused.clone());
    let opens = state.opens.as_ref().filter(|(_, was)| {
        let rows = &model.wire.manage;
        (rows.iter()).any(|row| matches!(row, Kept::Known(row) if row == was))
    });
    let problem = problem.or_else(|| opens.map(|(said, _)| said.clone()));
    let link = down(pane);
    let on_update = state.tab == Which::Update;
    let listed = matches!(state.tab, Which::Plugins | Which::Mcp | Which::Providers);
    let on_manage = on_update || listed;
    let add = fields::drawn(pane, Part::Add, "");
    let body = manage::view(&manage::Drawn {
        look: manage::Look {
            pane: pane.pane,
            key: &key,
            tokens,
            phone: slim,
        },
        tab: state.tab,
        rows: &model.wire.manage,
        add: &add,
        problem: problem.as_deref(),
        loading: model.wire.manage.is_empty() && link.is_none(),
    });
    let body = match on_update {
        true => update::view(pane, &key),
        false => body,
    };
    let said = match problem {
        Some(why) => Some((why, true)),
        None if model.wire.settings.is_empty() && link.is_none() => {
            Some((WORDS.loading.what.to_owned(), false))
        }
        None => None,
    };
    let searching = Some(state.search.as_str()).filter(|words| !words.trim().is_empty());
    let window = pane.hub.model.grid.window_of(pane.pane);
    let thread = window.and_then(|window| yd_ui::shown::thread(pane.hub, window));
    let choices = thread.and_then(|thread| thread.option("model"));
    let models: std::rc::Rc<[(String, String)]> = choices.map_or_else(Default::default, |option| {
        let each = option.options.iter();
        each.map(|c| (c.value.clone(), c.name.clone())).collect()
    });
    let look = rows::Look {
        pane: pane.pane,
        key: key.clone(),
        tokens: tokens.clone(),
        editing: state.editing.clone(),
        engines: model.wire.local.clone(),
        phone: slim,
        sure: state.sure,
        models: models.clone(),
    };
    let tint = tokens.pane_tint.alpha(if pane.focused {
        tokens.glass_pane_focus
    } else {
        tokens.glass_pane
    });
    let drawn = groups::Drawn {
        pane: pane.pane,
        key: &key,
        tokens,
        rows: &rows,
        state,
        search: &search,
        hint: command_box::keymap(pane.hub)
            .hint(picker::SHOW_SETTINGS)
            .unwrap_or_default(),
        listing: slim,
        models: &models,
    };
    let groups = groups::view(&drawn);
    let pages = searching.filter(|_| slim);
    let pages = pages.map_or_else(Vec::new, |words| groups::pages(&drawn, words));
    let shown = match (link, on_manage) {
        (Some(link), true) => col()
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .child(bar(pane, &key, &link, &SERVER))
            .child(body),
        (None, true) => body,
        (Some(link), false) => col()
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .child(bar(pane, &key, &link, &SERVER))
            .child(rows::view(look, shown, pages, said)),
        (None, false) => rows::view(look, shown, pages, said),
    };
    let frame = row()
        .key(key.clone())
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(colour(tint))
        .children(owes)
        .children(read_yi(model, &key))
        .children(read_manage(model, &key, listed))
        .children(read_local(model, &key));
    // Narrower than the two columns, the groups are a list, each opening alone.
    if slim {
        let listing = state.group.is_none() && state.tab == Which::Group;
        let alone = col().w_full().h_full();
        return frame.child(match (listing, searching) {
            (true, None) => groups.w_full(),
            (true, Some(_)) => alone.child(groups::search_box(&drawn)).child(shown),
            // A phone's top row names it and has the way back: see [`open_name`] and
            // [`close_group`]. Any other pane draws its own.
            (false, _) => alone
                .children((!phone).then(|| groups::back(&drawn)))
                .child(shown),
        });
    }
    frame.child(groups).child(shown)
}

/// Whether the pane fills a window too narrow for a grid: a phone's.
fn narrow(pane: &PaneCx<'_>) -> bool {
    let window = pane.hub.model.grid.window_of(pane.pane);
    window.is_some_and(|window| yd_ui::grid_view::view::narrow::of(pane.hub, window).is_some())
}

/// The Settings pane that fills a narrow window with anything but its list of groups open (a
/// group, the changed settings, a search), whose back is that list.
pub fn open_group(hub: &Hub, window: WindowId) -> Option<PaneId> {
    let pane = hub.model.grid.fills(window)?;
    let kind = hub.model.grid.kind(pane)?;
    let one = yd_ui::grid_view::view::narrow::of(hub, window)?;
    let shown = one.screen == yd_ui::grid_view::view::narrow::Screen::Pane;
    let state = hub.panes.get::<State>(Some(pane))?;
    let open =
        state.group.is_some() || state.tab != Which::Group || !state.search.trim().is_empty();
    (kind == PaneKind::Settings && shown && open).then_some(pane)
}

/// What a phone's top row calls the group or page [`open_group`] finds.
pub fn open_name(hub: &Hub, window: WindowId) -> Option<String> {
    let pane = open_group(hub, window)?;
    let name = hub.panes.get::<State>(Some(pane))?.open()?;
    Some(name.to_owned())
}

/// Closes the group or search [`open_group`] finds, back to the list of groups; false for none.
pub fn close_group(win: &mut Win) -> bool {
    let pane = win.hub.try_borrow().ok();
    let pane = pane.and_then(|hub| open_group(&hub, win.window));
    let Some(pane) = pane else {
        return false;
    };
    act::groups(win, pane);
    true
}
