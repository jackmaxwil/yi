//! Which kinds of pane have something to show in a window now. The grid rests a pane a
//! layout seated while its kind is not among them, and gives it its slot back once it is.

use rune::Tx;
use yd_core::feed::{FeedStatus, OPEN_FILES, Table};
use yd_core::grid::step::GridMsg;
use yd_core::ids::WindowId;
use yd_core::msg::Msg;
use yd_core::pane::{Opens, PaneKind};
use yd_core::row::Rows;
use yd_ui::grid_view::drag::GLIDE;
use yd_ui::win::{Hub, Win, dispatch};

use crate::{agents, changes, files, remote, report, terminal, web};

/// Whether a feed has a failure to say: a pane shows that even with no rows.
fn failing(table: Option<&Table>) -> bool {
    let status = table.map(Table::status);
    matches!(status, Some(FeedStatus::Offline | FeedStatus::Error(_)))
}

fn rows(table: Option<&Table>) -> bool {
    table.is_some_and(|table| !table.is_empty())
}

/// Whether `kind` has something to show in `window`: rows, a page, a file, a failure. A kind
/// with no test here always has.
fn has(hub: &Hub, window: WindowId, kind: PaneKind) -> bool {
    filled(hub, window, kind) || failed(hub, window, kind)
}

/// Whether `kind`'s feed failed and left it nothing to show: its pane says why.
pub fn failed(hub: &Hub, window: WindowId, kind: PaneKind) -> bool {
    let feed = match kind {
        PaneKind::Files => files::pane::FEED,
        PaneKind::Changes => changes::pane::FEED,
        PaneKind::Web => web::pane::FEED,
        _ => return false,
    };
    failing(hub.model.tables.get(feed)) && !filled(hub, window, kind)
}

/// [`has`] without failures: the kind has rows, a page or a file, so a change to it is news.
pub fn filled(hub: &Hub, window: WindowId, kind: PaneKind) -> bool {
    let tables = &hub.model.tables;
    let thread = yd_ui::shown::thread(hub, window);
    match kind {
        PaneKind::Files => rows(tables.get(files::pane::FEED)),
        PaneKind::Changes => !changes::pane::files(tables.get(changes::pane::FEED)).is_empty(),
        PaneKind::Code => rows(tables.get(OPEN_FILES)),
        PaneKind::Web => {
            web::pane::page_row(tables.get(web::pane::FEED), web::pane::FEED).is_some()
        }
        PaneKind::Remote => remote::pane::has(hub),
        PaneKind::Report => thread.and_then(report::pane::newest).is_some(),
        PaneKind::Terminal => terminal::pane::has(hub, window),
        PaneKind::Agents => agents::pane::has(hub, thread),
        // A cell's text is in the chat already: only a picture is worth a pane of its own.
        PaneKind::IPython => thread.is_some_and(|thread| thread.transcript.pictured()),
        _ => true,
    }
}

/// The kinds with something to show in `window`.
pub fn kinds(hub: &Hub, window: WindowId) -> Vec<PaneKind> {
    let all = PaneKind::ALL.iter().copied();
    all.filter(|kind| one(hub, window, *kind)).collect()
}

/// Whether `kind` is one of [`kinds`].
fn one(hub: &Hub, window: WindowId, kind: PaneKind) -> bool {
    // A kind the person always opens has its pane to show, whatever is in it.
    let always = matches!(
        hub.model.settings.opens().get(&kind),
        Some(Opens::Always(_))
    );
    always || has(hub, window, kind)
}

/// The reasons [`lacks`] gives, in the order a list of every panel says them.
pub const LACKS: [&str; 3] = [
    "Needs the Mac app",
    "These run beside the editor on a Mac",
    "These are scripting on a Mac",
];

/// Why a client with no source of its own has nothing of `kind`: a host that does not send it
/// ([`yd_core::reduce::state::Wire::served`]), or a Mac-only kind. None when something feeds it.
pub fn lacks(hub: &Hub, kind: PaneKind) -> Option<&'static str> {
    use PaneKind::*;
    let [host, editor, scripting] = LACKS;
    let served = hub.model.wire.served.as_ref();
    match kind {
        Files | Code | Changes | Logs | Containers | Daemons | Web | Design | Report | Remote
        | Vms | Assets | Hosts => match served {
            Some(served) if served.contains(&kind) => None,
            _ => Some(host),
        },
        // Desktop on the host puts these on its daemon for a far client to read.
        LanguageServers | Debugger | Plugins if served.is_some_and(|s| s.contains(&kind)) => None,
        LanguageServers | Debugger => Some(editor),
        Plugins | PluginKit | Script => Some(scripting),
        // A shell starts on the host from any session, so Terminal is never wanting.
        Chat | Agents | Trace | Findings | IPython | Settings | Themes | Terminal => None,
    }
}

