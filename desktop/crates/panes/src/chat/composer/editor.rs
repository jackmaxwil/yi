//! Ctrl-G opens the draft in `$VISUAL` or `$EDITOR` in a Terminal tab, as the terminal's
//! composer does; when the editor exits, the saved file comes back into the box.

use std::path::{Path, PathBuf};

use rune::{Chord, ChordKey, ChordMod, KeyEvent, Tx};
use yd_core::feed::SourceCmd;
use yd_core::ids::{FeedId, PaneId, RowId};
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_ui::grid_view::view::show_pane;
use yd_ui::term::view::state::Shells;
use yd_ui::win::{Win, dispatch};

use crate::settings::pane::file::Disk;

/// The editor the login shell names, falling back to `vi` as the terminal does; `$0` is the
/// draft's path. Invariant: `eval` splits `code --wait` into words in zsh as well as in bash.
const OPEN: &str = r#"eval "exec ${VISUAL:-${EDITOR:-vi}} \"\$0\"""#;

/// A draft out in an editor: whose box it goes back to and the tab it runs in.
struct Out {
    pane: PaneId,
    key: String,
    terminal: PaneId,
    feed: FeedId,
    path: PathBuf,
}

/// Every draft out in an editor, kept under no pane.
#[derive(Default)]
pub struct Editing(Vec<Out>);

/// The arguments the tab's login shell runs `path` in the editor with.
pub fn args(path: &Path) -> Vec<String> {
    let path = path.to_string_lossy().into_owned();
    vec!["-ilc".to_owned(), OPEN.to_owned(), path]
}

/// Ctrl-G: writes the draft to a file in the app's folder and opens it in a new Terminal tab.
pub(super) fn key(win: &mut Win, tx: &mut Tx, pane: PaneId, key: &str, event: &KeyEvent) -> bool {
    let chord = Chord::new(ChordKey::Char('g')).with(ChordMod::Ctrl);
    chord.matches_tx(event, tx) && open(win, tx, pane, key)
}

/// Opens the box's draft in the editor tab, for Ctrl-G and `/editor`; false when it cannot.
pub(super) fn open(win: &mut Win, tx: &mut Tx, pane: PaneId, key: &str) -> bool {
    let draft = super::edit(win, pane).text.clone();
    let folder = {
        let Ok(hub) = win.hub.try_borrow() else {
            return false;
        };
        hub.panes.get::<Disk>(None).and_then(Disk::folder)
    };
    // With no folder of the app's (a scene) there is nowhere to write the draft.
    let Some(path) =
        folder.and_then(|f| super::image::keep(&f, "drafts", "md", draft.as_bytes()).ok())
    else {
        return false;
    };
    let Some(terminal) = show_pane(win, tx, PaneKind::Terminal) else {
        return false;
    };
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return false;
    };
    let shells = hub.panes.get_mut::<Shells>(Some(terminal));
    let Some(feed) = shells.map(|shells| shells.run("editor", args(&path))) else {
        return false;
    };
    let key = key.to_owned();
    let out = Out {
        pane,
        key,
        terminal,
        feed,
        path,
    };
    if let Some(editing) = hub.panes.get_mut::<Editing>(None) {
        editing.0.push(out);
    }
    true
}

/// Each frame: a draft whose editor exited comes back into its box, then its tab closes. An
/// editor that failed leaves the draft as it was and its tab open, saying how it exited.
pub fn follow(win: &mut Win, tx: &mut Tx) -> bool {
    let done = {
        let Ok(mut hub) = win.hub.try_borrow_mut() else {
            return false;
        };
        let exited = |feed: FeedId| {
            let table = hub.model.tables.get(feed)?;
            let row = table.find(&RowId::new("shell"))?;
            row.words("exit").map(str::to_owned)
        };
        let finished: Vec<(usize, String)> = (hub.panes.get::<Editing>(None).map(|e| &e.0))
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(at, out)| Some((at, exited(out.feed)?)))
            .collect();
        let Some(editing) = hub.panes.get_mut::<Editing>(None) else {
            return false;
        };
        let mut done = Vec::new();
        for (at, code) in finished.into_iter().rev() {
            if at < editing.0.len() {
                done.push((editing.0.remove(at), code));
            }
        }
        done
    };
    let any = !done.is_empty();
    for (out, code) in done {
        let read = (code == "0")
            .then(|| std::fs::read_to_string(&out.path).ok())
            .flatten();
        let Some(text) = read else {
            continue;
        };
        super::history::put(win, out.pane, text.trim_end_matches('\n'));
        let _ = std::fs::remove_file(&out.path);
        let closed = win.hub.try_borrow_mut().ok().and_then(|mut hub| {
            let shells = hub.panes.get_mut::<Shells>(Some(out.terminal))?;
            Some(shells.close(out.feed))
        });
        if closed == Some(true) {
            dispatch(win, Msg::Source(out.feed, SourceCmd::Close));
        }
        tx.focus(format!("{}.composer.input", out.key), false);
    }
    any
}
