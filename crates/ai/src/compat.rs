//! Request-shape facts derived from a model's family and transport, never read from a catalog
//! flag whose absence silently meant "off" (D306, #749).

use serde_json::Value;
use yi_types::model::{Effort, Model};

use crate::anthropic::Thinking;

/// For the keys that still vary per entry and fail loudly with a 400 when wrong.
pub(crate) fn max_tokens_field(model: &Model) -> &'static str {
    if compat_bool(model, "plainMaxTokens", false) {
        "max_tokens"
    } else {
        "max_completion_tokens"
    }
}

pub(crate) fn sends_response_format(model: &Model) -> bool {
    model.provider != "lyber"
        || crate::request::host_of(&model.base_url)
            != crate::request::host_of(crate::catalog::LYBER_BASE_URL)
}

pub(crate) fn compat_bool(model: &Model, key: &str, default: bool) -> bool {
    model
        .compat
        .as_ref()
        .and_then(|compat| compat.get(key))
        .and_then(Value::as_bool)
        .unwrap_or(default)
}

/// OpenRouter nests effort as `reasoning: {effort}`; other completions endpoints send it flat.
pub(crate) fn nested_reasoning(model: &Model) -> bool {
    model.base_url.contains("openrouter.ai")
}

/// OpenAI's own providers take a reasoning model's system text as `developer`; every other route
/// takes `system`, so one model's stable prefix is one byte string whichever catalog named it.
pub(crate) fn developer_role(model: &Model) -> bool {
    model.reasoning && matches!(model.provider.as_str(), "openai" | "openai-codex")
}

/// Whose thinking needs `reasoning_content` on every assistant turn, by id prefix, first match
/// deciding: a family row covers ids the bundle has not seen; the rows above it keep D34's flags.
const REASONING_CONTENT: [(&str, bool); 5] = [
    ("deepseek/deepseek-r1", false),
    ("deepseek/deepseek-chat", false),
    ("deepseek/deepseek-v3", false),
    ("deepseek/", true),
    ("moonshotai/kimi-", true),
];

pub(crate) fn replays_reasoning_content(model: &Model) -> bool {
    let id = model.id.trim_start_matches('~');
    model.reasoning
        && (moonshot(model)
            || fireworks(model)
            || REASONING_CONTENT
                .iter()
                .find(|(prefix, _)| id.starts_with(prefix))
                .is_some_and(|(_, replays)| *replays))
}

/// Moonshot's own API, by host or by the `kimi` provider whose base the login profile names: it
/// reads effort from a `thinking` field, caches by `prompt_cache_key` and checks thinking per turn.
pub(crate) fn moonshot(model: &Model) -> bool {
    model.provider == "kimi" || moonshot_url(&model.base_url)
}

pub(crate) fn moonshot_url(url: &str) -> bool {
    on_host(url, &["kimi.com", "kimi.ai", "moonshot.ai"])
}

/// Fireworks' own API: its history must carry `reasoning_content` back and its cache keys off the
/// session, as models.dev's `interleaved` entry says.
pub(crate) fn fireworks(model: &Model) -> bool {
    on_host(&model.base_url, &["api.fireworks.ai"])
}

fn on_host(url: &str, domains: &[&str]) -> bool {
    let host = crate::request::host_of(url);
    domains.iter().any(|domain| {
        host.strip_suffix(domain)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    })
}

/// Strict tool decoding where the route enforces it: OpenAI's own API, and Anthropic's for a
/// Claude from 4.8 (4.5 to 4.7 400 the session's tool set as a too-large grammar); any other route opts in per entry, since one that cannot enforce a schema 400s.
pub(crate) fn strict_tools(model: &Model) -> bool {
    let native = model.base_url.contains("api.openai.com")
        || (model.base_url.contains("api.anthropic.com")
            && claude_generation(&model.id).is_none_or(|generation| generation >= (4, 8)));
    compat_bool(model, "strictTools", native)
}

/// `claude-opus-4-6` is (4, 6), `claude-opus-4-20250514` (4, 0), `claude-3-7-sonnet` (3, 7).
fn claude_generation(id: &str) -> Option<(u32, u32)> {
    let mut numbers = id
        .trim_start_matches('~')
        .strip_prefix("claude-")?
        .split('-')
        .filter_map(|part| part.parse::<u32>().ok())
        .filter(|number| *number < 100);
    Some((numbers.next()?, numbers.next().unwrap_or(0)))
}

/// A direct Claude thinks adaptively from 4.6 and on a token budget before it; the Messages API
/// refuses the other shape. An id with no generation is newer than this table.
pub fn anthropic_thinking(model: &Model, effort: Effort) -> Thinking {
    match effort {
        Effort::Off => Thinking::Off,
        effort if claude_generation(&model.id).is_none_or(|generation| generation >= (4, 6)) => {
            Thinking::Adaptive {
                effort: Some(effort.max(Effort::Low).to_string()),
            }
        }
        Effort::Minimal | Effort::Low => Thinking::Budget { tokens: 1024 },
        Effort::Medium => Thinking::Budget { tokens: 4096 },
        Effort::High | Effort::XHigh | Effort::Max | Effort::Ultra | Effort::Persistent => {
            Thinking::Budget { tokens: 16384 }
        }
    }
}
