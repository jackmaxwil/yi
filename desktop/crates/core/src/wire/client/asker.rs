//! Calls a source makes on the client's connection, each answer handed back to the one call
//! that waits on it and never to the model, which has no record of the call.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use serde_json::{Value, json};

use super::Out;
use crate::wire::frame::Refusal;
use crate::wire::request::{Request, RequestId};

/// What a source's call gets back: the result, or why none came.
pub type Answer = Result<Value, Refusal>;

/// The calls sources are waiting on, by the id each was sent with. Shared by the sources that
/// send, the writer that may fail to, and the reader that hears the answers.
#[derive(Debug, Default)]
pub(super) struct Waiting {
    next: AtomicU64,
    slots: Mutex<HashMap<RequestId, SyncSender<Answer>>>,
}

impl Waiting {
    /// Invariant: a slot is one entry of a map, so a holder that panicked left no half-made state.
    fn slots(&self) -> MutexGuard<'_, HashMap<RequestId, SyncSender<Answer>>> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn waits(&self, id: &RequestId) -> bool {
        self.slots().contains_key(id)
    }

    /// Hands `answer` to the call sent as `id`; false when no call waits on it.
    pub(super) fn answer(&self, id: &RequestId, answer: Answer) -> bool {
        let Some(slot) = self.slots().remove(id) else {
            return false;
        };
        // Each slot holds one answer, so this never blocks the reader; a call that gave up is gone.
        slot.try_send(answer).ok();
        true
    }

    /// The connection is gone: no call sent on it will be answered.
    pub(super) fn lose_all(&self) {
        let slots: Vec<_> = self.slots().drain().map(|(_, slot)| slot).collect();
        for slot in slots {
            slot.try_send(Err(Refusal::Lost)).ok();
        }
    }
}

/// A source's way to call the server over the app's own connection. Cloned freely.
#[derive(Debug, Clone)]
pub struct Asker {
    pub(super) out: SyncSender<Out>,
    pub(super) waiting: Arc<Waiting>,
}

impl Asker {
    /// Queues one call without waiting. Its id is text, apart from the model's numbers.
    pub fn send(&self, method: &str, params: Value) -> Result<Pending, Refusal> {
        let n = self.waiting.next.fetch_add(1, Ordering::Relaxed);
        let named = Value::from(format!("source-{n}"));
        let id = RequestId::of(&named);
        let (slot, answer) = sync_channel(1);
        self.waiting.slots().insert(id.clone(), slot);
        let line = json!({"jsonrpc": "2.0", "id": named, "method": method, "params": params});
        let request = Request {
            id: Some(id.clone()),
            line: line.to_string(),
        };
        // Built before the send, so a refused send drops it and frees its slot.
        let pending = Pending {
            id,
            answer,
            waiting: Arc::clone(&self.waiting),
        };
        match self.out.try_send(Out::Send(request)) {
            Ok(()) => Ok(pending),
            Err(_) => Err(Refusal::Unsent),
        }
    }
}

/// One call sent and not yet answered. Dropping it gives the call up: a late answer falls to the
/// model, which has no record of the call and ignores it.
#[derive(Debug)]
pub struct Pending {
    id: RequestId,
    answer: Receiver<Answer>,
    waiting: Arc<Waiting>,
}

impl Pending {
    /// The answer, or [`Refusal::TimedOut`] once `until` passes.
    pub fn wait(self, until: Instant) -> Answer {
        let left = until.saturating_duration_since(Instant::now());
        match self.answer.recv_timeout(left) {
            Ok(answer) => answer,
            Err(RecvTimeoutError::Timeout) => Err(Refusal::TimedOut),
            Err(RecvTimeoutError::Disconnected) => Err(Refusal::Lost),
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.waiting.slots().remove(&self.id);
    }
}
