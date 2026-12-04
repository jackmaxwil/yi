//! Plan steps in the transcript, read from what each call's result says moved: a live turn and
//! a replayed one draw the same lines, because neither asks the list.

use super::App;
use crate::cell::{Cell, ToolCell, ToolStatus, TranscriptMode};
use crate::motion::elapsed_ms;
use crate::transcript::ANSWER_TOOL;
use yi_types::message::Content;

use crate::section::{Mark, Moves, Since};

const ROW: &str = yi_types::todo_row::OPEN;

pub(super) fn narrates(content: &[Content]) -> bool {
    (content.iter())
        .any(|block| matches!(block, Content::ToolCall { name, .. } if name != ANSWER_TOOL))
}

impl App {
    /// Invariant: a step's line is drawn ahead of the first call under it and never for a step
    /// with no call, so ticks made in a batch draw no empty steps.
    pub(super) fn settle_call(&mut self, mut cell: ToolCell, text: &str) {
        if self.steps.saved.is_some() {
            self.count_kind(&cell.name);
        }
        let done = cell.status == ToolStatus::Done;
        let row = text.lines().next_back().filter(|row| row.starts_with(ROW));
        let said = match (row, cell.name.as_str()) {
            (Some(row), _) => Moves::read(row),
            (None, "todo") if done => {
                let under = self.steps.open.as_ref().map(|open| open.id.as_str());
                Moves::listed(text, under)
            }
            _ => Moves::default(),
        };
        let code = cell
            .details
            .get("exitCode")
            .and_then(serde_json::Value::as_i64);
        let said_twice = code
            .filter(|code| *code != 0)
            .map(|code| format!("exit code: {code}"));
        (cell.preview)
            .retain(|row| !row.starts_with(ROW) && Some(row.trim()) != said_twice.as_deref());
        while cell.preview.last().is_some_and(|row| row.trim().is_empty()) {
            cell.preview.pop();
        }
        if cell.name == "plan" && done {
            self.note_plan(&mut cell);
        }
        if said.closed.is_some() {
            self.close_step(said.proof.clone());
        }
        if said.ticked.is_none() {
            self.enter_step(&said);
        }
        self.steps.last = Some(self.stamp());
        if cell.name != "todo" || !done {
            self.draw_step();
            self.commit_cell(&Cell::Tool(cell));
            if said.ticked.is_some() {
                self.close_step(None);
                self.enter_step(&said);
            }
        }
    }

    pub(super) fn stamp(&self) -> Since {
        match self.steps.saved {
            Some(at) => Since::Saved(at),
            None => Since::Live(self.clock.now()),
        }
    }

    fn enter_step(&mut self, said: &Moves) {
        let Some(open) = &said.open else {
            return;
        };
        let same = |now: &crate::section::Step| now.id == open.id && now.label == open.label;
        if !self.steps.open.as_ref().is_some_and(same) {
            self.steps.open = Some(open.clone());
            self.steps.drawn = false;
            self.steps.since = Some(self.steps.last.unwrap_or_else(|| self.stamp()));
        }
    }

    fn draw_step(&mut self) {
        let Some(step) = self.steps.open.clone().filter(|_| !self.steps.drawn) else {
            return;
        };
        let (at, of, label) = (step.at, step.of, step.label);
        self.commit_cell(&Cell::Section(Mark::StepOpen { at, of, label }));
        self.steps.drawn = true;
    }

    /// `proof` comes with a close a later call brought, and that step ended where the call
    /// before it landed; a step its own call closes ends now.
    fn close_step(&mut self, proof: Option<String>) {
        let Some(step) = self.steps.open.take() else {
            return;
        };
        if std::mem::take(&mut self.steps.drawn) {
            let end = self.steps.last.filter(|_| proof.is_some());
            let end = end.unwrap_or_else(|| self.stamp());
            // A step that began in a saved session and ends live has no one clock to be timed on.
            let took = match (self.steps.since.take(), end) {
                (Some(Since::Live(from)), Since::Live(to)) => Some(elapsed_ms(from, to)),
                (Some(Since::Saved(from)), Since::Saved(to)) => Some(to.saturating_sub(from)),
                _ => None,
            };
            self.commit_cell(&Cell::Section(Mark::StepClose {
                at: step.at,
                label: step.label,
                proof,
                took,
            }));
        }
    }

    /// Opens a block of prose: what was held above it lands first, and the first block after
    /// a call gets the answer's rule, unless its message goes on to call a tool.
    pub(crate) fn open_prose(&mut self) {
        self.flush_thought();
        self.flush_explored();
        if !self.live_drawn && self.turn_tools > 0 && !self.steps.narrating {
            let took = match (self.steps.saved, self.steps.asked) {
                (Some(now), Some(asked)) => Some(now.saturating_sub(asked)),
                (Some(_), None) => None,
                (None, _) => Some(elapsed_ms(self.turn_started, self.clock.now())),
            };
            let calls = self.turn_tools;
            self.release_thought();
            self.commit_cell(&Cell::Section(Mark::Answer { calls, took }));
        }
        self.release_thought();
    }

    pub(crate) fn saved_at(&mut self, at: Option<u64>, typed: bool) {
        self.steps.saved = at;
        if typed {
            (self.steps.asked, self.turn_tools) = (at, 0);
        }
        if at.is_none() {
            self.release_thought();
            (self.steps.since, self.steps.last) = (None, None);
        }
    }

    pub(crate) fn open_answer(&mut self, content: &[Content]) {
        self.steps.narrating = narrates(content);
        self.open_prose();
        self.steps.narrating = false;
    }

    /// Invariant: a folded thought is one row that belongs to what it led to, so it waits for
    /// the step lines that call's result may draw; two with no card between them are one row.
    pub(crate) fn hold_thought(&mut self, markdown: String, took: Option<u64>) {
        if self.mode == TranscriptMode::Verbose {
            return self.commit_cell(&Cell::Thought { markdown, took });
        }
        let (markdown, took) = match self.steps.thought.take() {
            Some(Cell::Thought {
                markdown: head,
                took: before,
            }) => {
                let sum = before.unwrap_or(0).saturating_add(took.unwrap_or(0));
                let took = before.or(took).map(|_| sum);
                (format!("{head}\n\n{markdown}"), took)
            }
            _ => (markdown, took),
        };
        self.steps.thought = Some(Cell::Thought { markdown, took });
    }

    pub(crate) fn release_thought(&mut self) {
        if let Some(cell) = self.steps.thought.take() {
            self.commit_cell(&cell);
        }
    }
}
