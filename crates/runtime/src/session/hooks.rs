//! The session's handle vocabulary: every closure the runtime hands a subsystem so it can
//! steer, notice or read this session without holding it. The run loop stays out.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use yi_types::entry::Entry;
use yi_types::message::{AgentMessage, Attribution, Usage};
use yi_types::model::{Effort, Model};
use yi_types::wire::SessionStats;

use super::run::{self, Queued};
use super::{
    AgentSession, EnvironmentFn, ExtHook, RunParts, Shared, Status, StillNews, dispatch_ext,
    host_text, record_store_error, store_of,
};

pub(super) type LedgerFold = dyn FnMut(&str, &[Entry], &SessionStats, Option<&Path>) + Send;

pub(super) enum Choice {
    Restore(Model),
    Switch(Model),
    Effort,
}

pub(super) fn write_slot<T>(slot: &Mutex<T>, value: T) -> Option<T> {
    slot.lock()
        .ok()
        .map(|mut slot| std::mem::replace(&mut *slot, value))
}

/// Invariant: `at` is the last typed user text and `seen` the prefix already searched.
#[derive(Default)]
struct Task {
    at: Option<(usize, AgentMessage)>,
    seen: usize,
}

impl Task {
    fn latest(&mut self, messages: &[AgentMessage]) -> Option<(usize, AgentMessage)> {
        let moved = self
            .at
            .as_ref()
            .is_some_and(|(index, message)| messages.get(*index) != Some(message));
        if moved || messages.len() < self.seen {
            *self = Task::default();
        }
        let found = (self.seen..messages.len()).rev().find(|index| {
            note_examined();
            messages.get(*index).is_some_and(is_typed)
        });
        if let Some(index) = found {
            self.at = messages.get(index).cloned().map(|message| (index, message));
        }
        self.seen = messages.len();
        self.at.clone()
    }
}

fn is_typed(message: &AgentMessage) -> bool {
    crate::rules::typed_text(message).is_some()
}

