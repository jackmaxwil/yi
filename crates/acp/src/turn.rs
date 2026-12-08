//! A run's end record and a prompt's schema (#2460).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;
use yi_runtime::goal::chase::Chase;
use yi_runtime::run_close::{RunClose, schema_failed};
use yi_runtime::schema::Schema;
use yi_runtime::session_store::lock_session;
use yi_runtime::session_store::{LogMark, SessionStore};
use yi_types::acp::{AcpPromptResult, PromptRequestId, PromptRequestRecord};
use yi_types::acp_method::{AcpRequestYiMeta, AcpSessionParams};
use yi_types::acp_update::AcpTurn;
use yi_types::entry::{CustomRecord, Entry};
use yi_types::event::AgentEvent;
use yi_types::message::{AgentMessage, Usage};
use yi_types::plan::doc::TokenBudget;

use crate::INVALID_PARAMS;
use crate::daemon::now_ms;
use crate::update::PendingPrompt;

/// Whether each session's last `session/new` or `session/resume` here asked for run records.
#[derive(Default)]
pub(crate) struct Opened {
    turns: HashMap<String, Arc<AtomicBool>>,
}

impl Opened {
    pub(crate) fn note(&mut self, session_id: &str, asked: &AcpRequestYiMeta) {
        self.flag(session_id).store(asked.turns, Ordering::Relaxed);
    }

    /// The opt-in a session's forwarder reads, shared so a later resume reaches a built session.
    pub(crate) fn flag(&mut self, session_id: &str) -> Arc<AtomicBool> {
        Arc::clone(self.turns.entry(session_id.to_owned()).or_default())
    }

    /// Invariant: a close drops the session's handle, which aborts its forwarder, so no record
    /// outlives it; a later open builds a new forwarder on the flag that open sets.
    pub(crate) fn forget(&mut self, session_id: &str) {
        self.turns.remove(session_id);
    }
}

/// How many prompts may wait for a session before `_yi/queue` refuses one.
pub(crate) const QUEUE_CAP: usize = 8;

type Parts = (String, Vec<(String, String)>, Option<Arc<Schema>>);

/// A prompt's text and images, and its `_meta.yi.schema`, whose instruction rides that text.
pub(crate) fn prompt_parts(params: &Value) -> Result<Parts, String> {
    let (text, images) = crate::replay::prompt_parts(params);
    let asked: AcpSessionParams = crate::method::parse(params);
    let Some(value) = asked.meta.yi.schema else {
        return Ok((text, images, None));
    };
    let schema = Schema::from_value(value)?;
    let text = format!("{text}\n\n{}", schema.instruction());
    Ok((text, images, Some(Arc::new(schema))))
}

/// What a run billed in `span`, less every settled row: a cut turn's cost, booked after the cut
/// and in `_yi/stats` only. Every settled row names no run, so none is told apart.
pub(crate) fn run_usage(store: &SessionStore, span: (LogMark, LogMark)) -> Usage {
    store.usage_between(span, yi_runtime::spend::SETTLED_CAUSE)
}

/// Invariant: each run takes the log after the previous run's end through its own, so
/// consecutive spans partition the log: no row is counted twice or skipped.
pub(crate) struct Ledger {
    ordinal: u64,
    end: LogMark,
}

impl Ledger {
    pub(crate) fn new(store: &SessionStore) -> Self {
        let ordinal = store.run_ends().last().map_or(0, |(ordinal, _)| ordinal);
        Self {
            ordinal,
            end: store.mark(),
        }
    }

    /// The span of the run whose end was just read: the next end a run marked, or after lost
    /// events the newest; with none kept, the log as it stands.
    pub(crate) fn next(&mut self, store: &SessionStore, lagged: bool) -> (LogMark, LogMark) {
        let mut ends = store
            .run_ends()
            .filter(|(ordinal, _)| *ordinal > self.ordinal);
        let found = if lagged { ends.last() } else { ends.next() };
        let (ordinal, end) = found.unwrap_or((self.ordinal, store.mark()));
        let span = (self.end, end.max(self.end));
        (self.ordinal, self.end) = (ordinal, span.1);
        span
    }
}

#[derive(Default)]
pub(crate) struct Turn {
    close: RunClose,
    message_ids: Vec<String>,
    schema: Option<Arc<Schema>>,
    dropped: u64,
    pub(crate) check: Option<yi_types::ask_close::CheckLine>,
}

