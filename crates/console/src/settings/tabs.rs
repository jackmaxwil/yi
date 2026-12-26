//! The tab strip along the top of the settings pane.

use ratatui::style::Modifier;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use yi_tui::colors::Theme;

use super::{PROVIDERS, Settings, tab_name};

/// The strip's pieces and the tab each selects, so the drawn strip and its click targets agree.
pub(super) fn strip(settings: &Settings, width: usize) -> Vec<(String, Option<usize>)> {
    let span = |first: usize, last: usize| -> usize {
        let names: usize = (first..=last).map(|i| tab_name(i).chars().count()).sum();
        names + (last - first) + 6
    };
    let (mut first, mut last) = (settings.tab, settings.tab);
    loop {
        let right = (last < PROVIDERS && span(first, last + 1) <= width).then(|| last + 1);
        last = right.unwrap_or(last);
        let left = first.checked_sub(1).filter(|lo| span(*lo, last) <= width);
        first = left.unwrap_or(first);
        if right.is_none() && left.is_none() {
            break;
        }
    }
    let mut pieces = vec![((if first > 0 { "‹ " } else { "  " }).to_owned(), None)];
    for index in first..=last {
        if index > first {
            pieces.push((" ".to_owned(), None));
        }
        let name = if index == settings.tab {
            format!(" {} ", tab_name(index))
        } else {
            tab_name(index).to_owned()
        };
        pieces.push((name, Some(index)));
    }
    pieces.push(((if last < PROVIDERS { " ›" } else { "" }).to_owned(), None));
    pieces
}

pub(super) fn tab_bar(settings: &Settings, width: usize, theme: &Theme) -> Line<'static> {
    let chip = Style::default()
        .fg(theme.text)
        .bg(theme.selection_bg())
        .add_modifier(Modifier::BOLD);
    let spans = strip(settings, width).into_iter().map(|(text, tab)| {
        let current = tab == Some(settings.tab);
        Span::styled(text, if current { chip } else { theme.dim_style() })
    });
    Line::from(spans.collect::<Vec<_>>())
}
