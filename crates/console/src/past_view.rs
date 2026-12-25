//! A file's timeline in its editor's place: the changes on the left and what the picked one did
//! on the right, one under the other where the pane is narrow.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use yi_tui::colors::Theme;
use yi_tui::diffview::{self, DiffBudget};
use yi_tui::wrap::{fit, wrap_line};
use yi_types::history::{HistoryKind, HistoryRow};
use yi_types::past::{Against, Past};

use crate::model::{Drawn, Editor};

/// Below this the two stand one under the other: a side would hold no line of code whole.
const BESIDE: u16 = 100;
/// A row and the line under it.
const TALL: usize = 2;

/// A timeline as this console shows it.
pub struct PastPane {
    pub past: Past,
    /// The rows of the patch above the view.
    pub top: usize,
    first: usize,
    drawn: Drawn<(usize, Against, bool, u16)>,
    /// Where the last draw put each row.
    pub(crate) hits: Vec<(Rect, usize)>,
    pub(crate) page: usize,
    /// The file on disk, as the host last said it is.
    pub(crate) disk: Option<Option<String>>,
    pub(crate) again: Option<std::time::Instant>,
}

impl PastPane {
    pub(crate) fn new(path: &str, seek: Option<String>) -> Self {
        Self {
            past: Past::new(path, seek),
            top: 0,
            first: 0,
            drawn: None,
            hits: Vec::new(),
            page: 0,
            disk: None,
            again: None,
        }
    }

    /// What it draws moved.
    pub(crate) fn redraw(&mut self) {
        self.drawn = None;
    }

    pub(crate) fn picked(&mut self) {
        (self.top, self.drawn) = (0, None);
    }
}

pub(crate) fn keys(past: &Past) -> Vec<(&'static str, &'static str)> {
    let mut keys = Vec::new();
    if let Some(row) = past.row() {
        let other = match past.against() {
            Against::Before => "compare with the file now",
            Against::Now => "show what it changed",
        };
        keys.extend([("↑↓", "pick"), ("↵", row.back())]);
        if past.has_before() {
            keys.push(("b", "restore the one before"));
        }
        keys.push(("c", other));
        keys.push(("pgup pgdn", "scroll"));
    }
    keys.push(("esc", "back to the file"));
    keys
}

pub(crate) type Drew = (Vec<Line<'static>>, Option<(usize, usize)>);

pub(crate) fn view(editor: &mut Editor, inner: Rect, now: u64, theme: &Theme) -> Option<Drew> {
    let pane = editor.past.as_mut()?;
    pane.hits.clear();
    let height = usize::from(inner.height);
    if let Some(instead) = pane.past.instead() {
        let mut out = vec![Line::styled(instead.to_owned(), theme.muted_style())];
        out.extend(notes(&pane.past, usize::from(inner.width), theme));
        out.truncate(height);
        return Some((out, None));
    }
    let (list, diff) = if inner.width >= BESIDE {
        let width = (inner.width.saturating_mul(2) / 5).clamp(36, 64);
        let rest = inner.width.saturating_sub(width).saturating_sub(2);
        let x = inner.x.saturating_add(width).saturating_add(2);
        (
            Rect { width, ..inner },
            Rect {
                x,
                width: rest,
                ..inner
            },
        )
    } else {
        let wants = pane.past.rows().len().saturating_mul(TALL);
        let rows = u16::try_from(wants).unwrap_or(u16::MAX);
        let tall = rows.min(inner.height.saturating_mul(2) / 5).max(2);
        let y = inner.y.saturating_add(tall).saturating_add(1);
        let left = inner.height.saturating_sub(tall).saturating_sub(1);
        (
            Rect {
                height: tall,
                ..inner
            },
            Rect {
                y,
                height: left,
                ..inner
            },
        )
    };
    let left = rows(pane, list, now, theme);
    let (right, extent) = change(pane, diff, theme);
    if diff.y != inner.y {
        let mut out = left;
        out.push(Line::styled(
            "─".repeat(usize::from(inner.width)),
            theme.dim_style(),
        ));
        out.extend(right);
        return Some((out, extent));
    }
    let (mut left, mut right) = (left.into_iter(), right.into_iter());
    let mut out = Vec::new();
    for _ in 0..height {
        let row = left.next().unwrap_or_default();
        let mut line = Line::from(flat(row, usize::from(list.width)));
        line.push_span(Span::styled("│ ", theme.dim_style()));
        let change = right.next().unwrap_or_default();
        line.spans.extend(flat(change, usize::from(diff.width)));
        out.push(line);
    }
    Some((out, extent))
}

/// A row's spans carrying its own ground, out to `width`, so it may share its line.
fn flat(line: Line<'static>, width: usize) -> Vec<Span<'static>> {
    let ground = line.style;
    let pad = width.saturating_sub(line.width());
    let spans = line.spans.into_iter();
    let mut spans: Vec<_> = spans
        .map(|span| Span::styled(span.content, ground.patch(span.style)))
        .collect();
    spans.push(Span::styled(" ".repeat(pad), ground));
    spans
}

fn notes(past: &Past, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let notes = past.notes("↓ on the last one lists more").into_iter();
    let notes = notes.map(|note| Line::styled(note, theme.dim_style()));
    notes
        .flat_map(|note| wrap_line(&note, width, "  "))
        .collect()
}

fn mark(row: &HistoryRow, theme: &Theme) -> Span<'static> {
    let (mark, color) = match row.kind {
        HistoryKind::Save | HistoryKind::Undo => ("●", theme.success),
        HistoryKind::Commit => ("◆", theme.warning),
        HistoryKind::Step | HistoryKind::Turn | HistoryKind::Other(_) => ("●", theme.accent),
    };
    Span::styled(mark, Style::default().fg(color))
}

fn counts(row: &HistoryRow, theme: &Theme) -> Vec<Span<'static>> {
    let (Some(added), Some(removed)) = (row.added, row.removed) else {
        return Vec::new();
    };
    vec![
        Span::styled(format!("+{added}"), Style::default().fg(theme.success)),
        Span::styled(format!(" −{removed}"), Style::default().fg(theme.error)),
    ]
}

