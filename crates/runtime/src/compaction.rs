use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub use yi_context::Tokens;
use yi_context::{
    CompiledView, ContextUsage, Preparation, Settings, compose_summary, drop_internal,
    estimate_context, estimate_message, is_cut_point, keep_values, prepare_compaction, prompts,
    reply_tokens, serialize_conversation, should_compact, should_compact_with, usage_level,
};

use yi_loop::interrupt::InterruptSignal;
use yi_loop::run::StreamFn;
use yi_types::entry::Entry;
use yi_types::event::AssistantMessageEvent;
use yi_types::message::{AgentMessage, StopReason, Usage};
use yi_types::model::{Effort, LlmContext, Model, Reuse, ToolDef};

use crate::provider::ProviderStream;

pub type CompactFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = Option<Vec<AgentMessage>>> + Send>>;
pub type CompactHook = Box<dyn Fn(&[AgentMessage], &Model, Effort) -> CompactFuture + Send + Sync>;
pub type StoreOf = Arc<dyn Fn() -> Option<yi_session::SharedSession> + Send + Sync>;
pub type WaitFn = dyn Fn(Option<yi_types::event::Wait>) + Send + Sync;

#[derive(Clone)]
pub struct CompactReports {
    pub waiting: Arc<WaitFn>,
    pub compacted: Arc<dyn Fn() + Send + Sync>,
    pub failed: Arc<dyn Fn(&CompactError) + Send + Sync>,
    pub elided: Arc<dyn Fn(&Elision) + Send + Sync>,
    /// A line the session's model reads, for a pause that is not an error of this attempt.
    pub notice: Arc<dyn Fn(&str) + Send + Sync>,
}

/// What a compaction puts in place of the history.
pub struct Replacement {
    pub messages: Vec<AgentMessage>,
    /// Set when no summary came and the oldest context left the view instead (D337).
    pub elision: Option<Elision>,
}

/// How many messages `Compactor::elide` took out of the model's view (notes aside).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Elision {
    pub messages: usize,
    pub total: usize,
    pub window: Tokens,
}

/// One text for the user's notice, the summary's line and the marker where the messages sat.
impl std::fmt::Display for Elision {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let plural = if self.messages == 1 { "" } else { "s" };
        write!(
            formatter,
            "[compaction elided {} earlier message{plural} from the model's view: summary failed; \
             kept {} of {} (context_window {} tokens); the transcript keeps them: \
             read(\"history://self/since/0\")]",
            self.messages,
            self.total.saturating_sub(self.messages),
            self.total,
            self.window.0
        )
    }
}

/// What `Compactor::maybe_compact` did: the history was replaced, nothing was due, or another
/// compaction already held the session's one slot.
pub enum Compacted {
    Applied(Replacement),
    NotDue,
    Busy,
}

impl Compacted {
    /// The outcome of a call that replaced nothing: a refusal names itself, so `/compact` does
    /// not read as nothing to do.
    pub fn outcome(&self) -> CompactOutcome {
        if matches!(self, Self::Busy) {
            CompactOutcome::Busy
        } else {
            CompactOutcome::NotApplied
        }
    }
}

/// What `AgentSession::compact_now` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactOutcome {
    NotApplied,
    Summarized,
    Elided(Elision),
    /// Another compaction was in flight and this request left the history to it.
    Busy,
}

impl CompactOutcome {
    pub fn applied(&self) -> bool {
        matches!(self, Self::Summarized | Self::Elided(_))
    }
}

/// Bytes/3, not chars/4: code and JSON run denser, and a count that runs short overflows.
fn wide(tokens: Tokens) -> Tokens {
    Tokens(tokens.0.saturating_mul(4).div_ceil(3))
}

fn text_tokens(text: &str) -> Tokens {
    Tokens(u64::try_from(text.len()).unwrap_or(u64::MAX).div_ceil(3))
}

/// A summary's own words, without the view and file lists the new summary renders again.
fn carried(summary: &str) -> &str {
    let body = summary
        .rsplit_once("</yi_compact_view>")
        .map_or(summary, |(_, rest)| rest);
    let end = ["<read-files>", "<modified-files>"]
        .iter()
        .filter_map(|tag| body.find(tag))
        .min()
        .unwrap_or(body.len());
    body.get(..end).unwrap_or(body).trim()
}

fn left(messages: &[AgentMessage]) -> u64 {
    wide(
        messages
            .iter()
            .map(estimate_message)
            .fold(Tokens(0), Tokens::saturating_add),
    )
    .0
}

