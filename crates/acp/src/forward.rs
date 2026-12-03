//! The worker's event forwarders: the runtime's events verbatim as `_yi/event`, the
//! standard ACP projection beside them, and the child streams the parent adopts.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use agent_client_protocol_schema::v2 as acp;
use serde_json::Value;
use tokio::task::JoinSet;
use yi_runtime::session_store::{
    BranchBounds, EntryOrder, EntryQuery, LogMark, SharedSession, lock_session,
};
use yi_runtime::{AgentSession, SubagentHost};
use yi_types::acp_update::{AcpPlanProgress, AcpTurn};
use yi_types::ask_close::{CheckKind, FinalKind};
use yi_types::entry::Entry;
use yi_types::event::{AgentEvent, RunEnd};
use yi_types::message::AgentMessage;
use yi_types::subagent::ChildId;

use crate::LineSink;
use crate::update::update_notification;
use crate::update::{IdMap, event_update, gap_update, notice, to_updates};

#[derive(Clone)]
pub(crate) struct Forward {
    pub(crate) session_id: String,
    pub(crate) child: Option<ChildId>,
    pub(crate) seq: Arc<AtomicU64>,
    pub(crate) sink: LineSink,
}

impl Forward {
    fn emit(&self, update: acp::SessionUpdate) {
        (self.sink)(&update_notification(&self.session_id, update));
    }

    fn event(&self, event: &AgentEvent) {
        let seq = match self
            .seq
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        {
            Ok(seq) => seq,
            Err(_) => {
                self.seq.store(0, Ordering::Relaxed);
                self.emit(gap_update(0, 1, self.child.as_ref()));
                0
            }
        };
        self.emit(event_update(event, seq, self.child.as_ref()));
    }

    fn gap(&self, dropped: u64) {
        let seq = self.seq.load(Ordering::Relaxed);
        self.emit(gap_update(seq, dropped, self.child.as_ref()));
    }
}

async fn forward_child(mut events: tokio::sync::broadcast::Receiver<AgentEvent>, forward: Forward) {
    while let Some(next) = yi_runtime::next_event(&mut events).await {
        match next {
            Ok(event) => forward.event(&event),
            Err(gap) => forward.gap(gap.dropped),
        }
    }
}

fn changed(last: &mut Value, now: Value) -> bool {
    let differs = *last != now;
    *last = now;
    differs
}

pub(crate) struct Parent {
    pub(crate) forward: Forward,
    pub(crate) session: Arc<AgentSession>,
    pub(crate) host: Arc<SubagentHost>,
    pub(crate) ids: IdMap,
    pub(crate) children: JoinSet<()>,
    pub(crate) seen: HashSet<String>,
    pub(crate) last_goal: Value,
    pub(crate) last_workdir: Value,
    pub(crate) last_claims: Value,
    pub(crate) last_plan: Value,
    pub(crate) titled: bool,
    pub(crate) launch_cwd: std::path::PathBuf,
    pub(crate) last_active: Arc<AtomicU64>,
    pub(crate) last_committed_id: Option<String>,
    /// Invariant: true between the forwarded AgentStart and AgentEnd, the turn a client saw;
    /// the session's own status stays Running past AgentEnd while the end checkpoint settles.
    pub(crate) running: Arc<AtomicBool>,
    pub(crate) turns: Arc<std::sync::atomic::AtomicBool>,
    turn: crate::turn::Turn,
    ledger: crate::turn::Ledger,
    pub(crate) checks: crate::check::Checks,
    released: tokio::sync::mpsc::UnboundedReceiver<crate::check::Released>,
    held: crate::check::Hold,
}

