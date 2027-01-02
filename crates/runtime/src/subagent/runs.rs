use serde_json::{Map, Value};
use std::sync::Arc;

use yi_types::message::{AgentMessage, Attribution, Content, StopReason};
use yi_types::subagent::{ChildExit, FailClass};

use super::ending::{exit_of, failed};
use super::{Standing, Step, SubagentHost, preview};
use crate::family::Cause;
use crate::session::AgentSession;
use yi_types::event::AgentEvent;

pub(crate) fn schema_answer(messages: &[AgentMessage]) -> Option<&[AgentMessage]> {
    let start = messages.iter().rposition(|message| {
        matches!(
            message,
            AgentMessage::User {
                attribution: Attribution::Task,
                ..
            }
        ) || crate::mail::is_followup(message)
    })?;
    let answered = |message: &AgentMessage| match message {
        AgentMessage::Assistant { stop_reason, .. } => {
            !matches!(stop_reason, StopReason::ToolUse)
                || super::last_assistant_text(std::slice::from_ref(message)).is_some()
        }
        _ => false,
    };
    let answer_start = start.saturating_add(1);
    let first_end = messages
        .iter()
        .enumerate()
        .skip(answer_start)
        .find_map(|(index, message)| {
            (matches!(message, AgentMessage::User { .. }) && !crate::mail::is_chase(message)
                || crate::mail::envelope_id(message).is_some())
            .then_some(index)
        })
        .unwrap_or(messages.len());
    if messages
        .get(answer_start..first_end)
        .is_some_and(|run| run.iter().any(answered))
    {
        return messages.get(answer_start..first_end);
    }
    let end = messages
        .iter()
        .enumerate()
        .skip(first_end)
        .find_map(|(index, message)| answered(message).then_some(index.saturating_add(1)))
        .unwrap_or(messages.len());
    messages.get(answer_start..end)
}

fn schema_failure(
    session: &AgentSession,
    messages: &[AgentMessage],
    start: usize,
) -> Option<String> {
    let run = messages.get(start..).unwrap_or_default();
    let answer = super::schema_answer(run)?;
    let schema = crate::schema::Schema::from_value(session.request_shape()?.schema?).ok()?;
    crate::schema::extract(&super::answer_text(answer).unwrap_or_default())
        .map_or_else(Some, |value| schema.validate(&value).err())
}

fn has_tool_blocks(messages: &[AgentMessage]) -> bool {
    messages.iter().any(|message| match message {
        AgentMessage::ToolResult { .. } => true,
        AgentMessage::Assistant { content, .. } => content
            .iter()
            .any(|block| matches!(block, Content::ToolCall { .. })),
        _ => false,
    })
}

/// Invariant: a supervisor's rows wake it as they end, so its run is over only once its own
/// family holds nothing and no such wake is still running.
async fn released(session: &AgentSession, family: Option<&Arc<SubagentHost>>) {
    let gone = || session.is_retired() || exit_of(session).0 != ChildExit::Completed;
    loop {
        session.wait_idle().await;
        let Some(family) = family else {
            return;
        };
        if !gone() {
            family.quiet(&|| session.is_retired()).await;
        }
        if gone() || session.status() == crate::session::Status::Idle {
            return;
        }
    }
}

async fn complete(
    session: &AgentSession,
    mut ended: Option<(ChildExit, Option<String>)>,
    start: usize,
    family: Option<Arc<SubagentHost>>,
) -> (ChildExit, Option<String>) {
    if ended.is_none() {
        released(session, family.as_ref()).await;
        ended = Some(exit_of(session));
    }
    let (exit, error) = ended.unwrap_or((ChildExit::Completed, None));
    if exit != ChildExit::Completed {
        return (exit, error);
    }
    let messages = session.messages();
    let Some(error) = schema_failure(session, &messages, start) else {
        return (exit, error);
    };
    let repair = format!("schema retry: {error}; reply with JSON only.");
    let mut prompt = repair.clone();
    let mut cold = false;
    let (tools, turn_cap) = (session.tools(), session.turn_cap());
    // A full child's transcript is long and already cached under its tools: it is asked in place.
    let full = turn_cap.is_none();
    if !full && session.model().api == "anthropic-messages" {
        let converted = yi_context::convert_to_llm(&messages);
        cold = has_tool_blocks(&converted);
        if cold {
            let history = yi_context::serialize_conversation(&converted);
            prompt = format!("{history}\n\n{repair}");
        }
    }
    if cold {
        session.seed_messages(Vec::new());
    }
    // Invariant: no cap on a full child, whose parent's next message may join this very run.
    if !full {
        session.set_turn_cap(1);
        session.set_tools(Vec::new());
    }
    let mut repaired = session
        .prompt_message(crate::session::task(&prompt))
        .err()
        .map(|error| failed(FailClass::Other, error));
    if repaired.is_none() {
        session.wait_idle().await;
        repaired = Some(exit_of(session));
    }
    if !full {
        session.set_tools(tools);
        session.restore_turn_cap(turn_cap);
    }
    if cold {
        let repair_messages = session.messages();
        session.seed_messages(messages.into_iter().chain(repair_messages).collect());
    }
    repaired.unwrap_or((ChildExit::Completed, None))
}

