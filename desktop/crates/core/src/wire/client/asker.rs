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
    /// Who hears which notifications: the method, a number its params carry under a key, and
    /// where its params go.
    ears: Mutex<Vec<Ear>>,
}

type Ear = (u64, &'static str, &'static str, u64, SyncSender<Value>);

/// Notifications a source holds unread; one more is dropped, since the server sends the next
/// only when told the last was seen.
const HEARD: usize = 16;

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

    fn ears(&self) -> MutexGuard<'_, Vec<Ear>> {
        self.ears.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hands a notification's params to the source that hears it; false when none does, and
    /// the frame is the model's.
    pub(super) fn heard(&self, frame: &Value) -> bool {
        let Some(method) = frame.get("method").and_then(Value::as_str) else {
            return false;
        };
        if frame.get("id").is_some() {
            return false;
        }
        let params = frame.get("params");
        let ears = self.ears();
        let ear = ears.iter().find(|(_, heard, key, n, _)| {
            *heard == method && params.and_then(|p| p.get(*key)?.as_u64()) == Some(*n)
        });
        let Some((.., to)) = ear else {
            return false;
        };
        to.try_send(params.cloned().unwrap_or_default()).ok();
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

impl Asker {
    /// Queues one notification: no answer comes, so none is waited for.
    pub fn tell(&self, method: &str, params: Value) -> Result<(), Refusal> {
        let line = json!({"jsonrpc": "2.0", "method": method, "params": params});
        let request = Request {
            id: None,
            line: line.to_string(),
        };
        let sent = self.out.try_send(Out::Send(request));
        sent.map_err(|_| Refusal::Unsent)
    }

    /// The server's `method` notifications whose params carry `n` under `key`, from now until
    /// the [`Heard`] is dropped; they no longer reach the model.
    pub fn hear(&self, method: &'static str, key: &'static str, n: u64) -> Heard {
        let (to, notes) = sync_channel(HEARD);
        let ear = self.waiting.next.fetch_add(1, Ordering::Relaxed);
        self.waiting.ears().push((ear, method, key, n, to));
        Heard {
            ear,
            notes,
            waiting: Arc::clone(&self.waiting),
        }
    }
}

/// The notifications one source hears. Dropping it stops the hearing.
#[derive(Debug)]
pub struct Heard {
    ear: u64,
    pub notes: Receiver<Value>,
    waiting: Arc<Waiting>,
}

impl Drop for Heard {
    fn drop(&mut self) {
        self.waiting.ears().retain(|(ear, ..)| *ear != self.ear);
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