impl Parent {
    pub(crate) fn new(
        forward: Forward,
        session: Arc<AgentSession>,
        host: Arc<SubagentHost>,
        ids: IdMap,
        store: &SharedSession,
        launch_cwd: std::path::PathBuf,
        last_active: Arc<AtomicU64>,
    ) -> Self {
        let store = lock_session(store);
        let titled = store.name().is_some();
        let last_committed_id = store.find_on_branch("main", |entry| Some(entry.id().to_owned()));
        let ledger = crate::turn::Ledger::new(&store);
        let (done, released) = tokio::sync::mpsc::unbounded_channel();
        let checks = crate::check::Checks::new(done);
        Self {
            forward,
            session,
            host,
            ids,
            children: JoinSet::new(),
            seen: HashSet::new(),
            last_goal: Value::Null,
            last_workdir: Value::Null,
            last_claims: Value::Null,
            last_plan: Value::Null,
            titled,
            launch_cwd,
            last_active,
            last_committed_id,
            running: Arc::default(),
            turns: Arc::default(),
            turn: crate::turn::Turn::default(),
            ledger,
            checks,
            released,
            held: crate::check::Hold::default(),
        }
    }

    fn adopt_children(&mut self) {
        for child in self.host.children_view() {
            if !self.seen.insert(child.update.id.0.clone()) {
                continue;
            }
            let forward = Forward {
                session_id: self.forward.session_id.clone(),
                child: Some(child.update.id.clone()),
                seq: Arc::clone(&self.forward.seq),
                sink: Arc::clone(&self.forward.sink),
            };
            self.children
                .spawn(forward_child(child.session.subscribe(), forward));
        }
    }

    /// Invariant: a message is saved before its end is broadcast, but the leaf may already be a
    /// later one by the time this lags through, so the entry is found by the message it holds.
    fn committed(&mut self, message: &AgentMessage) {
        let _span = yi_types::trace::span("acp.committed");
        let last_committed_id = self.last_committed_id.clone();
        let committed = self.session.store().and_then(|store| {
            let session = lock_session(&store);
            let id = session.find_on_branch("main", |entry| {
                matches!(entry, Entry::Message { message: saved, .. } if saved == message)
                    .then(|| entry.id().to_owned())
            })?;
            let mut suffix = session
                .find_entries_on_branch(
                    "main",
                    &EntryQuery {
                        order: EntryOrder::NewestFirst,
                        ..EntryQuery::default()
                    },
                    &BranchBounds {
                        start: Some(id.clone()),
                        stop_at_id: last_committed_id,
                        ..BranchBounds::default()
                    },
                )
                .ok()?;
            let entry = suffix.first().cloned().filter(|entry| entry.id() == id)?;
            let mut ancestors = suffix.split_off(1);
            if ancestors
                .last()
                .is_some_and(|entry| Some(entry.id()) == self.last_committed_id.as_deref())
            {
                ancestors.pop();
            }
            ancestors.reverse();
            Some((
                id,
                yi_types::acp::AcpCommitted {
                    entry,
                    ancestors,
                    ancestors_notice: None,
                },
            ))
        });
        if let Some((id, mut committed)) = committed {
            Self::cap_committed(&mut committed);
            if let Some(update) = crate::update::committed_update(committed) {
                self.forward.emit(update);
                self.last_committed_id = Some(id);
            }
        }
    }

    fn cap_committed(committed: &mut yi_types::acp::AcpCommitted) {
        let total = committed.ancestors.len();
        committed.ancestors.reverse();
        let frames = crate::replay::frames(&committed.ancestors);
        let first_bytes = frames.first().map_or(0, |frame| {
            frame.iter().fold(0_usize, |bytes, entry| {
                bytes.saturating_add(serde_json::to_vec(entry).map_or(0, |encoded| encoded.len()))
            })
        });
        if frames.len() <= 1 && first_bytes <= crate::replay::REPLAY_BYTES {
            committed.ancestors.reverse();
            return;
        }
        let mut ancestors = if first_bytes > crate::replay::REPLAY_BYTES {
            Vec::new()
        } else {
            frames.first().map_or_else(Vec::new, |frame| frame.to_vec())
        };
        let kept = ancestors.len();
        ancestors.reverse();
        committed.ancestors = ancestors;
        committed.ancestors_notice = Some(format!(
            "[…] kept {kept} of {total} committed ancestors (replay frame caps {} entries and {} MiB); session/resume with replayFrom: 0 returns the complete branch",
            crate::replay::REPLAY_CHUNK,
            crate::replay::REPLAY_BYTES / (1024 * 1024),
        ));
    }

