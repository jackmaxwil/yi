use serde_json::{Value, json};
use std::borrow::Cow;
use tokio::sync::mpsc::Receiver;
use yi_types::event::AssistantMessageEvent;
use yi_types::message::{
    AgentMessage, Content, RAW_STOP_IN_BAND_ERROR, StopReason, Usage, UserContent,
};
use yi_types::model::{Effort, LlmContext, Model, ToolChoice, ToolDef};

mod stream;

use crate::breakpoints::{Breakpoints, CachePolicy, Dialect, Encoded, encode};
use crate::catalog::calculate_cost;
use crate::compat::{
    compat_bool, developer_role, fireworks, moonshot, nested_reasoning, replays_reasoning_content,
};
use crate::json_salvage::parse_streaming_json;
use crate::reasoning::{self, REASONING_FIELDS, ReasoningCarry};
use crate::request::{assistant_block_mut, content_end_events, push_assistant_block};
use crate::request::{image_url, object};
use crate::transform::{system_text, transform_messages};

#[derive(Debug, Clone, Default)]
pub struct OpenAiOptions {
    pub max_tokens: Option<u64>,
    pub reasoning_effort: Option<Effort>,
    pub session_id: Option<String>,
    pub proxy: Option<crate::request::ProxyConfig>,
    pub routing: Option<Value>,
    /// The upstream the session ledger pinned: a router is asked for that host first (#748).
    pub pin: Option<String>,
    /// The upstreams the session ledger convicted: a router is asked to skip them.
    pub avoid: Vec<String>,
    pub extra_headers: Vec<(String, String)>,
    pub codex_turn_state: Option<crate::request::CodexTurnState>,
    pub codex_compress_body: bool,
    /// A stored OAuth credential is on the wire (D191): a 401 names `yi login`.
    pub oauth: bool,
    /// The loop's cut of this request (D163): set, the pump stops at the next event.
    pub stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// Set, a turn owed a settlement ends at once and its usage reaches here once the record
    /// lands; unset, the turn waits for the record as before.
    pub settle: Option<crate::settle::Settle>,
    pub prompt_cache_key: Option<String>,
    pub prompt_cache_ttl: Option<String>,
    pub previous_response_id: Option<String>,
    pub incremental_input: Option<Value>,
    pub generate: Option<bool>,
    pub reasoning_summary: Option<String>,
    pub verbosity: Option<String>,
    pub include_output_encrypted_content: bool,
    pub continuation:
        Option<std::sync::Arc<std::sync::Mutex<crate::openai_responses::ResponseContinuation>>>,
}

/// OpenRouter routes by default: Auto Exacto ranks hosts on tool calls and `session_id` keeps a
/// conversation on one, so yi names a provider object only from config or for a schema's hosts.
pub fn routing_params(model: &Model, options: &OpenAiOptions, schema: bool) -> Option<Value> {
    if !model.base_url.contains("openrouter.ai") {
        return None;
    }
    let mut routing = options.routing.clone();
    let names = |key: &str| routing.as_ref().and_then(|r| r.get(key)).is_some();
    // Invariant: hosts the config names are the owner's, so a pin only fills an absent order and
    // a skip only joins a config that names none.
    let pin = options
        .pin
        .as_deref()
        .and_then(slug)
        .filter(|_| !names("order"));
    let avoid: Vec<String> = (options.avoid.iter())
        .filter_map(|host| slug(host))
        .filter(|_| !names("order") && !names("only"))
        .collect();
    // Invariant: a schema only reaches a host that takes `response_format`; the rest ignore it.
    let schema = schema.then(|| ("require_parameters", json!(true)));
    for (key, value) in [schema, pin.map(|slug| ("order", json!([slug])))]
        .into_iter()
        .flatten()
    {
        if let Some(slot) = field(&mut routing, key, Value::Null) {
            *slot = value;
        }
    }
    if !avoid.is_empty()
        && let Some(list) = field(&mut routing, "ignore", json!([])).and_then(Value::as_array_mut)
    {
        for slug in avoid {
            if !list.iter().any(|known| known == slug.as_str()) {
                list.push(json!(slug));
            }
        }
    }
    routing
}

