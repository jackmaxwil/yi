//! The shell's view: top bar, sidebar, the grid's place and the status bar, live from the model.

mod scenes;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use rune::{Cx, El, Tx, col, row};
use yd_core::address::attach::PICK;
use yd_core::command::by_kind::VM_SCREEN;
use yd_core::command::table::{
    ACTUAL_SIZE, CYCLE_WINDOWS, OPEN_FOLDER, Run, TOGGLE_NOTIFICATIONS, TOGGLE_SIDEBAR, Target,
    ZOOM_IN, ZOOM_OUT,
};
use yd_core::command::tools::{container, plugin, service};
use yd_core::ids::{CommandId, PaneId, WindowId};
use yd_core::model::Model;
use yd_core::pane::PaneKind;
use yd_core::reduce::step::commands::NEW;
use yd_core::row::{Row, Rows};
use yd_panes::chat_doc::view as chat_doc;
use yd_panes::new_chat::view as new_chat;
use yd_panes::notifications::view as notifications;
use yd_ui::grid_view;
use yd_ui::menu::command_box;
use yd_ui::overlay::pick;
use yd_ui::theme::wash::backdrop;
use yd_ui::win::{Hub, Win};

use crate::root;
use crate::shell::{sidebar, status_bar, top_bar};
use crate::windows::{self, hub::APART};

pub use scenes::SCENES;
/// The thread a window shows is kept where every pane reads it; the shell picks it.
pub use yd_ui::shown::{roots, show as select, thread as current};

pub const PICK_LAYOUT: CommandId = grid_view::picker::PICK;
/// What the window itself carries out: the table declares them, `carry` does them. The
/// container and service commands are here because a pane's `carry` asks before it sends.
pub const WINDOWED: &[CommandId] = &[
    TOGGLE_SIDEBAR,
    CYCLE_WINDOWS,
    ZOOM_IN,
    ZOOM_OUT,
    ACTUAL_SIZE,
    TOGGLE_NOTIFICATIONS,
    OPEN_FOLDER,
    PICK,
    container::LOGS,
    container::SHELL,
    container::RESTART,
    container::STOP,
    container::START,
    container::REMOVE,
    service::START,
    service::STOP,
    service::RESTART,
    service::LOGS,
    service::LOGIN,
    plugin::BUILD,
    plugin::RELOAD,
    plugin::OPEN_SOURCE,
    VM_SCREEN,
    grid_view::picker::SHOW_SETTINGS,
    grid_view::picker::SHOW_THEMES,
    grid_view::picker::SHOW_SEARCH,
    yd_panes::chat::pane::environment::TOGGLE,
    yd_panes::code_view::edit::SAVE,
    yd_panes::code_view::edit::FIND,
    yd_panes::code_view::past::WHO,
    yd_panes::code_view::edit::CARET,
];

/// The saved layout that is the conversation alone: no sidebar, no status bar.
pub const JUST_CHAT: &str = "just-chat";

/// One window's shell: whether its sidebar is hidden (open or gone, never folded), the width
/// a drag of its edge left it (none: the default) and the width while a drag is under way.
#[derive(Debug, Clone, Default)]
pub struct Shell {
    pub hidden: bool,
    pub width: Option<f32>,
    pub held: Option<f32>,
}

/// Every window's shell, kept in the hub so a scene can set it.
#[derive(Debug, Default)]
pub struct Shells(pub BTreeMap<WindowId, Shell>);

pub fn shell(hub: &Hub, window: WindowId) -> Shell {
    let shells = hub.panes.get::<Shells>(None);
    shells
        .and_then(|shells| shells.0.get(&window))
        .cloned()
        .unwrap_or_default()
}

/// Changes window `window`'s shell in place.
pub fn change(hub: &mut Hub, window: WindowId, edit: impl FnOnce(&mut Shell)) {
    if let Some(shells) = hub.panes.get_mut::<Shells>(None) {
        edit(shells.0.entry(window).or_default());
    }
}

/// Runs a command from a shell control, as a key or a menu would: the command box, the
/// grid, what the window carries, then the route the table gives it.
pub fn run(win: &mut Win, tx: &mut Tx, command: CommandId, target: Target) {
    command_box::run(win, tx, Run::new(command).on(target));
}

