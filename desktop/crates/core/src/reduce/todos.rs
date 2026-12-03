//! Todos with their evidence and checks.

use yi_types::goal::Goal;
use yi_types::message::Content;
use yi_types::plan::doc::TodoState;
use yi_types::todo::{Claim, TodoList};
pub use yi_types::todo_row::{Moved, Placed};

use crate::reduce::turns::ToolCall;

/// What the agent says it is working through.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Work {
    /// The task list; each item carries its state, its evidence and its check.
    pub todos: Option<Box<TodoList>>,
    pub plan: Option<Plan>,
    /// The thread's goal, with the discoveries recorded against it.
    pub goal: Option<Box<Goal>>,
    /// Done todos held against what the session recorded.
    pub claims: Vec<Claim>,
}

/// How far the thread's plan has come.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Plan {
    pub done: u64,
    pub total: u64,
    /// The label of the todo that is running.
    pub running: Option<String>,
}

impl Work {
    /// The todos done and the todos listed, over every phase; none with no list.
    pub fn todo_count(&self) -> Option<(usize, usize)> {
        let items = self.todos.as_ref()?.phases.iter().flat_map(|p| &p.items);
        let done = |todo: &&yi_types::plan::doc::Todo| {
            matches!(todo.state, yi_types::plan::doc::TodoState::Done { .. })
        };
        Some((items.clone().filter(done).count(), items.count()))
    }
}

/// The list as one row: how far it is, the item in hand and the one after it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Pinned {
    /// Where the item in hand sits, counted from one; none while nothing runs.
    pub at: Option<usize>,
    pub done: usize,
    pub of: usize,
    pub running: Option<String>,
    pub next: Option<String>,
    pub blocked: Option<String>,
}

impl Work {
    /// The list while any of it is still open or blocked; a finished list pins nothing.
    pub fn pinned(&self) -> Option<Pinned> {
        let list = self.todos.as_ref()?;
        let progress = list.progress();
        if progress.open.saturating_add(progress.blocked) == 0 {
            return None;
        }
        let items: Vec<_> = list.items().collect();
        let label = |at: usize| items.get(at).map(|item| item.label.to_string());
        let at = (items.iter()).position(|item| matches!(item.state, TodoState::Running { .. }));
        let after = at.map_or(0, |at| at.saturating_add(1));
        let next = (items.iter().enumerate().skip(after))
            .find(|(_, item)| matches!(item.state, TodoState::Pending));
        let blocked =
            (items.iter()).position(|item| matches!(item.state, TodoState::Blocked { .. }));
        Some(Pinned {
            at: at.map(|at| at.saturating_add(1)),
            done: progress.done,
            of: progress.total,
            running: at.and_then(label),
            next: next.and_then(|(at, _)| label(at)),
            blocked: blocked.and_then(label),
        })
    }
}

/// Rows of the list a side column shows before it says how many more there are.
pub const LIST_ROWS: usize = 24;

impl Work {
    /// The list as rows for a side column: each item's mark and label, in order.
    pub fn rows(&self) -> Vec<(&'static str, String)> {
        let items = self.todos.iter().flat_map(|list| list.items());
        let mark = |state: &TodoState| match state {
            TodoState::Done { .. } => "✓",
            TodoState::Running { .. } => "▶",
            TodoState::Blocked { .. } => "!",
            TodoState::Pending => "○",
            TodoState::Failed { .. } | TodoState::Abandoned | TodoState::Other(_) => "–",
        };
        (items.map(|item| (mark(&item.state), item.label.to_string()))).collect()
    }
}

impl ToolCall {
    /// What this call's result says it moved in the list: a work call's last line, read as
    /// the todo row, or a `todo` call's own listing. `under` is the item last seen in hand.
    pub fn moved(&self, under: Option<&str>) -> Moved {
        let said = self.output.iter().rev().find_map(|part| match part {
            Content::Text { text, .. } => Some(text.as_str()),
            _ => None,
        });
        match (said, self.name.as_str()) {
            (Some(said), "todo") => Moved::listed(said, under),
            (Some(said), _) => Moved::read(said.lines().next_back().unwrap_or_default()),
            (None, _) => Moved::default(),
        }
    }
}
