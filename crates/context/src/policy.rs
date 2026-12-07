use yi_types::config::CompactionConfig;
use yi_types::model::Model;

use crate::account::Tokens;

/// The output headroom a model's own ceiling is capped at before it is kept clear of the window:
/// a request that leaves a 20,000-token answer no room is already past the provider's wall.
pub const MAX_OUTPUT_HEADROOM: u64 = 20_000;

/// Where the surface says the request cannot go out uncompacted at all.
pub const BLOCK_BELOW: Tokens = Tokens(3_000);

/// The gap the summary request itself needs, on top of the model's own output ceiling.
pub const THRESHOLD_BELOW: Tokens = Tokens(13_000);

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
    /// The window kept clear for the summary request: the model's own output ceiling, capped,
    /// plus the gap the summary needs; never below `reserve_tokens`.
    pub fn reserve_for(&self, model: &Model) -> Tokens {
        let headroom = Tokens(model.max_tokens.min(MAX_OUTPUT_HEADROOM));
        self.reserve_tokens
            .max(headroom.saturating_add(self.threshold_below))
    }

    /// The policy a config asks for: a key absent keeps its default, so a config naming none
    /// compacts exactly as it did before the keys existed.
    pub fn from_config(config: &CompactionConfig) -> Self {
        let base = Self::default();
        Self {
            enabled: config.enabled.unwrap_or(base.enabled),
            reserve_tokens: Tokens(config.reserve.unwrap_or(base.reserve_tokens.0)),
            keep_recent_tokens: Tokens(config.keep_recent.unwrap_or(base.keep_recent_tokens.0)),
            ..base
        }
    }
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

pub fn should_compact(context_tokens: Tokens, context_window: Tokens, settings: &Settings) -> bool {
    over(
        context_tokens,
        context_window,
        settings.reserve_tokens,
        settings,
    )
}

/// [`should_compact`] against the model's own reserve, which keeps its output ceiling clear.
pub fn should_compact_with(context_tokens: Tokens, model: &Model, settings: &Settings) -> bool {
    over(
        context_tokens,
        Tokens(model.context_window),
        settings.reserve_for(model),
        settings,
    )
}

fn over(context_tokens: Tokens, window: Tokens, reserve: Tokens, settings: &Settings) -> bool {
    if !settings.enabled || window.0 == 0 {
        return false;
    }
    context_tokens > window.saturating_sub(reserve)
}

pub fn usage_level(sent: Tokens, model: &Model, settings: &Settings) -> ContextUsage {
    let window = Tokens(model.context_window);
    if !settings.enabled || window.0 == 0 {
        return ContextUsage::Ok;
    }
    if sent.saturating_add(settings.block_below) > window {
        return ContextUsage::Blocked;
    }
    if should_compact_with(sent, model, settings) {
        return ContextUsage::Compact;
    }
    let threshold = window.saturating_sub(settings.reserve_for(model));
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
