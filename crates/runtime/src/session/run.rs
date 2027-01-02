use std::collections::VecDeque;
use std::sync::Arc;

use std::sync::atomic::Ordering::SeqCst;
use yi_loop::{LoopConfig, LoopContext, run_loop};
use yi_types::event::AgentEvent;
use yi_types::mail::Delivery;
use yi_types::message::{AgentMessage, Attribution, StopReason};
use yi_types::model::Effort;

use super::answer::purge_after_answer;
mod last_word;
use super::{
    RunParts, SessionError, Shared, Status, dispatch_ext, extensions_of, hooks, persist_message,
    record_store_error, store_of, take_ended,
};
use last_word::wire_last_word;

pub(super) mod compact;
mod pending;
mod wire;

const TURN_CAP_WORD: &str = "[turns] No more tool calls: answer now from what you have, and name what is missing if it does not decide the question.";
const LAST_WORD: &str = "[deadline] Time is up: no more tool calls. Write your final answer now from what you have, and say plainly what is unfinished.";

/// Invariant: asked under the session's status lock when a turn would present the message, so
/// it may lock a host's roster but nothing that waits on this session; false drops it unread.
pub type StillNews = Arc<dyn Fn() -> bool + Send + Sync>;
pub type JobReportFn = dyn Fn(Vec<(String, StillNews)>) -> bool + Send + Sync;

pub(super) struct Queued {
    pub(super) message: AgentMessage,
    wakes: bool,
    news: Option<StillNews>,
    intake: Intake,
    pub(super) tag: Option<String>,
}

/// How an entry came in: a schema prompt shares a run with no other session prompt.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Intake {
    /// A steer, a wake, mail, a note or a `/queue` follow-up: joins any run, a schema run too.
    Note,
    /// A prompt through [`super::AgentSession::submit_message`].
    Prompt,
    /// A schema prompt: joins no running run, and no prompt joins its run.
    Alone,
}

impl Queued {
    pub(super) fn new(message: AgentMessage, wakes: bool, news: Option<StillNews>) -> Self {
        Self {
            message,
            wakes,
            news,
            intake: Intake::Note,
            tag: None,
        }
    }

    fn typed(&self) -> bool {
        matches!(
            self.message.attribution(),
            Attribution::User | Attribution::Task
        )
    }

    fn current(&self) -> bool {
        self.news.as_ref().is_none_or(|news| news())
    }

    /// What an answered turn still lets through: current news that could start a turn alone.
    pub(super) fn survives_answer(&self) -> bool {
        let starts = self.wakes
            || self.news.is_some()
            || crate::mail::envelope_id(&self.message).is_some()
            || matches!(
                self.message.attribution(),
                Attribution::User | Attribution::Task
            );
        starts && self.current()
    }
}

impl super::AgentSession {
    pub fn pending_count(&self) -> usize {
        let steer = self
            .shared
            .steer
            .lock()
            .map(|queue| queue.len())
            .unwrap_or(0);
        let follow = self
            .shared
            .follow_up
            .lock()
            .map(|queue| queue.len())
            .unwrap_or(0);
        steer.saturating_add(follow)
    }

    /// Starts an idle session's turn, or queues behind the running one.
    /// `Some(place)` is the queue place (1 is next after the turn); `None` means it started.
    pub(crate) fn adopt_pending(&self, dead: &super::AgentSession) {
        let taken = dead
            .shared
            .steer
            .lock()
            .map(|mut queue| std::mem::take(&mut *queue));
        if let (Ok(taken), Ok(mut queue)) = (taken, self.shared.steer.lock()) {
            taken.into_iter().for_each(|entry| push(&mut queue, entry));
            self.shared.mail.notify_waiters();
        }
        let follow_ups = dead
            .shared
            .follow_up
            .lock()
            .map(|mut queue| std::mem::take(&mut *queue));
        if let (Ok(taken), Ok(mut queue)) = (follow_ups, self.shared.follow_up.lock()) {
            queue.extend(taken);
        }
    }

    pub fn submit_message(&self, prompt: AgentMessage) -> Result<Option<usize>, SessionError> {
        self.submit_queued(prompt, false, None)
    }

    /// As [`Self::submit_message`], for a prompt whose run takes in no other prompt.
    pub fn submit_alone(&self, prompt: AgentMessage) -> Result<Option<usize>, SessionError> {
        self.submit_queued(prompt, true, None)
    }

    /// As [`Self::submit_alone`], tagged so [`Self::unqueue`] can take it back before it starts.
    pub fn submit_queued_alone(
        &self,
        prompt: AgentMessage,
        tag: String,
    ) -> Result<Option<usize>, SessionError> {
        self.submit_queued(prompt, true, Some(tag))
    }

    /// Takes back the tagged prompts not yet started, the one tagged `tag` or every one; their
    /// tags, in queue order.
    pub fn unqueue(&self, tag: Option<&str>) -> Vec<String> {
        let Ok(mut queue) = self.shared.follow_up.lock() else {
            return Vec::new();
        };
        let mut taken = Vec::new();
        queue.retain(|held| match held.tag.as_deref() {
            Some(held_tag) if tag.is_none_or(|tag| tag == held_tag) => {
                taken.push(held_tag.to_owned());
                false
            }
            _ => true,
        });
        taken
    }

    fn submit_queued(
        &self,
        prompt: AgentMessage,
        alone: bool,
        tag: Option<String>,
    ) -> Result<Option<usize>, SessionError> {
        if self.status() == Status::Idle {
            super::start_ext(&self.shared, &super::prompt::prompt_text(&prompt));
        }
        let intake = if alone { Intake::Alone } else { Intake::Prompt };
        crate::secret::heard(&prompt);
        let queued = Queued {
            intake,
            tag,
            ..Queued::new(prompt, false, None)
        };
        submit(self.parts(), queued)
    }

    pub fn steer(&self, text: &str) {
        self.steer_message(super::task(text));
    }

    pub fn steer_message(&self, message: AgentMessage) {
        self.deliver(message, false);
    }

    pub fn follow_up(&self, text: &str) {
        self.follow_up_message(super::task(text));
    }