impl SubagentHost {
    /// A harness's check environment, installed once: a session's hooks and wall, or a test's.
    pub fn set_checker(&self, checker: crate::goal::Checker) {
        let _first_wins = self.checker.set(checker);
    }

    /// A supervisor child's own host; `None` for every other child.
    fn family_of(&self, child_id: &str) -> Option<Arc<SubagentHost>> {
        let children = self.children.lock().ok()?;
        children.get(child_id)?.family.as_ref()?.upgrade()
    }

    pub(super) async fn run_child(
        self: Arc<Self>,
        child_id: String,
        session_name: String,
        prompt: String,
        context: Option<String>,
        session: Arc<AgentSession>,
        (requested, placement): (u64, Option<super::remote::Placement>),
    ) {
        // Incident: told only the doctrine, a child sent to find what its parent was told walked
        // the tree and gave up in two runs of three; a wall that denies history is never told it.
        let walled = session.wall().denies_history() || placement.is_some();
        let header = match walled {
            true => "[task from parent]",
            false => {
                "[task from parent]\n[its transcript: history://parent/since/0 · one line of it: grep with path=history://parent]"
            }
        };
        // Invariant: scope rides the first user message, never a trusted block.
        let content = match context {
            Some(block) => format!("{header}\n\n{block}\n\n{prompt}"),
            None => format!("{header}\n\n{prompt}"),
        };
        let seeded = session.messages();
        let start = seeded.len();
        if let Ok(mut children) = self.children.lock()
            && let Some(record) = children.get_mut(&child_id)
        {
            record.rows.brief = super::report::Brief::of(&seeded, &content);
            if record.step(Step::Started) {
                children.touch(&child_id, crate::family::Cause::Started);
            }
        }
        let (exit, error) = match placement {
            Some(placed) => {
                let child = Arc::clone(&session);
                placed
                    .drive(child, &session_name, &content, requested)
                    .await
            }
            None => {
                let task = crate::session::task(&content);
                let outcome = session.prompt_requested(task, Some(requested));
                let ended = outcome
                    .err()
                    .map(|error| failed(FailClass::RefusedSpawn, error));
                self.run_out(&child_id, &session, ended, start).await
            }
        };
        self.conclude(&child_id, &session_name, &session, exit, error);
    }

    /// A run to its ending. One the connection cut off after it had worked is no ending yet: it
    /// goes on from its transcript, on what is left of its lease.
    async fn run_out(
        self: &Arc<Self>,
        key: &str,
        session: &AgentSession,
        mut ended: Option<(ChildExit, Option<String>)>,
        start: usize,
    ) -> (ChildExit, Option<String>) {
        let family = self.family_of(key);
        let ending = loop {
            let requested = session.abort_epoch();
            let ending = complete(session, ended.take(), start, family.clone()).await;
            let Some(notice) = self.carries_on(key, session, &ending) else {
                break ending;
            };
            let word = "[The connection to your model dropped and your last reply was lost. Carry on from where you were.]";
            // Invariant: a stop asked for since the run began holds, so the next run ends at once.
            if session
                .prompt_requested(crate::session::task(word), Some(requested))
                .is_err()
            {
                break ending;
            }
            // Queued, not woken: the parent has nothing to do, so the line is not worth a turn.
            let source = yi_types::message::HostSource::Lifecycle;
            (self.options.report)(crate::session::host_text(source, &notice), false);
        };
        // Incident: a deleted supervisor's rows ran on and spent a lease already handed back.
        if let Some(family) = family
            && (session.is_retired() || ending.0 != ChildExit::Completed)
        {
            drop(family.close());
        }
        ending
    }

