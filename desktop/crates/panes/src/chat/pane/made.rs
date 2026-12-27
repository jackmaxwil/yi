//! What a chat made that is not open, a small button each above its message box: "Changes 3".
//! A press opens the pane. Nothing here opens one by itself.

use rune::{El, Tx, row};
use yd_core::pane::PaneKind;
use yd_core::reduce::threads::Thread;
use yd_ui::grid_view::view::{narrow, show_pane};
use yd_ui::kit::chip::{Chip, chip};
use yd_ui::pane::PaneCx;
use yd_ui::win::Win;

use super::environment::written;

/// Each kind this chat has something of its own for, and how many; one of a report says none.
/// The folder's other changes are not the chat's, and its children have rows in it already.
fn work(thread: &Thread) -> Vec<(PaneKind, usize)> {
    let pictures = thread
        .transcript
        .cells()
        .map(|cell| cell.pictures().count());
    let report = usize::from(crate::report::pane::newest(thread).is_some());
    let work = [
        (PaneKind::Changes, written(thread).len()),
        (PaneKind::IPython, pictures.sum()),
        (PaneKind::Report, report),
    ];
    work.into_iter().filter(|(_, count)| *count > 0).collect()
}

/// The buttons for what `thread` made; none on a phone, whose bar marks its panels instead,
/// nor for a kind already open in this chat, drawn or a tab behind.
pub(super) fn view(pane: &PaneCx<'_>, key: &str, thread: &Thread) -> Option<El> {
    let grid = &pane.model().grid;
    let window = grid.home_of(pane.pane).or(grid.window_of(pane.pane))?;
    if narrow::of(pane.hub, window).is_some() {
        return None;
    }
    let open = |kind: PaneKind| {
        let mut panes = grid.panes.iter().filter(|pane| pane.kind == kind);
        panes.any(|pane| {
            let here = grid.home_of(pane.id) == Some(window) && grid.showing(window, pane.id);
            pane.thing.is_none() && (here || grid.origin_of(pane.id) == Some(window))
        })
    };
    let work = work(thread).into_iter().filter(|(kind, _)| !open(*kind));
    let chips: Vec<El> = work
        .map(|(kind, count)| {
            let title = kind.title();
            let said = match count {
                1 if kind == PaneKind::Report => title.to_owned(),
                count => format!("{title} {count}"),
            };
            chip(pane.tokens(), Chip::Plain, &said, None, false)
                .key(format!("{key}.made.{}", kind.slug()))
                .label(format!("Open {said}"))
                .on_press(move |win: &mut Win, tx: &mut Tx| {
                    show_pane(win, tx, kind);
                })
        })
        .collect();
    let made = row().key(format!("{key}.made")).gap(6.0);
    (!chips.is_empty()).then(|| made.children(chips))
}
