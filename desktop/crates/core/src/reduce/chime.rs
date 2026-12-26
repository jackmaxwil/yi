//! The finished-turn chime: which run's end answers words sent from this app.

use yi_types::event::{AgentEvent, RunEnd};

use crate::ids::ThreadId;
use crate::reduce::state::Wire;
use crate::reduce::turns::words_of;
use crate::settings::yi;

/// Yi's own setting for it, which the terminal reads too.
const SOUND: &str = "console.sound";

/// Words sent from here whose run has not ended.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Typed {
    thread: ThreadId,
    text: String,
    /// One run has ended without them.
    missed: bool,
}

impl Wire {
    fn sound(&self) -> bool {
        yi::on(&self.settings, SOUND)
    }

    /// Whether a run's end will chime: words sent from here are not answered yet, with sound on.
    pub fn chimes(&self) -> bool {
        !self.typed.is_empty() && self.sound()
    }

    pub(crate) fn typed(&mut self, thread: &ThreadId, text: &str) {
        self.typed.push(Typed {
            thread: thread.clone(),
            text: text.to_owned(),
            missed: false,
        });
    }

    pub(crate) fn untyped(&mut self, thread: &ThreadId, text: &str) {
        let mut typed = self.typed.iter();
        if let Some(at) = typed.rposition(|one| one.thread == *thread && one.text == text) {
            self.typed.remove(at);
        }
    }

    /// Invariant: words outlive one run that did not carry them, since a steer the ending run
    /// never read opens the next; a run that was stopped ends their wait without a chime.
    pub(crate) fn rung(&mut self, ended: &ThreadId, event: &AgentEvent) {
        let AgentEvent::AgentEnd {
            messages, reason, ..
        } = event
        else {
            return;
        };
        let mut answered = false;
        self.typed.retain_mut(|one| {
            if one.thread != *ended {
                return true;
            }
            // The server stores a prompt's blocks as one text, so it begins with the words typed.
            let carried = messages
                .iter()
                .any(|message| words_of(message).is_some_and(|said| said.starts_with(&one.text)));
            answered |= carried;
            !carried && !std::mem::replace(&mut one.missed, true)
        });
        if answered && *reason != Some(RunEnd::Aborted) && self.sound() {
            self.finished.push(ended.clone());
        }
    }
}