    fn watch_goal(&mut self) {
        let goal = self
            .session
            .store()
            .and_then(|store| lock_session(&store).goal());
        let goal = serde_json::to_value(goal).unwrap_or(Value::Null);
        if changed(&mut self.last_goal, goal.clone()) {
            self.forward.emit(crate::update::goal_update(goal));
        }
    }

    pub(crate) fn watch_claims(&mut self) {
        let claims = yi_runtime::todo::claims::session_claims(&self.session);
        let now = serde_json::to_value(&claims).unwrap_or(Value::Null);
        if changed(&mut self.last_claims, now) {
            self.forward.emit(crate::update::claims_update(claims));
        }
    }

    pub(crate) fn watch_plan(&mut self) {
        let plan = self
            .session
            .plan_service()
            .and_then(|service| service.read_plan().ok())
            .map(|plan| {
                let progress = yi_types::plan::doc::progress(&plan.todos);
                let count = |n: usize| u64::try_from(n).unwrap_or(u64::MAX);
                AcpPlanProgress {
                    done: count(progress.done),
                    total: count(progress.total),
                    running: progress.running.map(|label| label.to_string()),
                    extra: serde_json::Map::new(),
                }
            });
        let now = serde_json::to_value(&plan).unwrap_or(Value::Null);
        if changed(&mut self.last_plan, now) {
            self.forward.emit(crate::update::plan_progress_update(plan));
        }
    }

    fn title(&mut self) {
        let scripted = self.session.provider_arc().forces_faux()
            || self.session.summarizer().provider == yi_runtime::faux::FAUX_PROVIDER;
        if std::mem::replace(&mut self.titled, true) || scripted {
            return;
        }
        let (session, forward) = (Arc::clone(&self.session), self.forward.clone());
        tokio::spawn(async move {
            let update = match yi_runtime::title::title_session(&session).await {
                Ok(Some(name)) => crate::update::name_update(name),
                Ok(None) => return,
                Err(error) => notice(format!("session title: {error}")),
            };
            forward.emit(update);
        });
    }

    pub(crate) fn watch_workdir(&mut self) {
        // A released lane hands the session back: say so, or the row names a lane that is gone.
        let (cwd, lane) = match self.session.lane().and_then(|lane| lane.row()) {
            Some((path, row)) => (path.to_string_lossy().into_owned(), Some(row)),
            None => (self.launch_cwd.to_string_lossy().into_owned(), None),
        };
        let now = serde_json::json!({ "cwd": cwd, "lane": lane });
        if changed(&mut self.last_workdir, now) {
            self.forward.emit(crate::update::workdir_update(cwd, lane));
        }
    }