/// Whether a list of every panel shows `kind` as one with something in it: [`kinds`] has it,
/// and a kind a far client [`lacks`] has rows of its own, not only a pane to open.
pub fn shows(hub: &Hub, window: WindowId, kind: PaneKind) -> bool {
    let tables = &hub.model.tables;
    // A cell with no picture seats no pane by itself, but it is something the list can open.
    let thread = yd_ui::shown::thread(hub, window);
    if kind == PaneKind::IPython && thread.is_some_and(|t| t.transcript.cells().next().is_some()) {
        return true;
    }
    let fed = |feed| rows(tables.get(feed));
    let fed = match kind {
        PaneKind::Logs => fed(crate::logs::pane::FEED),
        PaneKind::Containers => fed(crate::containers::pane::FEED),
        PaneKind::Daemons => fed(crate::daemons::pane::FEED),
        PaneKind::Vms => fed(crate::vms::pane::FEED),
        PaneKind::Assets => fed(crate::assets::pane::FEED),
        PaneKind::Design => fed(crate::design::pane::FEED),
        PaneKind::LanguageServers => fed(crate::lsp::pane::FEED),
        PaneKind::Plugins => fed(crate::script_pane::pane::library::FEED),
        PaneKind::Hosts => fed(crate::hosts::pane::FEED),
        PaneKind::Debugger | PaneKind::PluginKit | PaneKind::Script => false,
        _ => true,
    };
    fed && one(hub, window, kind)
}

/// One line about `kind` in `window`: what its pane's bar says at the right, "2 files · +54 −1".
/// None when the pane has nothing to say.
pub fn line(hub: &Hub, window: WindowId, kind: PaneKind) -> Option<String> {
    let grid = &hub.model.grid;
    let held = |pane: &&yd_core::grid::windows::Pane| {
        pane.kind == kind && pane.thing.is_none() && grid.home_of(pane.id) == Some(window)
    };
    let pane = grid.panes.iter().find(held).map(|pane| pane.id);
    let context = yd_ui::pane::PaneCx {
        hub,
        // A kind with no pane yet reads the tables alone: no pane's state is kept under this one.
        pane: pane.unwrap_or(yd_ui::pane::SCENE_PANE),
        focused: false,
        edits: None,
    };
    let tabs = yd_ui::grid_view::view::tabs_of(&context, kind);
    let said = tabs.active().map(|tab| tab.meta.trim().to_owned());
    said.filter(|said| !said.is_empty())
}

/// [`told`], then a narrow window is filled again if what was told took its fill.
pub fn tell(win: &mut Win, tx: &mut Tx) -> bool {
    let told = told(win, tx);
    yd_ui::grid_view::view::narrow::keep(win) || told
}

/// Tells the grid the session this window shows and its kinds when either changed, so its
/// panes rest and come back; true when it was told. The window's poll calls it.
fn told(win: &mut Win, tx: &mut Tx) -> bool {
    let window = win.window;
    let (kinds, thread) = {
        let Ok(hub) = win.hub.try_borrow() else {
            return false;
        };
        let grid = &hub.model.grid;
        let now = kinds(&hub, window);
        // New chat shows no session: only the panes kept across sessions stay with it.
        let fresh = yd_ui::shown::fresh(&hub, window);
        let thread = yd_ui::shown::thread(&hub, window).filter(|_| !fresh);
        let thread = thread.map(|thread| thread.id.clone());
        let told = grid.have.get(&(window, thread.clone()));
        let same = told.is_some_and(|told| told.iter().eq(now.iter()))
            && grid.shows.get(&window) == thread.as_ref();
        if same || grid.window(window).is_none() {
            return false;
        }
        (now, thread)
    };
    tx.motion_curve(GLIDE);
    let told = GridMsg::Have {
        window,
        kinds,
        thread,
    };
    dispatch(win, Msg::Grid(told));
    true
}

#[cfg(test)]
mod tests;
