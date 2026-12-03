//! The lines that part the transcript: a heavy one where a plan step starts, a thin one where
//! it ends, the answer's and the receipt's.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::colors::Theme;

use crate::thought::SIGN;

const THIN: char = '─';
const TAIL: usize = 2;
const HEAD_ROWS: usize = 2;
const NAMED_FILL: usize = 40;

pub(crate) fn rule(width: usize, tone: Style, note: Vec<Span<'static>>) -> Line<'static> {
    let fill = |cells: usize| Span::styled(THIN.to_string().repeat(cells), tone);
    if note.is_empty() {
        return Line::from(fill(width));
    }
    let said: usize = note.iter().map(|span| span.content.as_ref().width()).sum();
    // Invariant: a note as wide as the row still leaves one cell of rule, or it is not a rule.
    let lead = (width.saturating_sub(said.saturating_add(TAIL).saturating_add(2))).max(1);
    let mut spans = vec![fill(lead), Span::raw(" ")];
    spans.extend(note);
    spans.extend([Span::raw(" "), fill(TAIL)]);
    Line::from(spans)
}

fn drawn<'a>(line: &'a Line<'_>) -> impl Iterator<Item = char> + 'a {
    line.spans.iter().flat_map(|span| span.content.chars())
}

pub(crate) fn is_rule(line: &Line<'_>) -> bool {
    drawn(line)
        .next()
        .is_some_and(|first| matches!(first, '─' | '━'))
}

/// A folded thought's one row: it leads the block under it, so the gap goes above it.
pub(crate) fn is_thought(rows: &[Line<'_>]) -> bool {
    let says = |row: &Line<'_>| row.spans.iter().any(|span| span.content.starts_with(SIGN));
    matches!(rows, [row] if says(row))
}

pub(crate) fn head_rows(expanded: bool) -> usize {
    match expanded {
        true => usize::MAX,
        false => HEAD_ROWS,
    }
}

/// A written file is not a change to review, so it stops at the rows any other result gets.
pub(crate) fn diff_budget(expanded: bool, tool: &str, rows: usize) -> crate::diffview::DiffBudget {
    use crate::diffview::DiffBudget;
    match (expanded, tool) {
        (true, _) => DiffBudget::FULL,
        (false, "write") => DiffBudget { hunks: 1, rows },
        (false, _) => DiffBudget::NORMAL,
    }
}

pub(crate) fn divider(_width: usize, _theme: &Theme) -> Vec<Line<'static>> {
    vec![Line::default()]
}

pub(crate) fn named(text: &str, accent: Color, width: usize) -> Line<'static> {
    let label = format!("── {text} ");
    let fill = width.saturating_sub(label.chars().count()).min(NAMED_FILL);
    let fill = THIN.to_string().repeat(fill);
    Line::from(Span::styled(
        format!("{label}{fill}"),
        Style::default().fg(accent),
    ))
}

const HEAVY: char = '━';
/// Past this many items the beads would crowd the name they sit beside, so the count stands alone.
const BEADS_MAX: usize = 16;
const PROOF_CHARS: usize = 72;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mark {
    StepOpen {
        at: usize,
        of: usize,
        label: String,
    },
    /// A plan step ended: its name, the line of output it was closed on where that line is
    /// not the row right above, and how long it ran, where that is known.
    StepClose {
        at: usize,
        label: String,
        proof: Option<String>,
        took: Option<u64>,
    },
    Answer {
        calls: u64,
        took: Option<u64>,
    },
    Receipt(String),
}

impl Mark {
    /// A step's own lines go above a thought held for the call under them.
    pub(crate) fn leads(&self) -> bool {
        matches!(self, Self::StepOpen { .. } | Self::StepClose { .. })
    }
}

fn beads(done: usize, of: usize, theme: &Theme) -> Vec<Span<'static>> {
    if of > BEADS_MAX {
        return Vec::new();
    }
    let (past, rest) = (Style::default().fg(theme.success), theme.dim_style());
    let now = Style::default()
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD);
    let mut spans = Vec::new();
    for at in 0..of {
        let (bead, tone) = match at.cmp(&done) {
            std::cmp::Ordering::Less => ('●', past),
            std::cmp::Ordering::Equal => ('◉', now),
            std::cmp::Ordering::Greater => ('○', rest),
        };
        spans.push(Span::styled(bead.to_string(), tone));
        if at.saturating_add(1) < of {
            let (join, tone) = if at < done {
                (HEAVY, past)
            } else {
                (THIN, rest)
            };
            spans.push(Span::styled(join.to_string(), tone));
        }
    }
    spans
}

fn width_of(spans: &[Span<'_>]) -> usize {
    spans.iter().map(|span| span.content.as_ref().width()).sum()
}

fn titled(
    width: usize,
    (line, tone): (char, Style),
    title: Vec<Span<'static>>,
    note: Vec<Span<'static>>,
) -> Line<'static> {
    let fill = |cells: usize| Span::styled(line.to_string().repeat(cells), tone);
    let tail = if note.is_empty() { 0 } else { TAIL + 2 };
    let used = TAIL + 2 + width_of(&title) + width_of(&note) + tail;
    let mut spans = vec![fill(TAIL), Span::raw(" ")];
    spans.extend(title);
    spans.extend([Span::raw(" "), fill(width.saturating_sub(used))]);
    if !note.is_empty() {
        spans.push(Span::raw(" "));
        spans.extend(note);
        spans.extend([Span::raw(" "), fill(TAIL)]);
    }
    Line::from(spans)
}

