//! A `spec` call as a table when the spec is made, then only what each later check found; and
//! the one line above the plan panel that says where the spec stands.

use pulldown_cmark::Alignment;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use yi_types::spec_row::{Mark, SpecCall, SpecRow};

use crate::cell::{ToolCell, ToolStatus};
use crate::colors::Theme;
use crate::planrow::{fit, place, sub};
use crate::table::TableCell;

const EDGE: usize = 2;
const ID: usize = 4;
const TEXT: usize = 8;
/// Where the check's words start beside the request, and the width that leaves them room.
const CHECK: usize = 42;
const WIDE: usize = 90;
const BEADS_MAX: usize = 16;

fn mark(mark: Mark, theme: &Theme) -> Span<'static> {
    let tone = |color| Style::default().fg(color);
    let (glyph, style) = match mark {
        Mark::Passed => ("✓", tone(theme.success)),
        Mark::Failed => ("✕", tone(theme.error)),
        Mark::Stale => ("↻", theme.quiet_style()),
        Mark::Unchecked => ("○", theme.quiet_style()),
        Mark::Metric => ("·", theme.quiet_style()),
    };
    Span::styled(glyph, style)
}

fn head(call: &SpecCall, col: usize, theme: &Theme) -> Vec<Span<'static>> {
    let mut row = Vec::new();
    let strong = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
    place(&mut row, col, [Span::styled("Spec", strong)]);
    if !call.rows.is_empty() {
        let (passed, total) = call.count();
        let count = format!("  {passed}/{total}");
        row.push(Span::styled(count, theme.quiet_style()));
    }
    row
}

pub(crate) fn lines(cell: &ToolCell, width: usize, theme: &Theme) -> Option<Vec<Line<'static>>> {
    let settled = matches!(cell.status, ToolStatus::Done | ToolStatus::Failed);
    let call = SpecCall::read(&cell.details).filter(|_| settled)?;
    let mut out = vec![Line::from(head(&call, EDGE, theme))];
    if call.listed {
        out.extend(table(&call, width, theme));
    } else if let Some(id) = &call.added {
        let added = call.rows.iter().filter(|row| row.id == *id);
        out.extend(added.flat_map(|row| {
            let sign = Span::styled("+", theme.quiet_style());
            wide_row(sign, row, false, width, theme)
        }));
    } else {
        out.extend(found(&call, width, theme));
    }
    for why in &call.trouble {
        let mut row = Vec::new();
        place(&mut row, EDGE, [mark(Mark::Failed, theme)]);
        place(&mut row, ID, [Span::raw(why.clone())]);
        out.extend(fit(row, width, ID));
    }
    if let Some(note) = &call.note {
        let note = Span::styled(note.clone(), theme.quiet_style());
        out.extend(sub(vec![note], ID, width));
    }
    Some(out)
}

fn table(call: &SpecCall, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let quiet = theme.quiet_style();
    let cell = |span: Span<'static>| TableCell {
        lines: vec![Line::from(span)],
    };
    let label = |word: &'static str| {
        let style = quiet.remove_modifier(Modifier::BOLD);
        cell(Span::styled(word, style))
    };
    let body = call.rows.iter().map(|row| {
        let check = row.check.clone().unwrap_or_default();
        vec![
            cell(mark(call.mark(row), theme)),
            cell(Span::styled(row.id.as_str().to_owned(), quiet)),
            cell(Span::styled(
                row.text.clone(),
                request(call.mark(row) == Mark::Failed, theme),
            )),
            cell(Span::styled(check, quiet)),
        ]
    });
    let header = ["", "", "Request", "Check"].map(label).to_vec();
    let columns = [Alignment::Left; 4];
    let room = width.saturating_sub(1);
    let drawn = crate::table::render(header, body.collect(), &columns, room, theme);
    // The shared table rules off every row; a checklist keeps the one under its header.
    let rule = |line: &Line<'_>| {
        line.spans
            .first()
            .is_some_and(|s| s.content.starts_with('├'))
    };
    let mut ruled = false;
    let kept = drawn
        .into_iter()
        .filter(|line| !rule(line) || !std::mem::replace(&mut ruled, true));
    kept.map(|mut line| {
        line.spans.insert(0, Span::raw(" "));
        line
    })
    .collect()
}

