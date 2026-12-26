//! What the rows of a file's menu do, wherever the file was pressed.

use rune::{El, Tx, col, row, text};
use yd_core::address::uri::Address;
use yd_core::command::by_kind::{COPY_PATH, FILE_CHANGES, FIND, PROJECT_FOLDER, REVEAL};
use yd_core::command::run::{opened, shown_path};
use yd_core::command::table::{OPEN_FILE, Route, Run, Target};
use yd_core::command::tools::lsp;
use yd_core::feed::OPEN_FILES;
use yd_core::ids::CommandId;
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::row::Rows;
use yd_ui::grid_view::view::open_file;
use yd_ui::menu::file::server;
use yd_ui::pane::PaneCx;
use yd_ui::shown;
use yd_ui::theme::look::{META, colour};
use yd_ui::win::{Win, dispatch};

use crate::code_view::{edit, help};
use crate::{changes, compact, lsp as servers};

/// The one word that stays while a thread's panes read its project folder and not its own copy.
pub fn project(pane: &PaneCx<'_>) -> Option<El> {
    let thread = pane.thread()?;
    let shows = shown::in_project(pane.hub, &thread.id);
    let ink = colour(pane.tokens().faint);
    shows.then(|| text("project folder").font(META).color(ink))
}

/// `body` under that word, for a pane with no path to put it by.
pub fn named(pane: &PaneCx<'_>, body: El) -> El {
    let Some(word) = project(pane) else {
        return body;
    };
    let line = row().w_full().px(pane.tokens().gutter).pt(4.0).child(word);
    col()
        .w_full()
        .h_full()
        .child(line)
        .child(col().w_full().grow(1.0).min_h(0.0).child(body))
}

/// Shows the other folder, and asks for the open file's text again from there: moving the
/// files source drops what it read.
fn flip(win: &mut Win) {
    shown::flip_project(win);
    let open = win.hub.try_borrow().ok().and_then(|hub| {
        let tabs = hub.model.tables.get(OPEN_FILES)?;
        let tab = (0..tabs.len())
            .filter_map(|at| tabs.get(at))
            .max_by_key(|t| opened(t))?;
        Address::new(Kind::File, tab.words("path")?).ok()
    });
    if let Some(file) = open {
        let run = Run::new(OPEN_FILE).on(Target::Thing(file));
        dispatch(win, Msg::Command(Route::Model, run));
    }
}

/// Carries out a row of the menu of the file `target` names; `show` brings a panel to the front
/// as this window does.
pub fn carry(
    win: &mut Win,
    tx: &mut Tx,
    command: CommandId,
    target: &Target,
    show: fn(&mut Win, &mut Tx, PaneKind),
) -> bool {
    let Target::Thing(file) = target else {
        return false;
    };
    if file.kind() != Kind::File {
        return false;
    }
    match command {
        COPY_PATH => tx.copy(file.id().to_owned()),
        PROJECT_FOLDER => flip(win),
        FILE_CHANGES => {
            compact::over(win, tx, |win, tx| show(win, tx, PaneKind::Changes));
            changes::pane::find(win, tx, file.id());
        }
        REVEAL => {
            compact::over(win, tx, |win, tx| show(win, tx, PaneKind::Files));
            super::reveal(win, tx, file.id());
        }
        lsp::RESTART => {
            let hub = win.hub.try_borrow().ok();
            let row = hub.as_ref().and_then(|hub| server(hub, file.id()));
            let at = row.and_then(|row| Address::new(Kind::LanguageServer, row.id.as_str()).ok());
            drop(hub);
            if let Some(at) = at {
                servers::marks::ask(win, lsp::RESTART, at);
            }
        }
        FIND | lsp::OUTLINE | lsp::PROBLEMS | lsp::SYMBOLS => {
            // These ask of the file on screen, so one pressed in a list comes there first.
            if !in_front(win, file.id()) {
                open_file(win, tx, file.clone());
            }
            return match command {
                FIND => edit::carry(win, tx, command, &Target::App),
                _ => help::carry(win, tx, command, &Target::App),
            };
        }
        _ => return false,
    }
    true
}

/// Whether the code pane a command goes to shows the file at `path`.
fn in_front(win: &Win, path: &str) -> bool {
    let pane = edit::panes(win).first().copied();
    let hub = win.hub.try_borrow().ok();
    let shown = pane.zip(hub.as_ref());
    shown.is_some_and(|(pane, hub)| shown_path(&hub.model, pane) == Some(path))
}