/// The earliest cut point from which the rest of `messages` fits `budget`.
pub(crate) fn fitting_start(messages: &[AgentMessage], budget: Tokens) -> Option<usize> {
    let (mut kept, mut found) = (Tokens(0), None);
    for (index, message) in messages.iter().enumerate().rev() {
        kept = kept.saturating_add(wide(estimate_message(message)));
        if kept > budget {
            break;
        }
        if is_cut_point(message) {
            found = Some(index);
        }
    }
    found
}

/// The custom type of every compaction notice and marker: a note, never a turn of its own.
pub const COMPACTION_NOTICE: &str = "compaction_notice";

/// `compaction.render`: 1 composes the checkpoint from the view and the file lists alone.
pub const RENDER: u8 = 0;

/// Why a due compaction left the history as it was; the text is the notice the model reads.
#[derive(Debug, thiserror::Error)]
pub enum CompactError {
    #[error("compaction not saved: {0}; history left uncompacted, /compact retries")]
    Unsaved(#[from] yi_session::SessionError),
    #[error("compaction failed: {0}; history left uncompacted, the next prompt retries")]
    NoSummary(String),
}

pub(crate) struct Closing(Arc<WaitFn>);

impl Closing {
    pub(crate) fn compaction(waiting: Arc<WaitFn>, tokens: u64) -> Self {
        waiting(Some(yi_types::event::Wait::Compaction { tokens }));
        Self(waiting)
    }
}

impl Drop for Closing {
    fn drop(&mut self) {
        (self.0)(None);
    }
}

/// The loop's view stage, cuts included: the compaction sends the bytes the loop last sent.
pub type Convert = Arc<dyn Fn(&[AgentMessage]) -> Vec<AgentMessage> + Send + Sync>;

/// What the loop sends beside its messages (its tool choice past the first request is none): a
/// compaction on the session's model sends the same, so its prefix is a cache read (design §7).
#[derive(Clone)]
pub struct LoopRequest {
    pub system_prompt: String,
    pub tools: Option<Vec<ToolDef>>,
    pub effort: Effort,
    pub convert: Convert,
}

impl LoopRequest {
    /// The loop's own spelling: an empty table rides as no table.
    pub fn new(
        system_prompt: String,
        tools: &[Arc<dyn yi_loop::AgentTool>],
        effort: Effort,
        convert: Convert,
    ) -> Self {
        let tools: Vec<ToolDef> = tools.iter().map(|tool| tool.definition()).collect();
        Self {
            system_prompt,
            tools: (!tools.is_empty()).then_some(tools),
            effort,
            convert,
        }
    }
}

/// Built only when a compaction is due: a run's tool table is not free to render. Takes the
/// effort of the loop's last request, which the loop hands the hook.
pub type LoopRequestOf = Arc<dyn Fn(Effort) -> LoopRequest + Send + Sync>;

pub fn loop_hook(
    compactor: Arc<Compactor>,
    provider: Arc<ProviderStream>,
    request: LoopRequestOf,
    store: StoreOf,
    reports: CompactReports,
) -> CompactHook {
    // One failed compaction per run: the next prompt's run tries again (#946 F1).
    let gave_up = Arc::new(AtomicBool::new(false));
    let hook = move |messages: &[AgentMessage], model: &Model, effort: Effort| -> CompactFuture {
        let _span = yi_types::trace::span("compact.hook");
        if gave_up.load(Ordering::Relaxed) || !compactor.wanted(messages, model) {
            compactor.announce_pause(&reports);
            return Box::pin(std::future::ready(None));
        }
        let gave_up = Arc::clone(&gave_up);
        let compactor = Arc::clone(&compactor);
        let provider = Arc::clone(&provider);
        let model = model.clone();
        let request = request(effort);
        let store = store();
        let CompactReports {
            waiting,
            compacted,
            failed,
            elided,
            notice: _,
        } = reports.clone();
        let messages = messages.to_vec();
        Box::pin(async move {
            let signal = InterruptSignal::default();
            let due = compactor.wanted(&messages, &model);
            let closing = due.then(|| {
                let tokens = estimate_context(&messages).tokens.0;
                Closing::compaction(Arc::clone(&waiting), tokens)
            });
            let replaced = compactor
                .maybe_compact(
                    &messages,
                    &model,
                    &request,
                    provider.as_ref(),
                    store.as_ref(),
                    &signal,
                )
                .await;
            drop(closing);
            match replaced {
                Ok(Compacted::Applied(replaced)) => {
                    if let Some(elision) = &replaced.elision {
                        elided(elision);
                    }
                    compacted();
                    Some(replaced.messages)
                }
                Ok(Compacted::NotDue | Compacted::Busy) => None,
                Err(error) => {
                    gave_up.store(true, Ordering::Relaxed);
                    failed(&error);
                    None
                }
            }
        })
    };
    Box::new(hook)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactStatus {
    pub tokens: u64,
    pub context_window: u64,
    pub percent: u64,
    pub scheduled: bool,
    pub level: ContextUsage,
}

/// Invariant: three consecutive failed summaries stop auto-compaction; an explicit `/compact`
/// clears them, so a session that cannot summarize does not spend a request per prompt.
const MAX_FAILURES: u64 = 3;

/// Invariant: the refill breaker needs the whole ring, and every gap in it, to be short.
const MAX_REFILL_GAPS: usize = 3;
const MAX_REFILL_RUNS: u64 = 3;

/// Why auto-compaction is off until `/compact`: three summaries failed in a row.
const PAUSED_AFTER_FAILURES: &str =
    "[compaction paused: the last 3 summaries failed; /compact tries once more]";

/// Why auto-compaction is off until `/compact`: the work was undone as fast as it was made.
const PAUSED_AFTER_REFILLS: &str = "[compaction paused: the last 3 compactions were undone within 3 runs; /compact compacts anyway]";

/// `compaction.at` is a root session's ceiling: a ceiling under the floor is raised and the user
/// told, because a compaction that cannot get under it would summarize on every request.
pub(crate) fn apply_ceiling(session: &crate::session::AgentSession, at: Option<u64>, depth: u8) {
    if depth > 0 {
        return;
    }
    if let Some(why) = session
        .compactor()
        .and_then(|c| c.set_ceiling(at, &session.model()))
    {
        eprintln!("warning: {why}");
    }
}
#[derive(Default)]
pub struct Compactor {
    pub settings: Settings,
    /// §5 `summarizer` role. The window math stays on the turn's own model: a cheaper
    /// summarizer with a smaller window must not make compaction look overdue.
    pub summarizer: Option<Model>,
    pending: AtomicBool,
    running: AtomicBool,
    /// Invariant: set while the last entry failed to write; only `/compact` spends the summarizer.
    unsaved: AtomicBool,
    instructions: Mutex<Option<String>>,
    standing: Mutex<Option<Standing>>,
    /// The message that opened the latest run, which a rescue keeps (D337).
    opening: Mutex<Option<AgentMessage>>,
    /// The newest reply with a usage that the latest compaction kept: its count is the history
    /// before that compaction, so `due` does not read it (D338).
    stale: Mutex<Option<AgentMessage>>,
    /// `compaction.render`: 1 spends no summarizer request on a checkpoint, so what it composes
    /// is the view and the file lists a summary would have been prefixed with anyway.
    pub render: bool,
    /// `compaction.at` in tokens, 0 when unset: due once the request passes it, if that comes
    /// before the window's reserve.
    ceiling: AtomicU64,
    /// Invariant: the messages a compaction left, at bytes/3 without the prefix; 0 before the first.
    /// Incident: a kept tail over the ceiling made every request summarize again (#1757).
    settled: AtomicU64,
    /// Invariant: consecutive summarizer failures, zeroed by an applied compaction and by
    /// `/compact`; three in a row stop auto-compaction (see MAX_FAILURES).
    failures: AtomicU64,
    /// Runs started since the last applied compaction: the gap the refill breaker reads.
    runs_since: AtomicU64,
    /// The last three gaps between applied compactions, in runs (see MAX_REFILL_GAPS).
    refills: Mutex<VecDeque<u64>>,
    /// Invariant: set once a tripped breaker has told the model; cleared by `/compact`.
    paused: AtomicBool,
}

struct Raised<'a>(&'a AtomicBool);

impl<'a> Raised<'a> {
    /// Invariant: one compaction in flight per session. The caller that loses the guard gets
    /// `None` and has spent neither the pending request nor a summarizer call.
    fn new(flag: &'a AtomicBool) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self(flag))
    }
}

impl Drop for Raised<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Read at every compaction rather than stored, so a directive derived from
/// live state cannot go stale between the schedule and the summarizer call.
pub type Standing = std::sync::Arc<dyn Fn() -> Option<String> + Send + Sync>;

fn synthesize_entries(messages: &[AgentMessage]) -> Vec<Entry> {
    messages
        .iter()
        .enumerate()
        .map(|(index, message)| Entry::Message {
            id: format!("mem-{index}"),
            message: message.clone(),
            terminate: None,
            parent_id: None,
            seq: index as u64,
            timestamp: 0,
        })
        .collect()
}

/// Invariant: the usage is the terminal message's own, error stops included: a reply that
/// ended in an error was still billed when the provider reported tokens, so it is never dropped.
pub(crate) async fn complete_text(
    provider: &ProviderStream,
    model: &Model,
    context: &LlmContext,
    effort: Effort,
    signal: &InterruptSignal,
) -> (Result<String, String>, Usage) {
    reply_of(provider.stream(model, context, effort, signal)).await
}

async fn reply_of(
    mut receiver: tokio::sync::mpsc::Receiver<AssistantMessageEvent>,
) -> (Result<String, String>, Usage) {
    while let Some(event) = receiver.recv().await {
        let (message, failed) = match event {
            AssistantMessageEvent::Done { message, .. } => (message, false),
            AssistantMessageEvent::Error { error, .. } => (error, true),
            _ => continue,
        };
        let AgentMessage::Assistant {
            content,
            stop_reason,
            error_message,
            usage,
            ..
        } = message
        else {
            return (
                Err("summarizer returned a non-assistant message".to_owned()),
                Usage::unknown(),
            );
        };
        let text = if failed || stop_reason == StopReason::Error {
            Err(error_message.unwrap_or_else(|| "unknown error".to_owned()))
        } else {
            Ok(yi_types::message::join_text(&content, "\n"))
        };
        return (text, usage);
    }
    (
        Err("summarizer stream ended without a terminal event".to_owned()),
        Usage::unknown(),
    )
}

fn merge(standing: Option<String>, once: Option<String>) -> Option<String> {
    match (standing, once) {
        (Some(standing), Some(once)) => Some(format!("{standing}\n\n{once}")),
        (standing, once) => standing.or(once),
    }
}

fn directive_message(
    prepared: &Preparation,
    instructions: Option<&str>,
    key: &str,
) -> AgentMessage {
    let mut text = key.to_owned();
    if let Some(previous) = &prepared.previous_summary {
        text.push_str(&format!(
            "<previous-summary>\n{previous}\n</previous-summary>\n\n"
        ));
    }
    text.push_str(&prompts::build_summarization_prompt(
        instructions,
        prepared.previous_summary.as_deref(),
    ));
    AgentMessage::task(&text, 0)
}

impl Compactor {
    /// The row a session reads once, before it compacts: `compaction.render`.
    pub fn new(settings: Settings, summarizer: Option<Model>) -> Self {
        Self {
            settings,
            summarizer,
            render: crate::levers::get().compaction_render == 1,
            ..Self::default()
        }
    }

