use yi_types::message::AgentMessage;
use yi_types::model::Model;

use crate::account::{Tokens, estimate_message};

pub const OUTPUT_CEILING: u64 = 32_768;
pub const DEFAULT_ALPHA_MILLI: u64 = 1_000;
const MIN_ALPHA_MILLI: u64 = 1_000;
const MAX_ALPHA_MILLI: u64 = 3_000;

pub fn output_cap(model: &Model) -> u64 {
    model.max_tokens.min(OUTPUT_CEILING)
}

pub fn wide(tokens: Tokens) -> Tokens {
    Tokens(tokens.0.saturating_mul(4).div_ceil(3))
}

pub fn text_tokens(text: &str) -> Tokens {
    Tokens(u64::try_from(text.len()).unwrap_or(u64::MAX).div_ceil(3))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Charge {
    alpha_milli: u64,
}

impl Default for Charge {
    fn default() -> Self {
        Self {
            alpha_milli: DEFAULT_ALPHA_MILLI,
        }
    }
}

impl Charge {
    pub fn new(alpha_milli: u64) -> Self {
        Self {
            alpha_milli: alpha_milli.clamp(MIN_ALPHA_MILLI, MAX_ALPHA_MILLI),
        }
    }

    fn scaled(self, raw: Tokens) -> Tokens {
        if self.alpha_milli == DEFAULT_ALPHA_MILLI {
            raw
        } else {
            Tokens(raw.0.saturating_mul(self.alpha_milli).div_ceil(1_000))
        }
    }

    pub fn alpha_milli(self) -> u64 {
        self.alpha_milli
    }

    pub fn tokens(self, raw: Tokens) -> Tokens {
        self.scaled(raw)
    }

    pub fn message(self, message: &AgentMessage) -> Tokens {
        self.scaled(wide(estimate_message(message)))
    }

    pub fn messages(self, messages: &[AgentMessage]) -> Tokens {
        messages
            .iter()
            .map(|message| self.message(message))
            .fold(Tokens(0), Tokens::saturating_add)
    }

    pub fn text(self, text: &str) -> Tokens {
        self.scaled(text_tokens(text))
    }

    pub fn request(self, parts: &RequestParts<'_>) -> Tokens {
        let mut total = self.messages(parts.messages);
        total = total.saturating_add(self.messages(parts.tail));
        total = total.saturating_add(self.text(parts.system_prompt));
        total = total.saturating_add(self.text(parts.tools));
        for extra in parts.extra {
            total = total.saturating_add(self.text(extra));
        }
        total
    }

    pub fn observe(self, actual_input: Tokens, raw: Tokens) -> Self {
        if raw.0 == 0 || actual_input.0 == 0 {
            return self;
        }
        let observed = actual_input
            .0
            .saturating_mul(1_000)
            .div_ceil(raw.0)
            .clamp(MIN_ALPHA_MILLI, MAX_ALPHA_MILLI);
        let smoothed = self
            .alpha_milli
            .saturating_mul(3)
            .saturating_add(observed)
            .div_ceil(4);
        Self {
            alpha_milli: smoothed.clamp(MIN_ALPHA_MILLI, MAX_ALPHA_MILLI),
        }
    }
}

pub struct RequestParts<'a> {
    pub system_prompt: &'a str,
    pub tools: &'a str,
    pub tail: &'a [AgentMessage],
    pub extra: &'a [&'a str],
    pub messages: &'a [AgentMessage],
}