/// The list, moved only as far as keeps the picked row in view.
fn rows(pane: &mut PastPane, area: Rect, now: u64, theme: &Theme) -> Vec<Line<'static>> {
    let (width, height) = (usize::from(area.width), usize::from(area.height));
    let notes = notes(&pane.past, width, theme);
    let (total, picked) = (pane.past.rows().len(), pane.past.picked());
    let fits = (height / TALL).max(1);
    let last = total.saturating_sub(1);
    // The notes stand after the last row, so the view goes on past it to them.
    let after = if picked == last {
        notes.len().div_ceil(TALL)
    } else {
        0
    };
    let least = picked
        .saturating_add(after)
        .saturating_add(1)
        .saturating_sub(fits);
    pane.first = pane.first.max(least).min(picked);
    let mut out = Vec::new();
    for (index, row) in pane.past.rows().iter().enumerate().skip(pane.first) {
        if out.len() >= height {
            break;
        }
        let y = area
            .y
            .saturating_add(u16::try_from(out.len()).unwrap_or(u16::MAX));
        pane.hits.push((Rect::new(area.x, y, area.width, 2), index));
        let on = index == picked;
        let ground = if on {
            Style::default().bg(theme.selection_bg())
        } else {
            Style::default()
        };
        let weight = if on {
            Modifier::BOLD
        } else {
            Modifier::empty()
        };
        let counts = counts(row, theme);
        let taken: usize = counts.iter().map(Span::width).sum();
        let bold = Style::default().fg(theme.text).add_modifier(weight);
        let title = Line::from(vec![
            mark(row, theme),
            Span::styled(format!(" {}", row.title), bold),
        ]);
        let mut line = fit(title, width.saturating_sub(taken).saturating_sub(2));
        let gap = width
            .saturating_sub(taken)
            .saturating_sub(line.width())
            .saturating_sub(1);
        line.push_span(" ".repeat(gap));
        line.spans.extend(counts);
        out.push(line.style(ground));
        let ago = crate::sidebar::age(now.saturating_sub(row.at) / 1000);
        let under = Line::raw(format!("  {ago} ago · {}", row.under()));
        out.push(fit(under, width).style(ground.patch(theme.muted_style())));
    }
    if pane.first.saturating_add(fits) > last {
        out.extend(notes);
    }
    out.truncate(height);
    out
}

fn change(pane: &mut PastPane, area: Rect, theme: &Theme) -> Drew {
    let (width, height) = (usize::from(area.width), usize::from(area.height));
    let (at, against) = (pane.past.picked(), pane.past.against());
    let key = (at, against, pane.past.patch().is_some(), area.width);
    let past = &pane.past;
    let all = crate::panes::cached(&mut pane.drawn, key, theme.palette(), || {
        let strong = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
        let Some(row) = past.row() else {
            return Vec::new();
        };
        let mut out = wrap_line(&Line::styled(row.title.clone(), strong), width, "");
        // The list cuts a long name short.
        if let Some(from) = row.renamed_from() {
            let from = Line::styled(format!("Renamed from {from}"), theme.muted_style());
            out.extend(wrap_line(&from, width, ""));
        }
        let what = match against {
            Against::Before => "What this change did",
            Against::Now => "− is that version, + is the file now",
        };
        out.push(Line::styled(what, theme.muted_style()));
        let words = row.note.iter().map(String::as_str);
        let (patch, words): (_, Vec<&str>) = match past.patch() {
            None => (None, vec!["Reading…"]),
            Some(Err(why)) => (None, words.chain([why]).collect()),
            Some(Ok(told)) => (
                told.patch.as_deref(),
                words.chain(told.notes.iter().map(String::as_str)).collect(),
            ),
        };
        for word in words {
            let word = Line::styled(word.to_owned(), theme.dim_style());
            out.extend(wrap_line(&word, width, "  "));
        }
        out.push(Line::default());
        if let Some(patch) = patch {
            let drawn = diffview::render(patch, width, theme, DiffBudget::FULL);
            match drawn.is_empty() {
                true => out.push(Line::styled("The two are the same", theme.muted_style())),
                false => out.extend(drawn),
            }
        }
        out
    });
    pane.page = height.saturating_sub(1).max(1);
    pane.top = pane.top.min(all.len().saturating_sub(height));
    let shown = all.iter().skip(pane.top).take(height).cloned().collect();
    (shown, (all.len() > height).then_some((all.len(), pane.top)))
}

/// Each row the last draw laid out is a control, for this frame's panels only.
pub(crate) fn offer(app: &mut crate::app::App) {
    let mut found = Vec::new();
    for id in crate::hit::drawn(app) {
        let content = app.state.panes.get(&id).map(|pane| &pane.content);
        if let Some(crate::model::PaneContent::Editor(tabs)) = content
            && let Some(past) = &tabs.past
        {
            let rows = past.hits.iter();
            found.extend(rows.map(|(rect, row)| (*rect, crate::hit::Hit::Past(id, *row))));
        }
    }
    crate::hit::offer(app, found);
}