    /// The reason when `tokens` is under what a compaction keeps and was raised to it.
    pub fn set_ceiling(&self, tokens: Option<u64>, model: &Model) -> Option<String> {
        let tokens = tokens.unwrap_or(0);
        // Invariant: a compaction keeps `keep_recent` plus the prefix and summary, which a second
        // reserve covers; a ceiling under that would compact again on every request.
        let reserve = self.settings.reserve_for(model).0;
        let floor = self
            .settings
            .keep_recent_tokens
            .0
            .saturating_add(reserve.saturating_mul(2));
        let at = if tokens == 0 { 0 } else { tokens.max(floor) };
        self.ceiling.store(at, Ordering::Relaxed);
        (at > tokens && tokens > 0).then(|| {
            format!("compaction.at {tokens} is under the {floor} tokens a compaction keeps; using {floor}")
        })
    }

    /// Rebuilds the stale reply from the latest compaction entry's kept tail; resume would
    /// otherwise compact once more. A branch with none (a rewind past it) has no stale reply.
    pub fn resume(&self, entries: &[yi_types::entry::Entry]) {
        let latest = entries.iter().rev().find_map(|entry| match entry {
            yi_types::entry::Entry::Compaction {
                summary,
                retained_tail,
                tokens_before,
                ..
            } => Some((summary, retained_tail, *tokens_before)),
            _ => None,
        });
        let settled = latest.map_or(0, |(summary, tail, tokens_before)| {
            let head = AgentMessage::CompactionSummary {
                summary: summary.clone(),
                tokens_before,
                timestamp: 0,
            };
            left(&[head]).saturating_add(left(tail))
        });
        self.settled.store(settled, Ordering::Relaxed);
        let latest = latest.map(|(_, tail, _)| tail);
        if let Ok(mut slot) = self.stale.lock() {
            *slot = latest.and_then(|tail| {
                tail.iter()
                    .rfind(|message| reply_tokens(message).is_some())
                    .cloned()
            });
        }
    }