fn request(failed: bool, theme: &Theme) -> Style {
    let style = Style::default().fg(theme.text);
    match failed {
        true => style.add_modifier(Modifier::BOLD),
        false => style,
    }
}

fn found(call: &SpecCall, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let quiet = theme.quiet_style();
    let mut out = Vec::new();
    for told in [Mark::Passed, Mark::Unchecked] {
        let rows = call.rows.iter().filter(|row| call.mark(row) == told);
        let ids: Vec<&str> = rows.map(|row| row.id.as_str()).collect();
        if !ids.is_empty() {
            let mut row = Vec::new();
            place(&mut row, EDGE, [mark(told, theme)]);
            place(&mut row, ID, [Span::styled(ids.join(" "), quiet)]);
            out.extend(fit(row, width, ID));
        }
    }
    for row in &call.rows {
        let told = call.mark(row);
        if matches!(told, Mark::Failed | Mark::Metric) {
            out.extend(wide_row(mark(told, theme), row, true, width, theme));
        }
    }
    out
}

/// The request with its check beside it, or under it where the two leave each other no room.
fn wide_row(
    sign: Span<'static>,
    row: &SpecRow,
    check: bool,
    width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let mut opening = Vec::new();
    place(&mut opening, EDGE, [sign]);
    let id = Span::styled(row.id.as_str().to_owned(), theme.quiet_style());
    place(&mut opening, ID, [id]);
    let words = Span::styled(row.text.clone(), request(check && !row.metric, theme));
    let check = row.check.clone().filter(|_| check);
    let check = check.map(|check| Span::styled(check, Style::default().fg(theme.text)));
    let room = CHECK.saturating_sub(TEXT + 2);
    let beside = width >= WIDE && check.is_some();
    let left_room = if beside {
        room
    } else {
        width.saturating_sub(TEXT)
    };
    let left = crate::wrap::wrap_line(&Line::from(words), left_room.max(1), "");
    let right = match (&check, beside) {
        (Some(check), true) => {
            let room = width.saturating_sub(CHECK + 1);
            crate::wrap::wrap_line(&Line::from(check.clone()), room, "")
        }
        _ => Vec::new(),
    };
    let mut out = Vec::new();
    for at in 0..left.len().max(right.len()) {
        let mut line = std::mem::take(&mut opening);
        for (col, side) in [(TEXT, left.get(at)), (CHECK, right.get(at))] {
            if let Some(side) = side {
                place(&mut line, col, side.spans.iter().cloned());
            }
        }
        out.push(Line::from(line));
    }
    if let (Some(check), false) = (check, beside) {
        out.extend(sub(vec![check], TEXT, width));
    }
    out
}

/// The spec's resting line; none once every row passes on the files as they are.
pub(crate) fn pinned(call: &SpecCall, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    if call.rows.is_empty() || call.whole() {
        return Vec::new();
    }
    let mut row = head(call, 1, theme);
    let judged = call.rows.iter().filter(|row| !row.metric);
    let beads = judged.map(|row| match call.mark(row) {
        Mark::Passed => Span::styled("●", Style::default().fg(theme.success)),
        Mark::Failed => Span::styled("●", Style::default().fg(theme.error)),
        Mark::Stale => Span::styled("●", theme.quiet_style()),
        Mark::Unchecked | Mark::Metric => Span::styled("○", theme.quiet_style()),
    });
    if call.count().1 <= BEADS_MAX {
        row.push(Span::raw("  "));
        row.extend(beads);
    }
    let said = match (call.trouble.first(), call.first()) {
        (Some(why), _) => (Mark::Failed, why.clone()),
        (None, Some(first)) => (call.mark(first), first.text.clone()),
        (None, None) => (Mark::Stale, "Stale".to_owned()),
    };
    row.push(Span::raw("  "));
    row.push(mark(said.0, theme));
    row.push(Span::raw(" "));
    row.push(Span::styled(said.1, Style::default().fg(theme.text)));
    vec![crate::wrap::fit(Line::from(row), width)]
}
