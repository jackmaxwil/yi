//! The sources a run of read-only calls touched: one dim row in every mode but verbose, which
//! opens it into the per-call block.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::cell::{
    ToolCell, ToolStatus, TranscriptMode, explore_verb, glyph, subject_of, subject_spans,
};
use crate::colors::Theme;
use crate::wrap::wrap_line;

const EXPLORED_CAP: usize = 32;
/// Fixed, not measured: a width read off one run would leave two adjacent
/// Explored blocks with their subjects in different columns.
const VERB_WIDTH: usize = 6;

pub(crate) fn lines(
    rows: &[ToolCell],
    width: usize,
    theme: &Theme,
    mode: TranscriptMode,
) -> Vec<Line<'static>> {
    if rows.is_empty() {
        return Vec::new();
    }
    if mode != TranscriptMode::Verbose {
        return vec![citation_row(rows, width, theme)];
    }
    let head = Line::from(vec![
        Span::styled(
            "✱ Explored",
            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!(" ×{}", rows.len()), theme.muted_style()),
    ]);
    let inner = crate::card::body_width(width);
    let mut out = Vec::new();
    for row in rows.iter().take(EXPLORED_CAP) {
        let verb = explore_verb(&row.name).unwrap_or("Ran");
        let mut spans = vec![Span::styled(
            format!("{verb:<VERB_WIDTH$} "),
            Style::default().fg(theme.accent),
        )];
        let short = subject_of(&row.name, &row.summary);
        let style = Style::default().fg(theme.text);
        let digest = row.digest.as_ref().map_or(0, |digest| digest.width() + 2);
        let room = inner.saturating_sub(VERB_WIDTH + 1 + digest);
        match crate::links::subject(row, Some(short), (room, 0), theme, style) {
            Some(path) => spans.extend(path),
            None => spans.extend(subject_spans(&row.name, short, theme, style)),
        }
        if let Some(digest) = &row.digest {
            spans.push(Span::styled(format!("  {digest}"), theme.dim_style()));
        }
        out.extend(wrap_line(&Line::from(spans), inner, "        "));
    }
    if let Some(extra) = rows.len().checked_sub(EXPLORED_CAP).filter(|n| *n > 0) {
        out.push(Line::from(Span::styled(
            format!("… {extra} more"),
            theme.dim_style(),
        )));
    }
    crate::card::card(head, &[], out, width, theme, (ToolStatus::Done, usize::MAX))
}

fn citation_row(rows: &[ToolCell], width: usize, theme: &Theme) -> Line<'static> {
    let dim = theme.dim_style();
    let lead = |index: usize, row: &ToolCell| {
        let gap = if index == 0 { "" } else { "  " };
        format!("{gap}{} ", glyph(&row.name))
    };
    // The row holds what the names as called hold; a whole path takes only what they leave.
    let (mut used, mut shown) = (0_usize, 0_usize);
    for (index, row) in rows.iter().enumerate() {
        let piece = lead(index, row).width() + subject_of(&row.name, &row.summary).width();
        let hidden = rows.len().saturating_sub(index).saturating_sub(1);
        if index > 0 && used + piece + tail_of(hidden).width() > width {
            break;
        }
        used += piece;
        shown = index.saturating_add(1);
    }
    let tail = tail_of(rows.len().saturating_sub(shown));
    let mut spare = width.saturating_sub(used + tail.width());
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (index, row) in rows.iter().take(shown).enumerate() {
        let lead = lead(index, row);
        let short = subject_of(&row.name, &row.summary);
        let called = short
            .width()
            .min(width.saturating_sub(lead.width() + tail.width()));
        let subject = match crate::links::subject(row, Some(short), (called + spare, 0), theme, dim)
        {
            // The dim row keeps one tone: the link is the only thing a path span adds.
            Some(mut path) => {
                for span in &mut path {
                    span.style = Style {
                        underline_color: span.style.underline_color,
                        ..dim
                    };
                }
                path
            }
            None => vec![Span::styled(short.to_owned(), dim)],
        };
        let drawn: usize = subject.iter().map(Span::width).sum();
        spare = spare.saturating_sub(drawn.saturating_sub(called));
        spans.push(Span::styled(lead, dim));
        spans.extend(subject);
    }
    let room = width.saturating_sub(tail.width());
    spans = crate::wrap::fit(Line::from(spans), room).spans;
    spans.push(Span::styled(tail, dim));
    Line::from(spans)
}

/// A cut names what it hid, at the cut: `+N` is the calls the row could not carry.
fn tail_of(hidden: usize) -> String {
    if hidden == 0 {
        return String::new();
    }
    format!(" +{hidden}")
}