    /// A directive that rides every compaction, ahead of whatever `/compact`
    /// asked for once. The caller's own words win, so this leads.
    pub fn set_standing(&self, standing: Standing) {
        if let Ok(mut slot) = self.standing.lock() {
            *slot = Some(standing);
        }
    }

    pub fn standing_directive(&self) -> Option<String> {
        self.standing
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
            .and_then(|read| read())
    }

    /// What the next compaction would tell the summarizer, without spending the
    /// one-shot half — the same merge that compaction itself applies.
    pub fn pending_directive(&self) -> Option<String> {
        let once = self.instructions.lock().ok().and_then(|slot| slot.clone());
        merge(self.standing_directive(), once)
    }

    /// Recorded at a run's start, whoever sent it: a typed prompt, a child's brief, a wake.
    pub fn open_run(&self, prompt: &AgentMessage) {
        if let Ok(mut slot) = self.opening.lock() {
            *slot = Some(prompt.clone());
        }
        self.runs_since.fetch_add(1, Ordering::Relaxed);
    }

    /// An explicit `/compact` always tries: the breakers and their notice go with it.
    fn clear_breakers(&self) {
        self.failures.store(0, Ordering::Relaxed);
        self.paused.store(false, Ordering::Relaxed);
        if let Ok(mut gaps) = self.refills.lock() {
            gaps.clear();
        }
    }

