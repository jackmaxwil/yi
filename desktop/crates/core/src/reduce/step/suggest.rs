//! The next prompt Yi offers once a turn ends (`_yi/suggest`): asked for after the pause the
//! terminal waits, and kept for the composer to grey in its empty box.

use serde_json::Value;

use crate::ids::{Millis, ThreadId};
use crate::reduce::state::{Link, Wire};
use crate::reduce::threads::{Run, Thread};
use crate::wire::frame::Refusal;
use crate::wire::request::{self, Request};

/// How long a finished turn waits, with nobody typing, before a next prompt is asked for: the
/// terminal's pause. Checked on the wire's poll, so it is asked within one poll of it.
pub const IDLE: Millis = Millis(2_000);

/// Where asking a thread for its next prompt stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Suggestion {
    #[default]
    Quiet,
    /// A turn ended; asked at this time unless someone acts first.
    Armed(Millis),
    Asking,
    /// Invariant: drawn only in an empty composer and gone at the first key that is not its
    /// own, so what Return sends is the line the person saw.
    Showing(String),
}

/// The words the terminal says once a session when no suggestion can be made.
const NO_SUGGESTION: &str = "no next-prompt suggestion";

/// Whether the server said a new or resumed thread has a suggester model.
pub(crate) fn meta(thread: &mut Thread, result: &Value) {
    let suggester = result
        .pointer("/_meta/yi/suggester")
        .and_then(Value::as_bool);
    thread.suggester = suggester.unwrap_or(false);
}

impl Thread {
    /// Says once a thread why no suggestion came, as the terminal says it once a session.
    fn no_suggestion(&mut self, at: Millis, why: &str) {
        self.suggestion = Suggestion::Quiet;
        if !self
            .notes
            .iter()
            .any(|note| note.text.starts_with(NO_SUGGESTION))
        {
            self.note(at, format!("{NO_SUGGESTION}: {why}"));
        }
    }
}

impl Wire {
    /// A live turn just ended: a thread with a suggester waits [`IDLE`] for its next prompt.
    pub(crate) fn arm(&mut self, id: &ThreadId, was: &Run, at: Millis) {
        let busy = matches!(was, Run::Running | Run::NeedsYou);
        let Some(thread) = self.threads.get_mut(id) else {
            return;
        };
        if busy && thread.suggester && thread.sync.live() {
            thread.suggestion = Suggestion::Armed(Millis(at.0.saturating_add(IDLE.0)));
        }
    }

    /// Asks each thread whose pause is over for its next prompt; one that runs again waits on.
    pub(crate) fn suggest_due(&mut self, at: Millis, out: &mut Vec<Request>) {
        if !matches!(self.link, Link::Up { .. }) {
            return;
        }
        let due =
            |thread: &&Thread| matches!(thread.suggestion, Suggestion::Armed(when) if when <= at);
        let due: Vec<ThreadId> = self
            .threads
            .values()
            .filter(due)
            .map(|t| t.id.clone())
            .collect();
        for id in due {
            let asks = self.waiting().any(|ask| ask.thread == id);
            let busy = self.busy(&id) || asks;
            let Some(thread) = self.threads.get_mut(&id) else {
                continue;
            };
            thread.suggestion = match (busy, thread.views > 0) {
                (true, _) => Suggestion::Armed(Millis(at.0.saturating_add(IDLE.0))),
                (false, false) => Suggestion::Quiet,
                (false, true) => Suggestion::Asking,
            };
            if thread.suggestion == Suggestion::Asking {
                self.call(request::SUGGEST, request::of_thread(&id), at, out);
            }
        }
    }

    /// `_yi/suggest`'s answer: a text to show, null for nothing plain, or the reason none ran.
    pub(crate) fn suggested(&mut self, id: &ThreadId, result: &Value, at: Millis) {
        let thread = self.thread(id);
        if thread.suggestion != Suggestion::Asking {
            return;
        }
        let text = result.get("text").and_then(Value::as_str);
        let reason = result.get("reason").and_then(Value::as_str);
        match (text.map(str::trim).filter(|t| !t.is_empty()), reason) {
            (Some(text), _) => thread.suggestion = Suggestion::Showing(text.to_owned()),
            (None, Some(reason)) => thread.no_suggestion(at, reason),
            (None, None) => thread.suggestion = Suggestion::Quiet,
        }
    }

    pub(crate) fn unsuggested(&mut self, id: &ThreadId, why: &Refusal, at: Millis) {
        let thread = self.thread(id);
        if thread.suggestion == Suggestion::Asking {
            thread.no_suggestion(at, &why.to_string());
        }
    }
}
