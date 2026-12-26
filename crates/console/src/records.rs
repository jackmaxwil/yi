//! The lists pane: a session's findings, the steps of its last turn, and its log lines, one list at
//! a time, each row opening in place.

use std::collections::BTreeSet;
use std::time::Instant;

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;
use yi_tui::colors::Theme;

use crate::model::SessionId;

mod findings;
mod logs;
mod trace;

pub(crate) use findings::rows as findings;
pub(crate) use logs::rows as logs;
pub(crate) use trace::rows as trace;

/// Characters of one line kept: another program's output has no bound of its own.
const LINE_CHARS: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum List {
    #[default]
    Findings,
    Trace,
    Logs,
}

impl List {
    const ALL: [Self; 3] = [Self::Findings, Self::Trace, Self::Logs];

    fn name(self) -> &'static str {
        match self {
            Self::Findings => "findings",
            Self::Trace => "trace",
            Self::Logs => "logs",
        }
    }

    pub(crate) fn next(self) -> Self {
        match self {
            Self::Findings => Self::Trace,
            Self::Trace => Self::Logs,
            Self::Logs => Self::Findings,
        }
    }

    /// What one row is called in a prompt it is attached to.
    pub(crate) fn thing(self) -> &'static str {
        match self {
            Self::Findings => "finding",
            Self::Trace => "step",
            Self::Logs => "log line",
        }
    }

    fn empty(self) -> &'static str {
        match self {
            Self::Findings => {
                "No findings yet. Todos, the goal's discoveries and what was claimed done show here."
            }
            Self::Trace => {
                "No turn yet. The last turn's model calls, tools and children show here."
            }
            Self::Logs => "No lines yet. Tool calls and the worker's log show here.",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tone {
    #[default]
    Plain,
    Dim,
    Good,
    Warn,
    Bad,
}

/// One row of a list, and what it shows opened.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Row {
    /// The same from one refresh to the next, so an open row stays open.
    pub id: String,
    pub depth: usize,
    pub lead: String,
    pub text: String,
    pub tail: String,
    pub tone: Tone,
    pub more: Vec<String>,
    /// What an attach puts in the prompt; none for a row that only says a list was cut.
    pub words: Option<String>,
}

impl Row {
    /// A row that says what a cap left out.
    fn cut(id: &str, text: String) -> Self {
        Self {
            id: id.to_owned(),
            text,
            tone: Tone::Dim,
            ..Self::default()
        }
    }
}

fn clean(text: &str) -> String {
    kept(text, "the chat has the rest")
}

/// `text` as one drawable line: what does not show dropped, a tab or a line's end a space, and past
/// the cap the count cut and where the `rest` is.
fn kept(text: &str, rest: &str) -> String {
    let mut kept = (text.chars())
        .map(|c| if matches!(c, '\t' | '\n') { ' ' } else { c })
        .filter(|c| !c.is_control() && !yi_types::encoding::invisible(*c));
    let mut head: String = kept.by_ref().take(LINE_CHARS).collect();
    let more = kept.count();
    if more > 0 {
        head.push_str(&format!(
            " […] {LINE_CHARS} of {} characters (LINE_CHARS {LINE_CHARS}); {rest}",
            more.saturating_add(LINE_CHARS)
        ));
    }
    head
}

pub struct Records {
    pub session: SessionId,
    pub list: List,
    pub rows: Vec<Row>,
    pub at: usize,
    pub open: BTreeSet<String>,
    /// The worker's log as the host served it, or why it did not.
    pub log: Option<Result<String, String>>,
    /// The log is to be read once more on the next tick.
    pub read: bool,
    /// When the rows were last built; none asks for it now.
    pub built: Option<Instant>,
    /// The next draw brings the picked row into view.
    pub follow: bool,
    hits: Vec<(Rect, Pick)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    List(List),
    Row(usize),
}