/// `key` in the provider object, made when absent or of another kind than `empty`.
fn field<'a>(routing: &'a mut Option<Value>, key: &str, empty: Value) -> Option<&'a mut Value> {
    let object = routing.get_or_insert_with(|| json!({}));
    if !object.is_object() {
        *object = json!({});
    }
    let value = object.as_object_mut()?.entry(key).or_insert(Value::Null);
    if value.is_null() || (empty.is_array() && !value.is_array()) {
        *value = empty;
    }
    Some(value)
}

/// A host name from a reply as OpenRouter's slug; one that is not a plain slug is dropped, since
/// a reply supplies it.
fn slug(host: &str) -> Option<String> {
    let slug = host.to_lowercase().replace(' ', "-");
    (!slug.is_empty()
        && slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.'))
    .then_some(slug)
}

fn fnv1a(input: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in input.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub fn normalize_openai_tool_call_id(id: &str) -> String {
    let sanitize = |part: &str| -> String {
        part.chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() || character == '_' || character == '-' {
                    character
                } else {
                    '_'
                }
            })
            .collect()
    };
    if let Some((call, item)) = id.split_once('|') {
        let call_id = sanitize(call);
        let item_id = sanitize(item);
        let combined = if item_id.is_empty() {
            call_id.clone()
        } else {
            format!("{call_id}_{item_id}")
        };
        if combined.len() <= 40 {
            return combined;
        }
        let hash = format!("{:08x}", fnv1a(id) as u32);
        let prefix_len = 40usize.saturating_sub(hash.len().saturating_add(1)).max(1);
        let prefix: String = call_id.chars().take(prefix_len).collect();
        return format!("{prefix}_{hash}");
    }
    if id.len() > 40 {
        return id.chars().take(40).collect();
    }
    id.to_owned()
}