/// What only a window can do: the sidebar, the zoom, the bell, pick mode, New chat for a
/// `thread.new` with no words, and what each pane's own `carry` does for its buttons.
pub fn carry(win: &mut Win, tx: &mut Tx, command: CommandId, target: &Target) -> bool {
    if command == TOGGLE_SIDEBAR {
        let window = win.window;
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            change(&mut hub, window, |shell| shell.hidden = !shell.hidden);
        }
        return true;
    }
    if command == CYCLE_WINDOWS {
        return windows::hub::cycle(win);
    }
    if [ZOOM_IN, ZOOM_OUT, ACTUAL_SIZE].contains(&command) {
        return root::zoom_to(win, command);
    }
    if command == OPEN_FOLDER {
        new_chat::choose_folder(win, tx);
        return true;
    }
    if command == NEW {
        yd_ui::shown::start(win);
        tx.focus_when_shown("new-chat.composer.input", false);
        return true;
    }
    let apart = grid_view::picker::pane_of(command).filter(|kind| APART.contains(kind));
    if let Some(kind) = apart {
        return windows::hub::apart(win, kind);
    }
    notifications::run(win, tx, command)
        || (command == PICK && pick::run(win, tx, command, target))
        || yd_panes::settings::pane::pane_word(win, tx, command, target)
        || yd_panes::starts::carry(win, tx, command, show)
        || yd_panes::files::pane::menu::carry(win, tx, command, target, show)
        || yd_panes::code_view::edit::carry(win, tx, command, target)
        || yd_panes::code_view::past::carry(win, tx, command, target)
        || yd_panes::code_view::help::carry(win, tx, command, target)
        || yd_panes::search::pane::carry(win, tx, command, show)
        || yd_panes::agents::pane::carry(win, tx, command, target)
        || yd_panes::chat::pane::child::carry(win, tx, command, target)
        || yd_panes::chat::pane::moves::carry(win, tx, command, target)
        || yd_panes::trace::pane::carry(win, tx, command, target)
        || yd_panes::logs::pane::carry(win, tx, command, target)
        || yd_panes::settings::pane::carry(win, tx, command, target)
        || yd_panes::findings::pane::carry(win, tx, command, target)
        || yd_panes::code_view::refs::carry(win, tx, command, target)
        || yd_panes::debugger::pane::carry(win, tx, command, target, show)
        || yd_panes::lsp::pane::carry(win, tx, command, target)
        || yd_panes::plugins::pane::carry(win, tx, command, target)
        || yd_panes::plugin_kit::pane::carry(win, tx, command, target)
        || yd_panes::containers::feed::carry(win, tx, command, target)
        || yd_panes::daemons::feed::carry(win, tx, command, target)
        || yd_panes::assets::pane::carry(win, tx, command, target)
        || yd_panes::vms::pane::carry(win, tx, command, target)
        || yd_panes::design::pane::carry(win, tx, command, target)
        || yd_panes::remote::pane::carry(win, tx, command, target)
        || yd_panes::chat::pane::carry(win, tx, command, target)
}

pub use yd_panes::thread_list::{project, thing};

fn git_rows(model: &Model) -> impl Iterator<Item = &Row> {
    let table = model.tables.get(yd_sources::git::FEED);
    table
        .into_iter()
        .flat_map(|table| (0..table.len()).filter_map(|index| table.get(index)))
}

/// The git feed's row for `project`, else its `repo` row: the shown thread's repository.
pub fn repo<'a>(model: &'a Model, project: &str) -> Option<&'a Row> {
    let named = git_rows(model).find(|row| row.words("project") == Some(project));
    named.or_else(|| git_rows(model).find(|row| row.id.as_str() == "repo"))
}

/// Paths the git feed's own repository has changed: its `change:` rows, which name no project.
pub fn changed(model: &Model) -> usize {
    let changes = git_rows(model).filter(|row| row.id.as_str().starts_with("change:"));
    changes.count()
}

/// The branch `project`'s repository is based on, when the git feed names the project.
pub fn base<'a>(model: &'a Model, project: &str) -> Option<&'a str> {
    let named = git_rows(model).find(|row| row.words("project") == Some(project));
    named.and_then(|row| row.words("base"))
}

pub fn just_chat(model: &Model, window: WindowId) -> bool {
    let shown = model.grid.window(window).and_then(|window| window.saved);
    shown == Some(JUST_CHAT)
}

/// The chat pane of `window`: the one whose conversation Just chat shows as a document.
fn chat_pane(model: &Model, window: WindowId) -> Option<PaneId> {
    let docked = model.grid.window(window)?.layout.docked();
    let mut panes = docked.map(|(pane, _)| pane);
    panes.find(|pane| model.grid.kind(*pane) == Some(PaneKind::Chat))
}

/// What a window draws in place of its bars and grid: in Just chat the document alone (plan
/// default 12).
fn whole(win: &Win, hub: &Hub, cx: &mut Cx<Win>) -> Option<El> {
    let chat = chat_pane(&hub.model, win.window).filter(|_| just_chat(&hub.model, win.window));
    chat.map(|pane| chat_doc::page_of(win, hub, cx, pane))
}

/// The top bar over the sidebar and the grid, or New chat in the grid's place while it is
/// asked for or no thread exists; New chat has no thread for a status bar to read.
fn bars_and_grid(win: &Win, hub: &Hub, cx: &mut Cx<Win>, fresh: bool) -> El {
    // The grid fills this slot: every pane of the window's layout, where `place` puts it.
    let grid = col().grow(1.0).min_w(0.0).min_h(0.0).h_full();
    let grid = match fresh {
        true => grid.child(new_chat::body(win, hub, cx)),
        false => grid
            .key("shell.grid")
            .child(grid_view::view::grid(win, hub, cx)),
    };
    let side = (!shell(hub, win.window).hidden).then(|| sidebar::view(win, hub, cx));
    let body = row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .children(side)
        .child(grid);
    col()
        .w_full()
        .h_full()
        .child(top_bar::view(win, hub, cx))
        .child(body)
        .children((!fresh).then(|| status_bar::view(win, hub)))
}

pub fn view(win: &Win, hub: &Hub, cx: &mut Cx<Win>) -> El {
    let fresh = yd_ui::shown::fresh(hub, win.window);
    let page = (!fresh).then(|| whole(win, hub, cx)).flatten();
    let frame = match page {
        Some(page) => page,
        None => bars_and_grid(win, hub, cx, fresh),
    };
    let layers = std::iter::once(frame).chain(notifications::layer(hub));
    backdrop(hub, cx, "shell", layers)
}

/// Brings `kind` to the front for an empty panel's button.
fn show(win: &mut Win, tx: &mut Tx, kind: PaneKind) {
    grid_view::view::show_pane(win, tx, kind);
}