    pub fn schedule(&self) {
        self.clear_breakers();
        self.pending.store(true, Ordering::Relaxed);
    }

    /// A later call replaces earlier instructions.
    pub fn schedule_with_instructions(&self, instructions: Option<String>) {
        if let Ok(mut slot) = self.instructions.lock()
            && instructions.is_some()
        {
            *slot = instructions;
        }
        self.clear_breakers();
        self.pending.store(true, Ordering::Relaxed);
    }

    pub fn scheduled(&self) -> bool {
        self.pending.load(Ordering::Relaxed)
    }

    pub fn compacting(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    /// The request as the trigger charges it: the provider's count for the last reply plus bytes/3
    /// for what follows, or bytes/3 throughout when that count is the stale one a compaction kept.
    fn sent(&self, messages: &[AgentMessage]) -> Tokens {
        let estimate = estimate_context(messages);
        let stale = self.stale.lock().ok().and_then(|slot| slot.clone());
        let counted = estimate
            .last_usage_index
            .is_some_and(|index| Some(&messages[index]) != stale.as_ref());
        if counted {
            estimate
                .usage_tokens
                .saturating_add(wide(estimate.trailing_tokens))
        } else {
            Tokens(left(messages))
        }
    }

    /// Invariant: three applied compactions whose gaps were all three runs or fewer mean the
    /// summarizer's work is undone as fast as it is made, so auto-compaction waits.
    fn refilling(&self) -> bool {
        self.refills.lock().is_ok_and(|gaps| {
            gaps.len() >= MAX_REFILL_GAPS && gaps.iter().all(|gap| *gap <= MAX_REFILL_RUNS)
        })
    }

    /// The one notice a tripped breaker owes the model: queued once, cleared by `/compact`.
    pub fn announce_pause(&self, reports: &CompactReports) {
        let text = if self.failures.load(Ordering::Relaxed) >= MAX_FAILURES {
            PAUSED_AFTER_FAILURES
        } else if self.refilling() {
            PAUSED_AFTER_REFILLS
        } else {
            return;
        };
        if !self.paused.swap(true, Ordering::Relaxed) {
            (reports.notice)(text);
        }
    }

    pub fn status(&self, messages: &[AgentMessage], model: &Model) -> CompactStatus {
        let tokens = estimate_context(messages).tokens;
        let context_window = model.context_window;
        CompactStatus {
            tokens: tokens.0,
            context_window,
            percent: if context_window == 0 {
                0
            } else {
                tokens.0.saturating_mul(100) / context_window
            },
            scheduled: self.pending.load(Ordering::Relaxed),
            level: usage_level(self.sent(messages), model, &self.settings),
        }
    }

    fn wanted(&self, messages: &[AgentMessage], model: &Model) -> bool {
        self.settings.enabled && self.due(messages, model)
    }

    fn due(&self, messages: &[AgentMessage], model: &Model) -> bool {
        if self.pending.load(Ordering::Relaxed) {
            return true;
        }
        if self.unsaved.load(Ordering::Relaxed) {
            return false;
        }
        if self.failures.load(Ordering::Relaxed) >= MAX_FAILURES {
            return false;
        }
        if self.refilling() {
            return false;
        }
        let sent = self.sent(messages);
        let reserve = self.settings.reserve_for(model);
        let window = match self.ceiling.load(Ordering::Relaxed) {
            0 => model.context_window,
            at => {
                let capped = at.saturating_add(reserve.0);
                match model.context_window {
                    0 => capped,
                    window => window.min(capped),
                }
            }
        };
        let windowed = Settings {
            reserve_tokens: reserve,
            ..self.settings
        };
        let settled = self.settled.load(Ordering::Relaxed);
        let grown =
            settled == 0 || left(messages) > settled.saturating_add(self.settings.reserve_tokens.0);
        (should_compact_with(sent, model, &self.settings))
            || (grown && should_compact(sent, Tokens(window), &windowed))
    }

    /// No summary, no room (D337): keep the first user message, the work's opening and the earlier
    /// summary; fill the rest with the newest messages from a cut point, charged at bytes/3.
    fn elide(
        &self,
        messages: &[AgentMessage],
        model: &Model,
        loop_request: &LoopRequest,
        prepared: &Preparation,
    ) -> Option<(String, Vec<AgentMessage>, Elision)> {
        let window = Tokens(model.context_window);
        if estimate_context(messages).tokens < window {
            return None;
        }
        let (start, earlier) = match messages.first() {
            Some(AgentMessage::CompactionSummary { summary, .. }) => (1, carried(summary)),
            _ => (0, ""),
        };
        let opening = self.opening.lock().ok().and_then(|slot| slot.clone());
        let first = messages[start..]
            .iter()
            .position(|message| matches!(message, AgentMessage::User { .. }))
            .map(|offset| start.saturating_add(offset));
        let run = opening
            .and_then(|opening| messages.iter().rposition(|message| *message == opening))
            .filter(|run| Some(*run) != first);
        let tools = loop_request
            .tools
            .as_ref()
            .and_then(|tools| serde_json::to_string(tools).ok())
            .unwrap_or_default();
        // The marker rides twice: in the summary and where the dropped messages sat.
        let line = format!("[{}]", "#".repeat(96));
        let widest = format!("{earlier}\n\n{line}");
        // Incident: charging the whole-cut view here ate the room of every recent tool step. The
        // view rides only in what the kept tail leaves spare.
        let bare = CompiledView::default();
        let (summary_room, _) = compose_summary(&widest, &prepared.file_ops, &bare);
        let cost = |index: usize| wide(estimate_message(&messages[index]));
        let room = [&loop_request.system_prompt, &tools, &summary_room, &line]
            .into_iter()
            .map(|text| text_tokens(text))
            .chain(first.map(cost))
            .fold(
                window.saturating_sub(self.settings.reserve_for(model)),
                Tokens::saturating_sub,
            );
        let floor = first.map_or(start, |first| first.saturating_add(1));
        let fit = |room: Tokens| {
            fitting_start(&messages[floor..], room)
                .map_or(messages.len(), |offset| floor.saturating_add(offset))
        };
        // The run's opening rides in the kept tail when it fits, else it is kept ahead of it.
        let mut cut = fit(room);
        let run = run.filter(|run| *run < cut);
        let mut room = room;
        if let Some(run) = run {
            room = room.saturating_sub(cost(run));
            cut = fit(room);
        }
        let mut pinned: Vec<usize> = first.into_iter().chain(run).collect();
        pinned.sort_unstable();
        let mut tail: Vec<AgentMessage> = pinned
            .iter()
            .map(|index| messages[*index].clone())
            .collect();
        tail.extend_from_slice(&messages[cut..]);
        let mut tail = drop_internal(&tail);
        let dropped = (start..cut)
            .filter(|index| !pinned.contains(index))
            .filter(|index| !matches!(messages[*index], AgentMessage::Custom { .. }))
            .count();
        let elision = Elision {
            total: tail.len().saturating_add(dropped),
            window,
            messages: dropped,
        };
        if elision.messages == 0 {
            return None;
        }
        let marker = elision.to_string();
        tail.insert(
            pinned.len().min(tail.len()),
            AgentMessage::host_note(COMPACTION_NOTICE, marker.clone(), 0),
        );
        let body = if earlier.is_empty() {
            marker
        } else {
            format!("{earlier}\n\n{marker}")
        };
        let spare = (cut..messages.len())
            .map(cost)
            .fold(room, Tokens::saturating_sub);
        let (bare_summary, _) = compose_summary(&body, &prepared.file_ops, &bare);
        let (full, _) = compose_summary(&body, &prepared.file_ops, &prepared.view);
        let extra = text_tokens(&full).saturating_sub(text_tokens(&bare_summary));
        let summary = if extra <= spare { full } else { bare_summary };
        Some((summary, tail, elision))
    }

    /// The loop's request plus the directive, a cache read on its model (§7). A failed summary
    /// retries once trimmed and cold, then keeps the history (#871) unless `elide` must make room.
    pub async fn maybe_compact(
        &self,
        messages: &[AgentMessage],
        model: &Model,
        loop_request: &LoopRequest,
        provider: &ProviderStream,
        store: Option<&yi_session::SharedSession>,
        signal: &InterruptSignal,
    ) -> Result<Compacted, CompactError> {
        if !self.wanted(messages, model) {
            return Ok(Compacted::NotDue);
        }
        let Some(_in_flight) = Raised::new(&self.running) else {
            return Ok(Compacted::Busy);
        };
        let scheduled = self.pending.swap(false, Ordering::Relaxed);
        let once = self
            .instructions
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        let instructions = merge(self.standing_directive(), once.clone());
        let entries: Option<Vec<Entry>> = match store {
            Some(store) => yi_session::lock_session(store)
                .find_entries_on_branch(
                    "main",
                    &yi_session::EntryQuery {
                        order: yi_session::EntryOrder::OldestFirst,
                        ..yi_session::EntryQuery::default()
                    },
                    &yi_session::BranchBounds::default(),
                )
                .ok(),
            None => Some(synthesize_entries(messages)),
        };
        let findings = entries
            .as_deref()
            .map(crate::annotate::findings)
            .unwrap_or_default();
        let prepared = entries.and_then(|entries| prepare_compaction(&entries, &self.settings));
        let Some(mut prepared) = prepared else {
            return Ok(Compacted::NotDue);
        };
        prepared.view.findings = findings;
        let inputs = store.and_then(|store| crate::fetch::user_inputs(store).ok());
        let summarizer = self.summarizer.as_ref().unwrap_or(model);
        let warm = summarizer == model;
        let request = |window_messages: &[AgentMessage], warm: bool| LlmContext {
            cache_ttl: yi_types::model::Ttl::Min5,
            cache_tail: true,
            system_prompt: loop_request.system_prompt.clone(),
            messages: {
                // A cold attempt sends no tools, and Anthropic refuses tool blocks without them
                // (#948): it reads the history as text, whole, since no cache is gained by a cut.
                let mut converted = if warm {
                    (loop_request.convert)(window_messages)
                } else {
                    let text = serialize_conversation(&yi_context::convert_to_llm(window_messages));
                    vec![AgentMessage::task(&text, 0)]
                };
                let key = yi_context::user_key(window_messages, inputs.as_deref().unwrap_or(&[]));
                converted.push(directive_message(&prepared, instructions.as_deref(), &key));
                converted
            },
            transient: Vec::new(),
            schema: None,
            shared_through: None,
            reuse: if warm {
                Reuse::ReadOnly
            } else {
                Reuse::OneShot
            },
            tools: loop_request.tools.clone().filter(|_| warm),
            tool_choice: None,
        };
        let effort = |warm: bool| {
            if warm {
                loop_request.effort
            } else {
                summarizer.clamp_effort(Effort::Off)
            }
        };
        let summarize = |context: LlmContext, warm: bool| async move {
            let (reply, usage) =
                complete_text(provider, summarizer, &context, effort(warm), signal).await;
            if let Some(store) = store {
                // A lost cost row must not undo a compaction that can still apply.
                crate::spend::book_side_call(store, "side:compact", usage).ok();
            }
            match reply {
                // With the loop's tools attached a reply can be a call alone: no summary in it.
                Ok(text) if text.trim().is_empty() => {
                    Err("the summarizer returned no text".to_owned())
                }
                outcome => outcome,
            }
        };
        let summary = if self.render {
            // Invariant: a render compaction is the view and the file lists alone, so it opens no
            // summarizer stream and spends no side call.
            Ok(String::new())
        } else {
            // Past the window the warm request cannot go out: two cold tries, a quarter then half
            // trimmed. Else warm, then a cold quarter-trimmed retry (no tools, so it must be text).
            let over = estimate_context(messages).tokens >= Tokens(model.context_window);
            let len = messages.len();
            let attempts = if over {
                [(len / 4, false), (len / 2, false)]
            } else {
                [(0, warm), (len / 4, false)]
            };
            let mut summary = Err(String::new());
            for (skip, warm) in attempts {
                // Never open on a tool result, which no provider takes without its call.
                let skip = messages[skip..]
                    .iter()
                    .position(is_cut_point)
                    .map_or(len, |offset| skip.saturating_add(offset));
                summary = summarize(request(&messages[skip..], warm), warm).await;
                if summary.is_ok() {
                    break;
                }
            }
            summary
        };
        let (composed, details, retained_tail, elision) = match summary {
            Ok(text) => {
                let text = match inputs.as_deref() {
                    Some(inputs) => yi_context::mark_unmatched_quotes(&text, inputs),
                    None => text,
                };
                let text = if self.render {
                    text
                } else {
                    keep_values(prepared.previous_summary.as_deref(), &text)
                };
                let (composed, details) =
                    compose_summary(&text, &prepared.file_ops, &prepared.view);
                (
                    composed,
                    details,
                    drop_internal(&prepared.retained_tail),
                    None,
                )
            }
            Err(reason) => match self.elide(messages, model, loop_request, &prepared) {
                Some((summary, tail, elision)) => {
                    let (_, details) = compose_summary("", &prepared.file_ops, &prepared.view);
                    (summary, details, tail, Some(elision))
                }
                None => {
                    // The asked-for compaction and its instructions wait for the retry.
                    self.pending.fetch_or(scheduled, Ordering::Relaxed);
                    if let Ok(mut slot) = self.instructions.lock()
                        && slot.is_none()
                    {
                        *slot = once;
                    }
                    self.failures.fetch_add(1, Ordering::Relaxed);
                    return Err(CompactError::NoSummary(reason));
                }
            },
        };
        let timestamp = yi_session::now_ms();
        if let Some(store) = store {
            let details_value = serde_json::to_value(&details).ok();
            let saved = yi_session::lock_session(store).append_compaction(
                "main",
                composed.clone(),
                retained_tail.clone(),
                prepared.tokens_before.0,
                details_value,
            );
            self.unsaved.store(saved.is_err(), Ordering::Relaxed);
            saved?;
        }
        if let Ok(mut slot) = self.stale.lock() {
            *slot = retained_tail
                .iter()
                .rfind(|message| reply_tokens(message).is_some())
                .cloned();
        }
        let mut replacement = Vec::with_capacity(retained_tail.len().saturating_add(1));
        replacement.push(AgentMessage::CompactionSummary {
            summary: composed,
            tokens_before: prepared.tokens_before.0,
            timestamp,
        });
        replacement.extend(retained_tail);
        self.settled.store(left(&replacement), Ordering::Relaxed);
        self.failures.store(0, Ordering::Relaxed);
        let gap = self.runs_since.swap(0, Ordering::Relaxed);
        if let Ok(mut gaps) = self.refills.lock() {
            gaps.push_back(gap);
            while gaps.len() > MAX_REFILL_GAPS {
                gaps.pop_front();
            }
        }
        Ok(Compacted::Applied(Replacement {
            messages: replacement,
            elision,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yi_types::message::Content;

    /// A stream cut before its terminal event billed something nobody can read: the row it books
    /// must say "unknown", and a zero would leave the call off the books.
    #[tokio::test]
    async fn a_stream_cut_before_its_terminal_event_reports_unknown_usage() {
        let (sender, receiver) = tokio::sync::mpsc::channel(4);
        let partial = yi_ai::faux::faux_assistant_message(
            vec![Content::Text {
                text: "## Goal\nhalf a summ".to_owned(),
                text_signature: None,
            }],
            StopReason::Pending,
        );
        let _ = sender.send(AssistantMessageEvent::Start { partial }).await;
        drop(sender);
        let (reply, usage) = reply_of(receiver).await;
        assert!(reply.is_err());
        assert!(usage.unknown, "{usage:?}");
    }
}
