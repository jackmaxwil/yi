use yi_orb::OrbState;

use super::{App, Bottom};
use crate::cell::{TaskStatus, ToolStatus};
use crate::motion::TabMark;

impl App {
    /// The wait a session reports, as the one state it puts the orb in.
    fn wait_state(&self) -> Option<OrbState> {
        match self.wait.as_ref().map(|(wait, _)| wait) {
            Some(yi_types::event::Wait::Retry { .. }) => Some(OrbState::Stalled),
            Some(yi_types::event::Wait::Compaction { .. }) => Some(OrbState::Condensing),
            Some(yi_types::event::Wait::KernelBoot { .. }) => Some(OrbState::KernelBoot),
            None => None,
        }
    }

    /// Incident: `/compact` in an idle session reports its wait with no turn running, and the
    /// display drew nothing until it finished, so a slow compaction looked like a dropped command.
    pub fn condensing(&self) -> bool {
        !self.running && matches!(self.wait_state(), Some(OrbState::Condensing))
    }

    /// Whether a frame timer is owed: a turn, a running child, or work the row is timing.
    pub fn animating(&self) -> bool {
        self.running
            || self.wait.is_some()
            || self
                .tasks
                .values()
                .any(|state| state.cell.status == TaskStatus::Running)
    }

    pub fn working_label(&self) -> Option<String> {
        let state = self.orb_state()?;
        let waiting = self.wait.as_ref().map(|(wait, since)| {
            let now = self.clock.now();
            crate::pen::wait_label(wait, *since, now, &self.selection.model.provider)
        });
        Some(waiting.unwrap_or_else(|| state.label().to_owned()))
    }

    pub fn orb_state(&self) -> Option<OrbState> {
        let running = |t: &&crate::cell::ToolCell| t.status == ToolStatus::Running;
        let tasks = self.tasks.values();
        let turn = yi_orb::Turn {
            asked: matches!(
                self.bottom,
                Some(Bottom::Approval(..) | Bottom::Question(..))
            ),
            running: self.running,
            wait: self.wait_state(),
            armed: self.armed_wait,
            running_tool: self
                .live_tools
                .iter()
                .rev()
                .find(running)
                .map(|t| t.name.as_str()),
            writing_tool: self.pen.as_ref().map(|pen| pen.name.as_str()),
            children: tasks
                .filter(|s| s.cell.status == TaskStatus::Running)
                .count(),
            composing: !self.live_markdown.is_empty(),
            thinking: !self.live_thought.is_empty(),
            last_tool: self.last_tool.as_deref(),
        };
        OrbState::of_turn(&turn, || {
            let progress = self.todos.as_ref().map(|todos| todos.progress());
            progress.map_or((0, 0), |p| (p.done, p.total))
        })
    }

    pub(super) fn count_kind(&mut self, name: &str) {
        let verb = match name {
            "read" | "get_context" => "read",
            "grep" | "web_search" => "searched",
            "edit" | "write" => "edited",
            "bash" => "ran",
            "ipython" => "computed",
            "todo" | "plan" | "ask_user" | "annotate" => return,
            _ => "used",
        };
        self.turn_tools = self.turn_tools.saturating_add(1);
        match self.turn_kinds.iter_mut().find(|(kind, _)| *kind == verb) {
            Some((_, count)) => *count = count.saturating_add(1),
            None => self.turn_kinds.push((verb, 1)),
        }
    }

    /// The title to write now, or `None` while the one on screen still holds.
    pub fn refresh_title(&mut self) -> Option<String> {
        let mark = match self.orb_state() {
            None => TabMark::Ready,
            Some(OrbState::Listening) => TabMark::Attention,
            Some(_) => TabMark::Working,
        };
        let started = if self.condensing() {
            self.wait
                .as_ref()
                .map_or(self.turn_started, |(_, since)| *since)
        } else {
            self.turn_started
        };
        let title = crate::motion::tab_title(&self.base_title, mark, self.clock.since(started));
        (title != self.shown_title).then(|| {
            self.shown_title.clone_from(&title);
            title
        })
    }
}
