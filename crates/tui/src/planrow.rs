//! A settled `plan` call as one row a change, in one grid: mark, word, step, title. Trouble is a
//! filled chip; what it says wraps under the title, never cut.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;
use unicode_width::UnicodeWidthStr;
use yi_types::plan::doc::{TODO_LABEL_MAX, TodoStateName};
use yi_types::plan_row::{Change, PlanCall, Standing};

use crate::cell::{ToolCell, ToolStatus, TranscriptMode, elapsed_label};
use crate::colors::Theme;

const MARK: usize = 2;
const WORD: usize = 4;
const STEP: usize = 19;
const TITLE: usize = 28;
/// Under this a sub-row's 28-column hang leaves too little room, so it hangs at the word.
const NARROW: usize = 60;
const SHOWN_STEPS: usize = 12;
/// Details keys the terminal UI writes beside the runtime's record, so a redraw needs no app.
pub(crate) const TOOK: &str = "planTook";
pub(crate) const TRIES: &str = "planTries";

/// A label cut to [`TODO_LABEL_MAX`] ends in a digest that keeps two rows apart; a person reads `…`.
pub fn title_of(label: &str) -> String {
    let bare = label.trim_end_matches('…');
    let digest = |tail: &str| tail.len() == 8 && tail.bytes().all(|b| b.is_ascii_hexdigit());
    let full = bare.chars().count() >= TODO_LABEL_MAX.saturating_sub(1);
    match bare
        .rsplit_once(' ')
        .filter(|(_, tail)| full && digest(tail))
    {
        Some((head, _)) => format!("{head}…"),
        None => label.to_owned(),
    }
}

pub(crate) fn width_of(spans: &[Span<'_>]) -> usize {
    let widths = spans.iter().map(|span| span.content.as_ref().width());
    widths.fold(0, usize::saturating_add)
}

/// Pads to `col`; content already past it keeps one blank before what follows.
pub(crate) fn place(
    row: &mut Vec<Span<'static>>,
    col: usize,
    spans: impl IntoIterator<Item = Span<'static>>,
) {
    let used = width_of(row);
    let pad = col.saturating_sub(used).max(usize::from(used > 0));
    if pad > 0 {
        row.push(Span::raw(" ".repeat(pad)));
    }
    row.extend(spans);
}

pub(crate) fn right(
    row: &mut Vec<Span<'static>>,
    note: Vec<Span<'static>>,
    width: usize,
) -> Option<Vec<Span<'static>>> {
    let (used, said) = (width_of(row), width_of(&note));
    let room = width.saturating_sub(used);
    if note.is_empty() || said.saturating_add(2) > room {
        return (!note.is_empty()).then_some(note);
    }
    row.push(Span::raw(" ".repeat(room.saturating_sub(said))));
    row.extend(note);
    None
}

pub(crate) fn fit(spans: Vec<Span<'static>>, width: usize, hang: usize) -> Vec<Line<'static>> {
    let line = Line::from(spans);
    if width_of(&line.spans) <= width {
        return vec![line];
    }
    crate::wrap::wrap_line(&line, width, &" ".repeat(hang.min(width.saturating_sub(1))))
}

pub(crate) fn sub(spans: Vec<Span<'static>>, col: usize, width: usize) -> Vec<Line<'static>> {
    let room = width.saturating_sub(col).max(1);
    let col = col.min(width.saturating_sub(1));
    crate::wrap::wrap_line(&Line::from(spans), room, "")
        .into_iter()
        .map(|line| {
            let mut spans = vec![Span::raw(" ".repeat(col))];
            spans.extend(line.spans);
            Line::from(spans)
        })
        .collect()
}

pub(crate) fn chip(text: &str, tone: Color) -> Span<'static> {
    let style = Style::default().fg(Color::Black).bg(tone);
    Span::styled(format!(" {text} "), style.add_modifier(Modifier::BOLD))
}

pub(crate) fn state_mark(state: &TodoStateName, theme: &Theme) -> Span<'static> {
    let tone = |color: Color| Style::default().fg(color);
    let (glyph, style) = match state {
        TodoStateName::Done => ("✓", tone(theme.success)),
        TodoStateName::Running => ("▶", tone(theme.accent)),
        TodoStateName::Blocked => ("?", tone(theme.warning)),
        TodoStateName::Failed => ("✕", tone(theme.error)),
        TodoStateName::Abandoned => ("–", theme.quiet_style()),
        TodoStateName::Pending | TodoStateName::Other(_) => ("○", theme.quiet_style()),
    };
    Span::styled(glyph, style)
}

pub(crate) fn loud_tone(standing: Standing, theme: &Theme) -> Color {
    match standing {
        Standing::Asks => theme.warning,
        _ => theme.error,
    }
}