    /// Taken after a running turn's answer, or it starts an idle session's turn.
    pub fn follow_up_message(&self, message: AgentMessage) -> bool {
        crate::secret::heard(&message);
        follow(&self.parts(), message, None)
    }

    /// Presented in arrival order at the next boundary; `wakes` starts an idle session's turn.
    pub fn deliver(&self, message: AgentMessage, wakes: bool) -> yi_types::mail::Delivery {
        crate::secret::heard(&message);
        enqueue(&self.parts(), Queued::new(message, wakes, None))
    }

    pub(crate) fn answer_handle(&self) -> Arc<crate::answer::HandleFn> {
        self.later(|shared| Some(super::AnswerHandle(Arc::clone(shared))))
    }
}

/// Once the turn is answered, a host note is dropped unread and anything that survives opens
/// the next turn; typed input also gives a held draft's plain-text stop a fresh judgment.
fn after_answer(shared: &Arc<Shared>, mut taken: Vec<Queued>) -> Vec<Queued> {
    use super::answer::Answering;
    let mut state = super::answer::state(shared);
    match &mut *state {
        Answering::Answered => {
            taken.retain(Queued::survives_answer);
            if taken.is_empty() {
                return taken;
            }
        }
        Answering::Held { draft, .. } if draft.delivered() => {
            let reopens = |queued: &Queued| super::projection::reopens(&queued.message);
            if !taken.iter().any(reopens) {
                return taken;
            }
        }
        Answering::Held { noted, .. } => {
            *noted &= !taken.iter().any(Queued::typed);
            return taken;
        }
        _ => return taken,
    }
    drop(state);
    let opening: Vec<&AgentMessage> = taken.iter().map(|queued| &queued.message).collect();
    let note = super::answer::open(shared, &opening);
    taken.extend(note.map(|note| Queued::new(note, false, None)));
    taken
}

/// Invariant: an envelope is queued once; a sender's newer progress replaces its queued one.
pub(super) fn push(queue: &mut VecDeque<Queued>, entry: Queued) {
    if let Some(from) = crate::mail::progress_from(&entry.message) {
        queue.retain(|held| crate::mail::progress_from(&held.message) != Some(from));
    }
    let id = crate::mail::envelope_id(&entry.message);
    let queued = |held: &Queued| crate::mail::envelope_id(&held.message) == id;
    if id.is_none() || !queue.iter().any(queued) {
        queue.push_back(entry);
    }
}

pub(super) fn take_mail(queue: &mut VecDeque<Queued>) -> Vec<AgentMessage> {
    let (mail, rest) = std::mem::take(queue)
        .into_iter()
        .partition(|queued: &Queued| crate::mail::envelope_id(&queued.message).is_some());
    *queue = rest;
    mail.into_iter().map(|queued| queued.message).collect()
}

pub(super) fn drain(shared: &Arc<Shared>) -> Vec<AgentMessage> {
    // Incident: the run Esc interrupted read the steer at its last boundary, so the message
    // Esc was to send sat unanswered; an interrupt-to-send leaves it for the run's end.
    if shared.resume.load(SeqCst) {
        return Vec::new();
    }
    purge_after_answer(shared);
    let taken = shared
        .steer
        .lock()
        .map(|mut queue| {
            let cut = queue
                .iter()
                .position(|queued| queued.intake == Intake::Alone);
            let cut = cut.unwrap_or(queue.len());
            queue.drain(..cut).collect::<Vec<_>>()
        })
        .unwrap_or_default();
    after_answer(shared, taken)
        .into_iter()
        .filter(Queued::current)
        .map(|queued| queued.message)
        .collect()
}

/// Matched once admitted: at intake a prompt may be refused as busy, and a pointer would wake it.
fn pointers_for(shared: &Shared, message: &AgentMessage) -> Vec<AgentMessage> {
    let rules = shared.rules.lock().ok().and_then(|slot| slot.clone());
    rules.map_or_else(Vec::new, |rules| rules.observe_user(message))
}

fn with_pointers(shared: &Shared, messages: Vec<AgentMessage>) -> Vec<AgentMessage> {
    let mut placed = Vec::with_capacity(messages.len());
    for message in messages {
        let pointers = pointers_for(shared, &message);
        placed.push(message);
        placed.extend(pointers);
    }
    placed
}

/// The prompt a waking entry or a follow-up is owed, taken under the status lock enqueue takes.
/// `ended_clean` is true only where a run settles undisturbed: only then is a user steer owed a turn.
type Next = (AgentMessage, Option<String>);

fn owed(shared: &Shared, follow_ups: bool, ended_clean: bool) -> Option<Next> {
    if shared.winding_down() || shared.held.load(SeqCst) {
        return None;
    }
    // Invariant: paused, only a tagged prompt starts, the checked loop's own, from either queue.
    let paused = shared.paused.load(SeqCst);
    let tagged = |queued: &Queued| queued.tag.is_some();
    let next = 'pick: {
        if let Ok(mut queue) = shared.steer.lock() {
            queue.retain(Queued::current);
            // Incident: a user steer sent after the loop's last read waited behind the next prompt.
            let waking = |queued: &Queued| {
                queued.wakes || (ended_clean && queued.message.attribution() == Attribution::User)
            };
            let at = match paused {
                true => queue.iter().position(tagged),
                false => queue.iter().any(waking).then_some(0),
            };
            if let Some(next) = at.and_then(|at| queue.remove(at)) {
                break 'pick next;
            }
        }
        let mut follow = shared.follow_up.lock().ok()?;
        follow.retain(Queued::current);
        let at = follow.iter().position(|queued| !paused || tagged(queued));
        follow.remove(at.filter(|_| follow_ups)?)
    };
    (shared.alone).store(next.intake == Intake::Alone, SeqCst);
    Some((next.message, next.tag))
}

