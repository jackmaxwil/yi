use std::collections::{HashMap, HashSet};

use yi_runtime::{ChildFeed, ChildStatus, ChildUpdate};
use yi_types::message::{AgentMessage, Content};
use yi_types::subagent::{ChildEnded, ChildExit, ChildId, ChildTrail};

use super::App;
use crate::cell::{Cell, TaskCell, TaskStatus, ToolStatus};
use crate::motion::elapsed_ms;
use crate::transcript::{arg_summary, text_of};

pub struct TaskState {
    pub(crate) cell: TaskCell,
    pub(crate) streaming: Option<AgentMessage>,
    pub(crate) started: std::time::Instant,
    pub(crate) finished: Option<std::time::Instant>,
    pub(crate) born_under: Option<String>,
    /// The todo the spawning call named, so the table can say which step its children work for.
    pub(crate) step: Option<String>,
    pub(crate) session: Option<yi_runtime::ChildFeed>,
}

#[derive(Default)]
pub(crate) struct ChildProjection {
    pub(crate) rows: HashMap<String, ChildRow>,
    pub(crate) order: Vec<String>,
    pub(crate) settled_calls: HashSet<String>,
    pub(crate) sessions: HashMap<String, String>,
}

/// The cause a card carries when the roster stopped listing a child it still showed running.
const GONE: &str = "gone";

/// The last tool a child called, read from its own transcript: a client that subscribed after
/// the event still names it.
fn last_tool_of(session: &ChildFeed) -> Option<String> {
    crate::port::branch_in(session.store())
        .iter()
        .rev()
        .find_map(|entry| match entry {
            yi_types::entry::Entry::Message {
                message: AgentMessage::Assistant { content, .. },
                ..
            } => content.iter().rev().find_map(|block| match block {
                Content::ToolCall {
                    name, arguments, ..
                } => {
                    let args = serde_json::Value::Object(arguments.clone());
                    let summary = arg_summary(name, &args, false);
                    Some(if summary.is_empty() {
                        name.clone()
                    } else {
                        format!("{name} {summary}")
                    })
                }
                _ => None,
            }),
            _ => None,
        })
}

pub(crate) struct ChildRow {
    id: String,
    /// How the run ended, as its record said; none while it runs.
    end: Option<TaskCell>,
    born_under: Option<String>,
    deferred: bool,
    replayed: bool,
    end_committed: bool,
    end_pushed: bool,
}

impl ChildRow {
    fn new(id: &ChildId, born_under: Option<String>) -> Self {
        Self {
            id: id.as_str().to_owned(),
            end: None,
            deferred: born_under.is_some(),
            born_under,
            replayed: false,
            end_committed: false,
            end_pushed: false,
        }
    }
}

struct ChildEnd<'a> {
    name: &'a str,
    id: &'a ChildId,
    exit: Option<ChildExit>,
    completed: bool,
    elapsed_ms: Option<u64>,
    tokens: u64,
    cost: Option<&'a serde_json::Number>,
    answer_preview: Option<&'a str>,
    error: Option<&'a str>,
}

impl<'a> ChildEnd<'a> {
    fn live(update: &'a ChildUpdate) -> Self {
        let completed = update.exit == Some(ChildExit::Completed)
            || (update.exit.is_none() && update.status == ChildStatus::Completed);
        Self {
            name: &update.name,
            id: &update.id,
            exit: update.exit,
            completed,
            elapsed_ms: update.elapsed_ms,
            tokens: update.token_count,
            cost: update.cost.as_ref(),
            answer_preview: update.answer_preview.as_deref(),
            error: update.error.as_deref(),
        }
    }

    fn replay(line: &'a ChildEnded) -> Self {
        Self {
            name: &line.name,
            id: &line.id,
            exit: Some(line.exit),
            completed: line.exit == ChildExit::Completed,
            elapsed_ms: line.elapsed_ms,
            tokens: line.tokens,
            cost: line.cost.as_ref(),
            answer_preview: line.answer_preview.as_deref(),
            error: line.error.as_deref(),
        }
    }
}