impl Turn {
    pub(crate) fn observe(&mut self, event: &AgentEvent) {
        self.close.observe(event);
        if let AgentEvent::AgentEnd { messages, .. } = event
            && self.dropped > 0
            && !messages.is_empty()
        {
            self.close.said = (messages.iter())
                .filter_map(|message| match message {
                    AgentMessage::Assistant { content, .. } => {
                        Some(yi_types::message::join_text(content, ""))
                    }
                    _ => None,
                })
                .collect();
        }
    }

    /// Invariant: a gap loses folded events only; the prompts and schema came from admission.
    pub(crate) fn lagged(&mut self, dropped: u64) {
        self.dropped = self.dropped.saturating_add(dropped);
    }

    pub(crate) fn lost_events(&self) -> bool {
        self.dropped > 0
    }

    pub(crate) fn took(&mut self, prompt: &PendingPrompt) {
        self.message_ids.push(prompt.message_id.clone());
        if prompt.schema.is_some() {
            self.schema.clone_from(&prompt.schema);
        }
    }

    pub(crate) fn wanted(&self, turns: bool) -> bool {
        turns || self.schema.is_some()
    }

    pub(crate) fn record(self, usage: Usage, spent: Option<TokenBudget>) -> AcpTurn {
        let checked = (self.schema.as_deref())
            .map(|schema| yi_runtime::schema::answer(schema, &self.close.said));
        let mut line = yi_runtime::run_close::leased(self.close.final_line(false), spent);
        if matches!(checked, Some(Err(_))) {
            line = schema_failed(line);
        }
        let (answer, answer_error) = match checked {
            Some(Ok(value)) => (Some(value), None),
            Some(Err(error)) => (None, Some(error)),
            None => (None, None),
        };
        AcpTurn {
            message_ids: self.message_ids,
            end: self.close.how(),
            kind: line.kind,
            class: line.class,
            message: line.message,
            usage,
            answer,
            answer_error,
            events_dropped: (self.dropped > 0).then_some(self.dropped),
            leftovers: Vec::new(),
            check: self.check,
            extra: serde_json::Map::new(),
        }
    }
}

/// What `rlm.list_subagents` lists as `running` now, read from that very reply.
pub(crate) fn leftovers(host: &yi_runtime::SubagentHost) -> Vec<yi_types::host_verb::HostSubagent> {
    let listed = serde_json::Value::Object(host.list());
    let listed = serde_json::from_value::<yi_types::host_verb::HostSubagents>(listed);
    (listed.map(|listed| listed.subagents).unwrap_or_default())
        .into_iter()
        .filter(|row| row.status == "running")
        .collect()
}

fn request_id(params: &Value) -> Result<Option<PromptRequestId>, String> {
    match params.pointer("/_meta/yi/requestId") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(id)) => PromptRequestId::new(id.clone()).map(Some),
        Some(other) => Err(format!("_meta.yi.requestId is {other}, not a string")),
    }
}

/// The first answer to `id`: this worker's, or the log's record of a prompt it inserted.
fn answered(handle: &crate::SessionHandle, id: &PromptRequestId) -> Option<AcpPromptResult> {
    if let Some(first) = handle.answered.get(id) {
        return Some(first.clone());
    }
    let store = handle.session.store()?;
    let message_id = lock_session(&store).find_entry(|entry| match entry {
        Entry::Custom {
            custom_type,
            data: Some(data),
            ..
        } if custom_type == PromptRequestRecord::TYPE => {
            let record = serde_json::from_value::<PromptRequestRecord>(data.clone()).ok()?;
            (record.request_id == *id).then_some(record.message_id)
        }
        _ => None,
    })?;
    Some(AcpPromptResult {
        message_id,
        queue_place: None,
    })
}

