//! The one way a settled cell reaches scrollback: held rows above it land first, and the gap
//! and the rule between two cells are decided from the edge the last one left.

use ratatui::text::Line;

use super::App;
use crate::cell::{Cell, ToolStatus};

impl App {
    pub fn commit_cell(&mut self, cell: &Cell) {
        // A wake shows none of its work; what the app or a provider tells the user still draws.
        let work = matches!(
            cell,
            Cell::Tool(_) | Cell::Explored(_) | Cell::Thought { .. } | Cell::Section(_)
        );
        if work && self.answer.reconciling() {
            return;
        }
        if !matches!(cell, Cell::Section(mark) if mark.leads()) {
            self.release_thought();
        }
        if self.hold_plan(cell) {
            return;
        }
        if let Cell::Tool(tool) = cell {
            self.command_cache.remove(&tool.call_id);
            if tool.status == ToolStatus::Done
                && (tool.pictures.is_empty() || !self.theme.run)
                && crate::cell::explore_verb(&tool.name).is_some()
            {
                self.flush_plan();
                self.explored.push(tool.clone());
                self.scheduler.request();
                return;
            }
        }
        self.flush_explored();
        self.write_cell(cell);
    }

    /// A run of read-only calls closes when anything else is said.
    pub(crate) fn flush_explored(&mut self) {
        self.flush_plan();
        self.flush_reads();
    }

    /// Reasoning ends a run of reads but not a run of refusals, which it may sit between.
    pub(crate) fn flush_reads(&mut self) {
        if self.explored.is_empty() {
            return;
        }
        let rows = std::mem::take(&mut self.explored);
        let cell = crate::cell::explored_cell(rows);
        self.write_cell(&cell);
    }

    pub(crate) fn write_cell(&mut self, cell: &Cell) {
        if matches!(cell, Cell::User { .. }) {
            self.pending_prompt_mark = true;
        }
        self.commit_pictures(cell);
        // Incident: a console replay rendered every cell for scrollback the pane drops (1.3 s).
        if !self.pane && !self.resume_quiet {
            if let Cell::Assistant { markdown } = cell {
                self.commit_visuals(markdown);
            }
            let spinner = self.spinner_phase();
            let width = self.content_width();
            let rendering = yi_types::trace::span("tui.cell_lines");
            let mut lines = cell.lines(width, &self.theme, self.mode, spinner);
            drop(rendering);
            let blank = crate::history::is_blank;
            // A blank separates blocks, never a run of one-line calls, measured
            // from what the previous cell rendered — all an append path knows.
            let edge = (self.last_commit_blank, self.last_commit_rule);
            let target = if self.answer_start.is_some() {
                &mut self.answer_commit
            } else {
                &mut self.pending_commit
            };
            if crate::history::separated(self.last_commit_rows, edge, &lines) {
                target.push(Line::default());
            }
            if lines
                .first()
                .is_some_and(|first| blank(first) && self.last_commit_blank)
            {
                lines.remove(0);
            }
            self.last_commit_rows = lines.len();
            (self.last_commit_blank, self.last_commit_rule) =
                lines.last().map_or((false, false), crate::history::edge);
            target.extend(lines);
        }
        self.retain(cell.clone());
        // Only a streamed message's own slices merge; the next one opens its cell afresh.
        self.history.seal();
        self.live_drawn = false;
        self.live_thought_spaced = true;
        self.scheduler.request();
    }

    pub(crate) fn apply_projection(&mut self, outcome: &str, edited: bool) {
        if outcome == "candidate" {
            self.answer.projection(outcome, edited);
            self.begin_answer_hold();
            return;
        }
        let Some((canonical, candidate, revised)) = self.answer.projection(outcome, edited) else {
            return;
        };
        if revised {
            let text = self.history.prose_text(&candidate);
            self.history.replace_prose(&canonical, &text);
        }
        self.history.blank_prose(&candidate);
        self.refresh_answer_commit();
        self.pending_repaint = true;
    }

    fn begin_answer_hold(&mut self) {
        if self.answer_start.is_some() {
            return;
        }
        let Some(start) = self.answer.canonical().first().copied() else {
            return;
        };
        let lines = self.render_answer_cells(start);
        let keep = self.pending_commit.len().saturating_sub(lines.len());
        self.pending_commit.truncate(keep);
        self.answer_commit = lines;
        self.answer_start = Some(start);
    }

    pub(super) fn refresh_answer_commit(&mut self) {
        let Some(start) = self.answer_start else {
            return;
        };
        self.answer_commit = self.render_answer_cells(start);
    }

    fn render_answer_cells(&mut self, start: usize) -> Vec<Line<'static>> {
        let cells: Vec<Cell> = (start..self.history.len())
            .filter_map(|index| self.history.cell(index).cloned())
            .collect();
        let mut rendered = Vec::new();
        self.last_commit_rows = 0;
        self.last_commit_blank = false;
        self.last_commit_rule = false;
        for cell in cells {
            let mut lines = cell.lines(
                self.content_width(),
                &self.theme,
                self.mode,
                self.spinner_phase(),
            );
            let edge = (self.last_commit_blank, self.last_commit_rule);
            if crate::history::separated(self.last_commit_rows, edge, &lines) {
                rendered.push(Line::default());
            }
            if lines
                .first()
                .is_some_and(|first| crate::history::is_blank(first) && self.last_commit_blank)
            {
                lines.remove(0);
            }
            self.last_commit_rows = lines.len();
            (self.last_commit_blank, self.last_commit_rule) =
                lines.last().map_or((false, false), crate::history::edge);
            rendered.extend(lines);
        }
        rendered
    }

    pub(crate) fn flush_answer_commit(&mut self) {
        self.pending_commit
            .extend(std::mem::take(&mut self.answer_commit));
        self.answer_start = None;
    }
}
