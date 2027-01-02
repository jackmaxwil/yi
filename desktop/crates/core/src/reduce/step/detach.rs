//! Letting go of a thread nobody shows: the server is told, and the copy kept here is freed.

use crate::ids::{Millis, ThreadId};
use crate::reduce::state::{Asked, Link, Wire};
use crate::reduce::threads::Thread;
use crate::wire::replay::Sync;
use crate::wire::request::{DETACH, Request, of_thread};

/// How long no view shows an idle thread before it is let go: as long as an idle kernel keeps.
pub const LEFT: Millis = Millis(600_000);

impl Wire {
    /// Detaches from each thread no view showed for [`LEFT`] that does no work. Running, it stays
    /// attached: its end is what the bell tells of.
    pub(crate) fn let_go(&mut self, at: Millis, out: &mut Vec<Request>) {
        if self.undetached || !matches!(self.link, Link::Up { .. }) {
            return;
        }
        let threads = self.threads.values();
        let over = threads.filter(|thread| self.rests(thread, at));
        let over: Vec<ThreadId> = over.map(|thread| thread.id.clone()).collect();
        for id in over {
            self.call(DETACH, of_thread(&id), at, out);
        }
    }

    fn rests(&self, thread: &Thread, at: Millis) -> bool {
        let id = &thread.id;
        let since = thread.left.max(thread.last_activity);
        let asked = |asked: &Asked| matches!(asked, Asked::Detach(of) if of == id);
        thread.views == 0
            && matches!(thread.sync, Sync::Live(_) | Sync::Broken)
            && at.0.saturating_sub(since.0) >= LEFT.0
            && !self.works(thread, at)
            && !self.pending.values().any(|pending| asked(&pending.asked))
    }

    /// Whether `thread` or something of it still goes on, or waits on the person.
    pub fn works(&self, thread: &Thread, at: Millis) -> bool {
        let id = &thread.id;
        self.busy(id)
            || self.waits_unsent(id)
            || self.asks.iter().any(|ask| &ask.thread == id)
            || self.handoffs.iter().any(|handoff| &handoff.thread == id)
            || self.drafts.owed().any(|(file, _)| &file.thread == id)
            || self
                .debugs
                .get(id)
                .is_some_and(|held| held.view.state.status.live())
            || !thread.transcript.jobs(at).is_empty()
    }

    /// Whether nothing here needs the connection but a view: no thread works or waits.
    pub fn unused(&self, at: Millis) -> bool {
        let mut pending = self.pending.values();
        pending.all(|pending| matches!(pending.asked, Asked::Threads(_)))
            && !self.threads.values().any(|thread| self.works(thread, at))
    }

    /// The server let the thread go. One shown again meanwhile is asked for again.
    pub(crate) fn detached(&mut self, id: &ThreadId, at: Millis, out: &mut Vec<Request>) {
        let Some(thread) = self.threads.get_mut(id) else {
            return;
        };
        thread.sync = Sync::Apart;
        if thread.views > 0 {
            self.resume(id, at, out);
        } else if thread.unseen() == 0 && self.far.is_none() {
            // A far copy is what the phone reads with no link; one unseen gives the bell its words.
            thread.free();
        }
    }

    /// The system asked for memory: frees every thread no view shows that does no work, a far
    /// host's too. Each comes whole again when it is next opened.
    pub fn slim(&mut self, at: Millis) {
        let threads = self.threads.values();
        let over = threads.filter(|t| t.views == 0 && !self.works(t, at));
        let over: Vec<ThreadId> = over.map(|thread| thread.id.clone()).collect();
        for id in over {
            if let Some(thread) = self.threads.get_mut(&id) {
                // Broken, not apart: the server still follows it, until it is let go.
                if thread.sync.live() {
                    thread.sync = Sync::Broken;
                }
                thread.free();
            }
        }
    }
}

impl Thread {
    /// Drops what a resume from the start sends again.
    fn free(&mut self) {
        self.transcript = Default::default();
        self.entries = Default::default();
        self.agents = Vec::new();
        self.cursor = 0;
    }
}
