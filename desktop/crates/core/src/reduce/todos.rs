//! Todos with their evidence and checks, the groups their table counts, and the spec.

use serde_json::Value;
use yi_types::goal::Goal;
use yi_types::message::Content;
pub use yi_types::plan::doc::{BlockedOn, Todo, TodoLabel, TodoState, TodoStateName};
pub use yi_types::plan_row::{Change, Places, PlanCall, Standing};
pub use yi_types::spec_row::{Mark, SpecCall, SpecRow};
use yi_types::todo::{Claim, TodoList};
pub use yi_types::todo_row::{Moved, Placed};

use crate::reduce::turns::{ToolCall, ToolState, Transcript};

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

/// The key the runtime's mirror writes on the list, and on each row it projects, naming the plan.
const PLAN: &str = "plan";

/// One phase of the list as the plan panel and the side column draw it.
#[derive(Debug, Clone, PartialEq)]
pub struct Group<'a> {
    pub name: String,
    /// Its rows in list order, each child after its parent.
    pub rows: Vec<&'a Todo>,
}

pub fn done(item: &Todo) -> bool {
    matches!(item.state, TodoState::Done { .. })
}

pub fn dropped(item: &Todo) -> bool {
    matches!(item.state, TodoState::Abandoned)
}

/// A phase named for a plan reads as words: `stop-notebook-lag` is `Stop notebook lag`.
fn humanised(name: &str) -> String {
    let slug = name.contains('-')
        && (name.chars()).all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !slug {
        return name.to_owned();
    }
    let words = name.replace('-', " ");
    let mut chars = words.chars();
    let first = chars.next().map(|c| c.to_uppercase().collect::<String>());
    first.unwrap_or_default() + chars.as_str()
}

fn rows(items: &[Todo]) -> Vec<&Todo> {
    (items.iter())
        .flat_map(|item| std::iter::once(item).chain(item.children.iter()))
        .filter(|item| !dropped(item))
        .collect()
}

impl Work {
    /// The list while any of it is still open or blocked; a finished list shows no panel.
    pub fn open(&self) -> Option<&TodoList> {
        let list = self.todos.as_deref()?;
        let progress = list.progress();
        (progress.open.saturating_add(progress.blocked) > 0).then_some(list)
    }

    /// The list's phases that hold a row still in the plan, each with those rows.
    pub fn groups(&self) -> Vec<Group<'_>> {
        let phases = self.todos.iter().flat_map(|list| &list.phases);
        let groups = phases.map(|phase| Group {
            name: humanised(phase.name.as_str()),
            rows: rows(&phase.items),
        });
        groups.filter(|group| !group.rows.is_empty()).collect()
    }

    /// The rows that count: an open plan's own where the list mirrors one, else every row; a
    /// dropped row never counts.
    pub fn counted(&self) -> Vec<&Todo> {
        let Some(list) = self.todos.as_deref() else {
            return Vec::new();
        };
        let of_plan = |item: &Todo| item.extra.get(PLAN).is_some_and(Value::is_string);
        // Incident: a list whose rows lost their plan marks counted none of them: 0 of 0 done.
        let mirrored =
            list.extra.get(PLAN).is_some_and(Value::is_string) && list.items().any(of_plan);
        let counted = list.items().filter(|item| !mirrored || of_plan(item));
        counted.filter(|item| !dropped(item)).collect()
    }

    /// Done of total over [`Self::counted`]; none when nothing counts.
    pub fn count(&self) -> Option<(usize, usize)> {
        let counted = self.counted();
        let passed = counted.iter().filter(|item| done(item)).count();
        (!counted.is_empty()).then_some((passed, counted.len()))
    }

    /// Where the step `id` stands in the list, counted from one.
    pub fn place(&self, id: &str) -> Option<usize> {
        let mut items = self.todos.iter().flat_map(|list| list.items());
        let at = items.position(|item| item.id.as_ref().is_some_and(|own| own.as_str() == id));
        at.map(|at| at.saturating_add(1))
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

impl Transcript {
    /// The newest record of the spec, stale once a call after it may have written a file.
    pub fn spec(&self) -> Option<SpecCall> {
        let ended = |call: &&ToolCall| matches!(call.state, ToolState::Done | ToolState::Failed);
        let place = |call: &ToolCall| (call.started, call.order);
        let calls = self.tools.values().filter(ended);
        let specs = calls.clone().filter(|call| call.name == "spec");
        let read = specs.filter_map(|call| Some((call, SpecCall::read(&call.details)?)));
        // A freeze turned down lists no rows and leaves the spec before it standing.
        let read = read.filter(|(_, record)| !record.rows.is_empty());
        let (at, mut record) = read.max_by_key(|(call, _)| place(call))?;
        let mut later = calls.filter(|call| place(call) > place(at));
        record.stale |= later.any(|call| yi_types::event::writes(&call.name, &call.details));
        Some(record)
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use serde_json::json;

    use super::Work;

    /// A list in the shape the runtime sends: the session's own phase, then a plan's mirror.
    fn work(marked: bool) -> Result<Work, Box<dyn Error>> {
        let mark = |row: serde_json::Value| match (marked, row) {
            (true, serde_json::Value::Object(mut row)) => {
                row.insert("plan".to_owned(), json!("fix-lag"));
                serde_json::Value::Object(row)
            }
            (_, row) => row,
        };
        let list = json!({"format": 2, "plan": "fix-lag", "phases": [
            {"name": "Investigate", "items": [
                {"label": "Find the views", "state": "done"},
                {"label": "Draft a document", "state": "abandoned"}]},
            {"name": "fix-lag", "items": [
                mark(json!({"label": "Measure", "state": "done"})),
                mark(json!({"label": "Cap cells", "state": "running", "by": "main"})),
                mark(json!({"label": "Land", "state": "abandoned"})),
                mark(json!({"label": "Cut lines", "state": "pending"}))]}]});
        Ok(Work {
            todos: Some(Box::new(serde_json::from_value(list)?)),
            ..Work::default()
        })
    }

    #[test]
    fn a_list_mirroring_a_plan_counts_the_plans_rows_and_never_a_dropped_one()
    -> Result<(), Box<dyn Error>> {
        assert_eq!(work(true)?.count(), Some((1, 3)));
        let names: Vec<String> = work(true)?.groups().into_iter().map(|g| g.name).collect();
        assert_eq!(names, ["Investigate", "Fix lag"]);
        Ok(())
    }

    #[test]
    fn a_list_whose_rows_name_no_plan_counts_every_row() -> Result<(), Box<dyn Error>> {
        assert_eq!(work(false)?.count(), Some((2, 4)));
        Ok(())
    }
}