/// The answer is what happened, decided under the lock a run's end takes to go idle.
pub(super) fn enqueue(parts: &RunParts, entry: Queued) -> Delivery {
    let Ok(mut status) = parts.shared.status.lock() else {
        return Delivery::Inboxed;
    };
    let wakes = entry.wakes && entry.current();
    if let Ok(mut queue) = parts.shared.steer.lock() {
        push(&mut queue, entry);
    }
    parts.shared.mail.notify_waiters();
    if *status == Status::Running {
        return Delivery::Queued;
    }
    let Some(prompt) = wakes.then(|| owed(&parts.shared, false, false)).flatten() else {
        return Delivery::Inboxed;
    };
    admit(&parts.shared, &mut status);
    drop(status);
    if launch(parts.clone(), prompt, None) {
        Delivery::Woken
    } else {
        Delivery::Inboxed
    }
}

pub(super) fn kick(parts: &RunParts) {
    let Ok(mut status) = parts.shared.status.lock() else {
        return;
    };
    if *status == Status::Running {
        return;
    }
    if let Some(prompt) = owed(&parts.shared, true, false) {
        admit(&parts.shared, &mut status);
        drop(status);
        let _prompt_requeued_if_detached = launch(parts.clone(), prompt, None);
    }
}

pub(super) fn failed_compaction(parts: &RunParts, error: &crate::compaction::CompactError) {
    if let crate::compaction::CompactError::Unsaved(error) = error {
        record_store_error(&parts.shared, error);
    }
    queue_compaction_notice(parts, &format!("[{error}]"));
}

/// A newer compaction notice replaces one not yet read, so they never pile up in the queue.
pub(super) fn queue_compaction_notice(parts: &RunParts, notice: &str) {
    if let Ok(mut queue) = parts.shared.steer.lock() {
        queue.retain(|held| !compaction_notice(&held.message));
    }
    let note = AgentMessage::host_note(crate::compaction::COMPACTION_NOTICE, notice.to_owned(), 0);
    enqueue(parts, Queued::new(note, false, None));
}

fn compaction_notice(message: &AgentMessage) -> bool {
    matches!(message, AgentMessage::Custom { custom_type, .. } if custom_type == crate::compaction::COMPACTION_NOTICE)
}

pub(super) fn follow(parts: &RunParts, message: AgentMessage, news: Option<StillNews>) -> bool {
    let Ok(mut status) = parts.shared.status.lock() else {
        return false;
    };
    if let Ok(mut queue) = parts.shared.follow_up.lock() {
        queue.push(Queued::new(message, false, news));
    }
    if *status == Status::Running {
        return true;
    }
    if let Some(prompt) = owed(&parts.shared, true, false) {
        admit(&parts.shared, &mut status);
        drop(status);
        let _prompt_requeued_if_detached = launch(parts.clone(), prompt, None);
    }
    false
}

/// Incident: starting, then queuing on Busy, let a prompt sent between the two calls start
/// ahead of the queue. One status lock decides both.
fn submit(parts: RunParts, prompt: Queued) -> Result<Option<usize>, SessionError> {
    {
        let Ok(mut status) = parts.shared.status.lock() else {
            return Err(SessionError::Busy);
        };
        if *status == Status::Running {
            let mut queue = (parts.shared.follow_up.lock()).map_err(|_| SessionError::Busy)?;
            queue.push(prompt);
            return Ok(Some(queue.len()));
        }
        admit(&parts.shared, &mut status);
        let alone = prompt.intake == Intake::Alone;
        (parts.shared.alone).store(alone, std::sync::atomic::Ordering::SeqCst);
    }
    if launch(parts, (prompt.message, prompt.tag), None) {
        Ok(None)
    } else {
        Err(SessionError::Detached)
    }
}

pub(super) fn spawn_run(
    parts: RunParts,
    prompt: AgentMessage,
    requested: Option<u64>,
) -> Result<(), SessionError> {
    {
        let Ok(mut status) = parts.shared.status.lock() else {
            return Err(SessionError::Busy);
        };
        if *status == Status::Running || parts.shared.paused.load(SeqCst) {
            return Err(SessionError::Busy);
        }
        admit(&parts.shared, &mut status);
        (parts.shared.alone).store(false, std::sync::atomic::Ordering::SeqCst);
    }
    if launch(parts, (prompt, None), requested) {
        Ok(())
    } else {
        Err(SessionError::Detached)
    }
}

/// Invariant: every run is counted under the status lock that admits it.
fn admit(shared: &Shared, status: &mut Status) {
    *status = Status::Running;
    *super::answer::state(shared) = super::answer::Answering::Open;
    shared
        .runs
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// Incident: an admit that never spawned left Running and a spent run count, so later
/// prompts saw Busy while the dropped message was gone.
fn abandon_admit(shared: &Shared, (prompt, tag): Next) {
    if let Ok(mut status) = shared.status.lock() {
        *status = Status::Idle;
    }
    let _ = shared.runs.fetch_update(
        std::sync::atomic::Ordering::SeqCst,
        std::sync::atomic::Ordering::SeqCst,
        |n| Some(n.saturating_sub(1)),
    );
    let alone = shared
        .alone
        .swap(false, std::sync::atomic::Ordering::SeqCst);
    if let Ok(mut queue) = shared.steer.lock() {
        let intake = if alone { Intake::Alone } else { Intake::Note };
        queue.push_front(Queued {
            intake,
            tag,
            ..Queued::new(prompt, true, None)
        });
    }
    shared.idle.notify_waiters();
}

/// Incident: [`crate::lane::land::LaneHandle::land`], adapter supervisors and background slash
/// threads run outside tokio, so [`tokio::spawn`] panicked when an idle session woke (`daemon.worker.log`).
pub(super) fn reactor(shared: &Shared) -> Option<tokio::runtime::Handle> {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        if let Ok(mut slot) = shared.reactor.lock() {
            slot.get_or_insert_with(|| handle.clone());
        }
        return Some(handle);
    }
    shared.reactor.lock().ok().and_then(|slot| slot.clone())
}

fn launch(parts: RunParts, next: Next, requested: Option<u64>) -> bool {
    // Incident: nothing cleared the session-wide signal, so the first abort aborted every
    // later turn. Reading the epoch at admission still stops one hit before the spawn.
    let admitted_epoch = requested.unwrap_or_else(|| parts.shared.signal.epoch());
    let Some(handle) = reactor(&parts.shared) else {
        abandon_admit(&parts.shared, next);
        return false;
    };
    handle.spawn(async move {
        let ended_clean = run_once(&parts, next.0, admitted_epoch).await;
        settle(parts, ended_clean).await;
    });
    true
}

