use std::collections::HashMap;
use std::time::{Duration, Instant};

use yi_runtime::{ChildFeed, ChildStatus, ChildUpdate};
use yi_types::message::{AgentMessage, Content};
use yi_types::subagent::{ChildId, ChildTrail};

use super::{App, Bottom};
use crate::cell::{TaskCell, TaskStatus};
use crate::motion::elapsed_ms;
use crate::transcript::{arg_summary, text_of};

pub struct TaskState {
    pub(crate) cell: TaskCell,
    pub(crate) streaming: Option<AgentMessage>,
    pub(crate) started: Instant,
    pub(crate) finished: Option<Instant>,
    pub(crate) grace_until: Option<Instant>,
    /// The todo the spawning call named, so the table can say which step its children work for.
    pub(crate) step: Option<String>,
    pub(crate) session: Option<yi_runtime::ChildFeed>,
    /// The path in the row's last call, as shown and as linked.
    pub(crate) link: Option<(String, String)>,
}

#[derive(Default)]
pub(crate) struct ChildProjection {
    pub(crate) sessions: HashMap<String, String>,
}

/// The cause a card carries when the roster stopped listing a child it still showed running.
const GONE: &str = "gone";

/// The last call's row text, and the link its path needs.
fn last_tool_of(session: &ChildFeed, cwd: &str) -> Option<(String, Option<(String, String)>)> {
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
                    let summary = arg_summary(name, &args, false, "");
                    let text = if summary.is_empty() {
                        name.clone()
                    } else {
                        format!("{name} {summary}")
                    };
                    Some((text, crate::transcript::path_link(name, &args, cwd)))
                }
                _ => None,
            }),
            _ => None,
        })
}