/// Invariant: a table row in scrollback is read from the record alone, never from this
/// client's clock or feed, so a replayed session draws the bytes the live one drew.
fn ended(end: ChildEnd<'_>) -> TaskCell {
    let parent_closed = !end.completed && end.error == Some(yi_runtime::PARENT_CLOSED);
    let outcome = match yi_runtime::family::read_exit(end.exit).row {
        _ if parent_closed => Some("closed"),
        "cancelled" => Some("stopped"),
        row @ ("reaped" | "revoked") => Some(row),
        _ => None,
    };
    let said = end.answer_preview.filter(|_| end.completed);
    let error = end.error.filter(|_| !end.completed && !parent_closed);
    let said = said.map(|preview| {
        let cut = preview.rsplit_once(yi_runtime::mailbox::CUT_ROW);
        cut.map_or(preview, |(head, _)| head).to_owned()
    });
    TaskCell {
        child_id: end.id.as_str().to_owned(),
        description: end.name.to_owned(),
        status: if end.completed {
            TaskStatus::Done
        } else {
            TaskStatus::Failed
        },
        last_tool: None,
        toolcalls: 0,
        tokens: end.tokens,
        elapsed_ms: end.elapsed_ms.unwrap_or(0),
        error: error.map(str::to_owned),
        spawn: None,
        answer: said,
        activity: yi_types::subagent::ChildActivity::Waiting,
        flag: None,
        outcome,
        cost: end.cost.and_then(serde_json::Number::as_f64),
    }
}

impl App {
    /// A `/new` or a rewind drops every card with the transcript it belonged to.
    pub(crate) fn reset_transcript(&mut self) {
        self.history.clear();
        self.composer.clear_history();
        self.pending_commit.clear();
        self.armed_wait = false;
        self.reset_live();
        self.answer = super::AnswerTrack::default();
        self.live_tools.clear();
        self.command_cache.clear();
        self.pen_command_cache = crate::result_paint::CommandCache::default();
        self.user_turns = 0;
        self.retired_tasks.extend(self.task_order.drain(..));
        self.tasks.clear();
        self.committed_tasks.clear();
        self.projection.rows.clear();
        self.projection.order.clear();
        self.projection.settled_calls.clear();
        self.projection.sessions.clear();
        self.dropped_tasks = 0;
        self.focused = None;
        self.plan_rows = super::planrun::PlanRows::default();
    }
    /// Invariant: the roster is the truth a card is reconciled against. A card still running
    /// that the roster no longer lists ends as `gone`, which heals every lost update.
    pub fn sync_children(&mut self, children: &[yi_runtime::ChildView]) {
        for child in children {
            let spawned_by = child.spawned_by.as_deref();
            self.adopt(&child.update, Some(child.session.clone()), spawned_by);
            let Some(state) = self.tasks.get_mut(child.update.id.as_str()) else {
                continue;
            };
            // Invariant: only a real call is stored; a child with none shows its activity.
            if state.cell.last_tool.is_none() {
                state.cell.last_tool = (child.update.tool_use_count > 0)
                    .then(|| last_tool_of(&child.session))
                    .flatten();
            }
        }
        let gone: Vec<ChildUpdate> = self
            .tasks
            .iter()
            .filter(|(id, state)| {
                state.cell.status == TaskStatus::Running
                    && state.session.is_some()
                    && !children.iter().any(|child| child.update.id.as_str() == *id)
            })
            .map(|(id, state)| ChildUpdate {
                id: yi_types::subagent::ChildId(id.clone()),
                name: state.cell.description.clone(),
                status: ChildStatus::Error,
                activity: yi_types::subagent::ChildActivity::Waiting,
                tool_use_count: u64::from(state.cell.toolcalls),
                token_count: state.cell.tokens,
                cost: None,
                answer_preview: None,
                error: Some(GONE.to_owned()),
                exit: None,
                flag: None,
                session: None,
                role: None,
                task: None,
                elapsed_ms: None,
            })
            .collect();
        for update in &gone {
            self.reduce_child_update(update);
        }
    }

