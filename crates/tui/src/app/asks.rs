use serde_json::Value;
use yi_types::subagent::ChildFlag;

use super::App;
use crate::app::Bottom;
use crate::cell::{Cell, TaskStatus};

#[derive(Debug, Clone)]
pub(crate) struct ReplyTarget {
    pub(crate) child_id: String,
    pub(crate) question: String,
    pub(crate) title: String,
}

impl App {
    /// What a slash line came to; an `/advise` that is answered has nothing left to stop.
    pub(crate) fn replied(&mut self, text: String) {
        let answered = usize::from(text.starts_with("/advise: "));
        self.asks = self.asks.saturating_sub(answered);
        self.notice(text);
    }

    pub(crate) fn reply_target(&self) -> Option<ReplyTarget> {
        let id = self.focused.as_ref().or(self.reply_pick.as_ref())?;
        let state = self.tasks.get(id)?;
        let (TaskStatus::Running, Some(ChildFlag::NeedsYou { note })) =
            (state.cell.status, &state.cell.flag)
        else {
            return None;
        };
        let (question, _) = note.strip_prefix("asks ")?.split_once(':')?;
        Some(ReplyTarget {
            child_id: id.clone(),
            question: question.to_owned(),
            title: format!(" reply to {}: {note} ", state.cell.description),
        })
    }

    /// Invariant: a draft answers the question open when it started, whatever opens later.
    pub(crate) fn bind_reply(&mut self) {
        if self.composer.is_empty() {
            self.reply_bound = self.reply_target();
            if self.reply_bound.is_none() {
                self.reply_pick = None;
            }
        }
    }

    /// The todo a spawning call named in its `todo` argument: `t8`, from `t8` or `t8 done`.
    pub(crate) fn step_named(&self, call: Option<&str>) -> Option<String> {
        let tool = self
            .live_tools
            .iter()
            .rev()
            .find(|tool| Some(tool.call_id.as_str()) == call)?;
        let named = tool.details.get("todo")?.as_str()?;
        named.split_whitespace().next().map(str::to_owned)
    }

    /// The step every live child shares, as the list numbers and names it now.
    pub(crate) fn shared_step(&self) -> Option<(usize, String)> {
        let live = self.task_order.iter();
        let mut steps = live
            .filter_map(|id| self.tasks.get(id))
            .map(|state| state.step.as_deref());
        let first = steps.next()??;
        if !steps.all(|step| step == Some(first)) {
            return None;
        }
        let list = self.todos.as_ref()?;
        let rows = list.phases.iter().flat_map(|phase| &phase.items);
        let rows = rows.flat_map(|item| std::iter::once(item).chain(&item.children));
        let mut rows = rows.enumerate();
        let (at, row) =
            rows.find(|(_, row)| row.id.as_ref().is_some_and(|id| id.as_str() == first))?;
        Some((at.saturating_add(1), row.label.as_str().to_owned()))
    }

    /// The children the table lists: every child the session still holds, ended or not, so a
    /// finished one keeps a row a mouse can open.
    pub(crate) fn roster(&self) -> Vec<crate::roster::Child<'_>> {
        let now = self.clock.now();
        let mut children = Vec::new();
        for id in &self.task_order {
            let Some(state) = self
                .tasks
                .get(id)
                .filter(|_| !self.retired_tasks.contains(id))
            else {
                continue;
            };
            let finished = state.cell.status != TaskStatus::Running;
            let pinned = self.child_pinned(id);
            let leaves_in = finished.then(|| {
                state.grace_until.map_or(std::time::Duration::ZERO, |at| {
                    at.saturating_duration_since(now)
                })
            });
            children.push(crate::roster::Child {
                cell: &state.cell,
                elapsed_ms: match state.finished {
                    None => crate::motion::elapsed_ms(state.started, now),
                    Some(_) => state.cell.elapsed_ms,
                },
                leaves_in,
                held: finished && pinned,
            });
        }
        children
    }

    pub(crate) fn sync_pick(&self, pick: &mut crate::pick::AgentPick) {
        let children = self.roster();
        let (order, rows) = crate::roster::order(&children, pick.filter());
        let ids = order.iter().filter_map(|at| children.get(*at));
        let close = children
            .iter()
            .any(|child| child.cell.status != TaskStatus::Running);
        pick.sync(
            ids.map(|child| child.cell.child_id.clone()).collect(),
            rows,
            close,
        );
    }

    pub(crate) fn picks_agents(&self) -> bool {
        let finished = self
            .tasks
            .values()
            .any(|state| state.cell.status != TaskStatus::Running);
        self.focused.is_none() && (self.task_order.len() > 1 || finished)
    }

    pub(crate) fn act_on_pick(&mut self, act: Option<crate::pick::Act>) {
        match act {
            Some(crate::pick::Act::Stop(id)) if id != crate::pick::CLOSE => {
                self.stop_child(&id);
            }
            Some(crate::pick::Act::Close) => self.dismiss_finished(),
            Some(crate::pick::Act::Open(id)) => {
                let asks = self.tasks.get(&id).is_some_and(|state| {
                    let asking = matches!(state.cell.flag, Some(ChildFlag::NeedsYou { .. }));
                    asking && state.cell.status == TaskStatus::Running
                });
                if asks {
                    self.reply_pick = Some(id);
                    self.reply_bound = self.reply_target();
                } else {
                    crate::focus::set_focus(self, Some(id));
                }
            }
            Some(crate::pick::Act::Stop(_)) | None => {}
        }
        self.scheduler.request();
    }

    /// Enter on a picked row, for a host that opens the child itself instead of focusing it.
    /// Invariant: a child that asks keeps the draft, so it never opens a pane.
    pub fn open_picked_child(&mut self) -> Option<String> {
        if !matches!(self.bottom, Some(Bottom::Pick(_))) {
            return None;
        }
        let Some(Bottom::Pick(pick)) = self.bottom.take() else {
            return None;
        };
        let id = pick.picked()?;
        let asks = self.tasks.get(&id).is_some_and(|state| {
            let asking = matches!(state.cell.flag, Some(ChildFlag::NeedsYou { .. }));
            asking && state.cell.status == TaskStatus::Running
        });
        if asks {
            self.reply_pick = Some(id);
            self.reply_bound = self.reply_target();
            self.scheduler.request();
            return None;
        }
        self.scheduler.request();
        Some(id)
    }

    pub(crate) fn reply_title(&self) -> Option<String> {
        self.reply_bound.as_ref().map(|bound| bound.title.clone())
    }
}

/// A shown custom message is a callout sourced by its type or its mail envelope.
pub(crate) fn custom_cell(
    custom_type: &str,
    content: &yi_types::message::UserContent,
    details: Option<&Value>,
) -> Cell {
    let wake = details.filter(|_| custom_type == "heartbeat_prompt");
    if let Some(card) = crate::waitcard::watched(wake) {
        return card;
    }
    let text = crate::transcript::user_text(content);
    let source = yi_types::notice::source(custom_type, details);
    Cell::Advisory { source, text }
}
