//! The breakpoints beside a file's lines, as it is read and as it is typed into.

use yd_core::command::tools::debug::BREAK;
use yd_core::reduce::debug::Breakpoint;

use super::*;
use crate::debugger::pane;
use crate::debugger::pane::scenes::{marked, stands, thread};

const PATH: &str = "src/middleware/rate_limit.rs";

fn debugged() -> Result<Desk, Box<dyn Error>> {
    Desk::sized((900.0, 700.0), |hub, _| marked(hub))
}

fn set(line: u64) -> DebugAsk {
    DebugAsk::Break(Breakpoint {
        path: PATH.to_owned(),
        line,
        ..Breakpoint::default()
    })
}

fn unset(line: u64) -> DebugAsk {
    DebugAsk::Unbreak {
        path: format!("/work/atlas-api/{PATH}"),
        line,
    }
}

impl Desk {
    /// The middle of the room kept for a breakpoint beside 0-based `line` of the editor.
    fn lane(&self, line: u16) -> Result<(f32, f32), &'static str> {
        let [x, y, ..] = self.rect("code-0.edit").ok_or("no editor")?;
        let [_, _, _, tall] = self.rect("code-0.edit").ok_or("no editor")?;
        let lines = u16::try_from(self.text().split('\n').count()).map_err(|_| "too long")?;
        let each = (tall - 8.0) / f32::from(lines);
        Ok((x + 10.0, y + 4.0 + each * (f32::from(line) + 0.5)))
    }

    /// The marks drawn, by their words, top to bottom.
    fn marks(&self) -> Vec<String> {
        let all = self.rt.elements();
        let live = all.into_iter().filter(|e| !e.exiting);
        let mut found: Vec<(f32, String)> = live
            .filter_map(|e| Some((e.rect[1], e.label?)))
            .filter(|(_, label)| label.starts_with("Breakpoint") || label.starts_with("Prints"))
            .collect();
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        found.dedup();
        found.into_iter().map(|(_, label)| label).collect()
    }
}

const MARKS: [&str; 4] = [
    "Prints a line and runs on",
    "Breakpoint",
    "Breakpoint with a condition",
    "Breakpoint, off",
];

/// Dies with a file whose breakpoints do not show as it is read, or a press beside a number that
/// sets none, or that does not take away the one there.
#[test]
fn a_file_that_is_read_shows_its_breakpoints_and_a_press_sets_or_takes_one() -> Check {
    let mut desk = debugged()?;
    assert_eq!(desk.marks(), MARKS);
    for line in [16, 14] {
        let [x, y, _, h] = desk.rect(&format!("code-0.L{line}")).ok_or("no line")?;
        desk.press_at(x + 10.0, y + h / 2.0)?;
    }
    assert_eq!(desk.debug, [set(16), unset(14)]);
    Ok(())
}

/// Dies with an editor that hides the breakpoints, sets one on another line than the press, or
/// loses the caret's line to F9.
#[test]
fn a_file_typed_into_keeps_them_and_f9_works_on_the_carets_line() -> Check {
    let mut desk = debugged()?;
    desk.press_line(3)?;
    assert!(desk.rect("code-0.edit").is_some(), "no editor");
    assert_eq!(desk.marks(), MARKS);
    for line in [15, 13] {
        let (x, y) = desk.lane(line)?;
        desk.press_at(x, y)?;
    }
    assert_eq!(desk.debug, [set(16), unset(14)]);
    // The caret stays where typing began.
    desk.typed("é");
    desk.rt.update(|win, tx| {
        _ = pane::carry(win, tx, BREAK, &Target::App, |_, _, _| {});
    });
    desk.pass(100)?;
    assert_eq!(desk.debug.last(), Some(&set(3)));
    Ok(())
}

/// How far into its line the number of line 14 is.
fn number(desk: &Desk) -> Result<f32, Box<dyn Error>> {
    let all = desk.rt.elements();
    let [x, y, _, h] = desk.rect("code-0.L14").ok_or("no line")?;
    let own = all
        .iter()
        .find(|e| e.text.as_deref() == Some("14") && e.rect[1] >= y - 1.0 && e.rect[1] < y + h);
    Ok(own.ok_or("no number")?.rect[0] - x)
}

/// The marked file, with its breakpoints or `plain`, in a pane `wide`.
fn opened(wide: f32, small: bool, plain: bool) -> Result<Desk, Box<dyn Error>> {
    Desk::sized((wide, 874.0), move |hub, _| {
        marked(hub);
        if small {
            hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
        }
        if plain {
            let state = yd_core::reduce::debug::DebugState {
                rev: 99,
                breakpoints: Vec::new(),
                ..stands(yd_core::reduce::debug::DebugStatus::Idle)
            };
            let told = yd_core::reduce::debug::AcpDebugChanged {
                state: Some(Box::new(state)),
                ..Default::default()
            };
            stand_in::told(&mut hub.model, &thread(), &told);
        }
    })
}

/// Dies with a phone that gives a file with no breakpoint a column it has no room for.
#[test]
fn a_phone_keeps_room_only_for_a_file_that_has_one() -> Check {
    let (with, without) = (opened(402.0, true, false)?, opened(402.0, true, true)?);
    assert_eq!((with.marks().len(), without.marks().len()), (4, 0));
    assert_eq!(number(&with)? - number(&without)?, 13.0);
    Ok(())
}

/// Dies with a narrow pane whose code gives up room to a column with nothing in it.
#[test]
fn a_narrow_pane_keeps_room_only_for_a_file_that_has_one() -> Check {
    let (narrow, roomy) = (opened(319.0, false, true)?, opened(320.0, false, true)?);
    assert_eq!(number(&roomy)? - number(&narrow)?, 13.0);
    let with = opened(319.0, false, false)?;
    assert_eq!(number(&with)?, number(&roomy)?);
    Ok(())
}