    /// A child seen for the first time gets its task cell; every sighting updates it.
    /// `spawned_by` is the spawning cell's call id when the host recorded one.
    pub fn adopt(
        &mut self,
        update: &ChildUpdate,
        session: Option<ChildFeed>,
        spawned_by: Option<&str>,
    ) {
        let id = update.id.as_str().to_owned();
        let key = update.session.as_deref().unwrap_or(&id).to_owned();
        let running = matches!(update.status, ChildStatus::Running | ChildStatus::Other(_));
        if !running
            && (self.retired_tasks.contains(&id)
                || self
                    .projection
                    .rows
                    .get(&key)
                    .is_some_and(|row| row.end_committed))
        {
            return;
        }
        self.retired_tasks.remove(&id);
        if self.tasks.get(&id).is_some_and(|state| {
            self.projection.sessions.get(&id) != Some(&key)
                && (state.cell.status != TaskStatus::Running || self.committed_tasks.contains(&id))
        }) {
            self.tasks.remove(&id);
            self.task_order.retain(|held| held != &id);
            self.committed_tasks.remove(&id);
        }
        if !self.tasks.contains_key(&id) {
            // Invariant: a feed comes only with the roster's record, where no cell means none ran.
            let (spawn, born_under) = self.spawned_under(spawned_by, session.is_some());
            let step = self.step_named(born_under.as_deref());
            self.task_order.push(id.clone());
            self.tasks.insert(
                id.clone(),
                TaskState {
                    streaming: None,
                    cell: TaskCell {
                        child_id: id.clone(),
                        description: update.name.clone(),
                        status: TaskStatus::Running,
                        last_tool: None,
                        toolcalls: 0,
                        tokens: 0,
                        elapsed_ms: 0,
                        error: None,
                        spawn,
                        answer: None,
                        activity: update.activity.clone(),
                        flag: None,
                        outcome: None,
                        cost: None,
                    },
                    started: self.clock.now(),
                    finished: None,
                    born_under: born_under.clone(),
                    step,
                    session,
                },
            );
            self.scheduler.request();
        }
        self.projection.sessions.insert(id.clone(), key.clone());
        if !self.projection.rows.contains_key(&key) {
            let born_under = self
                .tasks
                .get(&id)
                .and_then(|state| state.born_under.clone());
            self.projection.order.push(key.clone());
            self.projection
                .rows
                .insert(key, ChildRow::new(&update.id, born_under));
        }
        self.reduce_child_update(update);
    }

    /// Invariant: the sole source of a child's status and counters; a task cell
    /// commits after the tool cell it was born under, never before.
    pub fn reduce_child_update(&mut self, update: &ChildUpdate) {
        let id = update.id.as_str();
        let Some(state) = self.tasks.get_mut(id) else {
            return;
        };
        let status = match update.status {
            ChildStatus::Running | ChildStatus::Other(_) => TaskStatus::Running,
            ChildStatus::Completed => TaskStatus::Done,
            ChildStatus::Error => TaskStatus::Failed,
        };
        let toolcalls = u32::try_from(update.tool_use_count).unwrap_or(u32::MAX);
        let row_key = self
            .projection
            .sessions
            .get(id)
            .cloned()
            .unwrap_or_else(|| update.session.as_deref().unwrap_or(id).to_owned());
        if state.cell.status != status
            || state.cell.toolcalls != toolcalls
            || state.cell.tokens != update.token_count
            || state.cell.activity != update.activity
            || state.cell.flag != update.flag
        {
            if status == TaskStatus::Running {
                self.committed_tasks.remove(id);
                if state.finished.is_some() {
                    state.finished = None;
                    state.started = self.clock.now();
                    state.cell.answer = None;
                }
                if let Some(row) = self.projection.rows.get_mut(&row_key) {
                    row.end_committed = false;
                    row.end_pushed = false;
                    row.end = None;
                }
            }
            state.cell.flag = update.flag.clone();
            state.cell.status = status;
            state.cell.activity = update.activity.clone();
            state.cell.error = update.error.clone();
            state.cell.toolcalls = toolcalls;
            state.cell.tokens = update.token_count;
            state.cell.elapsed_ms = elapsed_ms(state.started, self.clock.now());
            // The record's preview outranks a folded stream that lost events to a gap.
            if let Some(preview) = &update.answer_preview {
                let folded = state.cell.answer.as_deref().unwrap_or_default();
                let folded = folded.split_whitespace().collect::<Vec<_>>().join(" ");
                // Invariant: a cut preview ends in the runtime's cut row; the answer's head precedes it.
                let head = preview
                    .rsplit_once(yi_runtime::mailbox::CUT_ROW)
                    .map_or(preview.as_str(), |cut| cut.0);
                if !folded.contains(head) {
                    state.cell.answer = Some(preview.clone());
                }
            }
            if status != TaskStatus::Running && state.finished.is_none() {
                state.finished = Some(self.clock.now());
                let answer = state
                    .session
                    .as_ref()
                    .map(|session| session.messages())
                    .unwrap_or_default()
                    .iter()
                    .rev()
                    .find_map(|m| match m {
                        AgentMessage::Assistant { content, .. } => Some(text_of(content)),
                        _ => None,
                    });
                if let Some(text) = answer.filter(|t| !t.trim().is_empty()) {
                    state.cell.keep_answer(&text);
                }
            }
            self.scheduler.request();
        }
        if status != TaskStatus::Running
            && let Some(row) = self.projection.rows.get_mut(&row_key)
            && !row.end_pushed
        {
            row.end_pushed = true;
            row.end = Some(ended(ChildEnd::live(update)));
        }
        self.commit_finished_tasks();
    }

