//! A run's end record, the per-session system text and a prompt's schema (#2460).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Map, Value};
use yi_runtime::AgentSession;
use yi_runtime::ext::{Rank, Slot};
use yi_runtime::run_close::{RunClose, schema_failed};
use yi_runtime::schema::Schema;
use yi_runtime::session_store::{LogMark, SharedSession, lock_session};
use yi_types::acp_method::{AcpRequestYiMeta, AcpSessionParams};
use yi_types::acp_update::AcpTurn;
use yi_types::event::AgentEvent;
use yi_types::message::Usage;

use crate::update::PendingPrompt;

/// What a client asked for when it opened or resumed a session, applied on each build of it.
#[derive(Default)]
pub(crate) struct Opened {
    turns: HashSet<String>,
    system: HashMap<String, String>,
}

impl Opened {
    pub(crate) fn note(&mut self, session_id: &str, asked: &AcpRequestYiMeta) {
        if asked.turns {
            self.turns.insert(session_id.to_owned());
        }
        if let Some(text) = &asked.system {
            self.system.insert(session_id.to_owned(), text.clone());
        }
    }

    pub(crate) fn turns(&self, session_id: &str) -> bool {
        self.turns.contains(session_id)
    }

    pub(crate) fn apply(&self, session_id: &str, session: &AgentSession) {
        if let Some(text) = self.system.get(session_id) {
            attach(session, Slot::new(Rank::User, "system"), text.clone());
        }
    }
}

fn attach(session: &AgentSession, slot: Slot, text: String) {
    if let Some(host) = session.extensions()
        && let Ok(mut host) = host.lock()
    {
        host.attach(slot, text);
    }
}

/// A prompt's `_meta.yi.schema`, its instruction attached as `--schema` attaches its own.
pub(crate) fn prompt_schema(
    session: &AgentSession,
    params: &Value,
) -> Result<Option<Arc<Schema>>, String> {
    let asked: AcpSessionParams = crate::method::parse(params);
    let Some(value) = asked.meta.yi.schema else {
        return Ok(None);
    };
    let schema = Schema::from_value(value)?;
    attach(
        session,
        Slot::new(Rank::Schema, "schema"),
        schema.instruction(),
    );
    Ok(Some(Arc::new(schema)))
}

/// Where a run's usage starts counting, taken only for a client that will read the record.
pub(crate) fn mark(session: &AgentSession, wanted: bool) -> Option<LogMark> {
    let store = session.store().filter(|_| wanted)?;
    Some(lock_session(&store).mark())
}

#[derive(Default)]
pub(crate) struct Turn {
    mark: Option<LogMark>,
    close: RunClose,
    message_id: Option<String>,
    schema: Option<Arc<Schema>>,
}

impl Turn {
    pub(crate) fn observe(&mut self, event: &AgentEvent, store: Option<&SharedSession>) {
        if matches!(event, AgentEvent::AgentStart) && self.mark.is_none() {
            self.mark = store.map(|store| lock_session(store).mark());
        }
        self.close.observe(event);
    }

    /// A run's first prompt marks where its usage starts: the forwarder sees `agent_start` only
    /// once it has caught up, by when a fast run has already billed.
    pub(crate) fn took(&mut self, prompt: &PendingPrompt) {
        if self.message_id.is_none() && prompt.mark.is_some() {
            self.mark = prompt.mark;
        }
        self.message_id = Some(prompt.message_id.clone());
        if prompt.schema.is_some() {
            self.schema.clone_from(&prompt.schema);
        }
    }

    pub(crate) fn wanted(&self, turns: bool) -> bool {
        turns || self.schema.is_some()
    }

    /// Invariant: called once the run's settled charges have drained, as `yi ask` sums its own.
    pub(crate) fn record(&mut self, store: Option<&SharedSession>) -> Map<String, Value> {
        let turn = std::mem::take(self);
        let checked = (turn.schema.as_deref())
            .map(|schema| yi_runtime::schema::answer(schema, &turn.close.said));
        let mut line = turn.close.final_line(false);
        if matches!(checked, Some(Err(_))) {
            line = schema_failed(line);
        }
        let usage = match (turn.mark, store) {
            (Some(mark), Some(store)) => lock_session(store).usage_since(mark),
            _ => Usage::zero(),
        };
        let (answer, answer_error) = match checked {
            Some(Ok(value)) => (Some(value), None),
            Some(Err(error)) => (None, Some(error)),
            None => (None, None),
        };
        let record = AcpTurn {
            message_id: turn.message_id,
            end: turn.close.how(),
            kind: line.kind,
            class: line.class,
            message: line.message,
            usage,
            answer,
            answer_error,
            extra: Map::new(),
        };
        let record = serde_json::to_value(record).unwrap_or(Value::Null);
        let yi = Map::from_iter([("turn".to_owned(), record)]);
        Map::from_iter([("yi".to_owned(), Value::Object(yi))])
    }
}
