//! The room the chat keeps when a pane opens beside it: half of its window, or what it had.

use super::{edit, find};
use crate::grid::layout::{Axis, GridError, Layout, Line, MAX_TRACKS, Rect, Size};
use crate::grid::place::place;
use crate::grid::resize::resize;
use crate::grid::windows::Windows;
use crate::ids::{PaneId, WindowId};
use crate::pane::PaneKind;

/// Less than this many points short is as good as there.
const NEAR: f32 = 0.5;

fn rect(grid: &Windows, window: WindowId, pane: PaneId) -> Option<Rect> {
    let layout = &grid.window(window)?.layout;
    let mut placed = place(layout, grid.room(window), grid.side).into_iter();
    placed.find(|(other, _)| *other == pane).map(|(_, at)| at)
}

/// The window's own chat and where it is drawn, no fill counted.
pub(super) fn chat(grid: &Windows, window: WindowId) -> Option<(PaneId, Rect)> {
    let layout = &grid.window(window)?.layout;
    let own =
        |pane: &PaneId| grid.kind(*pane) == Some(PaneKind::Chat) && grid.thing(*pane).is_none();
    let chat = layout.docked().map(|(pane, _)| pane).find(own)?;
    Some((chat, rect(grid, window, chat)?))
}

/// Gives `chat` back, each way, the lesser of half the window (its frame, the session list and
/// all) and what it had in `was`: what is beside it gives way first, none under the minimum.
pub(super) fn keep(
    grid: &mut Windows,
    window: WindowId,
    chat: PaneId,
    was: Rect,
) -> Result<(), GridError> {
    let size = grid.room(window);
    for (axis, want) in [
        (Axis::Cols, was.w.min(size.w / 2.0)),
        (Axis::Rows, was.h.min(size.h / 2.0)),
    ] {
        for depth in 0..MAX_TRACKS {
            let short = |grid: &Windows| {
                let now = rect(grid, window, chat)?;
                let has = match axis {
                    Axis::Cols => now.w,
                    Axis::Rows => now.h,
                };
                Some(want - has).filter(|short| *short > NEAR)
            };
            if short(grid).is_none() {
                break;
            }
            for out in (0..=depth).rev() {
                for (line, sign) in lines(&find(grid, window)?.layout, chat, axis, out) {
                    if let Some(by) = short(grid) {
                        edit(grid, window, |layout| pull(layout, line, sign * by, size))?;
                    }
                }
            }
        }
    }
    Ok(())
}

/// The lines `out` tracks away from `chat` on each side, and which way each moves to give it
/// room.
fn lines(layout: &Layout, chat: PaneId, axis: Axis, out: usize) -> Vec<(Line, f32)> {
    let Some((start, end)) = layout.slot(chat).map(|slot| slot.span(axis)) else {
        return Vec::new();
    };
    let out = u16::try_from(out).unwrap_or(u16::MAX);
    let before = start.checked_sub(2).and_then(|at| at.checked_sub(out));
    let after = end.checked_sub(2).and_then(|at| at.checked_add(out));
    let before = before.map(|after| (Line { axis, after }, -1.0));
    let after = after.map(|after| (Line { axis, after }, 1.0));
    before.into_iter().chain(after).collect()
}

/// [`resize`], where a line that is none, past the grid's edge, moves nothing.
fn pull(layout: &mut Layout, line: Line, by: f32, size: Size) -> Result<(), GridError> {
    match resize(layout, line, by, size) {
        Err(GridError::NoSuchLine) => Ok(()),
        other => other,
    }
}
