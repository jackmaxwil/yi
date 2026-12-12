//! What the plan rows need beyond one call: when each step started, the refusal the panel shows,
//! and a run of calls refused alike, held as one block until something else is said.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use yi_types::plan::doc::TodoStateName;
use yi_types::plan_row::{Change, PlanCall};

use super::{App, Duration, SessionPort};
use crate::cell::{Cell, ToolCell, ToolStatus, TranscriptMode};
use crate::motion::elapsed_ms;
use crate::planrow::{TOOK, TRIES};
use crate::section::Since;

#[derive(Debug, Clone, Default)]
pub(crate) struct PlanRows {
    run: Option<(ToolCell, Since)>,
    /// Keyed by plan and label: a label another plan reuses starts its own clock.
    started: HashMap<(String, String), Since>,
    places: yi_types::plan_row::Places,
    /// The last plan call's refusal; a call that refuses nothing forgets it.
    pub(crate) refusal: Option<Change>,
}

impl PlanRows {
    pub(crate) fn held(&self) -> Option<&ToolCell> {
        self.run.as_ref().map(|(cell, _)| cell)
    }
}

fn span(from: Since, to: Since) -> Option<u64> {
    match (from, to) {
        (Since::Live(from), Since::Live(to)) => Some(elapsed_ms(from, to)),
        (Since::Saved(from), Since::Saved(to)) => Some(to.saturating_sub(from)),
        _ => None,
    }
}

/// A call folds with its neighbours when its one change is the same move refused on one step.
fn fold_key(cell: &ToolCell) -> Option<(String, TodoStateName)> {
    let settled = matches!(cell.status, ToolStatus::Done | ToolStatus::Failed);
    if cell.name != "plan" || !settled {
        return None;
    }
    let call = PlanCall::read(&cell.details).filter(|call| !call.listed())?;
    let [change] = call.changes.as_slice() else {
        return None;
    };
    let wanted = change.refused.as_ref()?.wanted.clone();
    Some((change.label.as_str().to_owned(), wanted))
}

fn sentence(cell: &ToolCell) -> Option<String> {
    let call = PlanCall::read(&cell.details)?;
    let refused = call.changes.first()?.refused.as_ref()?;
    Some(refused.sentence())
}

impl App {
    /// The HUD's plan and todo state, read from whichever port hosts this chat; the console
    /// paints through `paint_pane`, which never saw the port, so its HUD stayed empty.
    pub fn sync_port(&mut self, port: Option<&dyn SessionPort>) {
        self.plan_progress = port.and_then(|port| port.plan_progress());
        let todos = port.and_then(|port| port.todo_list());
        if todos != self.todos {
            let dropped: HashSet<_> = todos
                .as_ref()
                .into_iter()
                .flat_map(|list| list.items())
                .filter(|item| matches!(item.state, yi_types::plan::doc::TodoState::Abandoned))
                .map(crate::planpanel::DropKey::from)
                .collect();
            self.dropped_at.retain(|key, _| dropped.contains(key));
            for key in dropped {
                self.dropped_at.entry(key).or_insert(Some(self.clock.now()));
            }
        }
        if let Some(claims) = port.and_then(|port| port.claims(todos != self.todos)) {
            self.claims = claims;
        }
        self.todos = todos;
    }
    pub fn replay_todos(&mut self, port: &dyn SessionPort) {
        self.sync_port(Some(port));
        self.dropped_at.values_mut().for_each(|at| *at = None);
    }

    pub fn drops(&self) -> crate::planpanel::Drops {
        use crate::planpanel::{DROPS_FOR, Drops};
        let fresh: HashSet<_> = self
            .dropped_at
            .iter()
            .filter_map(|(key, at)| {
                at.filter(|at| self.clock.since(*at) < DROPS_FOR)
                    .map(|_| key.clone())
            })
            .collect();
        if fresh.is_empty() {
            Drops::Closed
        } else if fresh.len() == self.dropped_at.len() {
            Drops::Fresh
        } else {
            Drops::Selected(fresh)
        }
    }

