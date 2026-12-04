use ratatui::style::Modifier;
use ratatui::text::{Line, Span};

use crate::cell::{TranscriptMode, count_label, elapsed_label};
use crate::colors::Theme;
use crate::markdown;
use crate::wrap::wrap_line;

fn thought_style(theme: &Theme) -> ratatui::style::Style {
    let style = theme.file_or(crate::colors::Over::Thinking, theme.dim_style());
    style.add_modifier(Modifier::ITALIC)
}

const THOUGHT_INDENT: &str = "  ";
const FOLDED: &str = " · ctrl+o";

/// Invariant: ctrl+o advertises itself only where one press reaches the verbose view, which is
/// Thinking mode; Normal needs two presses and Verbose is already there.
pub(crate) fn fold_hint(mode: TranscriptMode) -> &'static str {
    if mode == TranscriptMode::Thinking {
        FOLDED
    } else {
        ""
    }
}

/// A thought's one-line face, `thought · 24s · 8.3k chars · ctrl+o`, counted, never summarised;
/// `cut` names what it hides from ctrl+o's verbose view, `took` the live ms replay lacks.
pub fn head(
    word: &str,
    markdown: &str,
    took: Option<u64>,
    cut: &str,
    theme: &Theme,
) -> Line<'static> {
    let style = thought_style(theme);
    let measure = measure(markdown, took).replacen(' ', " · ", 1);
    Line::from(Span::styled(format!("  {word}{measure}{cut}"), style))
}

pub(crate) const SIGN: char = '∴';

fn measure(markdown: &str, took: Option<u64>) -> String {
    let chars = markdown.chars().count();
    let size = match chars {
        0..1000 => count_label(chars, "char"),
        _ => format!("{}.{}k chars", chars / 1000, chars % 1000 / 100),
    };
    match took {
        Some(ms) => format!(" {} · {size}", elapsed_label(ms)),
        None => format!(" {size}"),
    }
}

/// Reasoning prose, dim and italic, with nothing over it: the style is the label. `header`
/// is false past the first slice, so a thought streamed in paragraphs opens one blank, not many.
pub fn lines(
    markdown: &str,
    took: Option<u64>,
    width: usize,
    theme: &Theme,
    mode: TranscriptMode,
    header: bool,
) -> Vec<Line<'static>> {
    let style = thought_style(theme);
    if mode != TranscriptMode::Verbose {
        // `∴ thought · 24s · 8.3k chars`: the row a press or ctrl+o opens where it stands.
        let measure = measure(markdown, took).replacen(' ', " · ", 1);
        let said = Span::styled(format!("{SIGN} thought{measure}"), theme.muted_style());
        return vec![Line::from(vec![Span::raw("  "), said])];
    }
    let mut out = Vec::new();
    if header {
        out.push(Line::default());
    }
    // Rendered two columns narrow, matching the indent below: a full-width row wrapped again.
    // Plain, since the restyle drops syntax colour; untrimmed, since a row's lead is its nesting.
    for line in markdown::render_plain(markdown, width.saturating_sub(THOUGHT_INDENT.len()), theme)
    {
        let text: String = line
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect::<String>();
        out.extend(wrap_line(
            &Line::from(Span::styled(format!("{THOUGHT_INDENT}{text}"), style)),
            width,
            THOUGHT_INDENT,
        ));
    }
    out
}
