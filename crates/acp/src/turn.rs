//! A run's end record, the per-session system text and a prompt's schema (#2460).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;
use yi_runtime::AgentSession;
use yi_runtime::ext::{Rank, Slot};
use yi_runtime::run_close::{RunClose, schema_failed};
use yi_runtime::schema::Schema;
use yi_runtime::session_store::{LogMark, SharedSession, lock_session};
use yi_types::acp_method::{AcpRequestYiMeta, AcpSessionParams};
use yi_types::acp_update::AcpTurn;
use yi_types::event::AgentEvent;
use yi_types::message::{AgentMessage, Usage};
use yi_types::record::LaneRecord;

use crate::update::PendingPrompt;

/// What this worker's client last said of each session on `session/new` or `session/resume`.
#[derive(Default)]
pub(crate) struct Opened {
    turns: HashMap<String, Arc<AtomicBool>>,
    system: HashMap<String, String>,
}

impl Opened {
    /// Invariant: refused before anything changes; a built session's prompt is fixed by its
    /// first request, so text named after it could never reach the model.
    pub(crate) fn note(
        &mut self,
        session_id: &str,
        asked: &AcpRequestYiMeta,
        built: Option<&AgentSession>,
    ) -> Result<(), String> {
        let text = (asked.system.as_deref()).filter(|text| !text.trim().is_empty());
        let host = built.and_then(AgentSession::extensions);
        if let Some(text) = text {
            if let Some(host) = &host
                && host.lock().is_ok_and(|host| host.frozen())
            {
                return Err("_meta.yi.system: this session's first request already fixed its system prompt in this worker".to_owned());
            }
            self.system.insert(session_id.to_owned(), text.to_owned());
            if let Some(host) = host
                && let Ok(mut host) = host.lock()
            {
                host.attach(Slot::new(Rank::User, "system"), text.to_owned());
            }
        }
        self.flag(session_id).store(asked.turns, Ordering::Relaxed);
        Ok(())
    }

    /// The opt-in a session's forwarder reads, shared so a later resume reaches a built session.
    pub(crate) fn flag(&mut self, session_id: &str) -> Arc<AtomicBool> {
        Arc::clone(self.turns.entry(session_id.to_owned()).or_default())
    }

    pub(crate) fn forget(&mut self, session_id: &str) {
        if let Some(flag) = self.turns.remove(session_id) {
            flag.store(false, Ordering::Relaxed);
        }
        self.system.remove(session_id);
    }

    pub(crate) fn apply(&self, session_id: &str, session: &AgentSession) {
        if let Some(text) = self.system.get(session_id)
            && let Some(host) = session.extensions()
            && let Ok(mut host) = host.lock()
        {
            host.attach(Slot::new(Rank::User, "system"), text.clone());
        }
    }
}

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

/// A schema's prompt runs alone: it joins no running run, and no later prompt joins its run.
pub(crate) fn submit(
    session: &AgentSession,
    prompt: AgentMessage,
    alone: bool,
) -> Result<Option<usize>, yi_runtime::SessionError> {
    if alone {
        session.submit_alone(prompt)
    } else {
        session.submit_message(prompt)
    }
}

/// What a run billed: the mutations from its first reported message through its last, past
/// `floor`, less settled rows, which name no run. The floor moves to the run's end.
pub(crate) fn run_usage(
    store: Option<&SharedSession>,
    floor: &mut LogMark,
    messages: &[AgentMessage],
) -> Usage {
    let Some(store) = store else {
        return Usage::zero();
    };
    let store = lock_session(store);
    let found = match (messages.first(), messages.last()) {
        (Some(first), Some(last)) => store.span(*floor, first, last),
        _ => None,
    };
    let span = found.unwrap_or((*floor, store.mark()));
    *floor = span.1;
    let settled = |record: &LaneRecord| matches!(record, LaneRecord::Usage { cause, .. } if cause == yi_runtime::spend::SETTLED_CAUSE);
    store.usage_between(span, settled)
}

#[derive(Default)]
pub(crate) struct Turn {
    close: RunClose,
    message_ids: Vec<String>,
    schema: Option<Arc<Schema>>,
}

impl Turn {
    pub(crate) fn observe(&mut self, event: &AgentEvent) {
        self.close.observe(event);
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

    pub(crate) fn record(self, usage: Usage) -> AcpTurn {
        let checked = (self.schema.as_deref())
            .map(|schema| yi_runtime::schema::answer(schema, &self.close.said));
        let mut line = self.close.final_line(false);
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
            extra: serde_json::Map::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use yi_runtime::faux::{faux_assistant_message, faux_text};
    use yi_runtime::session_store::{SessionMetadata, SessionStore, lock_session};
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

    /// Dies with a charge settled after an earlier run counted in a later one, or a reader that
    /// lags behind the session summing the next run's replies into this run's record.
    #[test]
    fn a_runs_usage_is_its_own_span_less_a_late_settled_charge()
    -> Result<(), Box<dyn std::error::Error>> {
        let metadata = SessionMetadata {
            id: "turn".to_owned(),
            created_at: 0,
            parent_session_id: None,
            name: None,
        };
        let store = Arc::new(Mutex::new(SessionStore::in_memory(metadata)));
        let mut floor = lock_session(&store).mark();
        let ask = |text: &str| AgentMessage::user_input(UserContent::Text(text.to_owned()), 0);
        let (one, two, three) = (ask("one"), ask("two"), ask("three"));
        let (first, second, third) = (reply("a1", 10), reply("a2", 20), reply("a3", 400));
        {
            let mut session = lock_session(&store);
            for message in [&one, &first, &two] {
                session.append_message("main", message.clone())?;
            }
            let id = session.next_id();
            session.append_record(LaneRecord::Usage {
                id,
                lane: "main".to_owned(),
                usage: tokens(5000),
                cause: yi_runtime::spend::SETTLED_CAUSE.to_owned(),
                run_id: None,
                entry_id: None,
                attempt: None,
                stop_reason: None,
                tool_call_id: None,
                details: None,
                seq: 0,
                timestamp: 0,
            })?;
            for message in [&second, &three, &third] {
                session.append_message("main", message.clone())?;
            }
        }
        let used = |floor: &mut _, run: &[AgentMessage]| {
            super::run_usage(Some(&store), floor, run).total_tokens
        };
        assert_eq!(used(&mut floor, &[one, first]), 10);
        assert_eq!(used(&mut floor, &[two, second]), 20);
        assert_eq!(used(&mut floor, &[three, third]), 400);
        assert_eq!(
            lock_session(&store).stats().total_tokens,
            5430,
            "stats keep it"
        );
        Ok(())
    }
}