impl App {
    /// Each child row's short path links to the whole one, for this frame.
    pub(crate) fn alias_child_paths(&self) {
        for (shown, full) in self.tasks.values().filter_map(|state| state.link.as_ref()) {
            crate::links::alias(shown, full);
        }
    }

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
        self.projection.sessions.clear();
        self.dropped_tasks = 0;
        self.pinned_children.clear();
        self.focused = None;
        self.plan_rows = super::planrun::PlanRows::default();
    }

    /// Invariant: the roster is the truth a card is reconciled against. A card still running
    /// that the roster no longer lists ends as `gone`, which heals every lost update.
    pub fn sync_children(&mut self, children: &[yi_runtime::ChildView]) {
        let cwd = self.cwd().to_owned();
        for child in children {
            let spawned_by = child.spawned_by.as_deref();
            self.adopt(&child.update, Some(child.session.clone()), spawned_by);
            let Some(state) = self.tasks.get_mut(child.update.id.as_str()) else {
                continue;
            };
            if state.cell.last_tool.is_none() {
                let last = (child.update.tool_use_count > 0)
                    .then(|| last_tool_of(&child.session, &cwd))
                    .flatten();
                if let Some((text, link)) = last {
                    state.cell.last_tool = Some(text);
                    state.link = link;
                }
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
                id: ChildId(id.clone()),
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
        self.sweep_finished(self.clock.now());
    }

    pub fn adopt(
        &mut self,
        update: &ChildUpdate,
        session: Option<ChildFeed>,
        spawned_by: Option<&str>,
    ) {
        let id = update.id.as_str().to_owned();
        let key = update.session.as_deref().unwrap_or(&id).to_owned();
        let running = matches!(update.status, ChildStatus::Running | ChildStatus::Other(_));
        if !running && self.retired_tasks.contains(&id) {
            return;
        }
        self.retired_tasks.remove(&id);
        if self.tasks.get(&id).is_some_and(|state| {
            self.projection.sessions.get(&id) != Some(&key)
                && state.cell.status != TaskStatus::Running
        }) {
            self.tasks.remove(&id);
            self.task_order.retain(|held| held != &id);
        }
        if !self.tasks.contains_key(&id) {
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
                    grace_until: None,
                    step,
                    session,
                    link: None,
                },
            );
            self.scheduler.request();
        }
        self.projection.sessions.insert(id.clone(), key);
        self.reduce_child_update(update);
    }

    pub fn reduce_child_update(&mut self, update: &ChildUpdate) {
        let now = self.clock.now();
        let linger = self.options.subagent_linger;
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
        if state.cell.status != status
            || state.cell.toolcalls != toolcalls
            || state.cell.tokens != update.token_count
            || state.cell.activity != update.activity
            || state.cell.flag != update.flag
        {
            if status == TaskStatus::Running && state.finished.is_some() {
                state.finished = None;
                state.started = now;
                state.cell.answer = None;
                state.grace_until = None;
            }
            state.cell.flag = update.flag.clone();
            state.cell.status = status;
            state.cell.activity = update.activity.clone();
            state.cell.error = update.error.clone();
            state.cell.toolcalls = toolcalls;
            state.cell.tokens = update.token_count;
            state.cell.elapsed_ms = elapsed_ms(state.started, now);
            if let Some(preview) = &update.answer_preview {
                let folded = state.cell.answer.as_deref().unwrap_or_default();
                let folded = folded.split_whitespace().collect::<Vec<_>>().join(" ");
                let head = preview
                    .rsplit_once(yi_runtime::mailbox::CUT_ROW)
                    .map_or(preview.as_str(), |cut| cut.0);
                if !folded.contains(head) {
                    state.cell.answer = Some(preview.clone());
                }
            }
            if status != TaskStatus::Running && state.finished.is_none() {
                state.finished = Some(now);
                state.grace_until = Some(now + linger);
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
        self.sweep_finished(now);
    }

    pub(crate) fn replay_child(&mut self, trail: &ChildTrail) {
        match trail {
            ChildTrail::Spawned(line) => {
                self.projection
                    .sessions
                    .insert(line.id.as_str().to_owned(), line.session.clone());
            }
            ChildTrail::Ended(line) => {
                let id = line.id.as_str().to_owned();
                self.projection.sessions.remove(&id);
                if self.tasks.contains_key(&id) {
                    self.retire_task(&id);
                } else {
                    self.retired_tasks.insert(id);
                }
            }
            ChildTrail::Other => {}
        }
    }

    pub(crate) fn retire_task(&mut self, id: &str) {
        let Some(_) = self.tasks.remove(id) else {
            return;
        };
        self.task_order.retain(|held| held != id);
        self.projection.sessions.remove(id);
        self.retired_tasks.insert(id.to_owned());
        self.dropped_tasks = self.dropped_tasks.saturating_add(1);
        self.scheduler.request();
    }

    pub(crate) fn close_finished(&mut self, now: Instant) {
        for id in self.task_order.clone() {
            let finished = self
                .tasks
                .get(&id)
                .is_some_and(|state| state.cell.status != TaskStatus::Running);
            if finished && let Some(state) = self.tasks.get_mut(&id) {
                state.grace_until = Some(now);
            }
        }
        self.sweep_children(now, true);
    }

    pub(crate) fn sweep_finished(&mut self, now: Instant) {
        self.sweep_children(now, false);
    }

    fn sweep_children(&mut self, now: Instant, force: bool) {
        let mut changed = false;
        for id in self.task_order.clone() {
            let expired = self.tasks.get(&id).is_some_and(|state| {
                state.cell.status != TaskStatus::Running
                    && state.grace_until.is_some_and(|at| at <= now)
                    && (force || !self.child_pinned(&id))
            });
            if expired {
                self.retire_task(&id);
                changed = true;
            }
        }
        loop {
            let finished: Vec<String> = self
                .task_order
                .iter()
                .filter(|id| {
                    self.tasks
                        .get(*id)
                        .is_some_and(|state| state.cell.status != TaskStatus::Running)
                })
                .cloned()
                .collect();
            if finished.len() <= crate::agents::FINISHED_CARDS {
                break;
            }
            let victim = finished
                .into_iter()
                .find(|id| self.focused.as_deref() != Some(id.as_str()) && !self.child_pinned(id));
            let Some(victim) = victim else {
                break;
            };
            self.retire_task(&victim);
            changed = true;
        }
        if changed {
            self.scheduler.request();
        }
    }

    pub(crate) fn child_pinned(&self, id: &str) -> bool {
        self.pinned_children.contains(id)
            || self.focused.as_deref() == Some(id)
            || self.hover_child.as_deref() == Some(id)
            || (matches!(self.bottom, Some(Bottom::Agents(_)))
                && self
                    .tasks
                    .get(id)
                    .is_some_and(|state| state.cell.status != TaskStatus::Running))
    }

    pub fn pin_child(&mut self, id: &str, on: bool) {
        if on {
            self.pinned_children.insert(id.to_owned());
        } else if self.pinned_children.remove(id) {
            self.resume_deadline(id, self.clock.now());
        }
    }

    pub(crate) fn resume_deadline(&mut self, id: &str, now: Instant) {
        let linger = self.options.subagent_linger;
        if let Some(state) = self.tasks.get_mut(id)
            && state.cell.status != TaskStatus::Running
        {
            state.grace_until = Some(now + linger);
        }
    }

    pub(crate) fn resume_finished(&mut self, now: Instant) {
        for id in self.task_order.clone() {
            self.resume_deadline(&id, now);
        }
    }

    pub fn expiry_wake(&self) -> Duration {
        let now = self.clock.now();
        self.task_order
            .iter()
            .filter_map(|id| {
                let state = self.tasks.get(id)?;
                if state.cell.status == TaskStatus::Running || self.child_pinned(id) {
                    return None;
                }
                state.grace_until
            })
            .min()
            .map_or(Duration::MAX, |at| at.saturating_duration_since(now))
    }
}

#[cfg(test)]
mod tests;