impl Mark {
    pub(crate) fn lines(&self, width: usize, theme: &Theme) -> Vec<Line<'static>> {
        let strong = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
        let accent = Style::default().fg(theme.accent);
        let quiet = theme.quiet_style();
        match self {
            Self::StepOpen { at, of, label } => {
                let title = vec![
                    Span::styled("▶ ", accent.add_modifier(Modifier::BOLD)),
                    Span::styled(format!("{at} of {of}  "), strong),
                    Span::styled(label.clone(), strong),
                ];
                let note = beads(at.saturating_sub(1), *of, theme);
                vec![Line::default(), titled(width, (HEAVY, accent), title, note)]
            }
            Self::StepClose {
                at,
                label,
                proof,
                took,
            } => {
                let clip = |text: &str| -> String { text.chars().take(PROOF_CHARS).collect() };
                let proof = proof.as_deref().map(|proof| format!(" · {}", clip(proof)));
                let took = took.map(|ms| format!(" · {}", crate::cell::elapsed_label(ms)));
                let tail = [proof, took].into_iter().flatten().collect::<String>();
                let note = vec![
                    Span::styled(
                        "✓ ",
                        Style::default()
                            .fg(theme.success)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(format!("{at} {}{tail}", clip(label)), quiet),
                ];
                vec![rule(width, theme.dim_style(), note)]
            }
            Self::Answer { calls, took } => {
                let calls =
                    crate::cell::count_label(usize::try_from(*calls).unwrap_or(usize::MAX), "call");
                let took = took.map(|ms| format!(" · {}", crate::cell::elapsed_label(ms)));
                let said = format!("{calls}{}", took.unwrap_or_default());
                let note = vec![Span::styled(said, quiet)];
                let title = vec![Span::styled("Answer", strong)];
                vec![Line::default(), titled(width, (THIN, accent), title, note)]
            }
            Self::Receipt(text) => {
                let note = vec![Span::styled(text.clone(), theme.muted_style())];
                vec![rule(width, theme.dim_style(), note)]
            }
        }
    }
}

pub(crate) use yi_types::todo_row::{Moved as Moves, Placed as Step};

#[derive(Debug, Clone, Default)]
pub(crate) struct Steps {
    pub open: Option<Step>,
    pub drawn: bool,
    pub since: Option<Since>,
    /// When the call before this one landed: a step starts there, not where its line is drawn.
    pub last: Option<Since>,
    /// While a saved session replays: the time of the entry in hand, and of the prompt it answers.
    pub saved: Option<u64>,
    pub asked: Option<u64>,
    pub thought: Option<crate::cell::Cell>,
    /// The prose about to commit ends a message that goes on to call a tool.
    pub narrating: bool,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Since {
    Live(std::time::Instant),
    Saved(u64),
}

pub(crate) fn pinned(list: &yi_types::todo::TodoList, theme: &Theme) -> Option<Line<'static>> {
    use yi_types::plan::doc::TodoState;
    let items: Vec<_> = list.items().collect();
    let progress = list.progress();
    if progress.open.saturating_add(progress.blocked) == 0 {
        return None;
    }
    let strong = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
    let quiet = theme.quiet_style();
    let running = items
        .iter()
        .position(|item| matches!(item.state, TodoState::Running { .. }));
    let blocked = items
        .iter()
        .position(|item| matches!(item.state, TodoState::Blocked { .. }));
    let count = match running {
        Some(at) => format!("{} of {}  ", at.saturating_add(1), progress.total),
        None => format!("{} of {} done  ", progress.done, progress.total),
    };
    let mut spans = vec![Span::styled("Plan ", strong), Span::styled(count, quiet)];
    spans.extend(beads(running.unwrap_or(progress.done), items.len(), theme));
    if running.or(blocked).is_some() {
        spans.push(Span::raw("   "));
    }
    match (running, blocked) {
        (Some(at), _) => {
            let label = items.get(at).map_or("", |item| item.label.as_str());
            spans.push(Span::styled(
                "▶ ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(label.to_owned(), strong));
            let mut later = items.iter().skip(at.saturating_add(1));
            let next = later.find(|item| matches!(item.state, TodoState::Pending));
            if let Some(next) = next {
                spans.push(Span::styled("   next  ", theme.muted_style()));
                spans.push(Span::styled(next.label.as_str().to_owned(), quiet));
            }
        }
        (None, Some(at)) => {
            let label = items.get(at).map_or("", |item| item.label.as_str());
            let warn = Style::default().fg(theme.warning);
            spans.push(Span::styled("! ", warn.add_modifier(Modifier::BOLD)));
            spans.push(Span::styled(label.to_owned(), strong));
            spans.push(Span::styled("  blocked", warn));
        }
        (None, None) => {}
    }
    Some(Line::from(spans))
}
