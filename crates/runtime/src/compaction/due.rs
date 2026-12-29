use std::sync::atomic::Ordering;

use yi_context::{Tokens, should_compact_with};
use yi_types::message::AgentMessage;
use yi_types::model::Model;

use super::{Compactor, MAX_FAILURES, MAX_REFILL_GAPS, MAX_REFILL_RUNS, left};

/// When a compaction is judged: at a request of unfinished work, or right after an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Moment {
    Working,
    /// Invariant: it never counts as a refill, whose breaker reads work that keeps filling the
    /// window; ordinary answers past the limit would pause auto-compaction.
    Answered,
}

impl Compactor {
    /// The reason when `tokens` is under what a compaction keeps and was raised to it.
    pub fn set_ceiling(&self, tokens: Option<u64>, model: &Model) -> Option<String> {
        let tokens = tokens.unwrap_or(0);
        let floor = self.settings.floor(self.settings.reserve_for(model)).0;
        let at = if tokens == 0 { 0 } else { tokens.max(floor) };
        self.ceiling.store(at, Ordering::Relaxed);
        (at > tokens && tokens > 0).then(|| {
            format!("compaction.at {tokens} is under the {floor} tokens a compaction keeps; using {floor}")
        })
    }

    pub(super) fn refilling(&self) -> bool {
        self.refills.lock().is_ok_and(|gaps| {
            gaps.len() >= MAX_REFILL_GAPS && gaps.iter().all(|gap| *gap <= MAX_REFILL_RUNS)
        })
    }

    pub(super) fn wanted(&self, messages: &[AgentMessage], model: &Model) -> bool {
        self.settings.enabled && self.due(messages, model)
    }

    fn due(&self, messages: &[AgentMessage], model: &Model) -> bool {
        if self.pending.load(Ordering::Relaxed) {
            return true;
        }
        self.past(messages, model, Moment::Working)
            || (!self.held_back()
                && should_compact_with(self.sent(messages), model, &self.settings))
    }

    /// Auto-compaction stopped itself, and only `/compact` starts it again.
    fn held_back(&self) -> bool {
        self.unsaved.load(Ordering::Relaxed)
            || self.failures.load(Ordering::Relaxed) >= MAX_FAILURES
            || self.refilling()
    }

    /// Whether the request grew past the limit of `moment` since the last compaction.
    fn past(&self, messages: &[AgentMessage], model: &Model, moment: Moment) -> bool {
        if self.held_back() {
            return false;
        }
        let reserve = self.settings.reserve_for(model);
        let usable = model.usable_context_window();
        let base_window = if model.codex_meta().is_some() {
            usable.min(model.auto_compact_token_limit())
        } else {
            usable
        };
        let window = Tokens(base_window);
        let working = self.settings.working_limit(window, reserve);
        let limit = match moment {
            Moment::Working => working,
            Moment::Answered => working.min(self.settings.answered_limit(window, reserve)),
        };
        let ceiling = Tokens(self.ceiling.load(Ordering::Relaxed));
        let limit = [limit, ceiling].into_iter().filter(|at| at.0 > 0).min();
        let settled = self.settled.load(Ordering::Relaxed);
        let grown =
            settled == 0 || left(messages) > settled.saturating_add(self.settings.reserve_tokens.0);
        grown && limit.is_some_and(|limit| self.sent(messages) > limit)
    }

    /// Whether the answer just given is followed by a compaction, for a caller whose work is done.
    pub fn answer_due(&self, messages: &[AgentMessage], model: &Model) -> bool {
        self.settings.enabled && self.past(messages, model, Moment::Answered)
    }
}