/// Every way a run ends comes here: an early stop, an error, an abort or the loop's own end.
async fn settle(parts: RunParts, ended_clean: bool) {
    let shared = Arc::clone(&parts.shared);
    if let Ok(mut tail) = shared.mcp_tail.lock() {
        *tail = None;
    }
    let next = release(&shared, || {
        // An abort keeps what was queued for after the answer until the user's next turn.
        let undisturbed = !shared.signal.is_fired();
        let steers_owed = shared.steers_owed(ended_clean);
        purge_after_answer(&shared);
        owed(&shared, undisturbed, steers_owed)
    });
    // The end capture runs after the session is idle again: holding Running across it
    // rejects the follow-up the user types the moment the answer lands.
    let end_hook = shared.on_turn_end.lock().ok().and_then(|slot| slot.clone());
    if let Some(hook) = end_hook {
        let _hook_failure_never_fails_a_turn = tokio::task::spawn_blocking(move || hook()).await;
    }
    (shared.settling).store(false, std::sync::atomic::Ordering::SeqCst);
    shared.idle.notify_waiters();
    match next {
        Some(prompt) => {
            let _prompt_requeued_if_detached = launch(parts, prompt, None);
        }
        None => compact::after_answer(&parts).await,
    }
}

/// Invariant: the owed prompt is admitted under the status lock that decides it; with none
/// owed the session goes idle and its waiters wake.
fn release(shared: &Shared, next_owed: impl FnOnce() -> Option<Next>) -> Option<Next> {
    let next = match shared.status.lock() {
        Ok(mut status) => {
            let next = next_owed();
            match next {
                Some(_) => admit(shared, &mut status),
                None => *status = Status::Idle,
            }
            next
        }
        Err(_) => None,
    };
    if next.is_none() {
        shared.idle.notify_waiters();
    }
    next
}

fn end_compaction(parts: &RunParts) {
    if let Some(prompt) = release(&parts.shared, || owed(&parts.shared, true, false)) {
        let _prompt_requeued_if_detached = launch(parts.clone(), prompt, None);
    }
}

/// Invariant: the screen's sidecar call holds neither the host's lock nor the session's worker,
/// so a hung endpoint costs one blocking thread instead of the turn it was asked for.
async fn screen_pending(shared: &Arc<Shared>) {
    let Some(host) = extensions_of(shared) else {
        return;
    };
    let Some((screeners, pending)) = host
        .lock()
        .ok()
        .map(|mut host| (host.screeners(), host.take_pending()))
    else {
        return;
    };
    if pending.is_empty() {
        return;
    }
    let mut screened = Vec::with_capacity(pending.len());
    for text in pending {
        let outcome = screeners.screen_off_reactor(text.kind(), text.text()).await;
        screened.push((text, outcome));
    }
    let store = store_of(shared);
    if let Ok(mut host) = host.lock() {
        host.attach_screened(screened, store.as_ref());
    }
}

async fn run_once(parts: &RunParts, prompt: AgentMessage, admitted_epoch: u64) -> bool {
    let RunParts {
        shared,
        provider,
        system_prompt,
        tool_execution,
        compactor,
        on_compacted,
        tool_cwd,
        ..
    } = parts.clone();
    let capture = start_capture(&shared);
    // The first request's fence carries the screen's mark, so the parked attach is drained here:
    // this task can await the blocking thread, the prompting thread it came from cannot.
    screen_pending(&shared).await;
    let assembling = yi_types::trace::span("turn.context");
    let mut context = LoopContext {
        system_prompt: {
            let _span = yi_types::trace::span("turn.system_prompt");
            system_prompt()
        },
        messages: shared
            .messages
            .lock()
            .map(|messages| messages.clone())
            .unwrap_or_default(),
        tools: shared.tools.lock().as_deref().cloned().unwrap_or_default(),
    };
    drop(assembling);
    let (model, effort) = hooks::settings_of(&shared);
    let mut config = LoopConfig::new(model.clone());
    config.effort = effort;
    config.guards = crate::levers::get().loop_guards();
    if let Some(shape) = shared.shape.get() {
        (config.schema, config.shared_through) = (shape.schema.clone(), shape.shared_through);
    }
    config.tool_execution = tool_execution;
    config.reuse = shared.reuse.lock().map(|reuse| *reuse).unwrap_or_default();
    // A cut names `read` as its restore, so a session without it, a narrow reader, cuts nothing.
    let reads = (context.tools.iter()).any(|tool| tool.name() == "read");
    let cut = Arc::clone(&shared.reclaimed);
    let stores = Arc::clone(&shared);
    let overlay = crate::reclaim::Overlay::new(
        Arc::clone(&cut),
        Box::new(move || super::store_of(&stores)),
        model.clone(),
        tool_cwd.clone(),
    );
    config.convert_to_llm = match reads {
        true => Box::new(move |messages| overlay.view(yi_context::convert_to_llm(messages))),
        false => Box::new(yi_context::convert_to_llm),
    };
    // The compaction repeats the loop's prefix, so it renders the cuts already on record.
    let convert = crate::reclaim::convert(reads.then_some(cut));
    if let Some(compactor) = compactor.clone() {
        compactor.open_run(&prompt);
        let stores = Arc::clone(&shared);
        let notify = Arc::clone(&shared);
        let hook = on_compacted.clone();
        let failed = parts.clone();
        let elided = parts.clone();
        let paused = parts.clone();
        let announce = Arc::clone(&shared);
        let tail_fn = Arc::new(wire::request_tail(Arc::clone(&shared)));
        config.maybe_compact = Some(crate::compaction::loop_hook(
            compactor,
            Arc::clone(&provider),
            {
                let (system, tools) = (context.system_prompt.clone(), context.tools.clone());
                let convert = Arc::clone(&convert);
                let tail_fn = Arc::clone(&tail_fn);
                Arc::new(move |effort| {
                    crate::compaction::LoopRequest::new(
                        system.clone(),
                        &tools,
                        effort,
                        Arc::clone(&convert),
                    )
                    .with_tail(tail_fn())
                })
            },
            Arc::new(move || store_of(&stores)),
            crate::compaction::CompactReports {
                waiting: Arc::new(move |wait| {
                    let _ = announce.events.send(AgentEvent::Wait { wait });
                }),
                compacted: Arc::new(move || {
                    dispatch_ext(&notify, &crate::ext::Event::Compacted);
                    if let Some(hook) = &hook {
                        hook();
                    }
                }),
                failed: Arc::new(move |error| failed_compaction(&failed, error)),
                elided: Arc::new(move |elision| {
                    queue_compaction_notice(&elided, &elision.to_string())
                }),
                notice: Arc::new(move |text| queue_compaction_notice(&paused, text)),
            },
            Arc::clone(&shared.signal),
        ));
    }
    wire_queues_and_coupling(&mut config, &shared, &prompt);
    crate::visual_check::wire(&mut config, &parts.wall);
    // A follow-up delivered inside this run opens the work it does next: a rescue keeps it.
    if let (Some(compactor), Some(follow)) =
        (compactor.clone(), config.get_follow_up_messages.take())
    {
        config.get_follow_up_messages = Some(Box::new(move || {
            let taken = follow();
            if let Some(opening) = taken
                .iter()
                .find(|message| matches!(message, AgentMessage::User { .. }))
            {
                compactor.open_run(opening);
            }
            taken
        }));
    }
    wire::wire_environment(&mut config, &shared);
    let gate = Arc::clone(&capture);
    config.side_work = Some(Box::new(move || Box::pin(settled(Arc::clone(&gate)))));
    wire_last_word(&mut config, &shared, parts.permission.clone());
    let failed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let folder = tool_cwd.clone().unwrap_or_else(|| ".".into());
    let mut emit = emit_event(&shared, &failed, folder);
    #[cfg(debug_assertions)]
    if let Some(errored) = first_system_prompt_broken(&shared, &context.system_prompt, &model) {
        failed_turn(&shared, prompt, errored, &mut emit);
        return false;
    }
    shared.reset_signal(admitted_epoch);
    shared.hold_spent_lease();
    let armed = provider.armed(context.tools.clone(), tool_cwd);
    run_loop(
        &mut context,
        vec![prompt],
        &config,
        &shared.signal,
        &mut emit,
        &armed,
    )
    .await;
    let _ = compactor.as_ref().map(|compactor| compactor.close_run());
    // The end capture must follow the start capture, or undo pairs the wrong trees.
    settled(capture).await;
    save_messages(&shared, context.messages);
    end_turn_extensions(&shared);
    !failed.load(std::sync::atomic::Ordering::SeqCst)
}