    fn reduce(&mut self, event: &AgentEvent) {
        match event {
            AgentEvent::AgentStart => self.running.store(true, Ordering::SeqCst),
            AgentEvent::AgentEnd { .. } => self.running.store(false, Ordering::SeqCst),
            _ => {}
        }
        self.forward.event(event);
        self.ids.context_window = self.session.context_window();
        self.turn.observe(event);
        let mut updates = to_updates(event, &mut self.ids);
        if matches!(event, AgentEvent::AgentEnd { .. }) {
            let lost = self.turn.lost_events();
            let span =
                (self.session.store()).map(|store| self.ledger.next(&lock_session(&store), lost));
            if self.checks.unstopped() {
                // The loop's turn already ended; the run that outlived it ends with no second idle.
                updates.retain(|update| !crate::check::idle(update));
                self.turn = crate::turn::Turn::default();
                let session = Arc::clone(&self.session);
                self.checks.finish(move || session.pause_wakes(false));
            } else if self.checks.is_open() {
                self.held.end(&mut updates, span);
            } else {
                let turn = std::mem::take(&mut self.turn);
                if turn.wanted(self.turns.load(Ordering::Relaxed)) {
                    let record = self.record(turn, span);
                    for update in &mut updates {
                        crate::update::with_turn(update, &record);
                    }
                }
            }
        }
        for update in updates {
            self.forward.emit(update);
        }
        for prompt in self.ids.take_inserted() {
            self.turn.took(&prompt);
            let Some(request) = prompt.request else {
                continue;
            };
            let inserted = yi_types::acp::AcpPromptResult {
                message_id: prompt.message_id,
                queue_place: None,
            };
            crate::respond(&self.forward.sink, request, Ok(serde_json::json!(inserted)));
        }
        if let AgentEvent::MessageEnd { message } = event
            && matches!(
                message,
                AgentMessage::User { .. } | AgentMessage::Assistant { .. }
            )
        {
            self.committed(message);
        }
        match event {
            AgentEvent::ChildUpdate { .. } => self.adopt_children(),
            AgentEvent::MessageEnd { .. }
            | AgentEvent::ToolExecutionEnd { .. }
            | AgentEvent::AgentEnd { .. } => {
                self.watch_goal();
                self.watch_workdir();
                self.watch_plan();
                if matches!(event, AgentEvent::ToolExecutionEnd { tool_name, .. } if tool_name == "todo")
                {
                    self.watch_claims();
                }
                if matches!(event, AgentEvent::AgentEnd { .. }) {
                    (self.last_active).store(crate::daemon::now_ms(), Ordering::Relaxed);
                    self.title();
                }
            }
            _ => {}
        }
    }
}

impl Parent {
    fn record(&self, turn: crate::turn::Turn, span: Option<(LogMark, LogMark)>) -> AcpTurn {
        let store = self.session.store();
        let usage = (store.zip(span))
            .map(|(store, span)| crate::turn::run_usage(&lock_session(&store), span))
            .unwrap_or_else(yi_types::message::Usage::zero);
        let mut record = turn.record(usage);
        record.leftovers = crate::turn::leftovers(&self.host);
        record
    }

    /// Invariant: the loop releases after its last run went idle, so that run's end was sent
    /// before the release, and the biased select below reads it first.
    fn release(&mut self, (line, cancelled): crate::check::Released) {
        let (mut idle, span) = std::mem::take(&mut self.held).release(cancelled);
        let unstopped =
            line.kind == CheckKind::Other(yi_runtime::goal::chase::UNSTOPPED.to_owned());
        let mut turn = std::mem::take(&mut self.turn);
        turn.check = Some(line);
        if turn.wanted(self.turns.load(Ordering::Relaxed)) {
            let mut record = self.record(turn, span);
            if cancelled {
                (record.end, record.kind) = (RunEnd::Aborted, FinalKind::NoAnswer);
            }
            crate::update::with_turn(&mut idle, &record);
        }
        match unstopped {
            true => self.checks.outlived(),
            false => {
                let session = Arc::clone(&self.session);
                self.checks.finish(move || session.pause_wakes(false));
            }
        }
        self.forward.emit(idle);
    }
}

pub(crate) async fn forward_parent(
    mut events: tokio::sync::broadcast::Receiver<AgentEvent>,
    mut parent: Parent,
) {
    loop {
        tokio::select! {
            biased;
            next = yi_runtime::next_event(&mut events) => match next {
                Some(Ok(event)) => parent.reduce(&event),
                Some(Err(gap)) => {
                    halt_refused(&parent.checks, &parent.ids);
                    lag(&parent.forward, &mut parent.turn, &parent.ids, gap.dropped);
                }
                None => break,
            },
            Some(released) = parent.released.recv() => parent.release(released),
        }
    }
}

/// A lag refuses every prompt whose insertion it may have dropped; a checked one's loop stops
/// with it, or it would go on re-prompting for a caller already told it failed.
fn halt_refused(checks: &crate::check::Checks, ids: &IdMap) {
    for prompt in crate::update::queued(ids.waiting()).iter() {
        if prompt.request.is_some() {
            checks.halt(Some(&prompt.message_id));
        }
    }
}

