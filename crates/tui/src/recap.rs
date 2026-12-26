//! What finished work came to, under its answer: how it looks, and the quiet spell before it.

use std::time::{Duration, Instant};

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use tokio::sync::mpsc::UnboundedSender;
use unicode_width::UnicodeWidthStr;
use yi_types::entry::CustomRecord;
use yi_types::recap::{AcpRecapResult, RecapRecord};
use yi_types::subagent::{CHILD_ENTRY, ChildTrail};

use crate::app::{App, Command};
use crate::cell::Cell;
use crate::colors::Theme;
use crate::wrap::wrap_line;

pub(crate) const QUIET: Duration = Duration::from_secs(5 * 60);
const LEAD: &str = "  ↳ ";
const LABEL: &str = "Recap: ";
/// Narrower than this, wrapped rows hang under the arrow's text and not under the summary.
const HANG_FROM: usize = 48;

#[derive(Debug, Default)]
enum State {
    #[default]
    Quiet,
    Armed(Instant),
    Asking {
        ask: u64,
        typed: bool,
    },
}

#[derive(Debug, Default)]
pub(crate) struct Recap {
    state: State,
    asked: u64,
}

impl Recap {
    pub(crate) fn arm(&mut self, now: Instant) {
        self.state = State::Armed(now.checked_add(QUIET).unwrap_or(now));
    }

    pub(crate) fn cancel(&mut self) {
        self.state = State::Quiet;
    }

    pub(crate) fn touch(&mut self, now: Instant) {
        if matches!(self.state, State::Armed(_)) {
            self.arm(now);
        }
    }

    fn begin(&mut self, typed: bool) -> u64 {
        self.asked = self.asked.saturating_add(1);
        let ask = self.asked;
        self.state = State::Asking { ask, typed };
        ask
    }
}

/// `next` hangs under the summary, so the two read as one block under the answer.
pub(crate) fn lines(
    summary: &str,
    next: Option<&str>,
    width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let quiet = theme.dim_style().add_modifier(Modifier::ITALIC);
    let bold = quiet.add_modifier(Modifier::BOLD);
    let hang = if width < HANG_FROM {
        LEAD.width()
    } else {
        LEAD.width().saturating_add(LABEL.width())
    };
    let hang = " ".repeat(hang);
    let head = Line::from(vec![
        Span::styled(LEAD, theme.dim_style()),
        Span::styled(LABEL, bold),
        Span::styled(summary.to_owned(), quiet),
    ]);
    let mut out = vec![Line::default()];
    out.extend(wrap_line(&head, width, &hang));
    if let Some(next) = next {
        let accent = Style::default().fg(theme.accent);
        let step = Line::from(vec![
            Span::raw(hang.clone()),
            Span::styled("Next: ", accent.add_modifier(Modifier::BOLD)),
            Span::styled(next.to_owned(), accent),
        ]);
        out.extend(wrap_line(&step, width, &hang));
    }
    out
}

impl App {
    pub fn recap_wake(&self) -> Duration {
        match self.recap.state {
            State::Armed(due) => due.saturating_duration_since(self.clock.now()),
            State::Quiet | State::Asking { .. } => Duration::MAX,
        }
    }

    pub fn poll_recap(&mut self, cmd_tx: &UnboundedSender<Command>) {
        let now = self.clock.now();
        if !matches!(self.recap.state, State::Armed(due) if now >= due) {
            return;
        }
        if self.occupied() || !self.composer.is_empty() {
            return self.recap.arm(now);
        }
        let ask = self.recap.begin(false);
        let _ = cmd_tx.send(Command::Recap { ask, auto: true });
    }

    pub(crate) fn ask_recap(&mut self, cmd_tx: &UnboundedSender<Command>) {
        if self.running || self.awaiting_turn() {
            return self.notice("/recap: the current turn is still running");
        }
        let ask = self.recap.begin(true);
        let _ = cmd_tx.send(Command::Recap { ask, auto: false });
    }

    /// `ask` is the request this app sent, or `None` for one its host sent on return. Only a
    /// typed `/recap` says why there is none; a new turn has already cancelled the rest.
    pub(crate) fn recapped(&mut self, ask: Option<u64>, result: AcpRecapResult) {
        let typed = match (ask, &self.recap.state) {
            (None, _) => false,
            (Some(sent), State::Asking { ask, typed }) if *ask == sent => {
                let typed = *typed;
                self.recap.cancel();
                typed
            }
            (Some(_), _) => return,
        };
        if self.running || self.awaiting_turn() || self.focused.is_some() {
            return;
        }
        match (result.text, result.reason) {
            (Some(summary), _) => {
                if typed || !self.history.recapped(&summary) {
                    self.draw_recap(summary, result.next);
                }
            }
            (None, Some(reason)) if typed => self.notice(format!("no recap: {reason}")),
            (None, None) if typed => {
                self.notice("nothing to recap: no work since your last message");
            }
            (None, _) => {}
        }
    }

    /// The stored records a reopened chat draws: a child's trail and a recap.
    pub(crate) fn replay_custom(&mut self, kind: &str, data: &serde_json::Value) {
        if kind == CHILD_ENTRY
            && let Ok(trail) = serde_json::from_value::<ChildTrail>(data.clone())
        {
            self.replay_child(&trail);
        } else if kind == RecapRecord::TYPE
            && let Ok(recap) = serde_json::from_value::<RecapRecord>(data.clone())
        {
            self.draw_recap(recap.summary, recap.next);
        }
    }

    /// Invariant: written past [`App::commit_cell`], which drops every cell but an answer while a
    /// late job's words are reconciled, and that state outlives the turn.
    fn draw_recap(&mut self, summary: String, next: Option<String>) {
        self.release_thought();
        self.flush_explored();
        self.write_cell(&Cell::Recap { summary, next });
        self.scheduler.request();
    }
}
