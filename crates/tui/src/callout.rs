use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;
use yi_types::notice::Level;

use crate::cell::CALLOUT_RAIL;
use crate::colors::Theme;
use crate::wrap::wrap_line;

/// How each kind looks here: its colour, the desktop app having its own.
fn tone(level: Level, theme: &Theme) -> Style {
    let hue = |color| Style::default().fg(color);
    match level {
        Level::Failed => hue(theme.error),
        Level::Refused => hue(theme.orange),
        Level::Warning => hue(theme.warning),
        Level::NeedsYou => hue(theme.teal),
        Level::Advice => hue(theme.accent),
        Level::Note => theme.quiet_style(),
        Level::Model => theme.muted_style(),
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
    let (mark, tone, yours) = (level.mark(), tone(level, theme), level.yours());
    let head = match level.shown(source) {
        "" => format!("{mark} "),
        word => format!("{mark} {word:<8} "),
    };
    let (lead, body, rest) = if yours {
        let rail = Span::styled(format!("  {CALLOUT_RAIL} "), tone);
        let said = Style::default().fg(theme.text);
        let rest = match level {
            Level::Advice => said,
            _ => theme.muted_style(),
        };
        (rail, said, rest)
    } else {
        (Span::raw("    "), tone, tone)
    };
    let indent = " ".repeat(head.width());
    let inner = width.saturating_sub(4);
    let mut out = Vec::new();
    for (at, row) in yi_types::notice::rows(source, text).into_iter().enumerate() {
        let room = tag.filter(|_| at == 0).map_or(0, |tag| tag.width() + 2);
        let spans = match at {
            0 => {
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

pub(crate) fn said(source: &str, text: String) -> crate::cell::Cell {
    let source = source.to_owned();
    crate::cell::Cell::Advisory { source, text }
}
