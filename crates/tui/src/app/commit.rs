//! The one way a settled cell reaches scrollback: held rows above it land first, and the gap
//! and the rule between two cells are decided from the edge the last one left.

use ratatui::text::Line;

use super::App;
use crate::cell::{Cell, ToolStatus};

impl App {
    pub fn commit_cell(&mut self, cell: &Cell) {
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

    pub(super) fn write_cell(&mut self, cell: &Cell) {
        if matches!(cell, Cell::User { .. }) {
            self.pending_prompt_mark = true;
        }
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
            if crate::history::separated(self.last_commit_rows, edge, &lines) {
                self.pending_commit.push(Line::default());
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
            self.pending_commit.extend(lines);
        }
        self.retain(cell.clone());
        // Only a streamed message's own slices merge; the next one opens its cell afresh.
        self.history.seal();
        self.live_drawn = false;
        self.live_thought_spaced = true;
        self.scheduler.request();
    }
}