impl crate::AcpState {
    /// Answered by the forwarder once the prompt is inserted; only a refusal answers here.
    /// `queue` is `_yi/queue`: the prompt takes a run of its own after every one ahead of it.
    pub(crate) fn prompt(
        &mut self,
        request: Value,
        params: &Value,
        queue: bool,
    ) -> Option<Result<Value, (i64, String)>> {
        if let Some(id) = params.get("sessionId").and_then(Value::as_str) {
            let id = id.to_owned();
            self.ensure_loaded(&id);
        }
        let request_id = match request_id(params) {
            Ok(id) => id,
            Err(error) => return Some(Err((INVALID_PARAMS, error))),
        };
        self.prompt_serial = self.prompt_serial.saturating_add(1);
        let message_id = format!("msg_p{}", self.prompt_serial);
        let (handle, session_id) = match self.session(params) {
            Ok(found) => found,
            Err(refused) => return Some(Err(refused)),
        };
        if let Some(first) = request_id.as_ref().and_then(|id| answered(handle, id)) {
            return Some(Ok(serde_json::json!(first)));
        }
        (handle.last_active).store(now_ms(), Ordering::Relaxed);
        if let Some(refused) = handle.checks.refusal() {
            return Some(Err(refused));
        }
        let waiting = crate::update::queued(&handle.prompts).len();
        if queue && waiting >= QUEUE_CAP {
            return Some(Err((
                crate::swap::BUSY,
                format!(
                    "[…] nothing queued: {waiting} prompts already wait and QUEUE_CAP is \
                     {QUEUE_CAP}; a slot frees when the next one's run starts (its user message), not when \
                     the run ahead answers; a cancel or `_yi/unqueue` drops them"
                ),
            )));
        }
        let (text, images, schema) = match prompt_parts(params) {
            Ok(parts) => parts,
            Err(error) => return Some(Err((INVALID_PARAMS, format!("_meta.yi.schema: {error}")))),
        };
        let checks = match crate::check::commands(params) {
            Ok(checks) => checks,
            Err(error) => return Some(Err((INVALID_PARAMS, error))),
        };
        let checked = match checks.is_empty() {
            true => None,
            false => match self.checked(handle, checks, queue) {
                Ok(checked) => Some(checked),
                Err(refused) => return Some(Err(refused)),
            },
        };
        let alone = queue || schema.is_some() || checked.is_some();
        let pending = PendingPrompt {
            text: text.clone(),
            message_id: message_id.clone(),
            request: Some(request),
            schema,
            queued: queue,
            request_id: request_id.clone(),
        };
        crate::update::queued(&handle.prompts).push(pending);
        let prompt = yi_types::message::AgentMessage::user_input_with_images(&text, images);
        let events = checked.as_ref().map(|_| handle.session.subscribe());
        if let Some(chase) = &checked {
            (handle.checks).open(&message_id, chase.halt());
        }
        let opened = checked.is_some();
        let submitted = if queue || opened {
            handle
                .session
                .submit_queued_alone(prompt, message_id.clone())
        } else if alone {
            handle.session.submit_alone(prompt)
        } else {
            handle.session.submit_message(prompt)
        };
        match (checked, events, &submitted) {
            (Some(chase), Some(events), Ok(_)) => {
                let session = Arc::clone(&handle.session);
                let started = (chase, text.clone(), message_id.clone());
                crate::check::spawn(session, events, started, &handle.checks);
            }
            _ if opened => handle.checks.finish(|| handle.session.pause_wakes(false)),
            _ => {}
        }
        let Ok(place) = submitted else {
            return None;
        };
        // The forwarder may have inserted it first and answered with the request.
        let unanswered = place.is_some()
            && (crate::update::queued(&handle.prompts).iter_mut())
                .find(|held| held.message_id == message_id)
                .and_then(|held| held.request.take())
                .is_some();
        let answer = yi_types::acp::AcpPromptResult {
            message_id,
            queue_place: place
                .filter(|_| unanswered)
                .and_then(|place| u64::try_from(place).ok()),
        };
        let handle = self.sessions.get_mut(&session_id);
        if let (Some(id), Some(handle)) = (request_id, handle) {
            handle.answered.insert(id, answer.clone());
        }
        unanswered.then(|| Ok(serde_json::json!(answer)))
    }