    pub fn drops_wake(&self) -> Duration {
        self.dropped_at
            .values()
            .filter_map(|at| {
                at.map(|at| crate::planpanel::DROPS_FOR.saturating_sub(self.clock.since(at)))
                    .filter(|remaining| !remaining.is_zero())
            })
            .min()
            .unwrap_or(Duration::MAX)
    }

    pub(crate) fn expire_drops(&mut self) {
        let mut changed = false;
        for at in self.dropped_at.values_mut() {
            if at.is_some_and(|at| self.clock.since(at) >= crate::planpanel::DROPS_FOR) {
                *at = None;
                changed = true;
            }
        }
        if changed {
            self.scheduler.request();
        }
    }
    pub(super) fn note_plan(&mut self, cell: &mut ToolCell) {
        let Some(mut call) = PlanCall::read(&cell.details) else {
            return;
        };
        self.plan_rows.places.settle(&mut call);
        if let (Ok(settled), Some(details)) =
            (serde_json::to_value(&call), cell.details.as_object_mut())
        {
            details.insert(yi_types::plan_row::KEY.to_owned(), settled);
        }
        let now = self.stamp();
        let mut took = serde_json::Map::new();
        for change in &call.changes {
            let label = change.label.as_str().to_owned();
            let key = (call.plan.as_str().to_owned(), label.clone());
            match change.standing() {
                yi_types::plan_row::Standing::Started => {
                    self.plan_rows.started.insert(key, now);
                }
                yi_types::plan_row::Standing::Finished => {
                    let from = self.plan_rows.started.remove(&key);
                    if let Some(ms) = from.and_then(|from| span(from, now)) {
                        took.insert(label, json!(ms));
                    }
                }
                _ => {}
            }
        }
        if let (false, Some(details)) = (took.is_empty(), cell.details.as_object_mut()) {
            details.insert(TOOK.to_owned(), Value::Object(took));
        }
        let refused = call.changes.iter().find(|change| change.refused.is_some());
        self.plan_rows.refusal = refused.cloned();
    }

    /// Holds a foldable plan call, or merges it into the run held; a thought between two calls
    /// lands above the run rather than ending it.
    pub(super) fn hold_plan(&mut self, cell: &Cell) -> bool {
        let tool = match cell {
            Cell::Thought { .. } if self.plan_rows.run.is_some() => {
                self.write_cell(cell);
                return true;
            }
            Cell::Tool(tool) if self.mode != TranscriptMode::Verbose => tool,
            _ => return false,
        };
        let Some(key) = fold_key(tool) else {
            return false;
        };
        let now = self.stamp();
        if let Some((held, first)) = self.plan_rows.run.as_mut()
            && fold_key(held).as_ref() == Some(&key)
        {
            let count = held.details.get(TRIES).and_then(|t| t.get("count"));
            let count = count.and_then(Value::as_u64).unwrap_or(1).saturating_add(1);
            let opened = held
                .details
                .get(TRIES)
                .and_then(|t| t.get("first"))
                .cloned();
            let opened = opened.or_else(|| sentence(held).map(Value::from));
            let mut next = tool.clone();
            if let Some(details) = next.details.as_object_mut() {
                let mut tries = json!({ "count": count, "first": opened });
                if let (Some(ms), Some(tries)) = (span(*first, now), tries.as_object_mut()) {
                    tries.insert("ms".to_owned(), json!(ms));
                }
                details.insert(TRIES.to_owned(), tries);
            }
            *held = next;
            self.scheduler.request();
            return true;
        }
        self.flush_explored();
        self.plan_rows.run = Some((tool.clone(), now));
        self.scheduler.request();
        true
    }

    pub(super) fn flush_plan(&mut self) {
        if let Some((cell, _)) = self.plan_rows.run.take() {
            self.write_cell(&Cell::Tool(cell));
        }
    }
}