impl Records {
    pub(crate) fn new(session: SessionId) -> Self {
        Self {
            session,
            list: List::default(),
            rows: Vec::new(),
            at: 0,
            open: BTreeSet::new(),
            log: None,
            read: false,
            built: None,
            follow: true,
            hits: Vec::new(),
        }
    }

    pub(crate) fn show(&mut self, list: List) {
        if self.list == list {
            return;
        }
        self.list = list;
        self.at = 0;
        self.rows = Vec::new();
        self.open = BTreeSet::new();
        self.read = list == List::Logs;
        self.built = None;
        self.follow = true;
    }

    /// Takes a fresh build, the cursor staying on the row it was on; says whether it changed.
    pub(crate) fn take(&mut self, rows: Vec<Row>) -> bool {
        if rows == self.rows {
            return false;
        }
        let was = self.rows.get(self.at).map(|row| row.id.as_str());
        let last = rows.len().saturating_sub(1);
        self.at = rows
            .iter()
            .position(|row| Some(row.id.as_str()) == was)
            .unwrap_or(self.at.min(last));
        self.rows = rows;
        true
    }

    pub(crate) fn toggle(&mut self, at: usize) {
        self.at = at;
        let Some(row) = self.rows.get(at).filter(|row| !row.more.is_empty()) else {
            return;
        };
        if !self.open.remove(&row.id) {
            self.open.insert(row.id.clone());
        }
    }
}

fn style(tone: Tone, theme: &Theme) -> Style {
    match tone {
        Tone::Plain => Style::default().fg(theme.text),
        Tone::Dim => theme.dim_style(),
        Tone::Good => Style::default().fg(theme.success),
        Tone::Warn => Style::default().fg(theme.warning),
        Tone::Bad => Style::default().fg(theme.error),
    }
}

fn light<'a>(spans: impl IntoIterator<Item = &'a mut Span<'static>>, theme: &Theme) {
    let band = Style::default().bg(theme.selection_bg());
    for span in spans {
        span.style = span.style.patch(band);
    }
}

/// One row on one line: cursor, lead column, the text cut to fit, and its tail at the right edge.
fn line(
    row: &Row,
    lead: usize,
    width: usize,
    (picked, open): (bool, bool),
    theme: &Theme,
) -> Line<'static> {
    let mark = match (row.more.is_empty(), open) {
        (true, _) => "  ",
        (false, true) => "▾ ",
        (false, false) => "▸ ",
    };
    let pad = lead.saturating_sub(row.lead.width());
    let head = format!("{}{}  ", row.lead, " ".repeat(pad));
    let indent = "  ".repeat(row.depth);
    let tail = if row.tail.is_empty() {
        String::new()
    } else {
        format!("  {}", row.tail)
    };
    let taken = [mark, &head, &indent, &tail].map(UnicodeWidthStr::width);
    let room = width.saturating_sub(taken.iter().sum());
    let text = yi_tui::wrap::fit(Line::raw(row.text.clone()), room).to_string();
    let gap = " ".repeat(room.saturating_sub(text.width()));
    let tone = style(row.tone, theme);
    let mut spans = vec![
        Span::styled(mark, theme.dim_style()),
        Span::styled(
            head,
            if row.lead.is_empty() {
                theme.dim_style()
            } else {
                tone
            },
        ),
        Span::raw(indent),
        Span::styled(
            text,
            if row.tone == Tone::Dim {
                tone
            } else {
                Style::default().fg(theme.text)
            },
        ),
        Span::raw(gap),
        Span::styled(tail, tone),
    ];
    if picked {
        light(&mut spans, theme);
    }
    Line::from(spans)
}