pub(crate) fn lag(forward: &Forward, turn: &mut crate::turn::Turn, ids: &IdMap, dropped: u64) {
    forward.gap(dropped);
    turn.lagged(dropped);
    // Invariant: a lag may have dropped an insertion; a refusal beats a success naming it.
    let lost = "the update stream lagged past this prompt's insertion";
    crate::resident::refuse_requests(&forward.sink, ids.waiting(), -32603, lost);
}

pub(crate) fn session_name(store: &SharedSession) -> Option<String> {
    let session = lock_session(store);
    if let Some(name) = session.name() {
        return Some(name);
    }
    session.find_entry(|entry| match entry {
        Entry::Message {
            message: AgentMessage::User { content, .. },
            ..
        } => yi_runtime::session_store::session_title(&crate::update::plain(content, " ")),
        _ => None,
    })
}

#[cfg(test)]
mod committed_tests {
    use super::*;
    use yi_types::acp::AcpCommitted;
    use yi_types::message::UserContent;

    fn message(id: &str, seq: u64, text: String) -> Entry {
        Entry::Message {
            id: id.to_owned(),
            parent_id: None,
            seq,
            timestamp: 0,
            message: AgentMessage::user_input(UserContent::Text(text), 0),
            terminate: None,
        }
    }

    #[test]
    fn an_oversized_committed_ancestor_is_dropped_with_a_resume_notice()
    -> Result<(), Box<dyn std::error::Error>> {
        let overhead = serde_json::to_vec(&message("large", 1, String::new()))?.len();
        let fits = crate::replay::REPLAY_BYTES
            .checked_sub(overhead)
            .ok_or("entry overhead exceeds budget")?;
        let mut exact = AcpCommitted {
            entry: message("target", 2, "target".to_owned()),
            ancestors: vec![message("large", 1, "x".repeat(fits))],
            ancestors_notice: None,
        };
        Parent::cap_committed(&mut exact);
        assert_eq!(exact.ancestors.len(), 1);
        assert_eq!(exact.ancestors_notice, None);

        let large = "x".repeat(crate::replay::REPLAY_BYTES.saturating_add(1));
        let mut committed = AcpCommitted {
            entry: message("target", 2, "target".to_owned()),
            ancestors: vec![message("large", 1, large)],
            ancestors_notice: None,
        };
        Parent::cap_committed(&mut committed);
        assert!(committed.ancestors.is_empty());
        let notice = committed
            .ancestors_notice
            .as_deref()
            .ok_or("no cap notice")?;
        assert!(
            notice.starts_with("[…] kept 0 of 1 committed ancestors"),
            "{notice}"
        );
        assert!(notice.contains("8 MiB"), "{notice}");
        assert!(notice.contains("session/resume"), "{notice}");
        assert!(notice.contains("replayFrom: 0"), "{notice}");
        Ok(())
    }
}

#[cfg(test)]
mod lag_tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use crate::update::{IdMap, PendingPrompt};

    /// Dies with a lag that refuses a checked prompt while its loop goes on re-prompting: the
    /// caller was told the prompt failed and model calls kept being spent.
    #[test]
    fn a_lag_that_refuses_the_checked_prompt_stops_its_loop_and_no_other() {
        let halted = |pending: &str, open: &str| {
            let (done, _released) = tokio::sync::mpsc::unbounded_channel();
            let checks = crate::check::Checks::new(done);
            let halt = Arc::new(AtomicBool::new(false));
            checks.open(open, Arc::clone(&halt));
            let prompt = PendingPrompt {
                text: "go".to_owned(),
                message_id: pending.to_owned(),
                request: Some(serde_json::json!(7)),
                schema: None,
                queued: false,
            };
            let ids = IdMap::with_prompts(0, Arc::new(Mutex::new(vec![prompt])));
            super::halt_refused(&checks, &ids);
            halt.load(Ordering::SeqCst)
        };
        assert_eq!(
            (halted("msg_p1", "msg_p1"), halted("msg_p2", "msg_p1")),
            (true, false)
        );
    }
}