fn change_mark(standing: Standing) -> &'static str {
    match standing {
        Standing::Asks => "?",
        Standing::Refused | Standing::Failed => "✕",
        Standing::Dropped => "–",
        Standing::Waits | Standing::Same => "·",
        Standing::Started => "▶",
        Standing::Finished => "✓",
        Standing::Added => "+",
        Standing::Reopened => "○",
    }
}

pub(crate) fn opening(change: &Change, theme: &Theme) -> Vec<Span<'static>> {
    let standing = change.standing();
    let mark = change_mark(standing);
    if standing.loud() {
        let words = format!("{mark} {}", change.verb());
        return vec![Span::raw(" "), chip(&words, loud_tone(standing, theme))];
    }
    let tone = match standing {
        Standing::Started => Style::default().fg(theme.accent),
        Standing::Finished => Style::default().fg(theme.success),
        _ => theme.quiet_style(),
    };
    let mut row = Vec::new();
    place(&mut row, MARK, [Span::styled(mark, tone)]);
    place(
        &mut row,
        WORD,
        [Span::styled(change.verb(), theme.quiet_style())],
    );
    row
}

pub(crate) fn lines(
    cell: &ToolCell,
    width: usize,
    theme: &Theme,
    mode: TranscriptMode,
) -> Option<Vec<Line<'static>>> {
    if cell.name == "spec" && mode != TranscriptMode::Verbose {
        return crate::specrow::lines(cell, width, theme);
    }
    let settled = matches!(cell.status, ToolStatus::Done | ToolStatus::Failed);
    if cell.name != "plan" || mode == TranscriptMode::Verbose || !settled {
        return None;
    }
    let call = PlanCall::read(&cell.details)?;
    // Invariant: an error that refused no row is said by the card, never as "No change".
    if cell.status == ToolStatus::Failed && call.changes.is_empty() {
        return None;
    }
    Some(draw(&call, &cell.details, width, theme))
}

fn hang(width: usize) -> usize {
    if width < NARROW { WORD } else { TITLE }
}

pub(crate) fn draw(
    call: &PlanCall,
    details: &Value,
    width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let mut changes: Vec<&Change> = call.changes.iter().collect();
    changes.sort_by_key(|change| (change.standing(), change.at));
    let quiet = theme.quiet_style();
    let mut out = Vec::new();
    if call.listed() {
        out.extend(made(call, width, theme));
        changes.retain(|change| change.standing() != Standing::Added);
    } else if changes.is_empty() {
        let mut row = Vec::new();
        place(&mut row, MARK, [Span::styled("·", quiet)]);
        place(&mut row, WORD, [Span::styled("No change", quiet)]);
        let count = format!("{} of {} done", call.done, call.total);
        place(&mut row, STEP, [Span::styled(count, quiet)]);
        out.extend(fit(row, width, hang(width)));
    }
    for change in changes {
        out.extend(change_rows(change, details, width, theme));
    }
    if call.listed() {
        out.extend(steps(call, width, theme));
    }
    out
}

fn made(call: &PlanCall, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let quiet = theme.quiet_style();
    let mut row = Vec::new();
    place(&mut row, MARK, [Span::styled("≡", quiet)]);
    let word = if call.goal.is_some() {
        "Plan made"
    } else {
        "Plan"
    };
    place(&mut row, WORD, [Span::styled(word, quiet)]);
    let count = crate::cell::count_label(usize::try_from(call.total).unwrap_or(0), "step");
    place(&mut row, STEP, [Span::styled(count, quiet)]);
    if let Some(goal) = &call.goal {
        place(&mut row, TITLE, [Span::styled(goal.clone(), plain(theme))]);
    }
    fit(row, width, hang(width))
}

fn plain(theme: &Theme) -> Style {
    Style::default().fg(theme.text)
}

fn steps(call: &PlanCall, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let quiet = theme.quiet_style();
    let changed = |label: &str| call.changes.iter().any(|c| c.label.as_str() == label);
    let mut out = Vec::new();
    for (place_at, step) in (1_usize..).zip(call.steps.iter().take(SHOWN_STEPS)) {
        let tone = match changed(step.label.as_str()) {
            true => plain(theme),
            false => quiet,
        };
        let mut row = Vec::new();
        place(&mut row, MARK, [state_mark(&step.state, theme)]);
        let number = match step.at {
            0 => place_at.to_string(),
            kept => kept.to_string(),
        };
        place(&mut row, STEP, [Span::styled(number, quiet)]);
        place(
            &mut row,
            TITLE,
            [Span::styled(title_of(step.label.as_str()), tone)],
        );
        let mut rows = fit(row, width, hang(width));
        if let ([only], false) = (rows.as_mut_slice(), step.after.is_empty()) {
            let after: Vec<String> = step.after.iter().map(u32::to_string).collect();
            let note = vec![Span::styled(format!("after {}", after.join(", ")), quiet)];
            let mut spans = std::mem::take(&mut only.spans);
            // A note that does not fit whole is left off: the order is in the numbers.
            let _ = right(&mut spans, note, width);
            only.spans = spans;
        }
        out.extend(rows);
    }
    let more = call.steps.len().saturating_sub(SHOWN_STEPS);
    if more > 0 {
        let said = crate::cell::count_label(more, "more step");
        out.extend(sub(vec![Span::styled(said, quiet)], hang(width), width));
    }
    out
}

