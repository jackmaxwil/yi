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
        if matches!(
            self.bottom,
            Some(Bottom::Approval(..) | Bottom::Question(..))
        ) {
            return Some(OrbState::Listening);
        }
        if self.condensing() {
            return Some(OrbState::Condensing);
        }
        if !self.running {
            return self.armed_wait.then_some(OrbState::Awaiting);
        }
        if let Some(state) = self.wait_state() {
            return Some(state);
        }
        if let Some(tool) = self
            .live_tools
            .iter()
            .rev()
            .find(|t| t.status == ToolStatus::Running)
        {
            return Some(self.tool_state(&tool.name));
        }
        if let Some(pen) = &self.pen {
            return Some(self.tool_state(&pen.name));
        }
        let children = self
            .tasks
            .values()
            .filter(|s| s.cell.status == TaskStatus::Running)
            .count();
        if children > 0 {
            return Some(OrbState::Delegating {
                children: u8::try_from(children).unwrap_or(u8::MAX),
            });
        }
        if !self.live_markdown.is_empty() {
            return Some(OrbState::Composing);
        }
        if !self.live_thought.is_empty() {
            return Some(OrbState::Thinking);
        }
        // Incident: a read or a todo update ends in milliseconds, far inside one exit's lead, so
        // its state never showed; the last tool holds the orb until the model streams again.
        Some(
            self.last_tool
                .as_deref()
                .map_or(OrbState::Awaiting, |name| self.tool_state(name)),
        )
    }

    /// Invariant: the names are the registered tools'; `answer`, `ask_user` and `annotate` are
    /// bookkeeping, not work, so they take the generic state.
    fn tool_state(&self, name: &str) -> OrbState {
        match name {
            "read" | "get_context" => OrbState::Reading,
            "grep" | "web_search" => OrbState::Searching,
            "edit" | "write" => OrbState::Editing,
            "bash" => OrbState::Executing,
            "ipython" => OrbState::Computing,
            "todo" | "plan" => {
                let progress = self.todos.as_ref().map(|todos| todos.progress());
                let count = |n: usize| u8::try_from(n).unwrap_or(u8::MAX);
                OrbState::Planning {
                    done: progress.map_or(0, |p| count(p.done)),
                    total: progress.map_or(0, |p| count(p.total)),
                }
            }
            _ => OrbState::Working,
        }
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