    fn checked(
        &self,
        handle: &crate::SessionHandle,
        checks: Vec<String>,
        queue: bool,
    ) -> Result<Chase, (i64, String)> {
        // Invariant: alone on an idle session with nothing waiting, paused before that test so no
        // wake starts a run after it; no other run is held as the loop's or folded into its record.
        handle.session.pause_wakes(true);
        let waiting = !crate::update::queued(&handle.prompts).is_empty();
        if queue || waiting || handle.session.status() != yi_runtime::Status::Idle {
            handle.session.pause_wakes(false);
            let busy = "_meta.yi.check: the session is running or has prompts waiting; a checked prompt is sent with session/prompt once it is idle";
            return Err((INVALID_PARAMS, busy.to_owned()));
        }
        let session = &handle.session;
        let dir = (session.lane().and_then(|lane| lane.path())).unwrap_or_else(|| self.cwd.clone());
        let chase = Chase::new(session, checks, dir);
        match chase.refusal() {
            Some(refusal) => {
                handle.session.pause_wakes(false);
                Err((INVALID_PARAMS, format!("_meta.yi.check: {refusal}")))
            }
            None => Ok(chase),
        }
    }
}

impl crate::AcpState {
    /// Drops the `_yi/queue` prompts not yet started, `one` by message id or every one, each
    /// told by name as a close tells it; a cancel of the run ahead drops them all.
    pub(crate) fn unqueue(
        &self,
        params: &Value,
        one: Option<&str>,
    ) -> Result<Value, (i64, String)> {
        let (handle, session_id) = self.session(params)?;
        if let Some(id) = one {
            let waiting = crate::update::queued(&handle.prompts);
            match waiting.iter().find(|prompt| prompt.message_id == id) {
                None => {
                    let why = format!("{id} is not waiting: it started, ended or was never sent");
                    return Err((INVALID_PARAMS, why));
                }
                Some(prompt) if !prompt.queued => {
                    let why = format!(
                        "{id} waits, but was sent with session/prompt, not _yi/queue: a cancel \
                         leaves it queued, and session/close drops it"
                    );
                    return Err((INVALID_PARAMS, why));
                }
                Some(_) => {}
            }
        }
        let ids = handle.session.unqueue(one);
        if let (Some(id), true) = (one, ids.is_empty()) {
            let why = format!("{id} is not waiting: its run started");
            return Err((INVALID_PARAMS, why));
        }
        let dropped: Vec<PendingPrompt> = {
            let mut pending = crate::update::queued(&handle.prompts);
            let (gone, kept) = std::mem::take(&mut *pending)
                .into_iter()
                .partition(|prompt| prompt.queued && ids.contains(&prompt.message_id));
            *pending = kept;
            gone
        };
        let why = match one {
            Some(_) => "the client cancelled this queued prompt before it started",
            None => "the run ahead was cancelled, which drops every prompt queued behind it",
        };
        crate::resident::tell(
            &self.sink,
            &session_id,
            dropped,
            crate::REQUEST_CANCELLED,
            why,
        );
        Ok(crate::method::empty())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use yi_runtime::faux::{faux_assistant_message, faux_text};
    use yi_runtime::session_store::{SessionMetadata, SessionStore};
    use yi_types::event::{AgentEvent, RunEnd};
    use yi_types::message::{AgentMessage, StopReason, Usage, UserContent};
    use yi_types::record::LaneRecord;

    fn tokens(total: i64) -> Usage {
        Usage {
            total_tokens: total,
            unknown: false,
            ..Usage::zero()
        }
    }

    fn reply(text: &str, total: i64) -> AgentMessage {
        let mut message = faux_assistant_message(vec![faux_text(text)], StopReason::Stop);
        if let AgentMessage::Assistant { usage, .. } = &mut message {
            *usage = tokens(total);
        }
        message
    }

    fn charge(id: String, total: i64, cause: &str) -> LaneRecord {
        LaneRecord::Usage {
            id,
            lane: "main".to_owned(),
            usage: tokens(total),
            cause: cause.to_owned(),
            run_id: None,
            entry_id: None,
            attempt: None,
            stop_reason: None,
            tool_call_id: None,
            details: None,
            seq: 0,
            timestamp: 0,
        }
    }

    fn store() -> SessionStore {
        SessionStore::in_memory(SessionMetadata {
            id: "turn".to_owned(),
            created_at: 0,
            parent_session_id: None,
            name: None,
        })
    }

    fn ask(text: &str) -> AgentMessage {
        AgentMessage::user_input(UserContent::Text(text.to_owned()), 0)
    }

    fn records(store: &SessionStore, ledger: &mut super::Ledger, runs: usize) -> Vec<i64> {
        (0..runs)
            .map(|_| super::run_usage(store, ledger.next(store, false)).total_tokens)
            .collect()
    }

    /// Dies with a run found by comparing messages: two identical prompts (an ACP prompt's
    /// timestamp is 0) made the second the run's start, and the first reply was in no record.
    #[test]
    fn identical_prompts_never_move_a_runs_rows() -> Result<(), Box<dyn std::error::Error>> {
        let mut store = store();
        let mut ledger = super::Ledger::new(&store);
        for message in [ask("go"), reply("a1", 10), ask("go"), reply("a2", 20)] {
            store.append_message("main", message)?;
        }
        store.end_run();
        for message in [ask("go"), reply("a3", 400)] {
            store.append_message("main", message)?;
        }
        store.end_run();
        assert_eq!(records(&store, &mut ledger, 2), [30, 400]);
        Ok(())
    }

    /// Dies with a row counted by two records or by none: a side call between runs, a run that
    /// saved no message (its prompt unsaved, or a zero-message run), a settled row inside or
    /// between runs, identical prompts, or a reader that lost events and skipped ahead. Over
    /// generated logs, consecutive records partition the log and add up to the statistics.
    #[test]
    fn records_partition_the_log_and_add_up_to_the_stats_with_the_settled_rows()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut seed: u64 = 0x2460;
        let mut roll = |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % n
        };
        for _ in 0..200 {
            let mut store = store();
            let mut ledger = super::Ledger::new(&store);
            let (mut settled, mut ends, mut cost) = (0, 0, 1);
            for _ in 0..roll(40) {
                cost += 1;
                match roll(6) {
                    0 => store.append_message("main", ask("go")).map(drop)?,
                    1 => store.append_message("main", reply("a", cost)).map(drop)?,
                    2 => {
                        let id = store.next_id();
                        store.append_record(charge(id, cost, "side:title"))?;
                    }
                    3 => {
                        let id = store.next_id();
                        store.append_record(charge(id, cost, yi_runtime::spend::SETTLED_CAUSE))?;
                        settled += cost;
                    }
                    _ => {
                        store.end_run();
                        ends += 1;
                    }
                }
            }
            store.end_run();
            ends += 1;
            let (mut sum, mut at) = (0, ledger.end);
            for run in 0..ends {
                let span = ledger.next(&store, run == ends / 2 && roll(2) == 0);
                assert_eq!(span.0, at, "a record starts where the last ended");
                at = span.1;
                sum += super::run_usage(&store, span).total_tokens;
            }
            assert_eq!(at, store.mark(), "the records reach the last run's end");
            assert_eq!(
                sum + settled,
                store.stats().total_tokens,
                "records + settled = stats"
            );
        }
        Ok(())
    }

    /// Dies with the forwarder's lag emptying a run's record: the prompt it took and its schema came
    /// from admission, so a client waiting on that prompt still reads its record, flagged, with
    /// the answer checked from the reply the run's end carries.
    #[test]
    fn a_record_after_lost_events_keeps_its_prompt_and_says_so()
    -> Result<(), Box<dyn std::error::Error>> {
        let schema = yi_runtime::schema::Schema::from_value(
            serde_json::json!({"type": "object", "required": ["n"]}),
        )?;
        let prompt = crate::update::PendingPrompt {
            text: "p1".to_owned(),
            message_id: "msg_p1".to_owned(),
            request: None,
            schema: Some(Arc::new(schema)),
            queued: false,
            request_id: None,
        };
        let mut turn = super::Turn::default();
        turn.observe(&AgentEvent::AgentStart);
        turn.took(&prompt);
        let forward = crate::forward::Forward {
            session_id: "s".to_owned(),
            child: None,
            seq: Arc::default(),
            sink: Arc::new(|_: &serde_json::Value| {}),
        };
        crate::forward::lag(&forward, &mut turn, &crate::update::IdMap::default(), 7);
        turn.observe(&AgentEvent::AgentEnd {
            messages: vec![ask("p1"), reply("{\"n\": 1}", 0)],
            reason: Some(RunEnd::Stop),
        });
        let record = turn.record(Usage::zero(), None);
        assert_eq!(record.message_ids, ["msg_p1"]);
        assert_eq!(record.answer, Some(serde_json::json!({"n": 1})));
        assert_eq!(record.events_dropped, Some(7));
        Ok(())
    }
}
