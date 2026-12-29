use yi_types::config::CompactionConfig;
use yi_types::model::Model;

use crate::account::Tokens;

/// Where the surface says the request cannot go out uncompacted at all.
pub const BLOCK_BELOW: Tokens = Tokens(3_000);

/// The gap the summary request itself needs, on top of the model's own output ceiling.
pub const THRESHOLD_BELOW: Tokens = Tokens(13_000);

/// The part of the window, in percent, past which a finished answer is followed by a compaction.
const ANSWERED_PERCENT: u64 = 45;

/// The part of the window, in percent, that unfinished work may fill before it is compacted.
const WORKING_PERCENT: u64 = 80;

/// Where the surface warns that a compaction is close.
pub const WARN_BELOW: Tokens = Tokens(20_000);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    pub reserve_tokens: Tokens,
    pub keep_recent_tokens: Tokens,
    pub threshold_below: Tokens,
    pub warn_below: Tokens,
    pub block_below: Tokens,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            reserve_tokens: Tokens(16_384),
            keep_recent_tokens: Tokens(20_000),
            threshold_below: THRESHOLD_BELOW,
            warn_below: WARN_BELOW,
            block_below: BLOCK_BELOW,
        }
    }
}

impl Settings {
    /// The window kept clear for the summary request: the model's own output ceiling plus the
    /// gap the summary needs; never below `reserve_tokens`.
    pub fn reserve_for(&self, model: &Model) -> Tokens {
        let headroom = Tokens(crate::charge::output_cap(model));
        self.reserve_tokens
            .max(headroom.saturating_add(self.threshold_below))
    }

    /// Where unfinished work compacts: [`WORKING_PERCENT`] of `window`, or where the reserve
    /// starts when that is sooner.
    pub fn working_limit(&self, window: Tokens, reserve: Tokens) -> Tokens {
        percent(window, WORKING_PERCENT).min(window.saturating_sub(reserve))
    }

    /// Where a finished answer compacts: [`ANSWERED_PERCENT`] of `window`, but never under what
    /// a compaction leaves, which would only compact again.
    pub fn answered_limit(&self, window: Tokens, reserve: Tokens) -> Tokens {
        percent(window, ANSWERED_PERCENT).max(self.floor(reserve))
    }

    /// Invariant: a compaction keeps `keep_recent_tokens` plus the prefix and summary, which a
    /// second reserve covers; a limit under that would compact again on every request.
    pub fn floor(&self, reserve: Tokens) -> Tokens {
        (self.keep_recent_tokens).saturating_add(Tokens(reserve.0.saturating_mul(2)))
    }

    /// The policy a config asks for: a key absent keeps its default, so a config naming none
    /// compacts exactly as it did before the keys existed.
    pub fn from_config(config: &CompactionConfig) -> Self {
        let base = Self::default();
        Self {
            reserve_tokens: Tokens(config.reserve.unwrap_or(base.reserve_tokens.0)),
            ..base
        }
    }
}

fn percent(window: Tokens, part: u64) -> Tokens {
    Tokens(window.0.saturating_mul(part) / 100)
}

/// How close a request is to the wall: the surface's warning, the trigger, and the point past
/// which the request cannot go out uncompacted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextUsage {
    Ok,
    Warn,
    Compact,
    Blocked,
}

/// Whether the request leaves less than the model's own reserve, which keeps its output ceiling
/// clear.
pub fn should_compact_with(context_tokens: Tokens, model: &Model, settings: &Settings) -> bool {
    let window = Tokens(model.usable_context_window());
    settings.enabled
        && window.0 > 0
        && context_tokens > window.saturating_sub(settings.reserve_for(model))
}

pub fn usage_level(sent: Tokens, model: &Model, settings: &Settings) -> ContextUsage {
    let window = Tokens(model.usable_context_window());
    if !settings.enabled || window.0 == 0 {
        return ContextUsage::Ok;
    }
    if sent.saturating_add(settings.block_below) > window {
        return ContextUsage::Blocked;
    }
    let threshold = settings.working_limit(window, settings.reserve_for(model));
    if sent > threshold {
        return ContextUsage::Compact;
    }
    if sent.saturating_add(settings.warn_below) > threshold {
        return ContextUsage::Warn;
    }
    ContextUsage::Ok
}

impl ContextUsage {
    /// The wire name the status frame carries.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Compact => "compact",
            Self::Blocked => "blocked",
        }
    }
}