    /// The line the parent reads when a run goes on by itself: only a dropped or timed-out
    /// connection or a provider's 5xx, and only after a tool call since the last time.
    fn carries_on(
        &self,
        key: &str,
        session: &AgentSession,
        (exit, error): &(ChildExit, Option<String>),
    ) -> Option<String> {
        let class = FailClass::Provider;
        let cause = error.as_deref().unwrap_or_default();
        if *exit != (ChildExit::Failed { class }) || !super::ending::dropped(cause) {
            return None;
        }
        let mut children = self.children.lock().ok()?;
        let now = self.lease_now();
        let record = children.get_mut(key)?;
        // Else a provider silent for each whole read deadline is carried on from for ever.
        let worked = record.tool_use_count > record.carried_on_at && !record.exhausted(now);
        let gone = session.cancelled() || !record.runs(session);
        if !worked || gone || matches!(record.standing, Standing::Service(_)) {
            return None;
        }
        record.carried_on_at = record.tool_use_count;
        let (name, calls) = (&record.session_name, record.tool_use_count);
        Some(format!(
            "[subagent {name} carried on by itself: its connection dropped after it had worked ({cause}); tool calls made: {calls}. Nothing to do; a drop before its next tool call ends it.]"
        ))
    }

    /// A run's ending, unless it is a service's crash and the record was respawned instead.
    pub(super) fn conclude(
        self: &Arc<Self>,
        child_id: &str,
        session_name: &str,
        session: &AgentSession,
        exit: ChildExit,
        error: Option<String>,
    ) {
        // Incident: a deleted child's last run ended after a follow-up had built the child again,
        // and its old answer was reported as the new run's.
        if !self.runs_in(child_id, session) {
            return;
        }
        let messages = session.messages();
        let (exit, error) = self.lease_ending(child_id, &messages, exit, error);
        let (exit, error) = self.deadline_ending(child_id, exit, error);
        let Some((exit, error)) = self.respawn(child_id, exit, error) else {
            return;
        };
        // Invariant: held from before the exit is visible, so `busy` never reads a gap.
        let _settling = crate::plan::finish::Settling::hold(self);
        let report = self.brief_report(child_id, session_name, &messages);
        // A retired child has no record left: `retire` already published its terminal update,
        // so a second one, a notice or a bill would only echo a closed slot.
        let mut ended = None;
        if let Ok(mut children) = self.children.lock()
            && let Some(record) = children.get_mut(child_id)
            && record.runs(session)
        {
            record.concluding = false;
            record.concluded_runs = session.runs().1;
            if record.step(Step::Exit(exit, error.clone())) {
                let service = matches!(record.standing, Standing::Service(_));
                let (replied, cause) = (record.replied, Cause::ended(exit));
                let trail = record.trail.clone();
                record.rows.report = report;
                record.finish();
                let last = record.exit.unwrap_or(exit);
                let journal = !(service && last == ChildExit::Completed);
                record.rows.end_journaled = journal;
                let ending = record.ended(child_id, last);
                let next = record.next_call();
                let epoch = children.touch(child_id, cause);
                ended = Some((replied, service, epoch, trail, last, ending, next));
            }
        }
        let Some((replied, service, epoch, trail, last, ending, next)) = ended else {
            return;
        };
        let (said, cause) = (ending.answer_preview.clone(), ending.error.clone());
        let briefed = ending.report.as_ref();
        let briefed = briefed.map(|report| super::report::render(report, session_name));
        let briefed = briefed.map_or_else(String::new, |lines| format!("{lines}\n"));
        if !(service && last == ChildExit::Completed) {
            self.trail_ended(trail.as_ref(), ending);
        }
        let steered = exit == ChildExit::Completed
            && self.chase_open_requests(session_name, session, &messages);
        self.publish(child_id);
        if session.status() == crate::session::Status::Running {
            self.resume(child_id);
        }
        if steered {
            return;
        }
        let taken = match exit {
            ChildExit::Completed if service => false,
            ChildExit::Completed
            | ChildExit::Failed { .. }
            | ChildExit::Interrupted
            | ChildExit::Other => self.finish_taken(session_name, exit, error.clone()),
            ChildExit::Reaped | ChildExit::Repossessed => false,
        };
        if taken {
            return;
        }
        // The record's ending, which holds a verdict the child sent before its run stopped.
        let verb = crate::family::read_exit(Some(last)).verb;
        let notice = match last {
            // An idle service has not ended: it waits on its inbox and there is nothing to reap.
            ChildExit::Completed if service => return,
            ChildExit::Completed => {
                let answer = super::answer_text(&messages)
                    .map(|text| preview(&text, session_name))
                    .unwrap_or_else(|| "(no final answer text)".to_owned());
                let silent = if replied {
                    ""
                } else {
                    "; it sent you no message"
                };
                format!(
                    "[subagent {session_name} ({child_id}) {verb}{silent}]\nLast answer: {answer}\n{briefed}{}",
                    crate::affordance::next(
                        "rlm.run",
                        &[yi_types::graph::CHILD_FINISHED],
                        session_name
                    )
                )
            }
            _ => {
                let cause = cause.filter(|cause| cause != super::INTERRUPTED);
                let said = said.map(|said| format!("Last text: {said}"));
                let head = format!("[subagent {session_name} ({child_id}) {verb}]");
                let rows = [Some(head), cause, said, Some(briefed), next];
                let rows: Vec<String> = rows.into_iter().flatten().collect();
                let rows = rows.iter().map(|row| row.trim_end());
                rows.filter(|row| !row.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        };
        let (host, key) = (Arc::downgrade(self), child_id.to_owned());
        let news = Arc::new(move || host.upgrade().is_some_and(|host| host.unseen(&key, epoch)));
        (self.options.notice)(&notice, Some(news));
    }

    /// A service has no brief to judge: its transcript spans every incarnation's inbox.
    fn brief_report(
        &self,
        child_id: &str,
        name: &str,
        messages: &[AgentMessage],
    ) -> Option<yi_types::subagent::BriefReport> {
        let (brief, tree) = {
            let children = self.children.lock().ok()?;
            let record = children.get(child_id)?;
            if matches!(record.standing, Standing::Service(_)) {
                return None;
            }
            let tree = record
                .worktree
                .as_ref()
                .map(|tree| tree.path().to_path_buf());
            (record.rows.brief, tree)
        };
        // Incident: the parent's in-memory history is empty until its run ends, so a real run
        // saw none of the reads made in the turn that spawned the child; its store is live.
        let parent = |spawned_ms: u64, see: &mut super::report::See<'_>| {
            let Some(store) = (self.options.store)() else {
                return;
            };
            let collected: Vec<(String, AgentMessage)> = yi_session::lock_session(&store)
                .entries()
                .take_while(|entry| !matches!(entry, yi_types::entry::Entry::Message { message: AgentMessage::Assistant { timestamp, .. }, .. } if *timestamp > spawned_ms))
                .filter_map(|entry| match entry {
                    yi_types::entry::Entry::Message { id, message, .. } => Some((id.clone(), message.clone())),
                    _ => None,
                })
                .collect();
            collected.iter().for_each(|(id, message)| see(id, message));
        };
        let family = super::report::Family {
            parent: &parent,
            parent_root: &self.options.cwd,
            holds: &self.brief_reports.1,
            looked: &self.brief_reports.0,
        };
        let root = tree.as_deref().unwrap_or(&self.options.cwd);
        Some(super::report::build(name, brief, messages, root, &family))
    }

    /// Invariant: a run stopped at its lease wears that class, whatever its aborted turn reads as.
    fn lease_ending(
        &self,
        child_id: &str,
        messages: &[AgentMessage],
        exit: ChildExit,
        error: Option<String>,
    ) -> (ChildExit, Option<String>) {
        let state = self.children.lock().ok().and_then(|children| {
            children
                .get(child_id)
                .map(|record| (record.spent.crossed, record.lease.tokens))
        });
        let Some((crossed, Some(_))) = state else {
            return (exit, error);
        };
        if !crossed {
            self.refold_messages(child_id, messages);
        }
        let spent = self.children.lock().ok().and_then(|children| {
            children
                .get(child_id)
                .filter(|record| record.spent.crossed)
                .map(|record| record.lease.tokens)
        });
        let Some(cap) =
            spent.filter(|_| matches!(exit, ChildExit::Completed | ChildExit::Interrupted))
        else {
            return (exit, error);
        };
        let why = format!(
            "it spent the {} token lease its parent drew, and was stopped at the reply that crossed it",
            cap.map_or_else(|| "whole".to_owned(), |cap| cap.to_string())
        );
        let class = FailClass::LeaseSpent;
        (ChildExit::Failed { class }, Some(why))
    }

    fn deadline_ending(
        &self,
        child_id: &str,
        exit: ChildExit,
        error: Option<String>,
    ) -> (ChildExit, Option<String>) {
        let hit = self.children.lock().ok().is_some_and(|children| {
            children
                .get(child_id)
                .is_some_and(|record| record.deadline_hit)
        });
        if hit && matches!(exit, ChildExit::Interrupted) {
            return (
                ChildExit::Failed {
                    class: FailClass::Deadline,
                },
                Some("the deadline ended the run before its task did".to_owned()),
            );
        }
        (exit, error)
    }

    /// Another run on a concluded record reads running again, and one reader concludes it.
    pub(crate) fn resume(self: &Arc<Self>, key: &str) {
        let claimed = self.children.lock().ok().and_then(|mut children| {
            let record = children.get_mut(key).filter(|record| {
                !record.concluding && record.session.runs().0 > record.concluded_runs
            })?;
            record.concluding = true;
            record.step(Step::Resumed);
            let claimed = (record.session_name.clone(), Arc::clone(&record.session));
            children.touch(key, Cause::Started);
            Some(claimed)
        });
        let Some((name, session)) = claimed else {
            return;
        };
        self.publish(key);
        let (host, key) = (Arc::clone(self), key.to_owned());
        let start = session.messages().len();
        tokio::spawn(async move {
            let (exit, error) = host.run_out(&key, &session, None, start).await;
            host.conclude(&key, &name, &session, exit, error);
        });
    }

    pub(crate) fn wait_states(
        &self,
        causes: &Map<String, Value>,
    ) -> (
        std::collections::BTreeMap<&'static str, u64>,
        Vec<crate::family::MemberView>,
    ) {
        let asking = self
            .mail
            .lock()
            .map(|desk| desk.asking())
            .unwrap_or_default();
        let counts = self.children.lock().ok().and_then(|children| {
            let mut counts = std::collections::BTreeMap::<&'static str, u64>::new();
            for record in children.values() {
                let state = if asking.contains_key(&record.session_name) && record.exit.is_none() {
                    crate::family::MemberState::NeedsYou
                } else {
                    match (record.exit, record.phase) {
                        (Some(_), _) => crate::family::read_exit(record.exit).state,
                        (None, crate::family::Phase::Queued) => crate::family::MemberState::Queued,
                        (None, crate::family::Phase::Failed) => crate::family::MemberState::Failed,
                        (None, crate::family::Phase::Pending) => {
                            crate::family::MemberState::RepossessionPending
                        }
                        _ => return None,
                    }
                };
                let count = counts.entry(state.as_str()).or_insert(0);
                *count = count.saturating_add(1);
            }
            Some(counts)
        });
        if let Some(counts) = counts {
            let mut views: Vec<_> = causes
                .keys()
                .flat_map(|name| self.member_states(Some(name)))
                .collect();
            views.sort_by(|left, right| left.name.cmp(&right.name));
            return (counts, views);
        }
        let views = self.states();
        let mut counts = std::collections::BTreeMap::<&'static str, u64>::new();
        for view in &views {
            let count = counts.entry(view.state.as_str()).or_insert(0);
            *count = count.saturating_add(1);
        }
        (counts, views)
    }

    /// Invariant: a derived `stuck` moves no record, so a newly stuck member moves the epoch.
    pub(crate) fn mark_stuck(&self) -> bool {
        let Ok(mut stuck) = self.stuck.lock() else {
            return false;
        };
        let now = std::time::Instant::now();
        let every = std::time::Duration::from_millis(crate::mailbox::STUCK_CHECK_MS);
        if stuck
            .1
            .is_some_and(|at| now.saturating_duration_since(at) < every)
        {
            return false;
        }
        stuck.1 = Some(now);
        let views = self.wait_states(&Map::new()).1;
        let fresh: Vec<String> = stuck
            .0
            .fresh(&views)
            .into_iter()
            .map(|view| view.name.clone())
            .collect();
        drop(stuck);
        if let Ok(mut children) = self.children.lock() {
            for name in fresh {
                if let Ok(key) = Self::key_of(&children, &name) {
                    children.touch(&key, Cause::Stuck);
                }
            }
        }
        true
    }

    fn unseen(&self, key: &str, epoch: u64) -> bool {
        self.children
            .lock()
            .is_ok_and(|children| children.get(key).is_some_and(|record| record.seen < epoch))
    }

    /// The owner read these endings through `result`, `wait` or `status`: their notices are old.
    pub(crate) fn saw(&self, only: Option<&str>) {
        if let Ok(mut children) = self.children.lock() {
            for record in children.values_mut() {
                let named = only.is_none_or(|name| record.session_name == name);
                if named && record.exit.is_some() {
                    record.seen = record.changed_at_epoch;
                }
            }
        }
    }
}

impl SubagentHost {
    pub(super) fn watch(self: &Arc<Self>, child_id: String, session: &Arc<AgentSession>) {
        // Held by name alone: the host holds the child whose events are waited for.
        let host = Arc::downgrade(self);
        let (mut events, watched) = (session.subscribe(), Arc::downgrade(session));
        tokio::spawn(async move {
            loop {
                let event = events.recv().await;
                let Some(host) = host.upgrade() else {
                    break;
                };
                // A continued child keeps its id, so a dead session's last events are not its own.
                let own = || host.runs_in(&child_id, watched.as_ptr());
                match event {
                    Ok(event) => {
                        if matches!(event, AgentEvent::AgentStart) && own() {
                            host.resume(&child_id);
                        }
                        let moved = host
                            .children
                            .lock()
                            .ok()
                            .and_then(|mut children| {
                                children
                                    .get_mut(&child_id)
                                    .filter(|record| record.runs(watched.as_ptr()))
                                    .map(|record| record.step(Step::Event(&event)))
                            })
                            .unwrap_or(false);
                        if moved {
                            host.publish(&child_id);
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        if own() && host.refold(&child_id) {
                            host.resume(&child_id);
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yi_types::message::UserContent;

    #[test]
    fn mail_before_the_task_answer_does_not_replace_it() -> Result<(), Box<dyn std::error::Error>> {
        let mail = AgentMessage::Custom {
            custom_type: crate::mail::INBOX_ENTRY.to_owned(),
            content: UserContent::Text("ordinary mail".to_owned()),
            display: true,
            details: Some(serde_json::json!({"id": "parent-1"})),
            timestamp: 0,
        };
        let answer = |text: &str| {
            yi_ai::faux::faux_assistant_message(
                vec![yi_ai::faux::faux_text(text)],
                StopReason::Stop,
            )
        };
        let messages = vec![
            crate::session::task("answer"),
            mail,
            answer("{\"answer\":\"sea\"}"),
            answer("mail prose"),
        ];
        let selected = crate::subagent::schema_answer(&messages).ok_or("no schema answer")?;
        assert_eq!(
            crate::subagent::answer_text(selected).as_deref(),
            Some("{\"answer\":\"sea\"}")
        );
        Ok(())
    }

    #[tokio::test]
    async fn lease_ending_refolds_a_final_reply_the_watcher_has_not_charged()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut reply = crate::plan::rig::reply("done");
        if let AgentMessage::Assistant { usage, .. } = &mut reply {
            usage.input = 1_200;
            usage.total_tokens = 1_200;
        }
        let rig = crate::plan::rig::rig_of(vec![reply], false)?;
        let kwargs = serde_json::Map::from_iter([
            ("name".to_owned(), serde_json::Value::from("kid")),
            ("tokens".to_owned(), serde_json::Value::from(1_000)),
        ]);
        rig.host.spawn("finish".to_owned(), kwargs)?;
        for _ in 0..400 {
            if rig
                .host
                .children_view()
                .iter()
                .any(|child| child.update.exit.is_some())
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let (key, session) = {
            let mut children = rig.host.children.lock().map_err(|_| "poisoned")?;
            let (key, record) = children.iter_mut().next().ok_or("no child")?;
            record.spent = crate::subagent::record::Billing::default();
            (key.clone(), std::sync::Arc::clone(&record.session))
        };
        let messages = session.messages();
        let (exit, _) = rig
            .host
            .lease_ending(&key, &messages, ChildExit::Completed, None);
        assert_eq!(
            exit,
            ChildExit::Failed {
                class: FailClass::LeaseSpent
            }
        );
        Ok(())
    }
}
