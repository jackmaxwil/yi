use std::time::{Duration, Instant};

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::cell::{Cell, TaskStatus, ToolStatus};
use crate::colors::{Theme, leaf_name, name_accent};
use crate::keymap::SingleKey;
use crate::popup::{BottomView, PopupResult};
use yi_types::status_mark::StatusMark;

/// In-row confirm window: long enough to be deliberate, short enough that a
/// stray key does not stay armed while the reader looks away.
pub(crate) const CONFIRM: Duration = Duration::from_secs(2);
const BAR_CELLS: u64 = 10;
/// Live rows kept at most; older finished rows leave through their deadline or the header ✕.
pub(crate) const FINISHED_CARDS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentState {
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone)]
pub struct AgentRow {
    pub id: String,
    pub name: String,
    pub state: AgentState,
    pub tokens: u64,
    pub toolcalls: u64,
    /// The kernel cell that spawned it, shown once above the children it made.
    pub spawn: Option<String>,
}

pub struct AgentsPopup {
    rows: Vec<AgentRow>,
    context_window: u64,
    selected: usize,
    /// Which row is one keystroke from being stopped, and since when.
    armed: Option<(usize, Instant)>,
    /// The child the user chose to interrupt; the event loop drains it.
    pub stop: Option<String>,
    dropped: usize,
}

/// The roster knows only running, done and failed, so a child that needs you or is
/// stuck reads `◐` here where the rail says `?` or `!`.
fn glyph(state: AgentState) -> &'static str {
    match state {
        AgentState::Running => StatusMark::Working,
        AgentState::Done => StatusMark::Idle,
        AgentState::Failed => StatusMark::Failed,
    }
    .glyph()
}

fn tokens_label(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{}.{}M", tokens / 1_000_000, (tokens % 1_000_000) / 100_000)
    } else if tokens >= 1_000 {
        format!("{}k", tokens / 1_000)
    } else {
        tokens.to_string()
    }
}

pub(crate) fn fill_track(
    cells: usize,
    filled: usize,
    beads: (&[usize], char),
    glyphs: (char, char),
    styles: (Style, Style),
) -> [Span<'static>; 2] {
    let (mut lit, mut track) = (String::new(), String::new());
    for at in 0..cells {
        match (beads.0.contains(&at), at < filled) {
            (true, _) => lit.push(beads.1),
            (false, true) => lit.push(glyphs.0),
            (false, false) => track.push(glyphs.1),
        }
    }
    [Span::styled(lit, styles.0), Span::styled(track, styles.1)]
}

impl AgentsPopup {
    pub fn new(rows: Vec<AgentRow>, context_window: u64) -> Self {
        Self {
            rows,
            context_window,
            selected: 0,
            armed: None,
            stop: None,
            dropped: 0,
        }
    }

    /// Finished children the card cap dropped, named on the popup's last rows.
    pub fn with_dropped(self, dropped: usize) -> Self {
        Self { dropped, ..self }
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The window lapses on its own, so an armed row that the reader walked
    /// away from disarms rather than waiting to be pressed.
    fn armed_row(&self) -> Option<usize> {
        self.armed
            .filter(|(_, at)| at.elapsed() < CONFIRM)
            .map(|(index, _)| index)
    }

    /// The `/context` bar: the root's own share of its window, in ten cells,
    /// warning once the window is most of the way gone.
    fn bar(&self, tokens: u64, theme: &Theme) -> Vec<Span<'static>> {
        if self.context_window == 0 {
            return Vec::new();
        }
        let share = tokens.saturating_mul(BAR_CELLS) / self.context_window.max(1);
        let filled = usize::try_from(share.min(BAR_CELLS)).unwrap_or(0);
        let percent = tokens.saturating_mul(100) / self.context_window.max(1);
        // §17.3's rule for the context gauge: over the window is an error, not a
        // warning, and the bar clamps while the number keeps telling the truth.
        let style = match percent {
            0..=79 => Style::default().fg(theme.accent),
            80..=100 => Style::default().fg(theme.warning),
            _ => Style::default().fg(theme.error),
        };
        let cells = usize::try_from(BAR_CELLS).unwrap_or(0);
        let mut spans = Vec::from(fill_track(
            cells,
            filled,
            (&[], ' '),
            ('▓', '░'),
            (style, theme.dim_style()),
        ));
        spans.push(Span::styled(format!(" {percent}%"), style));
        spans
    }
}