/// Renders transformed messages onto `params`, recording for each rendered message the index
/// of the message it came from, which is what a breakpoint position names.
fn convert_messages(
    model: &Model,
    transformed: &[Cow<'_, AgentMessage>],
    params: &mut Vec<Value>,
    origins: &mut Vec<Option<usize>>,
) {
    let _span = yi_types::trace::span("ai.convert_messages");
    let mut index = 0;
    while index < transformed.len() {
        match transformed[index].as_ref() {
            AgentMessage::User { content, .. } => match content {
                UserContent::Text(text) => {
                    params.push(json!({"role": "user", "content": text}));
                    origins.push(Some(index));
                }
                UserContent::Blocks(blocks) => {
                    let parts: Vec<Value> = blocks
                        .iter()
                        .filter_map(|block| match block {
                            Content::Text { text, .. } => {
                                Some(json!({"type": "text", "text": text}))
                            }
                            Content::Image { data, mime_type } => Some(image_url(data, mime_type)),
                            _ => None,
                        })
                        .collect();
                    if !parts.is_empty() {
                        params.push(object([
                            ("role", json!("user")),
                            ("content", Value::Array(parts)),
                        ]));
                        origins.push(Some(index));
                    }
                }
            },
            AgentMessage::Assistant { content, .. } => {
                if let Some(message) = assistant_param(model, content) {
                    params.push(message);
                    origins.push(Some(index));
                }
            }
            AgentMessage::ToolResult { .. } => {
                index = push_tool_results(model, transformed, index, params, origins);
            }
            _ => {}
        }
        index = index.saturating_add(1);
    }
}

fn assistant_param(model: &Model, content: &[Content]) -> Option<Value> {
    {
        let text: String = content
            .iter()
            .filter_map(|block| match block {
                Content::Text { text, .. } if !text.trim().is_empty() => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("");
        let tool_calls: Vec<Value> = content
            .iter()
            .filter_map(|block| match block {
                Content::ToolCall {
                    id,
                    name,
                    arguments,
                    thought_signature,
                    ..
                } => Some(reasoning::tool_call_param(
                    id,
                    name,
                    arguments,
                    thought_signature.as_deref(),
                )),
                _ => None,
            })
            .collect();
        let mut message = json!({"role": "assistant", "content": Value::Null});
        if !text.is_empty() {
            message["content"] = Value::String(text.clone());
        }
        reasoning::apply(&mut message, content);
        if !tool_calls.is_empty() {
            message["tool_calls"] = Value::Array(tool_calls);
        }
        if replays_reasoning_content(model) && message.get("reasoning_content").is_none() {
            message["reasoning_content"] = Value::String(String::new());
        }
        let has_content = message["content"].is_string();
        if has_content || message.get("tool_calls").is_some() {
            return Some(message);
        }
        None
    }
}

fn push_tool_results(
    model: &Model,
    transformed: &[Cow<'_, AgentMessage>],
    start: usize,
    params: &mut Vec<Value>,
    origins: &mut Vec<Option<usize>>,
) -> usize {
    let mut index = start;
    {
        let mut images: Vec<Value> = Vec::new();
        while let Some(AgentMessage::ToolResult {
            tool_call_id,
            content,
            ..
        }) = transformed.get(index).map(AsRef::as_ref)
        {
            let text: String = yi_types::message::join_text(content, "\n");
            let has_images = yi_types::message::has_image(content);
            let body = if !text.is_empty() {
                text
            } else if has_images {
                "(see attached image)".to_owned()
            } else {
                "(no tool output)".to_owned()
            };
            params.push(object([
                ("role", json!("tool")),
                ("content", Value::String(body)),
                ("tool_call_id", json!(tool_call_id)),
            ]));
            origins.push(Some(index));
            if has_images && model.input.iter().any(|kind| kind == "image") {
                for block in content {
                    if let Content::Image { data, mime_type } = block {
                        images.push(image_url(data, mime_type));
                    }
                }
            }
            index = index.saturating_add(1);
        }
        index = index.saturating_sub(1);
        if !images.is_empty() {
            let mut parts =
                vec![json!({"type": "text", "text": "Attached image(s) from tool result:"})];
            parts.extend(images);
            params.push(object([
                ("role", json!("user")),
                ("content", Value::Array(parts)),
            ]));
            // Synthesized, so no position names it: the mark stays on the tool message's text.
            origins.push(None);
        }
    }
    index
}

fn convert_tools(tools: &[ToolDef], strict: bool) -> Vec<Value> {
    tools
        .iter()
        .map(|tool| {
            let closed =
                crate::schema::strict_tool_json(&tool.parameters, strict, crate::schema::strict);
            json!({
                "type": "function",
                "function": {
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": closed.as_ref().unwrap_or(&tool.parameters),
                    "strict": closed.is_some(),
                },
            })
        })
        .collect()
}

fn convert_tool_choice(choice: &ToolChoice) -> Value {
    match choice {
        ToolChoice::Auto => json!("auto"),
        ToolChoice::None => json!("none"),
        ToolChoice::Tool(forced) => {
            json!({"type": "function", "function": {"name": forced.as_str()}})
        }
    }
}

/// Extended retention is free on the models that take it; the id prefix and
/// the catalog flag keep the parameter off the ones where a 400 has no retry.
pub(crate) fn prompt_cache_retention(model: &Model) -> Option<&'static str> {
    (model.base_url.contains("api.openai.com")
        && model.id.starts_with("gpt-5.")
        && !compat_bool(model, "supportsExplicitPromptCacheMode", false))
    .then_some("24h")
}

pub fn build_params(model: &Model, context: &LlmContext, options: &OpenAiOptions) -> Encoded {
    let _span = yi_types::trace::span("ai.build_params")
        .arg("api", "openai")
        .arg("messages", context.messages.len());
    let history = transform_messages(
        &context.messages,
        model,
        Some(normalize_openai_tool_call_id),
    );
    let mut messages: Vec<Value> = Vec::new();
    let mut origins: Vec<Option<usize>> = Vec::new();
    if !context.system_prompt.is_empty() {
        let role = if developer_role(model) {
            "developer"
        } else {
            "system"
        };
        messages.push(json!({"role": role, "content": system_text(&context.system_prompt)}));
        origins.push(None);
    }
    convert_messages(model, &history, &mut messages, &mut origins);
    let mut params = object([
        ("model", json!(model.id)),
        ("messages", Value::Array(messages)),
        ("stream", json!(true)),
        ("stream_options", json!({"include_usage": true})),
    ]);
    let transient = transform_messages(
        &context.transient,
        model,
        Some(normalize_openai_tool_call_id),
    );
    let mut tail: Vec<Value> = Vec::new();
    convert_messages(model, &transient, &mut tail, &mut Vec::new());
    if model.provider == "openai" {
        params["store"] = json!(false);
    }
    if let Some(session_id) = &options.session_id {
        if model.base_url.contains("api.openai.com") || moonshot(model) || fireworks(model) {
            params["prompt_cache_key"] = json!(session_id);
        } else if model.base_url.contains("openrouter.ai") {
            params["session_id"] = json!(session_id);
        }
    }
    if let Some(ttl) = prompt_cache_retention(model) {
        params["prompt_cache_retention"] = json!(ttl);
    }
    if let Some(routing) = routing_params(model, options, context.schema.is_some()) {
        params["provider"] = routing;
    }
    if let Some(schema) = context
        .schema
        .as_ref()
        .filter(|_| crate::compat::sends_response_format(model))
    {
        params["response_format"] = crate::schema::chat(schema);
    }
    if let Some(max_tokens) = options.max_tokens {
        params[crate::compat::max_tokens_field(model)] = json!(max_tokens);
    }
    if let Some(tools) = &context.tools
        && !tools.is_empty()
    {
        params["tools"] = Value::Array(convert_tools(tools, crate::compat::strict_tools(model)));
    }
    if let Some(choice) = &context.tool_choice {
        params["tool_choice"] = convert_tool_choice(choice);
    }
    if model.reasoning {
        apply_reasoning_params(model, options, &mut params);
    }
    // OpenRouter passes per-part breakpoints to every upstream; elsewhere the provider caches
    // its own prefix and no explicit breakpoint is known to be accepted (design §11).
    if model.base_url.contains("openrouter.ai") {
        let breakpoints = Breakpoints::build(
            &CachePolicy::of(
                model,
                context.cache_ttl,
                context.cache_ttl,
                context.cache_tail,
            ),
            &history,
            context.reuse,
            context.shared_through,
        );
        encode(
            &breakpoints,
            Dialect::OpenRouterParts,
            params,
            &origins,
            tail,
        )
    } else {
        Encoded::provider_prefix(params, "messages", tail)
    }
}

/// Invariant: callers clamp through [`Model::clamp_effort`] first, so the `null` arm is
/// unreachable; it stays as the safe answer rather than sending a rejected level.
pub(crate) fn mapped_effort(model: &Model, effort: Effort) -> Option<&str> {
    if let Some(map) = model.thinking_level_map.as_ref() {
        match map.get(effort.as_str()) {
            Some(Value::Null) => return None,
            Some(value) => return Some(value.as_str().unwrap_or(effort.as_str())),
            None => {}
        }
    }
    if model.codex_meta().is_some() {
        match effort {
            Effort::Persistent => return Some("disabled"),
            Effort::Ultra => {
                if let Some(multi) = model
                    .codex_meta()
                    .and_then(|meta| meta.get("multiAgentReasoningEffort"))
                    .and_then(Value::as_str)
                    .filter(|multi| *multi != "ultra")
                {
                    return Some(multi);
                }
                if model.supported_efforts().contains(&Effort::Max) {
                    return Some("max");
                }
                return Some("medium");
            }
            _ => {}
        }
    }
    Some(effort.as_str())
}

fn apply_reasoning_params(model: &Model, options: &OpenAiOptions, params: &mut Value) {
    if nested_reasoning(model) {
        let off = model
            .thinking_level_map
            .as_ref()
            .and_then(|map| map.get("off"));
        match options.reasoning_effort {
            Some(effort) => {
                if let Some(mapped) = mapped_effort(model, effort) {
                    params["reasoning"] = json!({"effort": mapped});
                }
            }
            None if !matches!(off, Some(Value::Null)) => {
                params["reasoning"] =
                    json!({"effort": off.and_then(Value::as_str).unwrap_or("none")});
            }
            None => {}
        }
    } else if moonshot(model) {
        let can_stop = !matches!(
            model
                .thinking_level_map
                .as_ref()
                .and_then(|map| map.get("off")),
            Some(Value::Null)
        );
        match options
            .reasoning_effort
            .map(|effort| mapped_effort(model, effort))
        {
            Some(Some("on")) => params["thinking"] = json!({"type": "enabled"}),
            Some(Some(effort)) => params["thinking"] = json!({"type": "enabled", "effort": effort}),
            None if can_stop => params["thinking"] = json!({"type": "disabled"}),
            Some(None) | None => {}
        }
    } else if let Some(effort) = options.reasoning_effort
        && let Some(mapped) = mapped_effort(model, effort)
    {
        params["reasoning_effort"] = json!(mapped);
    }
}

/// OpenRouter's mid-stream error rides at the chunk's top level beside the upstream's name; its
/// body follows whole, as a status error's does, since a 402's `metadata.reason` says which 402.
fn error_chunk_text(chunk: &Value, error: &Value) -> String {
    let field = |key: &str| {
        error.get(key).map(|value| {
            value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned)
        })
    };
    let message = field("message").unwrap_or_else(|| "provider error".to_owned());
    let mut tail: Vec<String> = Vec::new();
    if let Some(upstream) = chunk.get("provider").and_then(Value::as_str) {
        tail.push(format!("upstream {upstream}"));
    }
    if let Some(code) = field("code") {
        tail.push(format!("code {code}"));
    }
    let body = json!({ "error": error });
    if tail.is_empty() {
        format!("{message}: {body}")
    } else {
        format!("{message} ({}): {body}", tail.join(", "))
    }
}

fn map_finish_reason(reason: &str) -> (StopReason, Option<String>) {
    match reason {
        "stop" | "end" => (StopReason::Stop, None),
        "length" => (StopReason::Length, None),
        "function_call" | "tool_calls" => (StopReason::ToolUse, None),
        other => (
            StopReason::Error,
            Some(format!("Provider finish_reason: {other}")),
        ),
    }
}

pub(crate) fn parse_chunk_usage(raw: &Value, model: &Model) -> Usage {
    let prompt = raw
        .get("prompt_tokens")
        .or_else(|| raw.get("input_tokens"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let details = raw.get("prompt_tokens_details");
    let cache_read = details
        .and_then(|value| value.get("cached_tokens"))
        .and_then(Value::as_i64)
        .or_else(|| raw.get("prompt_cache_hit_tokens").and_then(Value::as_i64))
        .or_else(|| raw.get("cached_tokens").and_then(Value::as_i64))
        .unwrap_or(0);
    let cache_write = details
        .and_then(|value| value.get("cache_write_tokens"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let input = prompt
        .saturating_sub(cache_read)
        .saturating_sub(cache_write);
    let output = raw
        .get("completion_tokens")
        .or_else(|| raw.get("output_tokens"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let mut usage = Usage::zero();
    usage.input = input;
    usage.output = output;
    usage.cache_read = cache_read;
    usage.cache_write = cache_write;
    usage.reasoning = raw
        .get("completion_tokens_details")
        .and_then(|value| value.get("reasoning_tokens"))
        .and_then(Value::as_i64);
    usage.total_tokens = input
        .saturating_add(output)
        .saturating_add(cache_read)
        .saturating_add(cache_write);
    calculate_cost(model, &mut usage);
    // OpenRouter reports the account charge; the catalog rates only approximate it.
    if model.provider == "openrouter"
        && let Some(cost) = raw.get("cost").and_then(Value::as_f64)
        && let Some(total) = serde_json::Number::from_f64(cost)
    {
        usage.cost.total = total;
        split_charge(raw, cost, &mut usage);
    }
    usage.unknown = crate::request::nothing_reported(&usage);
    usage
}

/// Incident: Bedrock billed Kimi's cache writes while the catalog priced them at nothing, so the
/// parts said $0 of a $1.69 charge; the host's own prompt and completion costs set the parts.
fn split_charge(raw: &Value, charge: f64, usage: &mut Usage) {
    let part = |number: &serde_json::Number| number.as_f64().unwrap_or(0.0);
    let upstream = |key: &str| {
        raw.get("cost_details")
            .and_then(|details| details.get(key))
            .and_then(Value::as_f64)
    };
    let (prompt, output) = match (
        upstream("upstream_inference_prompt_cost"),
        upstream("upstream_inference_completions_cost"),
    ) {
        (Some(prompt), Some(output)) => (prompt, output),
        _ if usage.cache_write > 0 => {
            let output = part(&usage.cost.output);
            (charge - output, output)
        }
        _ => return,
    };
    let read = part(&usage.cost.cache_read).clamp(0.0, prompt.max(0.0));
    let rest = (prompt - read).max(0.0);
    // An unpriced write takes what input leaves; with no write, input is the whole rest.
    let input = if usage.cache_write > 0 {
        part(&usage.cost.input).min(rest)
    } else {
        rest
    };
    let cost = &mut usage.cost;
    for (slot, value) in [
        (&mut cost.input, input),
        (&mut cost.output, output),
        (&mut cost.cache_read, read),
        (&mut cost.cache_write, rest - input),
    ] {
        if let Some(number) = serde_json::Number::from_f64(value.max(0.0)) {
            *slot = number;
        }
    }
}

struct ToolSlot {
    content_index: usize,
    stream_index: Option<u64>,
    id: String,
    partial_args: String,
}

pub struct ChunkMapper {
    output: AgentMessage,
    model: Model,
    text_index: Option<usize>,
    thinking_index: Option<usize>,
    details: ReasoningCarry,
    tools: Vec<ToolSlot>,
    has_finish_reason: bool,
    refusal: String,
}

impl ChunkMapper {
    pub fn new(model: &Model) -> Self {
        Self {
            output: crate::request::empty_assistant(model),
            model: model.clone(),
            text_index: None,
            thinking_index: None,
            details: ReasoningCarry::default(),
            tools: Vec::new(),
            has_finish_reason: false,
            refusal: String::new(),
        }
    }

    pub fn start_event(&self) -> AssistantMessageEvent {
        AssistantMessageEvent::Start {
            partial: self.output.clone(),
        }
    }

    pub fn push_chunk(&mut self, chunk: &Value) -> Vec<AssistantMessageEvent> {
        let mut events = Vec::new();
        if let Some(id) = chunk.get("id").and_then(Value::as_str)
            && let AgentMessage::Assistant { response_id, .. } = &mut self.output
            && response_id.is_none()
        {
            *response_id = Some(id.to_owned());
        }
        if let Some(upstream) = chunk.get("provider").and_then(Value::as_str) {
            crate::request::note_upstream(&mut self.output, upstream);
        }
        if let Some(usage_value) = chunk.get("usage").filter(|value| !value.is_null()) {
            let usage = parse_chunk_usage(usage_value, &self.model);
            if let AgentMessage::Assistant {
                usage: output_usage,
                ..
            } = &mut self.output
            {
                *output_usage = usage;
            }
        }
        if let Some(error) = chunk.get("error").filter(|error| error.is_object())
            && let AgentMessage::Assistant {
                stop_reason: output_stop,
                raw_stop_reason,
                error_message: output_error,
                ..
            } = &mut self.output
        {
            *output_stop = StopReason::Error;
            *raw_stop_reason = Some(RAW_STOP_IN_BAND_ERROR.to_owned());
            *output_error = Some(error_chunk_text(chunk, error));
            self.has_finish_reason = true;
        }
        let Some(choice) = chunk
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|choices| choices.first())
        else {
            return events;
        };
        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            let (stop_reason, error_message) = map_finish_reason(reason);
            if let AgentMessage::Assistant {
                stop_reason: output_stop,
                raw_stop_reason,
                error_message: output_error,
                ..
            } = &mut self.output
            {
                *output_stop = stop_reason;
                *raw_stop_reason = Some(reason.to_owned());
                if error_message.is_some() && output_error.is_none() {
                    *output_error = error_message;
                }
            }
            self.has_finish_reason = true;
        }
        let Some(delta) = choice.get("delta") else {
            return events;
        };
        self.on_text_delta(delta, &mut events);
        self.details.absorb(delta);
        self.on_thinking_delta(delta, &mut events);
        if let Some(refusal) = delta.get("refusal").and_then(Value::as_str) {
            self.refusal.push_str(refusal);
        }
        if let Some(tool_calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for tool_call in tool_calls {
                self.on_tool_call_delta(tool_call, &mut events);
            }
        }
        events
    }

    fn on_text_delta(&mut self, delta: &Value, events: &mut Vec<AssistantMessageEvent>) {
        if let Some(text) = delta.get("content").and_then(Value::as_str) {
            crate::delta::push_text(&mut self.output, &mut self.text_index, text, events);
        }
    }

    fn seal_details(&mut self) {
        self.details
            .seal(&mut self.output, &mut self.thinking_index);
    }

    fn on_thinking_delta(&mut self, delta: &Value, events: &mut Vec<AssistantMessageEvent>) {
        for field in REASONING_FIELDS {
            if let Some(text) = delta
                .get(field)
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
            {
                crate::delta::push_thinking(
                    &mut self.output,
                    &mut self.thinking_index,
                    text,
                    Some(field),
                    events,
                );
                break;
            }
        }
    }

    fn on_tool_call_delta(&mut self, tool_call: &Value, events: &mut Vec<AssistantMessageEvent>) {
        {
            let stream_index = tool_call.get("index").and_then(Value::as_u64);
            let id = tool_call.get("id").and_then(Value::as_str).unwrap_or("");
            let name = tool_call
                .get("function")
                .and_then(|function| function.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let slot_position = self
                .tools
                .iter()
                .position(|slot| {
                    (stream_index.is_some() && slot.stream_index == stream_index)
                        || (!id.is_empty() && slot.id == id)
                })
                .unwrap_or_else(|| {
                    let content_index = push_assistant_block(
                        &mut self.output,
                        Content::ToolCall {
                            id: id.to_owned(),
                            name: name.to_owned(),
                            arguments: serde_json::Map::new(),
                            thought_signature: None,
                            namespace: None,
                        },
                    );
                    self.tools.push(ToolSlot {
                        content_index,
                        stream_index,
                        id: id.to_owned(),
                        partial_args: String::new(),
                    });
                    events.push(AssistantMessageEvent::ToolCallStart {
                        content_index,
                        name: (!name.is_empty()).then(|| name.to_owned()),
                    });
                    self.tools.len().saturating_sub(1)
                });
            let (content_index, delta_text) = {
                let Some(slot) = self.tools.get_mut(slot_position) else {
                    return;
                };
                if slot.id.is_empty() && !id.is_empty() {
                    slot.id = id.to_owned();
                }
                let arguments = tool_call
                    .get("function")
                    .and_then(|function| function.get("arguments"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                slot.partial_args.push_str(arguments);
                (slot.content_index, arguments.to_owned())
            };
            if let Some(Content::ToolCall {
                id: block_id,
                name: block_name,
                thought_signature: block_signature,
                ..
            }) = assistant_block_mut(&mut self.output, content_index)
            {
                if block_id.is_empty() && !id.is_empty() {
                    *block_id = id.to_owned();
                }
                if block_name.is_empty() && !name.is_empty() {
                    *block_name = name.to_owned();
                }
                if let Some(signature) = reasoning::thought_signature_of(tool_call) {
                    *block_signature = Some(signature);
                }
            }
            events.push(AssistantMessageEvent::ToolCallDelta {
                content_index,
                delta: delta_text,
            });
        }
    }

    pub fn finish(mut self) -> Vec<AssistantMessageEvent> {
        self.settle_calls();
        crate::leak::recover_in(&mut self.output);
        let mut events = content_end_events(&mut self.output, |_| true);
        self.seal_details();
        // Incident: a refusal arrived as `delta.refusal` and the turn ended as an empty Stop, so
        // the loop read it as an answer with no text. It is the provider's answer, named.
        if !self.refusal.is_empty() {
            let refusal = std::mem::take(&mut self.refusal);
            events.push(self.fail(&format!("The model refused: {refusal}")));
            return events;
        }
        let pending = matches!(
            &self.output,
            AgentMessage::Assistant {
                stop_reason: StopReason::Pending,
                ..
            }
        );
        if !self.has_finish_reason || pending {
            events.push(self.fail("Stream ended without finish_reason"));
            return events;
        }
        events.push(crate::request::terminal_event(self.output));
        events
    }

    pub fn fail(&mut self, message: &str) -> AssistantMessageEvent {
        self.settle_calls();
        crate::request::fail_message(&mut self.output, message)
    }

    fn settle_calls(&mut self) {
        for slot in &self.tools {
            if let Some(Content::ToolCall { arguments, .. }) =
                assistant_block_mut(&mut self.output, slot.content_index)
            {
                *arguments = parse_streaming_json(&slot.partial_args);
            }
        }
    }

    /// The stream was dropped at the reasoning budget (D163): no finish reason will come, and
    /// a cut is a length stop by definition, so `finish` ends it as a `Done`, not an error.
    pub fn cut(&mut self) {
        self.has_finish_reason = true;
        if let AgentMessage::Assistant { stop_reason, .. } = &mut self.output {
            *stop_reason = StopReason::Length;
        }
    }
}

pub fn stream(
    model: &Model,
    context: &LlmContext,
    options: &OpenAiOptions,
    api_key: &str,
) -> Receiver<AssistantMessageEvent> {
    crate::request::spawn_stream(
        |model, message| ChunkMapper::new(model).fail(message),
        model,
        build_params(model, context, options),
        crate::request::WireOwned {
            api_key: api_key.to_owned(),
            proxy: options.proxy.clone(),
            stop: options.stop.clone(),
            extra: options.extra_headers.clone(),
            codex_turn_state: options.codex_turn_state.clone(),
            codex_compress_body: options.codex_compress_body,
            oauth: options.oauth,
            settle: options.settle.clone(),
        },
        stream::run_request,
    )
}
