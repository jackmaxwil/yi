//! The board's accessors: the session's own seam, kept out of the session file's ceiling.

use std::sync::Arc;

use super::{AgentSession, fill};

impl AgentSession {
    /// The session's board: what it left running outside its turn. Interned by the session file,
    /// so the model's tool and both surfaces read one board.
    pub fn tasks(&self) -> Arc<crate::task::TaskStore> {
        if let Some(store) = self.shared.tasks.lock().ok().and_then(|slot| slot.clone()) {
            return store;
        }
        let store = match self.store() {
            Some(session) => crate::task::TaskStore::interned(&session),
            None => crate::task::TaskStore::new(self.store_handle()),
        };
        fill(&self.shared.tasks, Arc::clone(&store));
        store
    }

    /// The handle a tool registers running work through.
    pub fn task_sink(&self) -> Option<yi_tools::task::TaskSink> {
        Some(crate::task::register::sink(&self.tasks()))
    }

    /// Invariant: the board follows the file the session is attached to; a `/new` swaps the file
    /// under a live store, and the old session's rows must not survive it.
    pub(crate) fn attach_tasks(&self) {
        if let Some(session) = self.store() {
            let tasks = crate::task::TaskStore::interned(&session);
            tasks.rehydrate();
            fill(&self.shared.tasks, tasks);
        }
    }
}