impl BottomView for AgentsPopup {
    fn lines(&self, _width: usize, theme: &Theme) -> Vec<Line<'static>> {
        let mut out = vec![Line::from(Span::styled(
            "  agent                      tokens   calls   context".to_owned(),
            theme.muted_style().add_modifier(Modifier::BOLD),
        ))];
        let armed = self.armed_row();
        let last = self.rows.len().saturating_sub(1);
        let mut group: Option<&str> = None;
        for (index, row) in self.rows.iter().enumerate() {
            // The cell that made a family is shown once above it, not
            // repeated on every child.
            if let Some(spawn) = row.spawn.as_deref()
                && group != Some(spawn)
            {
                group = Some(spawn);
                out.push(Line::from(Span::styled(
                    format!(" ⊙ {spawn}"),
                    theme.dim_style(),
                )));
            }
            let connector = if index == last {
                " └─ "
            } else {
                " ├─ "
            };
            let selected = index == self.selected;
            let name = leaf_name(&row.name);
            let name_style = if selected {
                Style::default()
                    .fg(name_accent(name))
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(name_accent(name))
            };
            if armed == Some(index) {
                out.push(Line::from(vec![
                    Span::styled(connector.to_owned(), theme.dim_style()),
                    Span::styled(
                        format!("{name} x again to stop"),
                        Style::default().fg(theme.error),
                    ),
                ]));
                continue;
            }
            let mut spans = vec![
                Span::styled(connector.to_owned(), theme.dim_style()),
                Span::styled(format!("{} ", glyph(row.state)), name_style),
                Span::styled(format!("{name:<20}"), name_style),
                Span::styled(
                    format!("{:>8} ", tokens_label(row.tokens)),
                    theme.muted_style(),
                ),
                Span::styled(format!("{:>6}   ", row.toolcalls), theme.muted_style()),
            ];
            spans.extend(self.bar(row.tokens, theme));
            out.push(Line::from(spans));
        }
        if self.dropped > 0 {
            let shown = self
                .rows
                .iter()
                .filter(|row| row.state != AgentState::Running);
            let shown = shown.count();
            let all = shown.saturating_add(self.dropped);
            out.push(Line::from(Span::styled(
                format!("[…] agents: {shown} of {all} finished shown · cap {FINISHED_CARDS} live rows · finished rows leave on their deadline or the header ✕"),
                theme.dim_style(),
            )));
        }
        let total: u64 = self.rows.iter().map(|row| row.tokens).sum();
        out.push(Line::from(Span::styled(
            format!(
                " total {} over {} agent{}   ↑↓ select · x stop · esc close",
                tokens_label(total),
                self.rows.len(),
                if self.rows.len() == 1 { "" } else { "s" }
            ),
            theme.dim_style(),
        )));
        out
    }

    fn handle_key(&mut self, key: &SingleKey) -> PopupResult {
        use crate::keymap::KeyCodeValue;
        match key.code {
            KeyCodeValue::Up => {
                self.selected = self.selected.saturating_sub(1);
                self.armed = None;
            }
            KeyCodeValue::Down => {
                self.selected = self
                    .selected
                    .saturating_add(1)
                    .min(self.rows.len().saturating_sub(1));
                self.armed = None;
            }
            KeyCodeValue::Char('x') => match self.armed_row() {
                Some(index) if index == self.selected => {
                    self.stop = self.rows.get(index).map(|row| row.id.clone());
                    self.armed = None;
                    return PopupResult::Close;
                }
                _ => self.armed = Some((self.selected, Instant::now())),
            },
            KeyCodeValue::Esc | KeyCodeValue::Enter => return PopupResult::Close,
            _ => {}
        }
        PopupResult::Open
    }
}

/// The view's own half of the `App`: how the family becomes rows, and what a
/// stop does.
impl crate::app::App {
    /// Every child's own token use, so the column sums.
    pub fn open_agents(&mut self) {
        let rows = self
            .task_order
            .iter()
            .filter_map(|id| self.tasks.get(id))
            .map(|state| AgentRow {
                id: state.cell.child_id.clone(),
                name: state.cell.description.clone(),
                state: match state.cell.status {
                    TaskStatus::Running => AgentState::Running,
                    TaskStatus::Done => AgentState::Done,
                    TaskStatus::Failed => AgentState::Failed,
                },
                tokens: state.cell.tokens,
                toolcalls: u64::from(state.cell.toolcalls),
                spawn: state.cell.spawn.clone(),
            })
            .collect::<Vec<_>>();
        let popup =
            AgentsPopup::new(rows, self.options.context_window).with_dropped(self.dropped_tasks);
        if popup.is_empty() {
            self.commit_cell(&Cell::Notice {
                text: "no subagents in this session".to_owned(),
            });
            return;
        }
        self.bottom = Some(crate::app::Bottom::Agents(popup));
        self.scheduler.request();
    }

    /// The code preview and call id of the cell a child was born under: the cell its record names,
    /// or for an update with no record (a console's forwarded one) the `ipython` cell running now.
    pub(crate) fn spawned_under(
        &self,
        call: Option<&str>,
        recorded: bool,
    ) -> (Option<String>, Option<String>) {
        let tool = self.live_tools.iter().rev().find(|tool| match call {
            Some(call) => tool.call_id == call,
            None => !recorded && tool.name == "ipython" && tool.status != ToolStatus::Done,
        });
        let code = tool.and_then(|tool| tool.details.get("code")?.as_str());
        let preview = code
            .map(crate::pycell::preview)
            .filter(|line| !line.is_empty());
        let call = call.map(str::to_owned);
        (
            preview,
            call.or_else(|| tool.map(|tool| tool.call_id.clone())),
        )
    }

    /// A stop is the host's `interrupt`, asked for through the driver: the App holds a
    /// child's feed, never a handle that could end its run behind the host's record.
    pub fn stop_child(&mut self, child_id: &str) {
        if !self.tasks.contains_key(child_id) {
            return;
        }
        self.pending_stop = Some(child_id.to_owned());
        self.commit_cell(&Cell::Notice {
            text: format!("stopped {child_id}"),
        });
    }
}
