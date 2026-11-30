//! A run's end record and a prompt's schema (#2460).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;
use yi_runtime::AgentSession;
use yi_runtime::run_close::{RunClose, schema_failed};
use yi_runtime::schema::Schema;
use yi_runtime::session_store::{SharedSession, lock_session};
use yi_types::acp_method::{AcpRequestYiMeta, AcpSessionParams};
use yi_types::acp_update::AcpTurn;
use yi_types::event::AgentEvent;
use yi_types::message::{AgentMessage, Usage};
use yi_types::record::LaneRecord;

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

/// What a run billed: every charge after the previous run's last message through this run's
/// last, less a settled row naming no run, which lands after its run and is in `_yi/stats` only.
pub(crate) fn run_usage(store: Option<&SharedSession>, messages: &[AgentMessage]) -> Usage {
    let Some(store) = store else {
        return Usage::zero();
    };
    let store = lock_session(store);
    let span = store.run_span(messages.first(), messages.last());
    let late = |record: &LaneRecord| matches!(record, LaneRecord::Usage { cause, run_id: None, .. } if cause == yi_runtime::spend::SETTLED_CAUSE);
    store.usage_between(span, late)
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

    /// Dies with a side call between two runs (a title, a compaction) in no record, a charge
    /// settled after an earlier run counted in a later one, or a reader that lags behind the
    /// session summing the next run's replies into this run's record: the records and the
    /// settled rows no longer add up to the session's statistics.
    #[test]
    fn the_records_and_the_settled_rows_add_up_to_the_sessions_stats()
    -> Result<(), Box<dyn std::error::Error>> {
        let metadata = SessionMetadata {
            id: "turn".to_owned(),
            created_at: 0,
            parent_session_id: None,
            name: None,
        };
        let store = Arc::new(Mutex::new(SessionStore::in_memory(metadata)));
        let ask = |text: &str| AgentMessage::user_input(UserContent::Text(text.to_owned()), 0);
        let (one, two, three) = (ask("one"), ask("two"), ask("three"));
        let (first, second, third) = (reply("a1", 10), reply("a2", 20), reply("a3", 400));
        {
            let mut session = lock_session(&store);
            for message in [&one, &first] {
                session.append_message("main", message.clone())?;
            }
            let id = session.next_id();
            session.append_record(charge(id, 777, "side:title"))?;
            session.append_message("main", two.clone())?;
            let id = session.next_id();
            let settled = yi_runtime::spend::SETTLED_CAUSE;
            session.append_record(charge(id, 5000, settled))?;
            for message in [&second, &three, &third] {
                session.append_message("main", message.clone())?;
            }
        }
        let used = |run: &[AgentMessage]| super::run_usage(Some(&store), run).total_tokens;
        let records = [
            used(&[one, first]),
            used(&[two, second]),
            used(&[three, third]),
        ];
        assert_eq!(records, [10, 797, 400], "a side row is the next run's");
        let stats = lock_session(&store).stats().total_tokens;
        assert_eq!(
            records.iter().sum::<i64>() + 5000,
            stats,
            "records + settled = stats"
        );
        Ok(())
    }
}
