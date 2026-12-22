use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub use yi_context::Tokens;
use yi_context::{
    Charge, CompiledView, ContextUsage, OverheadTooLarge, Preparation, Settings, compose_summary,
    drop_internal, estimate_context, keep_values, prepare_compaction, reply_tokens, should_compact,
    should_compact_with, usage_level,
};

use yi_loop::interrupt::InterruptSignal;
use yi_loop::run::StreamFn;
use yi_types::entry::Entry;
use yi_types::event::AssistantMessageEvent;
use yi_types::message::{AgentMessage, StopReason, Usage};
use yi_types::model::{Effort, LlmContext, Model, ToolDef};

use crate::provider::ProviderStream;
mod summary;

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

fn tools_json(tools: Option<&Vec<ToolDef>>) -> String {
    tools
        .and_then(|tools| serde_json::to_string(tools).ok())
        .unwrap_or_default()
}

fn parse_number_after(text: &str, needle: &str) -> Option<u64> {
    let (_, rest) = text.split_once(needle)?;
    let digits: String = rest
        .chars()
        .skip_while(|ch| !ch.is_ascii_digit())
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

fn parse_output_tokens(text: &str) -> Option<u64> {
    let at = text
        .find(" in the output")
        .or_else(|| text.find(" in output"))?;
    let before = text.get(..at)?;
    let digits: String = before
        .chars()
        .rev()
        .skip_while(|ch| !ch.is_ascii_digit())
        .take_while(|ch| ch.is_ascii_digit())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    digits.parse().ok()
}

fn context_error_numbers(error: &str) -> Option<(u64, u64, u64)> {
    let window = parse_number_after(error, "maximum context length is ")?;
    let requested = parse_number_after(error, "requested about ")?;
    let output = parse_output_tokens(error).unwrap_or(0);
    Some((window, requested, output))
}

fn is_context_error(error: &str) -> bool {
    context_error_numbers(error).is_some()
        || error.to_ascii_lowercase().contains("context length")
        || error.to_ascii_lowercase().contains("too long")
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
    let charge = Charge::default();
    messages
        .iter()
        .map(|message| charge.message(message).0)
        .fold(0u64, u64::saturating_add)
}

fn brief_line(message: &AgentMessage) -> String {
    let head = |text: &str| text.chars().take(80).collect::<String>();
    match message {
        AgentMessage::User { content, .. } | AgentMessage::Custom { content, .. } => {
            let text = match content {
                yi_types::message::UserContent::Text(text) => text.clone(),
                yi_types::message::UserContent::Blocks(blocks) => {
                    yi_types::message::join_text(blocks, " ")
                }
            };
            format!("user: {}", head(text.trim()))
        }
        AgentMessage::Assistant { content, .. } => {
            let text = yi_types::message::join_text(content, " ");
            let name = content.iter().find_map(|block| match block {
                yi_types::message::Content::ToolCall { name, .. } => Some(name.as_str()),
                _ => None,
            });
            match name {
                Some(name) => format!("assistant called {name}"),
                None => format!("assistant: {}", head(text.trim())),
            }
        }
        AgentMessage::ToolResult {
            tool_name, content, ..
        } => {
            let chars = yi_types::message::join_text(content, " ").chars().count();
            format!("tool {tool_name}: {chars} chars")
        }
        AgentMessage::BashExecution { command, .. } => {
            format!("bash: {}", head(command.trim()))
        }
        AgentMessage::BranchSummary { summary, .. }
        | AgentMessage::CompactionSummary { summary, .. } => {
            format!("summary: {}", head(summary.trim()))
        }
        AgentMessage::Other(_) => yi_types::message::UNREAD_MESSAGE.to_owned(),
    }
}

fn digest_of(messages: &[AgentMessage], budget: Tokens, charge: Charge) -> String {
    if messages.is_empty() || budget.0 == 0 {
        return String::new();
    }
    let mut lines_rev: Vec<String> = Vec::new();
    let total = messages.len();
    let mut used = Tokens(0);
    for message in messages.iter().rev() {
        let line = format!("- {}", brief_line(message));
        let cost = charge.text(&line).saturating_add(Tokens(1));
        if used.saturating_add(cost) > budget {
            break;
        }
        used = used.saturating_add(cost);
        lines_rev.push(line);
    }
    lines_rev.reverse();
    let indexed = lines_rev.len();
    let mut out = lines_rev.join("\n");
    if indexed < total {
        let cut = format!(
            "\n[… {indexed} of {total} dropped messages indexed (digest cap {} tokens); the rest: read(\"history://self/since/0\")]",
            budget.0
        );
        if charge.text(&out).saturating_add(charge.text(&cut)) <= budget {
            out.push_str(&cut);
        }
    }
    out
}

/// The earliest cut point from which the rest of `messages` fits `budget`.
pub(crate) fn fitting_start(messages: &[AgentMessage], budget: Tokens) -> Option<usize> {
    let (mut kept, mut found) = (Tokens(0), None);
    for (index, message) in messages.iter().enumerate().rev() {
        kept = kept.saturating_add(yi_context::wide(yi_context::estimate_message(message)));
        if kept > budget {
            break;
        }
        if yi_context::is_cut_point(message) {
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
    #[error("{0}")]
    OverheadTooLarge(OverheadTooLarge),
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
    pub tail: Vec<AgentMessage>,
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
            tail: Vec::new(),
        }
    }

    pub fn with_tail(mut self, tail: Vec<AgentMessage>) -> Self {
        self.tail = tail;
        self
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
        compactor.note_live(compactor.sent(messages));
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
    alpha_milli: AtomicU64,
    live_tokens: AtomicU64,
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

    fn charge(&self) -> Charge {
        let alpha = self.alpha_milli.load(Ordering::Relaxed);
        Charge::new(if alpha == 0 {
            yi_context::DEFAULT_ALPHA_MILLI
        } else {
            alpha
        })
    }

    pub fn note_live(&self, tokens: Tokens) {
        self.live_tokens.store(tokens.0, Ordering::Relaxed);
    }

    pub fn close_run(&self) {
        self.live_tokens.store(0, Ordering::Relaxed);
    }

    fn sent(&self, messages: &[AgentMessage]) -> Tokens {
        let charge = self.charge();
        let estimate = estimate_context(messages);
        let stale = self.stale.lock().ok().and_then(|slot| slot.clone());
        let counted = estimate
            .last_usage_index
            .is_some_and(|index| Some(&messages[index]) != stale.as_ref());
        if counted {
            estimate
                .usage_tokens
                .saturating_add(charge.tokens(yi_context::wide(estimate.trailing_tokens)))
        } else {
            charge.messages(messages)
        }
    }

    fn refilling(&self) -> bool {
        self.refills.lock().is_ok_and(|gaps| {
            gaps.len() >= MAX_REFILL_GAPS && gaps.iter().all(|gap| *gap <= MAX_REFILL_RUNS)
        })
    }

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
        let live = self.live_tokens.load(Ordering::Relaxed);
        let tokens = if live > 0 {
            Tokens(live)
        } else {
            estimate_context(messages).tokens
        };
        let context_window = model.usable_context_window();
        let charged = self.sent(messages);
        CompactStatus {
            tokens: tokens.0,
            context_window,
            percent: if context_window == 0 {
                0
            } else {
                tokens.0.saturating_mul(100) / context_window
            },
            scheduled: self.pending.load(Ordering::Relaxed),
            level: usage_level(Tokens(charged.0.max(tokens.0)), model, &self.settings),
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
        let usable = model.usable_context_window();
        let base_window = if model.codex_meta().is_some() {
            usable.min(model.auto_compact_token_limit())
        } else {
            usable
        };
        let window = match self.ceiling.load(Ordering::Relaxed) {
            0 => base_window,
            at => {
                let capped = at.saturating_add(reserve.0);
                match base_window {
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
        let over_wall = self.over_wall(messages, model, loop_request);
        let prepared =
            match entries.and_then(|entries| prepare_compaction(&entries, &self.settings)) {
                Some(prepared) => prepared,
                None if over_wall => {
                    let previous_summary = messages.first().and_then(|message| match message {
                        AgentMessage::CompactionSummary { summary, .. } => Some(summary.clone()),
                        _ => None,
                    });
                    Preparation {
                        retained_tail: Vec::new(),
                        is_split_turn: false,
                        tokens_before: estimate_context(messages).tokens,
                        previous_summary,
                        file_ops: yi_context::FileOps::default(),
                        view: CompiledView::default(),
                    }
                }
                None => return Ok(Compacted::NotDue),
            };
        let mut prepared = prepared;
        prepared.view.findings = findings;
        let inputs = store.and_then(|store| crate::fetch::user_inputs(store).ok());
        let summarizer = self.summarizer.as_ref().unwrap_or(model);
        let warm = summarizer == model && !over_wall;
        let summary = if self.render {
            Ok(String::new())
        } else {
            self.summarize_fitted(
                messages,
                summarizer,
                warm,
                loop_request,
                &prepared,
                instructions.as_deref(),
                inputs.as_deref().unwrap_or(&[]),
                provider,
                store,
                signal,
            )
            .await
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
                let tail = drop_internal(&prepared.retained_tail);
                let fit = self.fit_replacement(
                    composed,
                    tail,
                    prepared.tokens_before.0,
                    model,
                    loop_request,
                );
                let (composed, tail) = fit.map_err(CompactError::OverheadTooLarge)?;
                (composed, details, tail, None)
            }
            Err(reason) => match self.elide(messages, model, loop_request, &prepared) {
                Ok(Some((summary, tail, elision))) => {
                    let (_, details) = compose_summary("", &prepared.file_ops, &prepared.view);
                    (summary, details, tail, Some(elision))
                }
                Ok(None) => {
                    self.pending.fetch_or(scheduled, Ordering::Relaxed);
                    if let Ok(mut slot) = self.instructions.lock()
                        && slot.is_none()
                    {
                        *slot = once;
                    }
                    self.failures.fetch_add(1, Ordering::Relaxed);
                    return Err(CompactError::NoSummary(reason));
                }
                Err(error) => return Err(CompactError::OverheadTooLarge(error)),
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

    #[test]
    fn provider_context_errors_yield_their_wall_and_requested_numbers() {
        let error = "HTTP 400: {\"error\":{\"message\":\"This endpoint's maximum context length is 1048576 tokens. However, you requested about 1166061 tokens (1133293 of text input, 32768 in the output). Please reduce the length of the input.\",\"code\":400}}";
        assert_eq!(
            context_error_numbers(error),
            Some((1_048_576, 1_166_061, 32_768))
        );
        assert!(is_context_error(error));
        assert_eq!(context_error_numbers("HTTP 500: upstream"), None);
    }
}
