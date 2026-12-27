//! The prompts a session already sent, kept beside the box so the recall keys reach past this
//! process and a new session starts empty.

use crate::composer::Composer;

impl Composer {
    /// A prompt the session already sent: a resumed session recalls its own turns, not none.
    pub fn seed_history(&mut self, text: &str) {
        if !text.trim().is_empty() {
            self.history.push(text.to_owned());
        }
    }

    /// A branch that is no longer the one shown, so its prompts are no longer the ones to recall.
    pub fn clear_history(&mut self) {
        self.history.clear();
        self.history_index = None;
        self.draft = None;
    }
}