/// The pane's title, its rows as scrolled, and the scroll's extent; what the draw laid out is kept
/// for the mouse.
pub(crate) fn draw(
    records: &mut Records,
    label: &str,
    inner: Rect,
    scroll: &mut usize,
    theme: &Theme,
) -> (String, Vec<Line<'static>>, Option<(usize, usize)>) {
    let width = usize::from(inner.width);
    let mut hits = Vec::new();
    let mut chips = Vec::new();
    let mut x = inner.x;
    for list in List::ALL {
        let on = list == records.list;
        let chip = format!(" {} ", list.name());
        let wide = u16::try_from(chip.width()).unwrap_or(0);
        hits.push((Rect::new(x, inner.y, wide, 1), Pick::List(list)));
        x = x.saturating_add(wide);
        let style = if on {
            theme.accent_style().add_modifier(Modifier::BOLD)
        } else {
            theme.dim_style()
        };
        chips.push(Span::styled(chip, style));
    }
    let mut keys = "s list · ↑/↓ row · ↵ open · a attach".to_owned();
    if records.list == List::Logs {
        keys.push_str(" · r read the log again");
    }
    let mut lines = vec![
        yi_tui::wrap::fit(Line::from(chips), width),
        yi_tui::wrap::fit(Line::styled(keys, theme.dim_style()), width),
        Line::default(),
    ];
    let lead = (records.rows.iter())
        .map(|row| row.lead.width())
        .max()
        .unwrap_or(0);
    let (mut body, mut heads) = (Vec::new(), Vec::new());
    if records.rows.is_empty() {
        let empty = Line::styled(records.list.empty(), theme.dim_style());
        body.extend(yi_tui::wrap::wrap_line(&empty, width, ""));
    }
    for (at, row) in records.rows.iter().enumerate() {
        heads.push(body.len());
        if row.words.is_none() {
            // A row that only tells is read whole: it has nothing to open for the rest.
            let said = Line::styled(format!("  {}", row.text), style(row.tone, theme));
            let mut told = yi_tui::wrap::wrap_line(&said, width, "  ");
            if at == records.at {
                light(told.iter_mut().flat_map(|line| &mut line.spans), theme);
            }
            body.extend(told);
            continue;
        }
        let open = records.open.contains(&row.id);
        body.push(line(row, lead, width, (at == records.at, open), theme));
        for more in row.more.iter().filter(|_| open) {
            let said = Line::styled(format!("    {more}"), theme.dim_style());
            body.extend(yi_tui::wrap::wrap_line(&said, width, "      "));
        }
    }
    let rows = usize::from(inner.height).saturating_sub(lines.len());
    if std::mem::take(&mut records.follow) {
        let picked = heads.get(records.at).copied().unwrap_or(0);
        let next = records.at.saturating_add(1);
        let end = heads.get(next).copied().unwrap_or(body.len());
        let (_, extent) = crate::panes::windowed(&body, scroll, rows);
        let top = extent.map_or(0, |(_, top)| top);
        // An opened row longer than the pane keeps its own line on screen.
        let low = end.saturating_sub(rows).min(picked);
        *scroll = crate::panes::TOP.saturating_sub(top.clamp(low, picked));
    }
    let (shown, extent) = crate::panes::windowed(&body, scroll, rows);
    let top = extent.map_or(0, |(_, top)| top);
    hits.extend(heads.iter().enumerate().filter_map(|(at, head)| {
        let down = head.checked_sub(top)?.checked_add(lines.len())?;
        let y = inner.y.saturating_add(u16::try_from(down).ok()?);
        (y < inner.bottom()).then_some((Rect::new(inner.x, y, inner.width, 1), Pick::Row(at)))
    }));
    records.hits = hits;
    lines.extend(shown);
    (
        format!("≡ {} · {label}", records.list.name()),
        lines,
        extent,
    )
}

/// Each list chip and row the last draw laid out is a control, for this frame's panes only.
pub(crate) fn offer(app: &mut crate::app::App) {
    let mut found = Vec::new();
    for id in crate::hit::drawn(app) {
        let pane = app.state.panes.get(&id).map(|pane| &pane.content);
        if let Some(crate::model::PaneContent::Records(records)) = pane {
            let hits = records.hits.iter();
            found.extend(hits.map(|(rect, pick)| (*rect, crate::hit::Hit::Record(id, *pick))));
        }
    }
    crate::hit::offer(app, found);
}
