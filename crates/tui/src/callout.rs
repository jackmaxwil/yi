use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;
use yi_types::status_mark::StatusMark;

use crate::cell::CALLOUT_RAIL;
use crate::colors::Theme;
use crate::wrap::wrap_line;

/// What a notice asks of its reader. The first four are for the person and draw on the rail;
/// a note is information, and `Model` is host text the model reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Failed,
    Refused,
    Warning,
    NeedsYou,
    Note,
    Model,
}

const CLASSES: [&str; 6] = [
    "refusal",
    "tool",
    "provider",
    "transport",
    "invariant",
    "harness",
];

/// The error class a refused or failed start carries as its last word: `[refusal:lane]`.
fn class(text: &str) -> Option<(&str, &str, &str)> {
    let (said, tag) = text.trim_end().strip_suffix(']')?.rsplit_once('[')?;
    let (kind, detail) = tag.split_once(':')?;
    CLASSES.contains(&kind).then_some((said, kind, detail))
}

impl Level {
    /// Invariant: a kind is read from what the notice carries, its source word, its error class
    /// or its advisory severity, and never guessed from its prose.
    fn of<'a>(source: Option<&str>, text: &'a str) -> (Self, Option<&'a str>) {
        let severity = || {
            text.split_once("severity=\"")?
                .1
                .split_once('"')
                .map(|(is, _)| is)
        };
        match source.and_then(|source| source.split([' ', '_']).next()) {
            Some("advisory") => match severity() {
                Some("hold") => (Self::NeedsYou, Some("hold")),
                Some("warn") => (Self::Warning, None),
                _ => (Self::Note, None),
            },
            Some("provider" | "editor") => (Self::Failed, None),
            Some("kernel" | "spend" | "cache" | "classifier" | "compaction" | "deadline") => {
                (Self::Warning, None)
            }
            Some(_) => (Self::Model, None),
            None => match class(text) {
                Some((_, "refusal", detail)) => (Self::Refused, Some(detail)),
                Some((_, _, detail)) => (Self::Failed, Some(detail)),
                None => (Self::Note, None),
            },
        }
    }

    /// The one table of how a kind looks: its mark, its own word, its colour, and the rail.
    fn look(self, theme: &Theme) -> (&'static str, &'static str, Style, bool) {
        let hue = |color| Style::default().fg(color);
        match self {
            Self::Failed => (StatusMark::Failed.glyph(), "failed", hue(theme.error), true),
            Self::Refused => ("⊘", "refused", hue(theme.orange), true),
            Self::Warning => ("▲", "warning", hue(theme.warning), true),
            Self::NeedsYou => (
                StatusMark::NeedsYou.glyph(),
                "needs you",
                hue(theme.teal),
                true,
            ),
            Self::Note => ("·", "", theme.quiet_style(), false),
            Self::Model => ("»", "", theme.muted_style(), false),
        }
    }
}

/// Injected text, whoever injected it, never reads as the user or as the agent: it carries its
/// kind's mark, and a notice for the person the callout rail as well.
pub(crate) fn callout(
    source: Option<&str>,
    text: &str,
    width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let (level, tag) = Level::of(source, text);
    let (mark, word, tone, yours) = level.look(theme);
    let word = source.map_or(word, |source| source.split('_').next().unwrap_or(source));
    let head = match word {
        "" => format!("{mark} "),
        word => format!("{mark} {word:<8} "),
    };
    let (lead, body, rest) = if yours {
        let rail = Span::styled(format!("  {CALLOUT_RAIL} "), tone);
        let said = Style::default().fg(theme.text);
        (rail, said, theme.muted_style())
    } else {
        (Span::raw("    "), tone, tone)
    };
    let said = match (source, class(text)) {
        (None, Some((said, ..))) => said,
        _ => text,
    };
    let indent = " ".repeat(head.width());
    let inner = width.saturating_sub(4);
    let rows = said.lines().map(|row| match source {
        Some("advisory") => strip_tags(row),
        _ => row.trim().to_owned(),
    });
    let mut out = Vec::new();
    for (at, row) in rows
        .filter(|row| !row.is_empty() && !is_element_row(row))
        .enumerate()
    {
        let room = tag.filter(|_| at == 0).map_or(0, |tag| tag.width() + 2);
        let spans = match at {
            0 => {
                let own = format!("[{word}] ");
                let row = row.strip_prefix(&own).map_or(row.clone(), str::to_owned);
                let weight = if yours {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                };
                let head = Span::styled(head.clone(), tone.add_modifier(weight));
                vec![head, Span::styled(row, body)]
            }
            _ => vec![Span::raw(indent.clone()), Span::styled(row, rest)],
        };
        let wrapped = wrap_line(&Line::from(spans), inner.saturating_sub(room), &indent);
        for (nth, wrapped) in wrapped.into_iter().enumerate() {
            let mut spans = vec![lead.clone()];
            spans.extend(wrapped.spans);
            if let Some(tag) = tag.filter(|_| at == 0 && nth == 0) {
                let used: usize = spans.iter().map(|span| span.content.width()).sum();
                let gap = width.saturating_sub(used + tag.width());
                let tag = format!("{}{tag}", " ".repeat(gap));
                spans.push(Span::styled(tag, theme.dim_style()));
            }
            out.push(Line::from(spans));
        }
    }
    out
}

/// The wrapper a producer puts round a body (`agent_message`, `reaped_child`) is one element.
fn is_element_row(row: &str) -> bool {
    row.strip_prefix('<')
        .and_then(|rest| rest.strip_suffix('>'))
        .is_some_and(|inner| !inner.contains(['<', '>']))
}

/// Advisories arrive as `<advisory …>text</advisory>` markup; the tags are
/// model-facing structure, not user content.
pub fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn said(source: &str, text: String) -> crate::cell::Cell {
    let source = source.to_owned();
    crate::cell::Cell::Advisory { source, text }
}
