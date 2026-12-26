//! A next prompt the composer offers, greyed out, when a turn ends and the person pauses.

use std::time::{Duration, Instant};

use tokio::sync::mpsc::UnboundedSender;

use crate::app::{App, Command};
use crate::keymap::{KeyCodeValue, SingleKey};

pub(crate) const IDLE: Duration = Duration::from_secs(2);
pub(crate) const GRACE: Duration = Duration::from_millis(300);

pub(crate) fn next_ask(asked: &mut u64) -> u64 {
    *asked = asked.saturating_add(1);
    *asked
}

#[derive(Debug, Default)]
enum State {
    #[default]
    Quiet,
    Armed(Instant),
    Asking(u64),
    Showing {
        text: String,
        since: Instant,
    },
}

/// Invariant: a suggestion is only ever drawn in an empty composer and leaves on the first key
/// that is not its own, so what Enter sends is always the line the person saw.
#[derive(Debug, Default)]
pub(crate) struct Suggest {
    on: bool,
    state: State,
    asked: u64,
    complained: bool,
}

impl Suggest {
    pub(crate) fn enable(&mut self) {
        self.on = true;
    }

    pub(crate) fn arm(&mut self, now: Instant) {
        if self.on {
            self.state = State::Armed(now.checked_add(IDLE).unwrap_or(now));
        }
    }

    pub(crate) fn cancel(&mut self) {
        self.state = State::Quiet;
    }

    fn touch(&mut self, now: Instant) {
        match self.state {
            State::Armed(_) => self.arm(now),
            State::Asking(_) => self.cancel(),
            State::Quiet | State::Showing { .. } => {}
        }
    }

    pub(crate) fn shown(&self) -> Option<&str> {
        match &self.state {
            State::Showing { text, .. } => Some(text),
            State::Quiet | State::Armed(_) | State::Asking(_) => None,
        }
    }

    pub(crate) fn wake(&self, now: Instant) -> Duration {
        match self.state {
            State::Armed(due) => due.saturating_duration_since(now),
            State::Quiet | State::Asking(_) | State::Showing { .. } => Duration::MAX,
        }
    }

    fn due(&self, now: Instant) -> bool {
        matches!(self.state, State::Armed(due) if now >= due)
    }

    fn begin(&mut self) -> u64 {
        let ask = next_ask(&mut self.asked);
        self.state = State::Asking(ask);
        ask
    }

    /// The one notice a failing suggester earns per session, so a misconfigured role is seen
    /// without a line after every turn.
    fn answer(
        &mut self,
        ask: u64,
        outcome: Result<Option<String>, String>,
        now: Instant,
    ) -> Option<String> {
        if !matches!(self.state, State::Asking(at) if at == ask) {
            return None;
        }
        self.cancel();
        match outcome {
            Ok(Some(text)) => {
                self.state = State::Showing { text, since: now };
                None
            }
            Ok(None) => None,
            Err(reason) => (!std::mem::replace(&mut self.complained, true))
                .then(|| format!("no next-prompt suggestion: {reason}")),
        }
    }
}

impl App {
    pub fn suggest_wake(&self) -> Duration {
        self.composer.suggest.wake(self.clock.now())
    }

    pub fn poll_suggest(&mut self, cmd_tx: &UnboundedSender<Command>) {
        let now = self.clock.now();
        if !self.composer.suggest.due(now) {
            return;
        }
        if !self.composer.textarea.is_empty() || self.composer.has_attachments() {
            return self.composer.suggest.cancel();
        }
        if self.occupied() {
            return self.composer.suggest.arm(now);
        }
        let ask = self.composer.suggest.begin();
        let _ = cmd_tx.send(Command::Suggest { ask });
    }

    /// Whether a turn, a popup, another view or a search has the screen or the keys.
    pub(crate) fn occupied(&self) -> bool {
        self.running
            || self.awaiting_turn()
            || self.bottom.is_some()
            || self.tree.is_some()
            || self.plan_tree.is_some()
            || self.focused.is_some()
            || self.reply_bound.is_some()
            || self.composer.search_active()
    }

    pub(crate) fn suggested(&mut self, ask: u64, outcome: Result<Option<String>, String>) {
        if !self.composer.textarea.is_empty() {
            return self.composer.suggest.cancel();
        }
        let now = self.clock.now();
        if let Some(notice) = self.composer.suggest.answer(ask, outcome, now) {
            self.notice(notice);
        }
    }

    /// Takes the four keys that answer a showing line; any other dismisses it and passes on.
    /// Enter inside [`GRACE`] of the line appearing is swallowed, so a late press sends nothing unread.
    pub(crate) fn suggest_key(
        &mut self,
        key: &SingleKey,
        cmd_tx: &UnboundedSender<Command>,
    ) -> bool {
        let now = self.clock.now();
        let (text, since) = match &self.composer.suggest.state {
            State::Showing { text, since } => (text.clone(), *since),
            State::Quiet | State::Armed(_) | State::Asking(_) => {
                self.composer.suggest.touch(now);
                return false;
            }
        };
        let bare = !key.ctrl && !key.alt && !key.shift;
        match key.code {
            KeyCodeValue::Enter if bare => {
                if now.saturating_duration_since(since) >= GRACE {
                    self.composer.suggest.cancel();
                    self.composer.set_text(&text);
                    if let Some((line, images)) = self.composer.take_message() {
                        crate::input::submit_line(self, cmd_tx, line, images);
                    }
                }
                true
            }
            KeyCodeValue::Space if bare => {
                self.composer.suggest.cancel();
                self.composer
                    .set_text(&format!("{} ", text.trim_end_matches('.')));
                true
            }
            KeyCodeValue::Backspace | KeyCodeValue::Esc if bare => {
                self.composer.suggest.cancel();
                true
            }
            _ => {
                self.composer.suggest.cancel();
                false
            }
        }
    }
}
