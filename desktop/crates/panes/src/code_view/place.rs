//! How far down each file was read in a code pane: coming back finds the lines the reader left.

use std::rc::Rc;

use rune::{El, ScrollPos, Tx};
use yd_core::command::run::shown_path;
use yd_core::ids::{PaneId, ThreadId};
use yd_ui::code::doc::LineNo;
use yd_ui::grid_view::view::narrow;
use yd_ui::shown;
use yd_ui::theme::scale::code_line;
use yd_ui::win::{Hub, Win};

use super::bars::key_of;
use super::edit::{self, Editor};

/// A file as one chat's pane shows it: two chats may each have one by the same path.
pub(super) type Place = (Option<ThreadId>, String);

/// The most files whose place a pane keeps.
const KEPT: usize = 32;

/// How far down each file was read, the last one read at the end.
#[derive(Debug, Default)]
pub(super) struct Tops(Vec<(Place, f32)>);

fn place(hub: &Hub, pane: PaneId, path: &str) -> Place {
    let thread = shown::of_pane(hub, pane).map(|thread| thread.id.clone());
    (thread, path.to_owned())
}

/// How far down the file at `path` was read in `pane`.
pub(super) fn top_of(hub: &Hub, pane: PaneId, path: &str) -> f32 {
    top(hub, pane, &place(hub, pane, path))
}

fn top(hub: &Hub, pane: PaneId, at: &Place) -> f32 {
    let editor = hub.panes.get::<Editor>(Some(pane));
    let tops = editor.and_then(|editor| editor.tops.try_borrow().ok());
    let top = tops.and_then(|tops| Some(tops.0.iter().find(|(of, _)| of == at)?.1));
    top.unwrap_or_default()
}

/// The first line that was whole in view of the file at `at`, when `pane` last showed it.
pub(super) fn first_of(hub: &Hub, pane: PaneId, at: &Place) -> LineNo {
    let row = code_line(&hub.model.tokens).line_px();
    LineNo::from_index((top(hub, pane, at) / row).ceil() as usize)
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
            // A file read again has no text for a while, and nothing to scroll.
            if edit::held(&hub, pane).is_none() {
                edit::read(&hub, path)?.words("text")?;
            }
            Some((place(&hub, pane, path), top_of(&hub, pane, path)))
        });
        let (at, top) = shown.unzip();
        let was = edit::with(win, pane, |editor| {
            std::mem::replace(&mut editor.shown, at.clone())
        });
        if let Some(top) = top.filter(|_| was != Some(at)) {
            tx.scroll_to_y(format!("{}.code", key_of(pane)), top);
        }
    }
}

/// Hears how far down `drawn`, the file at `path`, is read, for [`follow`].
pub(super) fn followed(drawn: El, hub: &Hub, pane: PaneId, editor: &Editor, path: &str) -> El {
    let (tops, tall) = (Rc::clone(&editor.tops), Rc::clone(&editor.tall));
    let file = place(hub, pane, path);
    drawn.on_scroll_offset(move |at: ScrollPos| {
        if let Ok(mut tops) = tops.try_borrow_mut() {
            tops.0.retain(|(of, _)| *of != file);
            tops.0.push((file.clone(), at.offset[1]));
            let over = tops.0.len().saturating_sub(KEPT);
            tops.0.drain(..over);
        }
        tall.set(at.viewport[1]);
    })
}