#[cfg(test)]
thread_local! {
    static EXAMINED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn note_examined() {
    #[cfg(test)]
    EXAMINED.with(|count| count.set(count.get().saturating_add(1)));
}

#[cfg(test)]
fn examinations() -> usize {
    EXAMINED.with(std::cell::Cell::get)
}

#[cfg(test)]
fn forget_examinations() {
    EXAMINED.with(|count| count.set(0));
}

pub(super) fn wait_hook(shared: &Shared) -> Arc<crate::compaction::WaitFn> {
    let events = shared.events.clone();
    Arc::new(move |wait| {
        let _ = events.send(yi_types::event::AgentEvent::Wait { wait });
    })
}

pub(super) fn settings_of(shared: &Shared) -> (Model, Effort) {
    let model = shared
        .model
        .lock()
        .map(|model| model.clone())
        .unwrap_or_else(|poisoned| poisoned.into_inner().clone());
    let effort = shared
        .effort
        .lock()
        .map(|effort| *effort)
        .unwrap_or_else(|poisoned| *poisoned.into_inner());
    (model, effort)
}

/// Incident: the kernel registry holds the heartbeat service, whose lane holds `shared`: no drop
/// broke that cycle, so an ended session's timer rewrote its ledger over the next holder's edits.
impl Drop for AgentSession {
    fn drop(&mut self) {
        if let Some(service) = self.heartbeat_service() {
            service.end();
        }
    }
}

impl AgentSession {
    /// What `read` finds in this session, and the default once it is gone. Invariant: a hook holds
    /// the session weakly, or what it is handed to, which the session holds, keeps it in memory.
    pub(super) fn later<T: Default + 'static>(
        &self,
        read: impl Fn(&Arc<Shared>) -> T + Send + Sync + 'static,
    ) -> Arc<dyn Fn() -> T + Send + Sync> {
        let shared = Arc::downgrade(&self.shared);
        Arc::new(move || {
            let shared = shared.upgrade();
            shared.map_or_else(T::default, |shared| read(&shared))
        })
    }

    /// [`Self::parts`] as they are now, for a hook: `None` once the session is gone.
    fn later_parts(&self) -> impl Fn() -> Option<RunParts> + Send + Sync + use<> {
        let RunParts {
            shared,
            provider,
            system_prompt,
            tool_execution,
            compactor,
            on_compacted,
            tool_cwd,
            permission,
            wall,
        } = self.parts();
        let shared = Arc::downgrade(&shared);
        move || {
            Some(RunParts {
                shared: shared.upgrade()?,
                provider: Arc::clone(&provider),
                system_prompt: Arc::clone(&system_prompt),
                tool_execution,
                compactor: compactor.clone(),
                on_compacted: on_compacted.clone(),
                tool_cwd: tool_cwd.clone(),
                permission: permission.clone(),
                wall: wall.clone(),
            })
        }
    }

    /// Resolves once the session is retired or dropped: what ends a task that serves it.
    pub(crate) fn gone(&self) -> impl Future<Output = ()> + Send + use<> {
        let mut retired = self.shared.retired.subscribe();
        async move {
            let _a_dropped_session_is_gone_too = retired.wait_for(|retired| *retired).await;
        }
    }

    /// Runs `observe` over this session's events until [`Self::gone`].
    pub(crate) fn observe(
        &self,
        mut observe: impl FnMut(&yi_types::event::AgentEvent) + Send + 'static,
    ) {
        let (mut events, gone) = (self.subscribe(), self.gone());
        tokio::spawn(async move {
            let mut gone = std::pin::pin!(gone);
            loop {
                let event = tokio::select! {
                    biased;
                    event = events.recv() => event,
                    () = &mut gone => break,
                };
                match event {
                    Ok(event) => observe(&event),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }

    pub fn set_environment(&self, hook: Arc<EnvironmentFn>) {
        if let Ok(mut slot) = self.shared.environment.lock() {
            *slot = Some(hook);
        }
    }

    /// Invariant: a resumed session's state is a fold of its ledger, never a count from zero;
    /// `fold` reads each store attached after this call (id, branch, totals) before a request.
    pub(crate) fn on_attach(
        &self,
        fold: impl FnMut(&str, &[Entry], &SessionStats, Option<&Path>) + Send + 'static,
    ) {
        let mut folds = self
            .on_attach
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        folds.push(Box::new(fold));
    }

    pub(crate) fn restore_choice(&self, model: Model, effort: Effort) {
        self.commit_choice(Choice::Restore(model), effort);
    }

    pub(super) fn commit_choice(&self, choice: Choice, effort: Effort) {
        let (model, record_effort) = match choice {
            Choice::Restore(model) => (Some(model), true),
            Choice::Switch(model) => (Some(model), false),
            Choice::Effort => (None, false),
        };
        let effort_only = model.is_none();
        if let Some(model) = model {
            self.record_model(&model);
            if record_effort {
                self.record_effort(effort);
            }
            let _ = write_slot(&self.shared.model, model);
        }
        if write_slot(&self.shared.effort, effort).is_some_and(|old| old != effort) && effort_only {
            self.record_effort(effort);
        }
    }

    pub(super) fn record_model(&self, model: &Model) {
        self.append_state_entry(Entry::ModelChange {
            id: String::new(),
            provider: model.provider.clone(),
            model_id: model.id.clone(),
            parent_id: None,
            seq: 0,
            timestamp: 0,
        });
    }

    pub(super) fn record_effort(&self, effort: Effort) {
        self.append_state_entry(Entry::ThinkingLevelChange {
            id: String::new(),
            thinking_level: effort.to_string(),
            parent_id: None,
            seq: 0,
            timestamp: 0,
        });
    }

    pub(super) fn restore_from_ledger(&self, entries: &[Entry]) {
        let (mut effort, mut last) = (None, None);
        for entry in entries {
            match entry {
                Entry::ModelChange {
                    provider, model_id, ..
                } => {
                    last = Some((provider, model_id));
                }
                Entry::ThinkingLevelChange { thinking_level, .. } => {
                    match thinking_level.parse::<Effort>() {
                        Ok(level) => effort = Some(level),
                        Err(_) => record_store_error(
                            &self.shared,
                            &yi_session::SessionError::InvalidPayload(format!(
                                "the ledger's thinking level {thinking_level} did not parse"
                            )),
                        ),
                    }
                }
                _ => {}
            }
        }
        // Invariant: waited for, or the next prompt would go to another model and nobody be told.
        if let Some((provider, id)) = last {
            match crate::provider::discover::select_model(provider, id) {
                Ok(model) => drop(write_slot(&self.shared.model, model)),
                Err(error) => record_store_error(
                    &self.shared,
                    &yi_session::SessionError::InvalidPayload(format!(
                        "the ledger switched to {provider}/{id}, which the catalog does not resolve: {error}"
                    )),
                ),
            }
        }
        let restored = self.model().clamp_effort(effort.unwrap_or(self.effort()));
        let _ = write_slot(&self.shared.effort, restored);
        let (id, stats, file) = store_of(&self.shared).map_or_else(
            || (String::new(), SessionStats::zero(), None),
            |store| {
                let session = yi_session::lock_session(&store);
                let file = session.file_path().cloned();
                (session.metadata().id.clone(), session.stats(), file)
            },
        );
        let mut folds = self
            .on_attach
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for fold in folds.iter_mut() {
            fold(&id, entries, &stats, file.as_deref());
        }
    }

    /// Invariant: the stop check holds the session weakly, since the session holds the broker; a
    /// session that is gone answers no ask, so it reads as stopped.
    pub(super) fn wire_broker(&self, broker: &crate::permission::PermissionBroker) {
        let (shared, journal) = (Arc::downgrade(&self.shared), Arc::downgrade(&self.shared));
        let store = move || journal.upgrade().and_then(|shared| store_of(&shared));
        broker.set_rule_journal(crate::wiring::journal_into(Arc::new(store)));
        let over = |shared: Arc<Shared>| shared.signal.is_fired() || *shared.retired.borrow();
        broker.set_stop(Arc::new(move || shared.upgrade().is_none_or(over)));
    }

    pub fn abort(&self) {
        (self.shared.stops).fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.shared.signal.fire();
    }

    /// How often this session was stopped; an interrupt that only sends what is queued is no stop.
    pub(crate) fn stops(&self) -> u64 {
        self.shared.stops.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// [`Self::stops`] for what outlives a borrow of the session.
    pub(crate) fn stop_count(&self) -> std::sync::Arc<dyn Fn() -> u64 + Send + Sync> {
        let shared = Arc::downgrade(&self.shared);
        Arc::new(move || {
            let shared = shared.upgrade();
            shared.map_or(0, |shared| {
                shared.stops.load(std::sync::atomic::Ordering::SeqCst)
            })
        })
    }

    /// Stops the running run and has its end start the steers queued behind it, which a plain
    /// [`Self::abort`] leaves for the user's next turn. An idle session has nothing to stop.
    pub fn interrupt_to_send(&self) {
        let Ok(status) = self.shared.status.lock() else {
            return;
        };
        if *status == Status::Running {
            self.shared
                .resume
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.shared.signal.fire();
        }
    }

    /// While on, a wake, a mail, a follow-up or a direct prompt waits instead of starting a run;
    /// off, the first one owed starts. A checked loop holds it so no run but its own folds in.
    pub fn pause_wakes(&self, on: bool) {
        let parts = self.parts();
        let was = (parts.shared.paused).swap(on, std::sync::atomic::Ordering::SeqCst);
        if was && !on {
            run::kick(&parts);
        }
    }

    /// Whether the prompt submitted tagged `tag` still waits in either queue for a run to take it.
    pub fn holds(&self, tag: &str) -> bool {
        let held = |queued: &Queued| queued.tag.as_deref() == Some(tag);
        let (steer, follow) = (&self.shared.steer, &self.shared.follow_up);
        steer.lock().is_ok_and(|queue| queue.iter().any(held))
            || follow.lock().is_ok_and(|queue| queue.iter().any(held))
    }

    /// Takes back the user's text-only steer `text` before any run reads it, so the queue does not
    /// also deliver what the person is editing; a steer with a picture stays, the box cannot hold it.
    pub fn unsteer(&self, text: &str) -> bool {
        let Ok(mut queue) = self.shared.steer.lock() else {
            return false;
        };
        let held = |queued: &Queued| {
            queued.message.attribution() == Attribution::User
                && !super::prompt::carries_image(&queued.message)
                && super::prompt::prompt_text(&queued.message) == text
        };
        let Some(at) = queue.iter().position(held) else {
            return false;
        };
        queue.remove(at);
        true
    }

    /// True from an [`Self::abort`] until the next run starts: what stops work between runs.
    pub(crate) fn abort_flag(&self) -> yi_tools::CancelFlag {
        let shared = Arc::downgrade(&self.shared);
        // A session that is gone is a stopped one.
        Arc::new(move || (shared.upgrade()).is_none_or(|shared| shared.signal.is_fired()))
    }

    /// The interrupt's epoch, read when a run is requested for [`Self::prompt_requested`].
    pub fn abort_epoch(&self) -> u64 {
        self.shared.signal.epoch()
    }

    pub async fn wait_idle(&self) {
        super::until(&self.shared.idle, || match self.status() {
            Status::Idle => std::ops::ControlFlow::Break(()),
            _ => std::ops::ControlFlow::Continue(None),
        })
        .await;
    }

    /// Returns once the last run's end checkpoint and turn-end records are in the store.
    pub async fn wait_settled(&self) {
        super::until(&self.shared.idle, || match self.settling() {
            true => std::ops::ControlFlow::Continue(None),
            false => std::ops::ControlFlow::Break(()),
        })
        .await;
    }

    #[must_use]
    pub fn settling(&self) -> bool {
        (self.shared.settling).load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn ext_hook(&self) -> ExtHook {
        let shared = Arc::downgrade(&self.shared);
        Arc::new(move |event| {
            if let Some(shared) = shared.upgrade() {
                dispatch_ext(&shared, &event);
            }
        })
    }

    /// Read per call: the engine attaches after the heartbeat service is wired.
    pub fn rules_handle(
        &self,
    ) -> Arc<dyn Fn() -> Option<Arc<crate::rules::RuleEngine>> + Send + Sync> {
        self.later(|shared| shared.rules.lock().ok().and_then(|slot| slot.clone()))
    }

    pub fn store_handle(
        &self,
    ) -> std::sync::Arc<dyn Fn() -> Option<yi_session::SharedSession> + Send + Sync> {
        self.later(store_of)
    }

    /// The environment block as the host would render it now, for checks that count its facts.
    pub fn environment_handle(&self) -> Arc<dyn Fn() -> Option<String> + Send + Sync> {
        self.later(|shared| {
            let hook = shared
                .environment
                .lock()
                .ok()
                .and_then(|slot| slot.clone())?;
            hook()
        })
    }

    /// Incident: snapshotting these left `rlm.run` and `model.info` on the
    /// startup model once the TUI could switch.
    pub fn kernel_state_handle(&self) -> Arc<dyn Fn() -> Option<String> + Send + Sync> {
        let kernel = Arc::downgrade(&self.kernel);
        Arc::new(move || {
            let kernel = kernel.upgrade()?;
            let service = kernel.lock().ok()?.clone();
            service.map(|service| service.state())
        })
    }

    pub fn settings_handle(&self) -> Arc<dyn Fn() -> (Model, Effort) + Send + Sync> {
        let (shared, last) = (Arc::downgrade(&self.shared), settings_of(&self.shared));
        Arc::new(move || match shared.upgrade() {
            Some(shared) => settings_of(&shared),
            None => last.clone(),
        })
    }

    /// A steer wakes an idle session through the one queue; a follow-up waits for a turn's answer.
    pub fn heartbeat_hook(
        &self,
    ) -> Arc<dyn Fn(AgentMessage, yi_types::schedule::DeliveryMode) + Send + Sync> {
        let parts = self.later_parts();
        Arc::new(move |message, mode| {
            let Some(parts) = parts() else { return };
            match mode {
                yi_types::schedule::DeliveryMode::Steer => {
                    run::enqueue(&parts, Queued::new(message, true, None));
                }
                yi_types::schedule::DeliveryMode::FollowUp => {
                    run::follow(&parts, message, None);
                }
            }
        })
    }

    pub fn deliver_hook(&self) -> Arc<dyn Fn(AgentMessage, bool) + Send + Sync> {
        let parts = self.later_parts();
        Arc::new(move |message, wakes| {
            if let Some(parts) = parts() {
                run::enqueue(&parts, Queued::new(message, wakes, None));
            }
        })
    }

    pub fn install_extensions(&self, host: crate::ext::Host) {
        if let Ok(mut slot) = self.shared.ext.lock() {
            *slot = Some(Arc::new(Mutex::new(host)));
        }
        let deliver = self.deliver_hook();
        if let Some(host) = self.extensions()
            && let Ok(mut host) = host.lock()
        {
            host.set_screen(self.screeners());
            host.set_deliver(Arc::new(move |message| {
                deliver(message, false);
            }));
        }
    }

    /// The screen this session's outside text is judged by: its own, never another session's.
    pub fn screeners(&self) -> crate::classifier::Screeners {
        self.shared.screen.clone()
    }
    /// Delivers each text `observe` returns as a shown notice of `custom_type`, never a wake:
    /// a notice must not buy another turn.
    pub fn show_notices(
        &self,
        custom_type: &'static str,
        mut observe: impl FnMut(&yi_types::event::AgentEvent) -> Option<String> + Send + 'static,
    ) {
        let deliver = self.deliver_hook();
        self.observe(move |event| {
            if let Some(text) = observe(event) {
                let notice = AgentMessage::host_note(custom_type, text, yi_session::now_ms());
                deliver(notice, false);
            }
        });
    }

    pub fn mail_hook(&self) -> Arc<dyn Fn() -> Vec<serde_json::Value> + Send + Sync> {
        self.later(|shared| {
            let taken = shared
                .steer
                .lock()
                .map(|mut queue| run::take_mail(&mut queue));
            crate::mail::received(store_of(shared), taken.unwrap_or_default())
        })
    }

    /// Notified whenever a message joins the steer queue, for a wait on [`Self::mail_hook`].
    pub fn mail_arrived(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.shared.mail)
    }

    /// Incident: under a client's cell every finished child woke the idle root, a paid model
    /// turn for news the cell was about to read itself; while one runs, the notice only queues.
    pub fn wake_idle_hook(&self) -> Arc<dyn Fn(AgentMessage, Option<StillNews>) + Send + Sync> {
        let (parts, kernel) = (self.later_parts(), Arc::downgrade(&self.kernel));
        Arc::new(move |message, news| {
            let (Some(parts), Some(kernel)) = (parts(), kernel.upgrade()) else {
                return;
            };
            let cell = kernel
                .lock()
                .ok()
                .and_then(|slot| slot.clone())
                .is_some_and(|service| service.user_cell_running());
            run::enqueue(&parts, Queued::new(message, !cell, news));
        })
    }

    /// Running ⇒ steer queue (next tool boundary); idle ⇒ follow-up queue: a
    /// message sent through here never wakes an idle session.
    pub fn advisory_hook(&self) -> Arc<dyn Fn(AgentMessage) + Send + Sync> {
        let shared = Arc::downgrade(&self.shared);
        Arc::new(move |message| {
            let Some(shared) = shared.upgrade() else {
                return;
            };
            let Ok(status) = shared.status.lock() else {
                return;
            };
            if *status == Status::Running {
                if let Ok(mut queue) = shared.steer.lock() {
                    run::push(&mut queue, Queued::new(message, false, None));
                }
            } else if let Ok(mut queue) = shared.follow_up.lock() {
                queue.push(Queued::new(message, false, None));
            }
        })
    }

    /// What a fork is seeded with: the history as this session's requests send it, cut results as
    /// placeholders, so a child never carries bytes this session's model already stopped seeing.
    pub fn history_handle(&self) -> Arc<dyn Fn() -> Vec<AgentMessage> + Send + Sync> {
        self.later(|shared| {
            let messages = shared
                .messages
                .lock()
                .map(|messages| messages.clone())
                .unwrap_or_default();
            crate::reclaim::for_fork(&shared.reclaimed, messages)
        })
    }

    /// Invariant: a judgement reads the tail plus the last typed user text, found once and then
    /// tracked by index, so its cost is the bound and not the session.
    pub fn history_tail(&self, tail: usize) -> Arc<dyn Fn() -> Vec<AgentMessage> + Send + Sync> {
        let task = Mutex::new(Task::default());
        self.later(move |shared| {
            let Ok(messages) = shared.messages.lock() else {
                return Vec::new();
            };
            let start = messages.len().saturating_sub(tail);
            let (_, window) = messages.split_at(start);
            let Ok(mut task) = task.lock() else {
                return window.to_vec();
            };
            match task.latest(&messages).filter(|(index, _)| *index < start) {
                Some((_, message)) => std::iter::once(message)
                    .chain(window.iter().cloned())
                    .collect(),
                None => window.to_vec(),
            }
        })
    }

    /// Summed under the lock, not over a history clone; `None` when poisoned, never a fake `0.0`.
    /// The flag is true when a reply came back without usage, so the sum is a lower bound.
    pub fn cost_handle(&self) -> Arc<dyn Fn() -> Option<(f64, bool)> + Send + Sync> {
        self.later(|shared| {
            let messages = shared.messages.lock().ok()?;
            let usages = messages.iter().filter_map(|message| match message {
                AgentMessage::Assistant { usage, .. } => Some(usage),
                AgentMessage::ToolResult {
                    usage: Some(usage), ..
                } => Some(usage),
                _ => None,
            });
            Some(usages.fold((0.0, false), |(cost, lower_bound), usage| {
                let spent = usage.cost.total.as_f64().unwrap_or(0.0);
                (cost + spent, lower_bound || usage.unknown)
            }))
        })
    }

    pub fn usage_handle(&self) -> Arc<dyn Fn() -> Option<Usage> + Send + Sync> {
        self.later(|shared| {
            shared
                .last_usage
                .lock()
                .ok()
                .and_then(|usage| usage.clone())
        })
    }

    pub fn activity_handle(&self) -> Arc<dyn Fn() -> bool + Send + Sync> {
        self.later(|shared| {
            shared
                .status
                .lock()
                .map(|status| *status == Status::Running)
                .unwrap_or(false)
        })
    }

    pub fn halt_hook(&self) -> Arc<dyn Fn(bool) -> bool + Send + Sync> {
        let parts = self.later_parts();
        Arc::new(move |on| {
            let Some(parts) = parts() else { return false };
            let held = &parts.shared.held;
            let was = held.swap(on, std::sync::atomic::Ordering::SeqCst);
            if !on {
                if was {
                    run::kick(&parts);
                }
                return was;
            }
            let running = parts
                .shared
                .status
                .lock()
                .is_ok_and(|status| *status == Status::Running);
            parts.shared.signal.fire();
            running
        })
    }

    /// Before anything builds a [`crate::goal::Checker`]. Incident: the broker arrived last, so every
    /// check held none and ran on the host, while a test that built one by hand stayed green.
    pub(crate) fn hold_gate(
        &self,
        broker: Option<Arc<crate::permission::PermissionBroker>>,
        wall: crate::wall::Wall,
    ) {
        if let Ok(mut slot) = self.permission.lock() {
            *slot = broker;
        }
        self.set_wall(wall);
    }

    /// Sandbox and wall for a check this session runs.
    pub(crate) fn checker(&self) -> crate::goal::Checker {
        let broker = self.permission.lock().ok().and_then(|slot| slot.clone());
        crate::goal::Checker::new(broker, self.wall())
    }

    /// Invariant: an idle queue holds inboxed notices and held follow-ups waiting for another
    /// turn, so only a queue behind a running turn is pending work that defers a heartbeat.
    pub fn heartbeat_deliverer(&self) -> Arc<crate::schedule::DeliverFn> {
        let shared = Arc::downgrade(&self.shared);
        let compactor = self.compactor.clone();
        let checker = self.checker();
        let (hook, quiet) = (self.heartbeat_hook(), self.deliver_hook());
        Arc::new(move |job, firing| {
            let shared = shared.upgrade().ok_or("the session has ended")?;
            let is_streaming = shared
                .status
                .lock()
                .is_ok_and(|status| *status == Status::Running);
            let queued = shared.steer.lock().is_ok_and(|queue| !queue.is_empty())
                || shared.follow_up.lock().is_ok_and(|queue| !queue.is_empty());
            let activity = crate::schedule::SessionActivity {
                is_streaming,
                is_compacting: compactor.as_ref().is_some_and(|c| c.compacting()),
                has_pending_session_work: is_streaming && queued,
            };
            // Paused and idle, the tick stays owed: its wake would wait in a queue already copied.
            let paused = shared.paused.load(std::sync::atomic::Ordering::SeqCst);
            if (paused && !is_streaming) || crate::schedule::should_defer(job, &activity) {
                return Ok(crate::schedule::RunOutcome::Deferred);
            }
            let todos = shared
                .todos
                .lock()
                .ok()
                .and_then(|slot| slot.as_ref().map(Arc::clone))
                .ok_or("a tick creates a todo, and this session has no todo list")?;
            let fired =
                crate::schedule::clock::fire_with_hooks(&todos, job, firing, Some(&checker))?;
            let outcome = crate::schedule::clock::outcome(&fired);
            if let Some(wake) =
                crate::schedule::clock::wake_message(job, &fired, yi_session::now_ms())
            {
                let mode = job
                    .delivery_mode
                    .unwrap_or(crate::schedule::DEFAULT_HEARTBEAT_DELIVERY_MODE);
                match crate::post::rings(job, &wake) {
                    true => hook(wake, mode),
                    false => quiet(wake, false),
                }
            }
            Ok(outcome)
        })
    }

    /// Job reports (§4.3) start a turn on an idle session; false once retired, ending the loop.
    /// Each carries its `news`: a report already read by a wait on the job is dropped unread.
    pub fn job_report_hook(&self) -> Arc<super::run::JobReportFn> {
        let parts = self.later_parts();
        Arc::new(move |reports: Vec<(String, StillNews)>| {
            let Some(parts) = parts().filter(|parts| !*parts.shared.retired.borrow()) else {
                return false;
            };
            for (text, news) in reports {
                run::follow(
                    &parts,
                    host_text(yi_types::message::HostSource::Job, &text),
                    Some(news),
                );
            }
            true
        })
    }

    pub fn is_retired(&self) -> bool {
        *self.shared.retired.borrow()
    }

    pub fn job_owner(&self) -> yi_tools::jobs::JobOwner {
        self.shared.job_owner
    }

    pub fn wait_hook(&self) -> Arc<crate::compaction::WaitFn> {
        wait_hook(&self.shared)
    }

    pub fn notice_hook(
        &self,
        source: yi_types::message::HostSource,
    ) -> Arc<dyn Fn(&str) + Send + Sync> {
        let parts = self.later_parts();
        Arc::new(move |text: &str| {
            if let Some(parts) = parts() {
                run::enqueue(&parts, Queued::new(host_text(source, text), false, None));
            }
        })
    }

    /// The model snapshot is taken now: a later [`AgentSession::set_model`] leaves percent
    /// computed against the old window until re-wired.
    pub fn compact_status_handle(
        &self,
    ) -> Option<Arc<dyn Fn() -> crate::compaction::CompactStatus + Send + Sync>> {
        let compactor = self.compactor.clone()?;
        let shared = Arc::downgrade(&self.shared);
        let model = self.model();
        Some(Arc::new(move || {
            let shared = shared.upgrade();
            match shared.as_ref().map(|shared| shared.messages.lock()) {
                Some(Ok(messages)) => compactor.status(&messages, &model),
                _ => compactor.status(&[], &model),
            }
        }))
    }

    /// Usable after the session ends: a child's late usage still lands on the ledger and the bill.
    pub fn attribution_handle(&self) -> Arc<dyn Fn(&Usage) + Send + Sync> {
        let (book, shared) = (self.book(), Arc::downgrade(&self.shared));
        let bill = Arc::clone(&self.shared.bill);
        Arc::new(move |child: &Usage| {
            if let Some(bill) = bill.get() {
                bill(child);
            }
            if let Some(shared) = shared.upgrade()
                && let Ok(mut messages) = shared.messages.lock()
                && let Some(AgentMessage::Assistant { usage, .. }) = messages
                    .iter_mut()
                    .rev()
                    .find(|message| matches!(message, AgentMessage::Assistant { .. }))
            {
                yi_context::attribution::attribute_child_usage(usage, child);
            }
            book(
                yi_context::attribution::CHILD_USAGE_CAUSE,
                child.clone(),
                None,
            );
        })
    }

    /// Writes one usage row on the ledger of the store attached when it is called. Invariant: it
    /// holds the store's slot, never the session, since a turn's usage can settle after both.
    fn book(&self) -> impl Fn(&str, Usage, Option<serde_json::Value>) + Send + Sync + use<> {
        let (store, shared) = (Arc::clone(&self.shared.store), Arc::downgrade(&self.shared));
        move |cause, usage, details| {
            let Some(store) = store.lock().ok().and_then(|slot| slot.clone()) else {
                return;
            };
            let booked = crate::spend::append_main_usage(&store, cause.to_owned(), usage, details);
            if let (Err(error), Some(shared)) = (booked, shared.upgrade()) {
                record_store_error(&shared, &error);
            }
        }
    }

    /// A turn's usage settled after it ended is a `settled` main-lane row with its upstream;
    /// a child's also bills its parent, as its entries do.
    pub(crate) fn settle_hook(
        &self,
        parent: Option<Arc<crate::subagent::AttributeFn>>,
    ) -> yi_ai::settle::Settle {
        let book = self.book();
        yi_ai::settle::Settle(Arc::new(move |usage: Usage, upstream: Option<String>| {
            let details = upstream.map(|name| serde_json::json!({"provider": name}));
            book(crate::spend::SETTLED_CAUSE, usage.clone(), details);
            if let Some(attribute) = &parent {
                attribute(&usage);
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use yi_types::message::Usage;
    use yi_types::model::Effort;
    use yi_types::record::LaneRecord;

    /// Dies with an ask that outlives its session: nobody is left to answer it for, and it held
    /// its thread until the process ended.
    #[test]
    fn an_ask_ends_with_the_session_it_is_for() {
        for retired in [true, false] {
            let (events, _) = tokio::sync::broadcast::channel(8);
            let asker: crate::permission::Asker =
                Arc::new(|ask| match ask.stop.is_some_and(|stop| stop()) {
                    true => crate::permission::AskOutcome::Reject,
                    false => crate::permission::AskOutcome::AllowOnce,
                });
            let (mode, cwd) = (yi_permission::PermissionMode::Ask, std::env::temp_dir());
            let broker = crate::permission::PermissionBroker::new(
                mode,
                cwd,
                Vec::new(),
                Some(asker),
                events,
            );
            let provider = Arc::new(crate::provider::ProviderStream::new(None));
            let session = crate::session::AgentSession::new(settle_test_config(), provider);
            session.wire_broker(&broker);
            let waits = || {
                let ask = crate::permission::PermissionAsk {
                    stop: None,
                    agent: None,
                    title: "a",
                    description: "b",
                    patch: None,
                    changes: &[],
                    grants: &[],
                    tool_call_id: None,
                };
                broker.confirm(&ask).allows()
            };
            assert!(waits());
            match retired {
                true => drop(session.retire()),
                false => drop(session),
            }
            assert!(!waits(), "an ask waits on a session that is gone");
        }
    }

    fn settle_test_config() -> crate::session::SessionConfig {
        crate::session::SessionConfig {
            system_prompt: String::new(),
            model: yi_ai::faux::faux_model(),
            thinking_level: None,
            tool_execution: yi_loop::ExecutionMode::Sequential,
        }
    }

    fn store(id: &str) -> yi_session::SharedSession {
        Arc::new(Mutex::new(yi_session::SessionStore::in_memory(
            yi_session::SessionMetadata {
                id: id.to_owned(),
                created_at: 0,
                parent_session_id: None,
                name: None,
            },
        )))
    }

    fn wiring(
        provider: &Arc<crate::provider::ProviderStream>,
        root: &std::path::Path,
        parent_link: Option<crate::ParentLink>,
    ) -> crate::RuntimeWiring {
        crate::RuntimeWiring {
            lsp: None,
            provider: Arc::clone(provider),
            system_prompt: String::new(),
            tool_execution: yi_loop::ExecutionMode::Sequential,
            cwd: root.join("cwd"),
            home: root.join("home"),
            lane_slots: 1,
            broker: None,
            tools: Arc::new(Vec::new),
            depth: u8::from(parent_link.is_some()),
            max_depth: 1,
            rlm_dir: root.join("rlm"),
            family_dir: None,
            summarizer: None,
            advisor: None,
            plan_stale_turns: None,
            plans_dir: Some(root.join("plans")),
            parent_link,
            wall: crate::wall::Wall::default(),
            auto_background: None,
            exits_idle: false,
            deadline: None,
            kernel_prewarm: false,
            mcp_read: None,
            sessions_dir: None,
            compact: Default::default(),
            kernels: crate::fetch::KernelServiceMap::new(),
        }
    }

    /// Dies with the hook unwired: a child's cut turn settled after it ended reached neither its
    /// own ledger nor the parent's bill.
    #[test]
    fn a_settled_usage_lands_on_the_ledger_and_bills_the_parent()
    -> Result<(), Box<dyn std::error::Error>> {
        let provider = Arc::new(crate::provider::ProviderStream::new(None));
        let session = super::AgentSession::new(settle_test_config(), provider);
        let store = store("settled");
        session.attach_store(Arc::clone(&store))?;
        let billed = Arc::new(Mutex::new(Vec::new()));
        let bill = Arc::clone(&billed);
        let parent: Arc<crate::subagent::AttributeFn> = Arc::new(move |usage: &Usage| {
            if let Ok(mut seen) = bill.lock() {
                seen.push(usage.clone());
            }
        });
        let mut usage = Usage::zero();
        usage.output = 3089;
        (session.settle_hook(Some(parent)).0)(usage.clone(), Some("Z.AI".to_owned()));
        let records = yi_session::lock_session(&store).find_records(&Default::default())?;
        let booked = records.iter().find_map(|record| match record {
            LaneRecord::Usage {
                cause,
                usage,
                details,
                ..
            } if cause == "settled" => Some((usage.output, details.clone())),
            _ => None,
        });
        assert_eq!(
            booked,
            Some((3089, Some(serde_json::json!({"provider": "Z.AI"}))))
        );
        let seen = billed.lock().map_err(|_| "poisoned")?;
        assert_eq!(
            seen.iter().map(|usage| usage.output).collect::<Vec<_>>(),
            [3089]
        );
        Ok(())
    }

    /// A reader or worker child never reaches attach_runtime, so `new` itself must wire the
    /// hook: unwired, its cut OpenRouter turn settles inline and stalls the child.
    #[test]
    fn a_session_built_without_attach_runtime_still_carries_a_settle_hook() {
        let provider = Arc::new(crate::provider::ProviderStream::new(None));
        super::AgentSession::new(settle_test_config(), Arc::clone(&provider));
        assert!(provider.settle_wired_for_test().is_some());
    }

    /// Dies with the parent bill wired only in attach_runtime: a reader or worker child never
    /// reaches it, so its settled cost booked on its own ledger and the parent's total missed it.
    #[test]
    fn every_child_bills_its_settled_usage_to_its_parent() -> Result<(), Box<dyn std::error::Error>>
    {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let _reactor = runtime.enter();
        let dir = std::env::temp_dir().join(format!("yi-settle-rewire-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("cwd"))?;
        std::fs::create_dir_all(dir.join("home"))?;
        let root_stream = Arc::new(crate::provider::ProviderStream::new(None));
        let mut root = super::AgentSession::new(settle_test_config(), Arc::clone(&root_stream));
        let ledger = store("root");
        root.attach_store(Arc::clone(&ledger))?;
        let host = crate::attach_runtime(&mut root, wiring(&root_stream, &dir, None));
        let lease = yi_types::lease::Lease {
            holder: String::new(),
            parent: String::new(),
            deadline_ms: None,
            tokens: None,
            granted_at: 0,
            revoked: None,
        };
        for (output, role) in [(1, "root"), (2, "reader"), (3, "worker")] {
            let kwargs = serde_json::json!({ "role": role });
            let reader = crate::subagent::reader::parse(kwargs.as_object().ok_or("kwargs")?)?;
            let model = settle_test_config().model;
            let cast = (model, Effort::Low, crate::wall::Wall::default(), reader);
            let (child, _) = host.build(cast, role, &dir.join(role), None, &lease, None)?;
            let hook = child.provider().settle_wired_for_test().ok_or("no hook")?;
            let mut usage = Usage::zero();
            usage.output = output;
            (hook.0)(usage, None);
        }
        let records = yi_session::lock_session(&ledger).find_records(&Default::default())?;
        let mut billed: Vec<_> = records
            .iter()
            .filter_map(|record| match record {
                LaneRecord::Usage { cause, usage, .. }
                    if cause == yi_context::attribution::CHILD_USAGE_CAUSE =>
                {
                    Some(usage.output)
                }
                _ => None,
            })
            .collect();
        billed.sort_unstable();
        let _cleanup = std::fs::remove_dir_all(&dir);
        assert_eq!(
            billed,
            [1, 2, 3],
            "a child's settled usage missed the parent"
        );
        Ok(())
    }

    /// Dies with a hook that holds the session: each of them kept a closed session, its family and
    /// its transcript in memory for the life of the process.
    #[test]
    fn a_closed_session_is_freed_and_what_its_child_owes_late_still_reaches_the_bill()
    -> Result<(), Box<dyn std::error::Error>> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let _reactor = runtime.enter();
        let dir = crate::scratch::Scratch::new("yi-freed")?;
        std::fs::create_dir_all(dir.join("cwd"))?;
        std::fs::create_dir_all(dir.join("home"))?;
        let stream = Arc::new(crate::provider::ProviderStream::new(None));
        let mut root = super::AgentSession::new(settle_test_config(), Arc::clone(&stream));
        let ledger = store("root");
        root.attach_store(Arc::clone(&ledger))?;
        let host = crate::attach_runtime(&mut root, wiring(&stream, &dir, None));
        root.prompt("one turn")?;
        runtime.block_on(root.wait_idle());
        let kwargs = serde_json::json!({"name": "done", "role": "root"});
        let reply = host.spawn(
            "reply".to_owned(),
            kwargs.as_object().cloned().ok_or("kwargs")?,
        )?;
        let id = reply["rlm_child_id"].as_str().ok_or("no child id")?;
        let (late, child) = {
            let children = host.children.lock().map_err(|_| "poisoned")?;
            let child = &children.get(id).ok_or("no child")?.session;
            let hook = child.provider().settle_wired_for_test().ok_or("no hook")?;
            (hook, Arc::downgrade(&child.shared))
        };
        let wait = |what: &str, met: &dyn Fn() -> bool| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while !met() {
                if std::time::Instant::now() >= until {
                    return Err(format!("{what} is held still"));
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Ok(())
        };
        wait("the child's run", &|| {
            (host.children.lock()).is_ok_and(|all| all.values().all(|one| one.exit.is_some()))
        })?;
        let session = Arc::downgrade(&root.shared);
        let kernel = root.kernel_service().map(|kernel| Arc::downgrade(&kernel));
        let family = Arc::downgrade(&host);

        host.close();
        let ended = root.retire();
        runtime.block_on(Arc::clone(&host).finish());
        assert!(runtime.block_on(ended.within(std::time::Duration::from_secs(30))));
        let refused = host.spawn("late".to_owned(), serde_json::Map::new());
        assert!(
            refused.is_err_and(|why| why.contains(crate::PARENT_CLOSED)),
            "a closed parent took another child"
        );
        drop((root, host));

        wait("the session", &|| session.upgrade().is_none())?;
        wait("its kernel", &|| {
            kernel
                .as_ref()
                .is_none_or(|kernel| kernel.upgrade().is_none())
        })?;
        wait("its family", &|| family.upgrade().is_none())?;
        wait("its child", &|| child.upgrade().is_none())?;
        let mut usage = Usage::zero();
        usage.output = 3089;
        (late.0)(usage, None);
        let records = yi_session::lock_session(&ledger).find_records(&Default::default())?;
        assert!(
            records.iter().any(|record| matches!(
                record,
                LaneRecord::Usage { cause, usage, .. }
                    if cause == yi_context::attribution::CHILD_USAGE_CAUSE && usage.output == 3089
            )),
            "a child's cost settled after the close missed the bill"
        );
        Ok(())
    }

    /// Dies with a clock copied at build: an extended worker's plan checks abstained at the old
    /// end, and a copy stamped through the borrowed host moved the parent's clock instead.
    #[test]
    fn an_extension_reaches_the_plan_check_and_the_host_of_that_session_alone()
    -> Result<(), Box<dyn std::error::Error>> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let _reactor = runtime.enter();
        let dir = std::env::temp_dir().join(format!("yi-run-ends-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("cwd"))?;
        std::fs::create_dir_all(dir.join("home"))?;
        let stream = Arc::new(crate::provider::ProviderStream::new(None));
        let mut root = super::AgentSession::new(settle_test_config(), Arc::clone(&stream));
        root.attach_store(store("root"))?;
        let mut wired = wiring(&stream, &dir, None);
        wired.deadline = Some(std::time::Duration::from_secs(1_000));
        let host = crate::attach_runtime(&mut root, wired);
        let spawn = |name: &str| -> Result<Arc<super::AgentSession>, Box<dyn std::error::Error>> {
            let kwargs = serde_json::json!({"name": name, "role": "root", "deadline_s": 60});
            let kwargs = kwargs.as_object().cloned().ok_or("kwargs")?;
            let reply = host.spawn("hold".to_owned(), kwargs)?;
            let id = reply["rlm_child_id"].as_str().ok_or("no child id")?;
            let children = host.children.lock().map_err(|_| "poisoned")?;
            Ok(Arc::clone(&children.get(id).ok_or("no child")?.session))
        };
        let (extended, sibling) = (spawn("extended")?, spawn("sibling")?);
        let checks = |session: &super::AgentSession| {
            let (engine, _) = session.plan_service()?.engine()?;
            engine.verifier.deadline()
        };
        let before = (checks(&extended), checks(&sibling), host.deadline());
        let by = std::time::Duration::from_secs(600);
        host.extend("extended", 600_000)?;
        let after = (checks(&extended), checks(&sibling), host.deadline());
        let end = before.0.ok_or("the worker's plan check has no clock")?;
        assert_eq!(after, (end.checked_add(by), before.1, before.2));
        assert!(before.1.is_some() && before.2.is_some());
        root.extend_deadline(by)?;
        let moved = before.2.and_then(|end| end.checked_add(by));
        assert_eq!((host.deadline(), checks(&root)), (moved, moved));
        let _cleanup = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// Dies with the hook overwritten: a side session built on the root's stream took
    /// the slot, and with no store of its own it dropped the root's settled cost.
    #[test]
    fn a_side_session_on_the_root_stream_keeps_the_root_hook()
    -> Result<(), Box<dyn std::error::Error>> {
        let provider = Arc::new(crate::provider::ProviderStream::new(None));
        let root = super::AgentSession::new(settle_test_config(), Arc::clone(&provider));
        let store = store("root");
        root.attach_store(Arc::clone(&store))?;
        let _reviewer = super::AgentSession::new(settle_test_config(), Arc::clone(&provider));
        let hook = provider.settle_wired_for_test().ok_or("no hook wired")?;
        let mut usage = Usage::zero();
        usage.output = 3089;
        (hook.0)(usage, None);
        let records = yi_session::lock_session(&store).find_records(&Default::default())?;
        let settled = records.iter().any(|record| {
            matches!(record, LaneRecord::Usage { cause, usage, .. }
                if cause == "settled" && usage.output == 3089)
        });
        assert!(settled, "the root's settled usage was dropped");
        Ok(())
    }

    fn result(index: usize) -> Result<yi_types::message::AgentMessage, serde_json::Error> {
        serde_json::from_value(serde_json::json!({
            "role": "toolResult", "toolCallId": format!("c{index}"), "toolName": "bash",
            "content": [{"type": "text", "text": "ok"}], "isError": false, "timestamp": 1
        }))
    }
    fn transcript(
        typed: Option<(usize, &str)>,
    ) -> Result<Vec<yi_types::message::AgentMessage>, serde_json::Error> {
        (0..300)
            .map(|index| match typed {
                Some((at, text)) if at == index => Ok(crate::session::user_input(text)),
                _ => result(index),
            })
            .collect()
    }
    #[test]
    fn a_judgement_reads_the_task_past_its_tail() -> Result<(), Box<dyn std::error::Error>> {
        let provider = Arc::new(crate::provider::ProviderStream::new(None));
        let session = super::AgentSession::new(settle_test_config(), provider);
        let history = session.history_tail(256);
        let mut messages = transcript(Some((0, "tidy the vault")))?;
        session.seed_messages(messages.clone());
        let seen = history();
        assert_eq!(seen.len(), 257, "the tail alone carries no typed text");
        assert_eq!(
            crate::rules::typed_text(&seen[0]).as_deref(),
            Some("tidy the vault"),
            "the task before the tail was dropped"
        );
        messages.push(crate::session::user_input("ship it"));
        session.seed_messages(messages);
        let seen = history();
        assert_eq!(seen.len(), 256);
        assert_eq!(
            crate::rules::typed_text(&seen[255]).as_deref(),
            Some("ship it"),
            "a typed message appended after the first read did not replace the task"
        );
        let mut rewritten = transcript(Some((2, "start over")))?;
        rewritten.push(result(300)?);
        session.seed_messages(rewritten);
        let seen = history();
        assert_eq!(
            seen.len(),
            257,
            "a rewritten transcript kept the stale task"
        );
        assert_eq!(
            crate::rules::typed_text(&seen[0]).as_deref(),
            Some("start over"),
            "the task was not re-read after the history was rewritten under it"
        );
        Ok(())
    }

    /// Invariant: the second judgement searches the appended messages only, not the session.
    #[test]
    fn a_second_judgement_rescans_no_message_it_already_searched()
    -> Result<(), Box<dyn std::error::Error>> {
        let session = super::AgentSession::new(
            settle_test_config(),
            Arc::new(crate::provider::ProviderStream::new(None)),
        );
        let history = session.history_tail(256);
        let mut messages = transcript(Some((0, "tidy the vault")))?;
        session.seed_messages(messages.clone());
        assert_eq!(
            history().len(),
            257,
            "the first judgement missed the only typed message"
        );
        super::forget_examinations();
        assert_eq!(
            history().len(),
            257,
            "the task was lost between two judgements over one transcript"
        );
        assert_eq!(
            super::examinations(),
            0,
            "a judgement read messages the last one had already searched"
        );
        messages.push(crate::session::user_input("ship it"));
        session.seed_messages(messages);
        let seen = history();
        assert_eq!(seen.len(), 256);
        assert_eq!(
            crate::rules::typed_text(&seen[255]).as_deref(),
            Some("ship it")
        );
        assert_eq!(
            super::examinations(),
            1,
            "the appended message was not the only one read"
        );
        Ok(())
    }
}
