//! What a file's menu needs to know of the file: which rows are offered and which are ticked.

use yd_core::address::uri::Address;
use yd_core::command::by_kind::{ATTACH, FIND, PROJECT_FOLDER, TIMELINE};
use yd_core::command::tools::lsp;
use yd_core::feed::{FILES, LSP};
use yd_core::ids::{CommandId, RowId, WindowId};
use yd_core::reduce::drafts::{Draft, DraftId};
use yd_core::row::{Dot, Row, Rows, Value};

use crate::code::doc::Lang;
use crate::shown;
use crate::theme::scale::touch;
use crate::win::Hub;

/// The file at `path` as the thread shown in `window` edits it.
pub fn named(hub: &Hub, window: WindowId, path: &str) -> Option<DraftId> {
    let thread = shown::thread(hub, window)?;
    let path = match path.starts_with('/') {
        true => path.to_owned(),
        false => format!("{}/{path}", shown::panes_in(hub, thread)),
    };
    path.starts_with('/').then(|| DraftId {
        thread: thread.id.clone(),
        path,
    })
}

/// The row of the server that reads the file at `path`; none while its language has none.
pub fn server<'a>(hub: &'a Hub, path: &str) -> Option<&'a Row> {
    let table = hub.model.tables.get(LSP)?;
    let language = Lang::for_path(path).title();
    (0..table.len())
        .filter_map(|at| table.get(at))
        .filter(|row| row.id.as_str().starts_with("server:"))
        .find(|row| row.words("language") == Some(language))
}

/// Why the server that reads the file at `path` failed; none while it has not.
pub fn failed<'a>(hub: &'a Hub, path: &str) -> Option<&'a str> {
    let server = server(hub, path)?;
    let failed = server.get("state") == Some(&Value::Dot(Dot::Fail));
    failed.then(|| server.words("status").unwrap_or_default())
}

/// The line under the name of `command` in the menu on `file`: what is wrong that it mends.
pub(super) fn mends<'a>(hub: &'a Hub, command: CommandId, file: &Address) -> Option<&'a str> {
    let said = failed(hub, file.id()).filter(|_| command == lsp::RESTART)?;
    said.lines().next()
}

/// Whether the thread `window` shows works in a copy of its own, so there is another to show.
fn two(hub: &Hub, window: WindowId) -> bool {
    shown::thread(hub, window).is_some_and(|thread| {
        let own = shown::works_in(hub, thread).trim_end_matches('/');
        own != thread.cwd.trim_end_matches('/')
    })
}

/// Whether the menu on `file` offers `command`. Invariant: Find is here while no icon over the
/// text is it, and Attach only while the file on disk, which it sends, is what is seen.
pub(super) fn offered(hub: &Hub, window: WindowId, command: CommandId, file: &Address) -> bool {
    let unsaved = || {
        let id = named(hub, window, file.id());
        let draft = id.and_then(|id| hub.model.wire.drafts.get(&id));
        draft.is_some_and(Draft::dirty)
    };
    // One that no pane has shown has no text here yet to look in.
    let read = || {
        let row = RowId::new(format!("file:{}", file.id()));
        let files = hub.model.tables.get(FILES);
        let row = files.and_then(|files| files.find(&row));
        row.is_some_and(|row| row.get("text").is_some())
    };
    match command {
        FIND => unsaved() || (read() && !touch(&hub.model.tokens)),
        ATTACH => !unsaved(),
        lsp::OUTLINE | lsp::PROBLEMS | lsp::SYMBOLS => hub.model.wire.langs.helps(file.id()),
        lsp::RESTART => server(hub, file.id()).is_some(),
        PROJECT_FOLDER => two(hub, window),
        _ => true,
    }
}

/// Whether what `command` shows of `file` is shown now: its row is ticked, and shuts it.
pub(super) fn chosen(
    hub: &Hub,
    window: WindowId,
    command: CommandId,
    file: &Address,
) -> Option<bool> {
    match command {
        TIMELINE => {
            let id = named(hub, window, file.id())?;
            Some(hub.model.wire.pasts.get(&id).is_some())
        }
        PROJECT_FOLDER => {
            let thread = shown::thread(hub, window)?;
            Some(shown::in_project(hub, &thread.id))
        }
        _ => None,
    }
}