    pub(crate) fn replay_child(&mut self, trail: &ChildTrail) {
        match trail {
            ChildTrail::Spawned(line) => {
                let key = line.session.clone();
                self.projection
                    .sessions
                    .insert(line.id.as_str().to_owned(), key.clone());
                if !self.projection.rows.contains_key(&key) {
                    self.projection.order.push(key.clone());
                    self.projection
                        .rows
                        .insert(key, ChildRow::new(&line.id, line.spawned_by.clone()));
                }
            }
            ChildTrail::Ended(line) => {
                let Some(key) = self.projection.sessions.get(line.id.as_str()).cloned() else {
                    return;
                };
                if let Some(row) = self.projection.rows.get_mut(&key) {
                    if row.replayed {
                        return;
                    }
                    row.end = Some(ended(ChildEnd::replay(line)));
                    row.end_committed = false;
                }
            }
            ChildTrail::Other => {}
        }
        self.commit_finished_tasks();
    }

    pub(crate) fn commit_finished_tasks(&mut self) {
        for row in self.projection.rows.values_mut() {
            if row
                .born_under
                .as_ref()
                .is_some_and(|call| self.projection.settled_calls.contains(call))
            {
                row.deferred = false;
            }
        }
        let waits = |row: &ChildRow| {
            let call = row.born_under.as_deref();
            let running = |tool: &crate::cell::ToolCell| tool.status != ToolStatus::Done;
            row.deferred
                || call.is_some_and(|call| {
                    let mut live = self.live_tools.iter().filter(|tool| running(tool));
                    live.any(|tool| tool.call_id == call)
                })
        };
        // Invariant: a family lands as one table, once every open child has ended and the
        // cell it was born under has settled; one still running holds the rest in the live table.
        let open = |row: &&ChildRow| !row.end_committed;
        let lands = |row: &ChildRow| row.end.is_some() && !waits(row);
        // Incident: finished cards once piled up without bound, so past the cap the ended land.
        let family = self.projection.order.iter();
        let family = family.filter_map(|key| self.projection.rows.get(key));
        let (mut held, mut whole) = (0_usize, true);
        for row in family.filter(open) {
            held = held.saturating_add(usize::from(lands(row)));
            whole &= lands(row);
        }
        if held > 0 && (whole || held > crate::agents::FINISHED_CARDS) {
            let landing: Vec<String> = (self.projection.order.iter())
                .filter(|key| {
                    self.projection
                        .rows
                        .get(*key)
                        .is_some_and(|row| open(&row) && lands(row))
                })
                .cloned()
                .collect();
            let mut cells = Vec::new();
            for key in &landing {
                let Some(row) = self.projection.rows.get_mut(key) else {
                    continue;
                };
                row.end_committed = true;
                self.committed_tasks.insert(row.id.clone());
                cells.extend(row.end.take());
            }
            self.commit_cell(&Cell::Agents(cells));
        }
        while self.committed_tasks.len() > crate::agents::FINISHED_CARDS {
            let focused = self.focused.as_ref();
            let Some(at) = (self.task_order.iter())
                .position(|id| self.committed_tasks.contains(id) && focused != Some(id))
            else {
                break;
            };
            let id = self.task_order.remove(at);
            self.tasks.remove(&id);
            self.committed_tasks.remove(&id);
            self.retired_tasks.insert(id);
            self.dropped_tasks = self.dropped_tasks.saturating_add(1);
        }
    }

    pub(crate) fn release_child_rows(&mut self) {
        // Invariant: a child the replayed trail never ended holds no table back; if it still
        // runs, the roster brings it back and its row is re-armed.
        for row in self.projection.rows.values_mut() {
            row.deferred = false;
            row.replayed = true;
            row.end_committed |= row.end.is_none();
        }
        self.commit_finished_tasks();
    }
}

#[cfg(test)]
mod tests;
