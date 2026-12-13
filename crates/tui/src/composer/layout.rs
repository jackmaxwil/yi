//! The box's rows: word-wrapped by display width, and the row a cursor sits on.

use unicode_width::UnicodeWidthChar;

/// Invariant: each step is about the golden ratio past the last, so a long paste moves the
/// layout a handful of times rather than once per row.
pub(super) const GROWTH: [usize; 10] = [1, 2, 3, 5, 8, 13, 21, 34, 55, 89];

/// Incident: the textarea counted logical lines, so a long paragraph sat on one row and
/// scrolled sideways. Rows here are `(line, start char, end char)`, word-wrapped by display width.
pub(super) fn wrap(lines: &[String], width: usize) -> Vec<(usize, usize, usize)> {
    let mut rows = Vec::new();
    for (line, text) in lines.iter().enumerate() {
        let (mut start, mut used, mut space) = (0, 0, None);
        for (at, ch) in text.chars().enumerate() {
            let cells = cell_width(ch);
            if used + cells > width && at > start {
                let cut = space.filter(|&cut| cut > start).unwrap_or(at);
                rows.push((line, start, cut));
                used = text.chars().skip(cut).take(at - cut).map(cell_width).sum();
                start = cut;
                space = None;
            }
            used += cells;
            if ch == ' ' {
                space = Some(at + 1);
            }
        }
        rows.push((line, start, text.chars().count()));
    }
    rows
}

/// Invariant: the width [`crate::transcript::show_controls`] gives the char, or wrapping and the
/// cursor drift from the row the render draws.
pub(super) fn cell_width(ch: char) -> usize {
    match ch {
        '\t' => crate::markdown::TAB_STOP,
        c if c.is_control() => 1,
        c => c.width().unwrap_or(0),
    }
}

pub(super) fn cursor_row(rows: &[(usize, usize, usize)], line: usize, col: usize) -> usize {
    rows.iter()
        .rposition(|&(l, start, _)| l == line && start <= col)
        .unwrap_or(0)
}

pub(super) fn width_of(text: Option<&String>, from: usize, to: usize) -> usize {
    text.map_or(0, |text| {
        text.chars()
            .skip(from)
            .take(to.saturating_sub(from))
            .map(cell_width)
            .sum()
    })
}