fn save_messages(shared: &Arc<Shared>, messages: Vec<AgentMessage>) {
    if let Ok(mut slot) = shared.messages.lock() {
        *slot = messages;
    }
}

fn end_turn_extensions(shared: &Arc<Shared>) {
    if let Some(host) = extensions_of(shared) {
        let event = host.lock().ok().map(|host| host.turn_end_event());
        if let Some(event) = event {
            dispatch_ext(shared, &event);
        }
    }
}

fn emit_event(
    shared: &Arc<Shared>,
    failed: &Arc<std::sync::atomic::AtomicBool>,
    folder: std::path::PathBuf,
) -> impl FnMut(AgentEvent) {
    let shared = Arc::clone(shared);
    let failed = Arc::clone(failed);
    let mut writes = crate::lsp_service::Writes::new(folder);
    move |event: AgentEvent| {
        shared.time_turn(&event);
        shared.lease_event(&event);
        let mut projected = None;
        if let AgentEvent::ToolExecutionEnd {
            tool_call_id,
            result,
            ..
        } = &event
            && result.terminate == Some(true)
            && let Ok(mut ended) = shared.ended.lock()
        {
            ended.push(tool_call_id.clone());
        }
        if let AgentEvent::MessageEnd { message } = &event {
            if let AgentMessage::Assistant {
                stop_reason: StopReason::Error,
                ..
            } = message
            {
                failed.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            if let AgentMessage::Assistant { usage, .. } = message {
                if let Ok(mut last) = shared.last_usage.lock() {
                    *last = Some(usage.clone());
                }
                dispatch_ext(
                    &shared,
                    &crate::ext::Event::Usage {
                        input: usage.input,
                        cache_read: usage.cache_read,
                        cache_write: usage.cache_write,
                    },
                );
            }
            let terminate = match message {
                AgentMessage::ToolResult { tool_call_id, .. } => take_ended(&shared, tool_call_id),
                _ => None,
            };
            let _span = yi_types::trace::span("turn.persist");
            let entry = persist_message(&shared, message, terminate);
            projected = super::projection::note(&shared, message, entry);
        }
        if let Some(telemetry) = shared.telemetry.lock().ok().and_then(|slot| slot.clone()) {
            telemetry.on_event(&event);
        }
        if let AgentEvent::AgentEnd { .. } = &event {
            (shared.settling).store(true, std::sync::atomic::Ordering::SeqCst);
            // Invariant: marked before the end is broadcast, so its reader finds where it ended.
            if let Some(store) = store_of(&shared) {
                yi_session::lock_session(&store).end_run();
            }
        }
        crate::environment::GitSummary::note_event(&shared.tree_generation, &event);
        writes.note(&event);
        if let Some(spec) = shared.spec.lock().ok().and_then(|slot| slot.clone()) {
            crate::spec::note_event(&spec, &event);
        }
        let _ = shared.events.send(event);
        if let Some(message) = projected {
            super::projection::emit(&shared, message);
        }
    }
}

/// D310: the first request's bytes are the conversation's. In a debug build a later turn whose
/// bytes differ ends before any request with this errored reply, fast and loud, and the
/// session still settles idle; a release build rests on `ext::Host::frozen` alone.
#[cfg(debug_assertions)]
fn first_system_prompt_broken(
    shared: &Shared,
    system: &str,
    model: &yi_types::model::Model,
) -> Option<AgentMessage> {
    let first = shared.first_system_prompt.get_or_init(|| system.to_owned());
    if first == system {
        return None;
    }
    let at = first
        .bytes()
        .zip(system.bytes())
        .position(|(a, b)| a != b)
        .unwrap_or(first.len().min(system.len()));
    let text = format!(
        "the system prompt changed after the first request: {} bytes, was {}, first difference at byte {at}",
        system.len(),
        first.len()
    );
    Some(yi_loop::synthesized_error_message(model, &text))
}

/// Ends a turn before any request with `errored` as its reply, through the events a run emits,
/// so the transcript, the store and every front end see the same failed turn.
#[cfg(debug_assertions)]
fn failed_turn(
    shared: &Shared,
    prompt: AgentMessage,
    errored: AgentMessage,
    emit: &mut impl FnMut(AgentEvent),
) {
    emit(AgentEvent::AgentStart);
    for message in [&prompt, &errored] {
        emit(AgentEvent::MessageStart {
            message: message.clone(),
        });
        emit(AgentEvent::MessageEnd {
            message: message.clone(),
        });
    }
    emit(AgentEvent::AgentEnd {
        messages: vec![prompt.clone(), errored.clone()],
        reason: Some(yi_types::event::RunEnd::Error),
    });
    if let Ok(mut messages) = shared.messages.lock() {
        messages.extend([prompt, errored]);
    }
}

type Capture = Arc<tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>;

fn start_capture(shared: &Shared) -> Capture {
    let hook = shared
        .on_turn_start
        .lock()
        .ok()
        .and_then(|slot| slot.clone());
    let handle = hook.map(|hook| {
        tokio::task::spawn_blocking(move || {
            let _span = yi_types::trace::span("turn.start_hook");
            hook();
        })
    });
    Arc::new(tokio::sync::Mutex::new(handle))
}

async fn settled(capture: Capture) {
    let handle = capture.lock().await.take();
    if let Some(handle) = handle {
        let _span = yi_types::trace::span("turn.start_hook_wait");
        let _hook_failure_never_fails_a_turn = handle.await;
    }
}

/// A prompt never joins a schema run or overtakes a queued one; every other entry does.
fn take_follow_ups(shared: &Shared) -> Vec<Queued> {
    let alone = shared.alone.load(std::sync::atomic::Ordering::SeqCst);
    (shared.follow_up.lock())
        .map(|mut queue| {
            let mut held = false;
            let (kept, taken): (Vec<_>, Vec<_>) =
                std::mem::take(&mut *queue).into_iter().partition(|queued| {
                    held |= queued.intake == Intake::Alone;
                    queued.intake == Intake::Alone
                        || (queued.intake == Intake::Prompt && (alone || held))
                });
            *queue = kept;
            taken
        })
        .unwrap_or_default()
}

fn wire_queues_and_coupling(config: &mut LoopConfig, shared: &Arc<Shared>, prompt: &AgentMessage) {
    let steer = Arc::clone(shared);
    let follow = Arc::clone(shared);
    // The loop reads steering once before its first request: the prompt's pointers ride that read.
    let mut opening = pointers_for(shared, prompt);
    opening.extend(super::answer::open(shared, &[prompt]));
    let opening = std::sync::Mutex::new(opening);
    config.get_steering_messages = Some(Box::new(move || {
        let mut taken = opening
            .lock()
            .map(|mut pointers| std::mem::take(&mut *pointers))
            .unwrap_or_default();
        taken.extend(with_pointers(&steer, drain(&steer)));
        taken
    }));
    config.get_follow_up_messages = Some(Box::new(move || {
        purge_after_answer(&follow);
        let taken: Vec<AgentMessage> = after_answer(&follow, take_follow_ups(&follow))
            .into_iter()
            .filter(Queued::current)
            .map(|queued| queued.message)
            .collect();
        with_pointers(&follow, taken)
    }));
    let coupling = shared
        .coupling
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().cloned());
    config.first_turn_tool_choice = (coupling.as_ref()).and_then(|c| (c.on_prompt)(prompt));
    let (observe, gate) =
        coupling.map_or((None, None), |c| (Some(c.on_turn), Some(c.intercept_stop)));
    super::answer::wire(config, shared, observe, gate);
    config.waiting = shared.waits.lock().ok().and_then(|slot| slot.clone());
}

