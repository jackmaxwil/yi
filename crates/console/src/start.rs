//! What an empty chat or notebook pane shows above its composer, and the sessions to go back to.
//! It names no key: the hint row and the header are each action's one place on screen.

use std::cmp::Reverse;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};
use yi_tui::colors::Theme;

use crate::app::App;
use crate::hit::Hit;
use crate::layout::PaneId;
use crate::model::{PaneContent, SessionId, now_ms};

const WIDTH: u16 = 44;
const RECENT: usize = 5;

type Row = (Line<'static>, Option<Hit>);

/// Named sessions other than `own`, newest first, each with the sidebar index a press opens.
fn recent_rows(app: &App, own: Option<&SessionId>, width: usize, theme: &Theme) -> Vec<Row> {
    let mut named: Vec<_> = (app.state.sessions.values())
        .filter(|row| row.name.is_some() && Some(&row.id) != own)
        .collect();
    named.sort_by_key(|row| Reverse(row.recency()));
    let now = now_ms();
    let room = width.saturating_sub(8);
    named
        .into_iter()
        .filter_map(|row| {
            let index = app.state.order.iter().position(|id| *id == row.id)?;
            let age = crate::sidebar::age(now.saturating_sub(row.recency()) / 1000);
            let label: String = row.label().chars().take(room).collect();
            let line = Line::from(vec![
                Span::styled(format!("{label:<room$} "), Style::default().fg(theme.text)),
                Span::styled(format!("{age:>4}"), theme.dim_style()),
            ]);
            Some((line, Some(Hit::Session(index))))
        })
        .take(RECENT)
        .collect()
}

fn blank() -> Row {
    (Line::default(), None)
}

fn paint(app: &mut App, buffer: &mut Buffer, area: Rect, rows: Vec<Row>) {
    let height = u16::try_from(rows.len())
        .unwrap_or(u16::MAX)
        .min(area.height);
    let width = WIDTH.min(area.width);
    let x = area.x.saturating_add(area.width.saturating_sub(width) / 2);
    let top = area
        .y
        .saturating_add(area.height.saturating_sub(height) / 2);
    let words_only = rows.iter().all(|(_, hit)| hit.is_none());
    for (offset, (line, hit)) in (0..height).zip(rows) {
        let line = if words_only { line.centered() } else { line };
        let rect = Rect::new(x, top.saturating_add(offset), width, 1);
        Paragraph::new(line).render(rect, buffer);
        if let (Some(hit), Some(hits)) = (hit, app.hits.as_mut()) {
            hits.controls.push((rect, hit));
        }
    }
}

fn title(lines: &[&'static str], theme: &Theme) -> Vec<Row> {
    let mut rows: Vec<Row> = lines
        .iter()
        .map(|text| (Line::styled(*text, theme.muted_style()), None))
        .collect();
    rows.push(blank());
    rows
}

/// A chat whose transcript is empty paints this in the `rows` above its composer.
pub(crate) fn chat(
    app: &mut App,
    buffer: &mut Buffer,
    inner: Rect,
    pane: PaneId,
    blank_rows: Option<u16>,
    theme: &Theme,
) {
    let Some(rows) = blank_rows else { return };
    let own = app
        .state
        .panes
        .get(&pane)
        .and_then(|pane| pane.session())
        .cloned();
    let mut all = title(&["ask below"], theme);
    let recent = recent_rows(app, own.as_ref(), usize::from(WIDTH), theme);
    if !recent.is_empty() {
        all.push((Line::styled("recent", theme.dim_style()), None));
        all.extend(recent);
    }
    paint(
        app,
        buffer,
        Rect {
            height: rows,
            ..inner
        },
        all,
    );
}

/// A notebook with no cells yet.
pub(crate) fn notebook(
    app: &mut App,
    buffer: &mut Buffer,
    pane: PaneId,
    inner: Rect,
    theme: &Theme,
) {
    let empty = match app.state.panes.get(&pane).map(|pane| &pane.content) {
        Some(PaneContent::Notebook { session, .. }) => session
            .as_ref()
            .is_none_or(|id| crate::panes::notebook_cells(&app.state.notebooks, id).is_empty()),
        _ => false,
    };
    if !empty {
        return;
    }
    let all = title(
        &["no kernel cells yet", "they appear as the agent computes"],
        theme,
    );
    paint(app, buffer, inner, all);
}