fn took(details: &Value, label: &str) -> Option<u64> {
    details.get(TOOK)?.get(label)?.as_u64()
}

fn change_rows(
    change: &Change,
    details: &Value,
    width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let standing = change.standing();
    let quiet = theme.quiet_style();
    let mut row = opening(change, theme);
    place(
        &mut row,
        STEP,
        [Span::styled(
            format!("{} of {}", change.at, change.of),
            quiet,
        )],
    );
    let title = match standing.loud() {
        true => plain(theme).add_modifier(Modifier::BOLD),
        false => plain(theme),
    };
    place(
        &mut row,
        TITLE,
        [Span::styled(title_of(change.label.as_str()), title)],
    );
    let tries = details.get(TRIES);
    let count = tries.and_then(|t| t.get("count")).and_then(Value::as_u64);
    let note = match (standing, count) {
        (Standing::Finished, _) => {
            let checks = change.checks.map(|n| {
                crate::cell::count_label(usize::try_from(n).unwrap_or(usize::MAX), "check")
            });
            let checks = checks.map(|said| format!("{said} passed"));
            let took = took(details, change.label.as_str()).map(elapsed_label);
            let said: Vec<String> = [checks, took].into_iter().flatten().collect();
            said.join(" · ")
        }
        (Standing::Refused, Some(count)) if count > 1 => {
            let span = tries.and_then(|t| t.get("ms")).and_then(Value::as_u64);
            // A run inside a second says no more than its count does.
            let span = span.filter(|ms| *ms >= 1000);
            let span = span.map(|ms| format!(" in {}", elapsed_label(ms)));
            format!("{count} tries{}", span.unwrap_or_default())
        }
        _ => String::new(),
    };
    let hang = hang(width);
    let mut out = fit(row, width, hang);
    let note = vec![Span::styled(note, quiet)]
        .into_iter()
        .filter(|s| !s.content.is_empty());
    let mut left = note.collect::<Vec<_>>();
    if let [only] = out.as_mut_slice() {
        let mut spans = std::mem::take(&mut only.spans);
        left = right(&mut spans, left, width).unwrap_or_default();
        only.spans = spans;
    }
    if !left.is_empty() {
        out.extend(sub(left, hang, width));
    }
    let text = plain(theme);
    let said = |words: String, style: Style| sub(vec![Span::styled(words, style)], hang, width);
    match standing {
        Standing::Started => {
            if let Some(picked) = &change.picked {
                out.extend(said(format!("You chose: {picked}"), quiet));
            }
        }
        Standing::Asks => {
            out.extend(
                change
                    .note
                    .clone()
                    .map(|note| said(note, text))
                    .unwrap_or_default(),
            );
            let options: Vec<String> = (1_usize..)
                .zip(&change.options)
                .map(|(n, option)| format!("{n} {option}"))
                .collect();
            if !options.is_empty() {
                out.extend(options_rows(
                    &options,
                    hang,
                    width,
                    text.add_modifier(Modifier::BOLD),
                ));
            }
        }
        Standing::Refused => {
            let latest = change
                .refused
                .as_ref()
                .map(|no| no.sentence())
                .unwrap_or_default();
            let first = tries.and_then(|t| t.get("first")).and_then(Value::as_str);
            out.extend(said(latest.clone(), text));
            if let Some(first) = first.filter(|first| *first != latest) {
                out.extend(said(format!("First try: {}", lower_first(first)), quiet));
            }
        }
        Standing::Dropped => {
            out.extend(
                change
                    .note
                    .clone()
                    .map(|note| said(note, quiet))
                    .unwrap_or_default(),
            );
        }
        Standing::Failed => {
            out.extend(
                change
                    .note
                    .clone()
                    .map(|note| said(note, text))
                    .unwrap_or_default(),
            );
        }
        Standing::Waits
        | Standing::Finished
        | Standing::Added
        | Standing::Reopened
        | Standing::Same => {}
    }
    out
}

fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_lowercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Numbered options three blanks apart; an option never splits from its number across rows.
pub(crate) fn options_rows(
    options: &[String],
    col: usize,
    width: usize,
    style: Style,
) -> Vec<Line<'static>> {
    let room = width.saturating_sub(col).max(1);
    let mut rows: Vec<String> = Vec::new();
    for option in options {
        match rows.last_mut() {
            Some(row) if row.width().saturating_add(3).saturating_add(option.width()) <= room => {
                row.push_str("   ");
                row.push_str(option);
            }
            _ => rows.push(option.clone()),
        }
    }
    let spans = rows
        .into_iter()
        .map(|row| sub(vec![Span::styled(row, style)], col, width));
    spans.flatten().collect()
}
