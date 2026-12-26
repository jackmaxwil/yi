//! How far down each file was read in a code pane: coming back finds the lines the reader left.

use std::rc::Rc;

use rune::{El, ScrollPos, Tx};
use yd_core::command::run::shown_path;
use yd_core::ids::PaneId;
use yd_ui::grid_view::view::narrow;
use yd_ui::win::{Hub, Win};

use super::bars::key_of;
use super::edit::{self, Editor};

/// How far down the file at `path` was read in `pane`.
pub(super) fn top_of(hub: &Hub, pane: PaneId, path: &str) -> f32 {
    let editor = hub.panes.get::<Editor>(Some(pane));
    let tops = editor.and_then(|editor| editor.tops.try_borrow().ok());
    tops.and_then(|tops| tops.get(path).copied())
        .unwrap_or_default()
}

/// Puts a file that a pane begins to show at the lines the reader left in it. One scroller is
/// drawn for every file, so without this the next one opens as far down as the last was read.
pub(super) fn follow(win: &Win, tx: &mut Tx) {
    for pane in edit::panes(win) {
        let hub = win.hub.try_borrow().ok();
        let shown = hub.and_then(|hub| {
            let narrow = narrow::of(&hub, win.window).is_some();
            let here = narrow::here(&hub, win.window).map(|step| step.pane);
            let path = shown_path(&hub.model, pane).filter(|_| !narrow || here == Some(pane))?;
            Some((path.to_owned(), top_of(&hub, pane, path)))
        });
        let (path, top) = shown.unzip();
        let was = edit::with(win, pane, |editor| {
            std::mem::replace(&mut editor.shown, path.clone())
        });
        if let Some(top) = top.filter(|_| was != Some(path)) {
            tx.scroll_to_y(format!("{}.code", key_of(pane)), top);
        }
    }
}

/// Hears how far down `drawn`, the file at `path`, is read, for [`follow`].
pub(super) fn followed(drawn: El, editor: &Editor, path: &str) -> El {
    let (tops, tall) = (Rc::clone(&editor.tops), Rc::clone(&editor.tall));
    let path = path.to_owned();
    drawn.on_scroll_offset(move |at: ScrollPos| {
        if let Ok(mut tops) = tops.try_borrow_mut() {
            tops.insert(path.clone(), at.offset[1]);
        }
        tall.set(at.viewport[1]);
    })
}
