//! The command palette and the keys overlay: popups over the panes.
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use yi_tui::colors::{Theme, name_tile, tile_style_at};

use crate::app::App;
use crate::keys;
use crate::model::{Mode, SessionStatus};
use crate::render::{ViewState, label_of, status_style};

pub(crate) fn popup_in(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x.saturating_add(area.width.saturating_sub(width) / 2),
        y: area.y.saturating_add(1),
        width,
        height,
    }
}

const HOLDS: &str = " commands, chats, text in files";
/// What the rows share the popup with: its border, the words typed and the blank under them, and
/// a heading each for the actions, the sessions and the files.
const NOT_ROWS: u16 = 7;

pub(crate) const DISMISS: &str = " esc ✕ ";

pub(crate) fn dismiss_mark(popup: Rect) -> Rect {
    let width = u16::try_from(DISMISS.chars().count()).unwrap_or(7);
    Rect::new(
        popup.right().saturating_sub(width.saturating_add(1)),
        popup.y,
        width,
        1,
    )
}

/// Two cells, so a pinned name lines up with the rest.
fn pin_mark(app: &App, id: &crate::model::SessionId) -> String {
    match app.state.sessions.get(id).and_then(|row| row.pinned) {
        Some(_) => format!("{} ", yi_types::status_mark::PIN_MARK),
        None => "  ".to_owned(),
    }
}

pub(crate) fn render_navigator(
    app: &App,
    frame: &mut Frame<'_>,
    view: &ViewState,
    theme: &Theme,
) -> Option<Rect> {
    let Mode::Navigator { query, selected } = &app.state.mode else {
        return None;
    };
    let area = view.panes_area;
    let width = area.width.saturating_sub(8).clamp(44, 72).min(area.width);
    let height = area.height.saturating_sub(4).clamp(6, 22).min(area.height);
    let popup = popup_in(area, width, height);
    frame.render_widget(ratatui::widgets::Clear, popup);
    let block = ratatui::widgets::Block::bordered()
        .border_type(ratatui::widgets::BorderType::Rounded)
        .border_style(theme.muted_style())
        .title(" Command Palette ")
        .title_top(Line::from(DISMISS).right_aligned());
    let inner = usize::from(width.saturating_sub(4));
    let amber = Style::default().fg(theme.warning);
    let over = query.chars().count().saturating_sub(inner);
    let typed: String = query.chars().skip(over).collect();
    let mut lines = vec![
        Line::from(vec![
            Span::styled(" › ", amber),
            Span::styled(typed, Style::default().fg(theme.text)),
            Span::styled("▌", amber),
            Span::styled(if query.is_empty() { HOLDS } else { "" }, theme.dim_style()),
        ]),
        Line::default(),
    ];
    let entries = app.palette_entries(query);
    let visible = usize::from(height.saturating_sub(NOT_ROWS).max(1));
    let picked_index = (*selected).min(entries.len().saturating_sub(1));
    let first = picked_index.saturating_sub(visible.saturating_sub(1));
    let mut section: Option<&str> = None;
    for (index, entry) in entries.iter().enumerate().skip(first).take(visible) {
        let picked = index == picked_index;
        let marker = if picked { " ▸ " } else { "   " };
        let row_style = if picked {
            Style::default()
                .fg(theme.text)
                .bg(theme.selection_bg())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };
        let (heading, spans) = match entry {
            crate::app::PaletteEntry::Action { index } => {
                let Some(chord) = keys::CHORDS.get(*index) else {
                    continue;
                };
                let key = chord.key(app.cmd_hints);
                let pad =
                    inner.saturating_sub(chord.what.chars().count() + key.chars().count() + 4);
                (
                    "actions",
                    vec![
                        Span::styled(marker, row_style),
                        Span::styled(chord.what, row_style),
                        Span::styled(format!("{}{key}", " ".repeat(pad)), theme.muted_style()),
                    ],
                )
            }
            crate::app::PaletteEntry::Place(place) => (
                place.section,
                vec![
                    Span::styled(marker, row_style),
                    Span::styled(place.label.clone(), row_style),
                ],
            ),
            crate::app::PaletteEntry::Search => {
                let found = app.palette_search.as_deref();
                let found = found.map(crate::search_view::aside).unwrap_or_default();
                let what = format!("search files for {}", query.trim());
                let room = inner.saturating_sub(found.chars().count().saturating_add(4));
                let what = yi_tui::wrap::fit(Line::styled(what, row_style), room);
                let pad = " ".repeat(room.saturating_sub(what.width()));
                let mut spans = vec![Span::styled(marker, row_style)];
                spans.extend(what.spans);
                spans.push(Span::styled(format!("{pad}{found}"), theme.muted_style()));
                ("files", spans)
            }
            crate::app::PaletteEntry::Line(file, hit) => {
                let files = app.palette_search.as_deref();
                let file = files.and_then(|search| search.finder.files().get(*file));
                let Some((file, hit)) = file.and_then(|file| Some((file, file.hits.get(*hit)?)))
                else {
                    continue;
                };
                let name = file.path.rsplit('/').next().unwrap_or(&file.path);
                let at = format!("{name}:{}  ", hit.line);
                let room = inner.saturating_sub(at.chars().count());
                let mut spans = vec![
                    Span::styled(marker, row_style),
                    Span::styled(at, theme.muted_style()),
                ];
                spans.extend(crate::search_view::hit_spans(hit, true, room, theme));
                ("files", yi_tui::wrap::fit(Line::from(spans), inner).spans)
            }
            crate::app::PaletteEntry::Session(id) => {
                let row_status = app
                    .state
                    .sessions
                    .get(id)
                    .map_or(SessionStatus::Unknown, |row| row.status);
                let seed = app
                    .state
                    .sessions
                    .get(id)
                    .map_or_else(|| id.0.clone(), |row| row.seed().to_owned());
                let hue = app.accent_of(
                    &id.0,
                    app.state
                        .sessions
                        .get(id)
                        .map_or(&id.0, crate::avatar::hue_seed),
                );
                // Invariant: a palette row with no name yet reads as the session it is, never as
                // a blank line, and a shortened id beats a wrapped uuid.
                let label = label_of(&app.state.sessions, id, inner.saturating_sub(10));
                let label = if label.is_empty() {
                    id.0.chars().take(8).collect()
                } else {
                    label
                };
                (
                    "sessions",
                    vec![
                        Span::styled(marker, row_style),
                        Span::styled(name_tile(&seed), tile_style_at(hue)),
                        Span::styled(
                            format!(" {} ", row_status.glyph()),
                            status_style(theme, row_status),
                        ),
                        Span::styled(pin_mark(app, id), theme.dim_style()),
                        Span::styled(label, row_style),
                    ],
                )
            }
        };
        if section != Some(heading) {
            section = Some(heading);
            lines.push(Line::styled(format!(" {heading}"), theme.dim_style()));
        }
        let mut line = Line::from(spans);
        if picked {
            line = line.patch_style(Style::default().bg(theme.selection_bg()));
            let rest = usize::from(width.saturating_sub(2)).saturating_sub(line.width());
            line.push_span(Span::styled(" ".repeat(rest), row_style));
        }
        lines.push(line);
    }
    if entries.is_empty() {
        lines.push(Line::styled(
            "   nothing matches — `in path` starts a chat there, `attach name` adds one to the prompt, `e path` opens a file, `md path`, `diff path`, `nb`",
            theme.dim_style(),
        ));
    }
    frame.render_widget(Paragraph::new(lines).block(block), popup);
    Some(popup)
}