/// The loop's request with the cuts on record rendered: a manual `/compact` repeats its prefix.
fn loop_request(
    shared: &Arc<Shared>,
    system: String,
    effort: Effort,
) -> crate::compaction::LoopRequest {
    let tools = shared.tools.lock().as_deref().cloned().unwrap_or_default();
    let reads = tools.iter().any(|tool| tool.name() == "read");
    let convert = crate::reclaim::convert(reads.then(|| Arc::clone(&shared.reclaimed)));
    let tail = wire::request_tail(Arc::clone(shared))();
    crate::compaction::LoopRequest::new(system, &tools, effort, convert).with_tail(tail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::ProviderStream;
    use crate::session::{AgentSession, SessionConfig, user_input};
    use yi_ai::faux::faux_model;
    use yi_ai::faux::{faux_assistant_message, faux_text};
    use yi_types::message::{StopReason, UserContent};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn the_refusal_limit_forces_the_last_word() -> TestResult {
        let session = session(0);
        let broker = crate::permission::PermissionBroker::new(
            crate::PermissionMode::Auto,
            std::env::temp_dir(),
            Vec::new(),
            None,
            session.events_sender(),
        );
        for _ in 0..3 {
            let _ = broker.note_auto_refusal();
        }
        let parts = session.parts();
        let mut config = LoopConfig::new(faux_model());
        wire_last_word(&mut config, &parts.shared, Some(Arc::new(broker)));
        let message = faux_assistant_message(vec![faux_text("call")], StopReason::ToolUse);
        let results = [];
        let snapshot = yi_loop::TurnSnapshot {
            message: &message,
            tool_results: &results,
        };
        let stop = config.should_stop_after_turn.as_ref().ok_or("stop hook")?;
        assert!(!stop(&snapshot));
        let word = config.last_word.as_ref().ok_or("last word")?(&snapshot);
        assert!(word.is_none(), "{word:?}");
        Ok(())
    }

    pub(super) fn session(replies: usize) -> AgentSession {
        let provider = Arc::new(ProviderStream::new(None));
        provider.queue_faux(
            (0..replies)
                .map(|_| faux_assistant_message(vec![faux_text("on it")], StopReason::Stop))
                .collect(),
        );
        AgentSession::new(
            SessionConfig {
                system_prompt: String::new(),
                model: faux_model(),
                thinking_level: None,
                tool_execution: yi_loop::ExecutionMode::Sequential,
            },
            provider,
        )
    }

    fn running_with_a_steer(session: &AgentSession) -> Result<RunParts, &'static str> {
        let parts = session.parts();
        *parts.shared.status.lock().map_err(|_| "status poisoned")? = Status::Running;
        let held = Queued::new(user_input("one more thing"), false, None);
        parts
            .shared
            .steer
            .lock()
            .map_err(|_| "queue poisoned")?
            .push_back(held);
        Ok(parts)
    }

    pub(super) fn user_texts(session: &AgentSession) -> Vec<String> {
        session
            .messages()
            .into_iter()
            .filter_map(|message| match message {
                AgentMessage::User {
                    content: UserContent::Text(text),
                    ..
                } => Some(text),
                _ => None,
            })
            .collect()
    }

    /// Dies with a user steer that landed after the loop's last read: the run settled idle, the
    /// UI forgot the row, and the text waited for the next prompt to arrive behind it.
    #[tokio::test]
    async fn a_steer_the_loop_never_read_runs_as_the_next_prompt() -> TestResult {
        let session = session(1);
        settle(running_with_a_steer(&session)?, true).await;
        session.wait_idle().await;
        assert_eq!(user_texts(&session), ["one more thing"]);
        Ok(())
    }

    /// Dies with an abort that restarts the run: the queue keeps what was steered for the user's
    /// next turn, so a settle after a fired signal leaves it there and goes idle.
    #[tokio::test]
    async fn a_steer_left_by_an_abort_waits_for_the_next_turn() -> TestResult {
        let session = session(1);
        let parts = running_with_a_steer(&session)?;
        parts.shared.signal.fire();
        let shared = Arc::clone(&parts.shared);
        settle(parts, true).await;
        assert_eq!(session.status(), Status::Idle);
        assert_eq!(shared.steer.lock().map_err(|_| "queue poisoned")?.len(), 1);
        Ok(())
    }

    /// Dies with a steer the person took back still delivering: up arrow loads it into the box to
    /// edit, so the queue must not also hand it to the run.
    #[tokio::test]
    async fn unsteer_takes_back_a_steer_no_run_has_read() -> TestResult {
        let session = session(1);
        let parts = running_with_a_steer(&session)?;
        assert!(session.unsteer("one more thing"));
        assert_eq!(
            parts
                .shared
                .steer
                .lock()
                .map_err(|_| "queue poisoned")?
                .len(),
            0,
            "the queue still holds the message the person is editing"
        );
        assert!(
            !session.unsteer("one more thing"),
            "a second take-back found a message that was already gone"
        );
        Ok(())
    }

    /// Dies with a take-back reaching a steer the run already read: the person would edit and
    /// resend a message the model already has.
    #[tokio::test]
    async fn unsteer_refuses_a_steer_the_run_already_read() -> TestResult {
        let session = session(1);
        let parts = running_with_a_steer(&session)?;
        let taken = owed(&parts.shared, true, true);
        assert!(taken.is_some(), "the run read nothing to test against");
        assert!(!session.unsteer("one more thing"));
        Ok(())
    }

    /// Dies with a take-back reaching a host note worded like a prompt: only the person's own
    /// message is the one they can be editing.
    #[tokio::test]
    async fn unsteer_leaves_a_host_note_of_the_same_words() -> TestResult {
        let session = session(1);
        let parts = running_with_a_steer(&session)?;
        let note =
            AgentMessage::host_text(yi_types::message::HostSource::Notice, "one more thing", 0);
        parts
            .shared
            .steer
            .lock()
            .map_err(|_| "queue poisoned")?
            .push_back(Queued::new(note, false, None));
        assert!(session.unsteer("one more thing"));
        assert_eq!(
            parts
                .shared
                .steer
                .lock()
                .map_err(|_| "queue poisoned")?
                .len(),
            1,
            "a host note was taken back in place of the person's message"
        );
        Ok(())
    }

    /// Dies with a take-back dropping a queued message whose picture the box cannot hold: the
    /// words come back and the picture is gone.
    #[tokio::test]
    async fn unsteer_leaves_a_steer_carrying_a_picture() -> TestResult {
        let session = session(1);
        let parts = running_with_a_steer(&session)?;
        let picture = ("AAAA".to_owned(), "image/png".to_owned());
        let with = AgentMessage::user_input_with_images("look at this", [picture]);
        parts
            .shared
            .steer
            .lock()
            .map_err(|_| "queue poisoned")?
            .push_back(Queued::new(with, false, None));
        assert!(!session.unsteer("look at this"));
        Ok(())
    }

    /// Dies with Esc-to-send leaving the message queued: an interrupt that asks for the queue
    /// ends the run and the steer opens the next one, where a plain abort leaves it waiting.
    #[tokio::test]
    async fn an_interrupt_to_send_runs_the_queued_steer() -> TestResult {
        let session = session(1);
        let parts = running_with_a_steer(&session)?;
        session.interrupt_to_send();
        settle(parts, false).await;
        session.wait_idle().await;
        assert_eq!(user_texts(&session), ["one more thing"]);
        Ok(())
    }

    /// Dies with an interrupt that stopped no run (a compaction held the session) outliving it:
    /// the next run left its steer unread and its end started the steer as a turn of its own.
    #[tokio::test]
    async fn an_interrupt_that_stopped_no_run_is_dropped_when_the_next_run_starts() -> TestResult {
        let session = session(2);
        let shared = Arc::clone(&session.parts().shared);
        *shared.status.lock().map_err(|_| "status poisoned")? = Status::Running;
        session.interrupt_to_send();
        *shared.status.lock().map_err(|_| "status poisoned")? = Status::Idle;
        session.steer_message(user_input("one more thing"));
        session.submit_message(user_input("next"))?;
        session.wait_idle().await;
        let replies = session.messages().into_iter();
        let replies = replies.filter(|message| matches!(message, AgentMessage::Assistant { .. }));
        assert_eq!(replies.count(), 1, "{:?}", user_texts(&session));
        Ok(())
    }

    /// Dies with an interrupt on an idle session arming the next run to start queued work.
    #[tokio::test]
    async fn an_interrupt_to_send_on_an_idle_session_does_nothing() -> TestResult {
        let session = session(1);
        session.interrupt_to_send();
        assert!(!session.parts().shared.resume.load(SeqCst));
        assert!(!session.parts().shared.signal.is_fired());
        Ok(())
    }

    /// Dies with an errored settle waking the steer: a run that ended in error owes the steer
    /// nothing, so a queued steer stays for the user's next turn instead of billing a prompt.
    #[tokio::test]
    async fn an_errored_settle_leaves_a_queued_steer_for_the_next_turn() -> TestResult {
        let session = session(1);
        let parts = running_with_a_steer(&session)?;
        let shared = Arc::clone(&parts.shared);
        settle(parts, false).await;
        assert_eq!(session.status(), Status::Idle);
        assert_eq!(shared.steer.lock().map_err(|_| "queue poisoned")?.len(), 1);
        assert_eq!(user_texts(&session), Vec::<String>::new());
        Ok(())
    }

    /// Dies with a follow-up to an idle session starting the steer it found inboxed as the
    /// prompt: only the end of a run owes a stranded steer a turn, so the follow-up is the prompt.
    #[tokio::test]
    async fn a_follow_up_does_not_start_a_steer_inboxed_while_idle() -> TestResult {
        let session = session(2);
        session.steer_message(user_input("one more thing"));
        session.follow_up("later");
        session.wait_idle().await;
        assert_eq!(user_texts(&session), ["later", "one more thing"]);
        Ok(())
    }

    /// Dies with a schema run holding back a `/queue` follow-up it should read, or taking in a
    /// prompt queued behind it: only a session prompt waits for a run of its own.
    #[test]
    fn a_schema_run_takes_a_queued_note_and_holds_a_prompt() -> TestResult {
        let session = session(0);
        let shared = Arc::clone(&session.parts().shared);
        *shared.status.lock().map_err(|_| "status poisoned")? = Status::Running;
        shared
            .alone
            .store(true, std::sync::atomic::Ordering::SeqCst);
        session.submit_message(user_input("a prompt"))?;
        session.follow_up("a note");
        let taken: Vec<String> = take_follow_ups(&shared)
            .iter()
            .map(|queued| super::super::prompt::prompt_text(&queued.message))
            .collect();
        assert_eq!(taken, ["a note"]);
        assert_eq!(shared.follow_up.lock().map_err(|_| "poisoned")?.len(), 1);
        Ok(())
    }

    /// An MCP prompt rides only this turn's request tail as untrusted context;
    /// it never enters the persisted transcript, and turn end clears it.
    #[tokio::test]
    async fn an_mcp_prompt_rides_only_this_turns_request_tail() -> TestResult {
        let provider = Arc::new(ProviderStream::new(None));
        provider.queue_faux_timed(vec![(
            faux_assistant_message(vec![faux_text("done")], StopReason::Stop),
            std::time::Duration::from_millis(200),
        )]);
        let session = AgentSession::new(
            SessionConfig {
                system_prompt: String::new(),
                model: faux_model(),
                thinking_level: None,
                tool_execution: yi_loop::ExecutionMode::Sequential,
            },
            provider,
        );
        let shared = Arc::clone(&session.parts().shared);
        session.prompt_mcp(
            "/fixture:review path=src/app.ts",
            "mcp:fixture",
            "Review src/app.ts",
            session.abort_epoch(),
        )?;
        let mut config = LoopConfig::new(faux_model());
        wire::wire_environment(&mut config, &shared);
        let tail = config
            .request_tail
            .as_ref()
            .ok_or("request tail not wired")?;
        let text = |messages: Vec<AgentMessage>| {
            messages
                .into_iter()
                .filter_map(|message| match message {
                    AgentMessage::User {
                        content: UserContent::Text(text),
                        ..
                    } => Some(text),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let during = text(tail());
        assert!(during.contains("source=\"mcp\""), "{during}");
        assert!(during.contains("trust=\"untrusted\""), "{during}");
        assert!(during.contains("Review src/app.ts"), "{during}");

        session.wait_idle().await;
        assert!(
            shared
                .mcp_tail
                .lock()
                .map_err(|_| "tail poisoned")?
                .is_none()
        );
        let after = text(tail());
        assert!(!after.contains("Review src/app.ts"), "{after}");
        let transcript = format!("{:?}", session.messages());
        assert!(
            transcript.contains("/fixture:review path=src/app.ts"),
            "{transcript}"
        );
        assert!(!transcript.contains("Review src/app.ts"), "{transcript}");
        Ok(())
    }

    #[tokio::test]
    async fn a_normal_prompt_clears_an_mcp_tail() -> TestResult {
        let session = session(1);
        let shared = Arc::clone(&session.parts().shared);
        *shared.mcp_tail.lock().map_err(|_| "tail poisoned")? = Some("fenced".to_owned());
        session.prompt("ordinary")?;
        assert!(
            shared
                .mcp_tail
                .lock()
                .map_err(|_| "tail poisoned")?
                .is_none()
        );
        session.wait_idle().await;
        Ok(())
    }

    /// Dies with a schema prompt whose run could not start coming back from the queue as a
    /// prompt other prompts may join.
    #[test]
    fn a_requeued_schema_prompt_still_runs_alone() -> TestResult {
        let session = session(0);
        let shared = Arc::clone(&session.parts().shared);
        shared
            .alone
            .store(true, std::sync::atomic::Ordering::SeqCst);
        abandon_admit(&shared, (user_input("schema"), None));
        shared
            .alone
            .store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(
            owed(&shared, true, false).is_some(),
            "the prompt comes back"
        );
        assert!(shared.alone.load(std::sync::atomic::Ordering::SeqCst));
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/session_check.rs"]
mod check_tests;
