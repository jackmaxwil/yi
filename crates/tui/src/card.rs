//! The call card: the head with its chips flush right on the first row, and the body rows
//! under it beside a rail.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::cell::ToolStatus;
use crate::colors::Theme;
use crate::wrap::{flatten_spans, rebuild, take_cells, wrap_line};

pub const RAIL: &str = "│ ";
const INSET: &str = "  ";
const GAP: usize = 2;

/// A number that carries the colour and a unit that does not: `412` bright, `lines` dim.
pub struct Chip {
    pub value: String,
    pub unit: String,
    pub style: Style,
}

impl Chip {
    pub fn new(value: impl Into<String>, unit: &str, style: Style) -> Self {
        Self {
            value: value.into(),
            unit: unit.to_owned(),
            style,
        }
    }

    pub fn count(count: usize, noun: &str, theme: &Theme) -> Self {
        let unit = if count == 1 {
            noun.to_owned()
        } else {
            format!("{noun}s")
        };
        Self::new(count.to_string(), &unit, Style::default().fg(theme.text))
    }

    /// Dim under a second, amber past one, red past ten: the wait is the story.
    pub fn elapsed(ms: u64, theme: &Theme) -> Option<Self> {
        if ms == 0 {
            return None;
        }
        let style = if ms >= 10_000 {
            Style::default().fg(theme.error)
        } else if ms >= 1_000 {
            Style::default().fg(theme.warning)
        } else {
            theme.dim_style()
        };
        Some(Self::new(crate::cell::elapsed_label(ms), "", style))
    }

    /// Zero is the expected outcome and says nothing; a nonzero code is the story.
    pub fn exit(code: i64, theme: &Theme) -> Option<Self> {
        (code != 0).then(|| {
            Self::new(
                format!("exit {code}"),
                "",
                Style::default()
                    .fg(theme.error)
                    .add_modifier(Modifier::BOLD),
            )
        })
    }
}

pub(crate) fn call_style(theme: &Theme, status: ToolStatus) -> Style {
    match status {
        ToolStatus::Awaiting => Style::default().fg(theme.warning),
        ToolStatus::Failed => Style::default().fg(theme.error),
        ToolStatus::Denied => theme.muted_style().add_modifier(Modifier::CROSSED_OUT),
        ToolStatus::Running | ToolStatus::Done => Style::default().fg(theme.text),
    }
}

pub fn body_width(width: usize) -> usize {
    width.saturating_sub(RAIL.width()).max(1)
}

fn line_width(line: &Line<'_>) -> usize {
    line.spans
        .iter()
        .map(|span| span.content.as_ref().width())
        .sum()
}

fn chip_spans(chips: &[Chip], theme: &Theme) -> (Vec<Span<'static>>, usize) {
    let mut spans = Vec::new();
    let mut used = 0;
    for (index, chip) in chips.iter().enumerate() {
        if index > 0 {
            spans.push(Span::raw(" ".repeat(GAP)));
            used += GAP;
        }
        spans.push(Span::styled(chip.value.clone(), chip.style));
        used += chip.value.width();
        if !chip.unit.is_empty() {
            spans.push(Span::styled(format!(" {}", chip.unit), theme.dim_style()));
            used += chip.unit.width() + 1;
        }
    }
    (spans, used)
}

/// The columns [`card`] keeps free on the head's first row for `chips`.
pub(crate) fn chips_width(chips: &[Chip], theme: &Theme) -> usize {
    match chip_spans(chips, theme).1 {
        0 => 0,
        width => width.saturating_add(GAP),
    }
}

/// The head keeps `head_rows` rows and counts the rest; its chips sit flush right on its first
/// row, which every head row leaves room for. The rail runs beside the body, never the head.
pub fn card(
    head: Line<'static>,
    chips: &[Chip],
    body: Vec<Line<'static>>,
    width: usize,
    theme: &Theme,
    (status, head_rows): (ToolStatus, usize),
) -> Vec<Line<'static>> {
    let inner = width.max(1);
    let (chip_row, chip_width) = chip_spans(chips, theme);
    let reserve = match chip_width {
        0 => 0,
        chips => chips.saturating_add(GAP),
    };
    let measure = inner.saturating_sub(reserve).max(1);
    let mut rows = wrap_line(&head, measure, INSET);
    let folded = rows.len().saturating_sub(head_rows.max(1));
    if folded > 0 {
        rows.truncate(head_rows.max(1));
        let note = format!(" … +{}", crate::cell::count_label(folded, "row"));
        if let Some(last) = rows.pop() {
            let cells = flatten_spans(&last.spans);
            let room = measure.saturating_sub(note.width());
            let mut kept = rebuild(take_cells(&cells, room), None);
            kept.spans.push(Span::styled(note, theme.muted_style()));
            rows.push(kept);
        }
    }
    if chip_width > 0
        && let Some(first) = rows.first_mut()
    {
        let used = line_width(first);
        first.spans.push(Span::raw(
            " ".repeat(inner.saturating_sub(used.saturating_add(chip_width))),
        ));
        first.spans.extend(chip_row);
    }
    let rail = match status {
        ToolStatus::Failed | ToolStatus::Denied => Style::default().fg(theme.error),
        _ => theme.dim_style(),
    };
    for row in body {
        let ground = if theme.result_color {
            theme.user_style()
        } else {
            Style::default()
        };
        let used = line_width(&row) + RAIL.width();
        let mut spans = vec![Span::styled(RAIL, ground.patch(rail))];
        spans.extend(
            row.spans
                .into_iter()
                .map(|span| Span::styled(span.content, ground.patch(row.style).patch(span.style))),
        );
        if theme.result_color {
            spans.push(Span::styled(" ".repeat(inner.saturating_sub(used)), ground));
        }
        rows.push(Line::from(spans));
    }
    rows
}
