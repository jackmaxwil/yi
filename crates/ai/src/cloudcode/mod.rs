//! The Antigravity Code Assist wire: Gemini `contents` inside the project envelope `v1internal`
//! requires. Its shapes are Antigravity's, so encode and decode live beside each other here.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Map, Value, json};
use tokio::sync::mpsc::Receiver;
use yi_types::event::AssistantMessageEvent;
use yi_types::message::{
    AgentMessage, Content, RAW_STOP_IN_BAND_ERROR, StopReason, Usage, UserContent,
};
use yi_types::model::{Effort, LlmContext, Model, ToolChoice, ToolDef};

mod stream;

use crate::breakpoints::Encoded;
use crate::catalog::calculate_cost;
use crate::request::{content_end_events, push_assistant_block};
use crate::transform::{system_text, transform_messages};

mod catalog;
pub use catalog::{BASE_URL, MODELS_URL, catalog_from, split_tier};

/// What a catalog entry names in `api`.
pub const API: &str = "cloudcode";
/// What the IDE sends as its user agent, and what the host checks for by name.
pub(super) const USER_AGENT: &str = "antigravity";

#[derive(Debug, Clone, Default)]
pub struct CloudcodeOptions {
    pub max_tokens: Option<u64>,
    pub effort: Option<Effort>,
    pub session_id: Option<String>,
    pub proxy: Option<crate::request::ProxyConfig>,
    pub stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    pub oauth: bool,
}

static REQUEST: AtomicU64 = AtomicU64::new(0);

/// The host pairs a request with its trajectory by this string; a counter in front of the
/// family's session id is unique per process and stable per conversation.
fn request_id(session: Option<&str>) -> String {
    let step = REQUEST.fetch_add(1, Ordering::Relaxed);
    format!("{}/{step}", session.unwrap_or("yi"))
}

pub fn build_body(
    model: &Model,
    context: &LlmContext,
    project: Option<&str>,
    options: &CloudcodeOptions,
) -> Encoded {
    let _span = yi_types::trace::span("ai.build_params")
        .arg("api", "cloudcode")
        .arg("messages", context.messages.len());
    let mut names: HashMap<String, String> = HashMap::new();
    let history = transform_messages(&context.messages, model, None);
    let mut contents = contents_of(model, &history, &mut names);
    let transient = transform_messages(&context.transient, model, None);
    contents.extend(contents_of(model, &transient, &mut names));
    let mut request = Map::new();
    request.insert("contents".to_owned(), Value::Array(contents));
    if !context.system_prompt.is_empty() {
        request.insert(
            "systemInstruction".to_owned(),
            json!({"parts": [{"text": system_text(&context.system_prompt)}]}),
        );
    }
    if let Some(tools) = &context.tools
        && !tools.is_empty()
    {
        request.insert(
            "tools".to_owned(),
            json!([{"functionDeclarations": declarations(tools)}]),
        );
    }
    if let Some(choice) = &context.tool_choice
        && let Some(config) = tool_config(choice)
    {
        request.insert(
            "toolConfig".to_owned(),
            json!({"functionCallingConfig": config}),
        );
    }
    let mut generation = Map::new();
    if let Some(max_tokens) = options.max_tokens {
        generation.insert("maxOutputTokens".to_owned(), json!(max_tokens));
    }
    let wire_id = wire_model(model, options.effort);
    if let Some(thinking) = thinking_config(model, options.effort, wire_id) {
        generation.insert("thinkingConfig".to_owned(), thinking);
    }
    if !generation.is_empty() {
        request.insert("generationConfig".to_owned(), Value::Object(generation));
    }
    if let Some(session) = &options.session_id {
        request.insert("sessionId".to_owned(), json!(session));
    }
    let envelope = json!({
        "project": project.unwrap_or_default(),
        "model": wire_id,
        "request": Value::Object(request),
        "requestType": "agent",
        "userAgent": USER_AGENT,
        "requestId": request_id(options.session_id.as_deref()),
    });
    Encoded::provider_prefix(envelope, "contents", Vec::new())
}

fn contents_of(
    model: &Model,
    messages: &[std::borrow::Cow<'_, AgentMessage>],
    names: &mut HashMap<String, String>,
) -> Vec<Value> {
    let mut contents: Vec<Value> = Vec::new();
    let mut index = 0usize;
    while let Some(message) = messages.get(index).map(AsRef::as_ref) {
        match message {
            AgentMessage::User { content, .. } => {
                let parts = user_parts(model, content);
                if !parts.is_empty() {
                    contents.push(json!({"role": "user", "parts": parts}));
                }
            }
            AgentMessage::Assistant { content, .. } => {
                let parts = model_parts(content, names);
                if !parts.is_empty() {
                    contents.push(json!({"role": "model", "parts": parts}));
                }
            }
            AgentMessage::ToolResult { .. } => {
                let (parts, start) = tool_parts(model, messages, index, names);
                if !parts.is_empty() {
                    contents.push(json!({"role": "user", "parts": parts}));
                }
                index = start;
                continue;
            }
            _ => {}
        }
        index = index.saturating_add(1);
    }
    contents
}

fn user_parts(model: &Model, content: &UserContent) -> Vec<Value> {
    let blocks = match content {
        UserContent::Text(text) => {
            return if text.is_empty() {
                Vec::new()
            } else {
                vec![json!({"text": text})]
            };
        }
        UserContent::Blocks(blocks) => blocks.as_slice(),
    };
    let vision = model.input.iter().any(|kind| kind == "image");
    blocks
        .iter()
        .filter_map(|block| match block {
            Content::Text { text, .. } if !text.is_empty() => Some(json!({"text": text})),
            Content::Image { data, mime_type } if vision => {
                Some(json!({"inlineData": {"mimeType": mime_type, "data": data}}))
            }
            _ => None,
        })
        .collect()
}

/// Several tool results in a row are one user turn with several `functionResponse` parts,
/// which is the only shape the host answers.
fn tool_parts(
    model: &Model,
    messages: &[std::borrow::Cow<'_, AgentMessage>],
    start: usize,
    names: &HashMap<String, String>,
) -> (Vec<Value>, usize) {
    let mut parts: Vec<Value> = Vec::new();
    let mut images: Vec<Value> = Vec::new();
    let mut index = start;
    while let Some(AgentMessage::ToolResult {
        tool_call_id,
        content,
        ..
    }) = messages.get(index).map(AsRef::as_ref)
    {
        let text = yi_types::message::join_text(content, "\n");
        let name = names
            .get(tool_call_id)
            .cloned()
            .unwrap_or_else(|| "tool".to_owned());
        let result = if text.is_empty() {
            "(no tool output)".to_owned()
        } else {
            text
        };
        parts.push(json!({"functionResponse": {"name": name, "response": {"result": result}}}));
        if yi_types::message::has_image(content) && model.input.iter().any(|kind| kind == "image") {
            for block in content {
                if let Content::Image { data, mime_type } = block {
                    images.push(json!({"inlineData": {"mimeType": mime_type, "data": data}}));
                }
            }
        }
        index = index.saturating_add(1);
    }
    parts.extend(images);
    (parts, index)
}

/// A thought is replayed through the signature on the call it produced, never as text: the host
/// bills a resent thought and rejects one without its signature.
fn model_parts(content: &[Content], names: &mut HashMap<String, String>) -> Vec<Value> {
    let mut parts: Vec<Value> = Vec::new();
    let mut text = String::new();
    for block in content {
        match block {
            Content::Text { text: chunk, .. } => text.push_str(chunk),
            Content::ToolCall {
                id,
                name,
                arguments,
                thought_signature,
                ..
            } => {
                if !text.is_empty() {
                    parts.push(json!({"text": std::mem::take(&mut text)}));
                }
                names.insert(id.clone(), name.clone());
                let mut part = json!({"functionCall": {"name": name, "args": Value::Object(arguments.clone())}});
                if let Some(signature) = thought_signature {
                    part["thoughtSignature"] = json!(signature);
                }
                parts.push(part);
            }
            Content::Thinking { .. } | Content::Image { .. } | Content::Other(_) => {}
        }
    }
    if !text.is_empty() {
        parts.push(json!({"text": text}));
    }
    parts
}

fn declarations(tools: &[ToolDef]) -> Vec<Value> {
    tools
        .iter()
        .map(|tool| {
            json!({
                "name": tool.name,
                "description": tool.description,
                "parameters": sanitized(&tool.parameters),
            })
        })
        .collect()
}

/// Invariant: the host's Schema proto takes a closed key set and one type, so anything outside it
/// is dropped here rather than becoming a 400 per tool; a union type becomes one type + nullable.
fn sanitized(schema: &Value) -> Value {
    const KEYS: [&str; 20] = [
        "anyOf",
        "default",
        "description",
        "enum",
        "example",
        "format",
        "items",
        "maxItems",
        "maxLength",
        "maximum",
        "minItems",
        "minLength",
        "minimum",
        "nullable",
        "pattern",
        "properties",
        "propertyOrdering",
        "required",
        "title",
        "type",
    ];
    let Some(map) = schema.as_object() else {
        return schema.clone();
    };
    let mut out = Map::new();
    for (key, value) in map {
        if !KEYS.contains(&key.as_str()) {
            continue;
        }
        let cleaned = match key.as_str() {
            "type" if value.is_array() => continue,
            "properties" => {
                let Some(properties) = value.as_object() else {
                    continue;
                };
                Value::Object(
                    properties
                        .iter()
                        .map(|(name, sub)| (name.clone(), sanitized(sub)))
                        .collect(),
                )
            }
            "anyOf" => {
                let Some(items) = value.as_array() else {
                    continue;
                };
                Value::Array(items.iter().map(sanitized).collect())
            }
            _ => sanitized(value),
        };
        out.insert(key.clone(), cleaned);
    }
    for kind in (map.get("type"))
        .into_iter()
        .filter_map(Value::as_array)
        .flatten()
    {
        match kind.as_str() {
            Some("null") => {
                out.insert("nullable".to_owned(), Value::Bool(true));
            }
            Some(name) if !out.contains_key("type") => {
                out.insert("type".to_owned(), Value::String(name.to_owned()));
            }
            _ => {}
        }
    }
    // `items` describes an array and `properties` an object; either beside the wrong type is a
    // 400, and a union that collapsed to one type leaves the other one behind.
    match out.get("type").and_then(Value::as_str) {
        Some("array") => {
            out.remove("properties");
        }
        Some(_) => {
            out.remove("items");
        }
        None => {}
    }
    Value::Object(out)
}

fn tool_config(choice: &ToolChoice) -> Option<Value> {
    match choice {
        ToolChoice::Auto => None,
        ToolChoice::None => Some(json!({"mode": "NONE"})),
        ToolChoice::Tool(forced) => Some(json!({
            "mode": "ANY",
            "allowedFunctionNames": [forced.as_str()],
        })),
    }
}

fn wire_model(model: &Model, effort: Option<Effort>) -> &str {
    let effective = model.clamp_effort(effort.unwrap_or_default());
    if let Some(mapped) = crate::openai::mapped_effort(model, effective)
        && mapped
            .strip_prefix(&model.id)
            .is_some_and(|rest| rest.starts_with('-'))
    {
        return mapped;
    }
    &model.id
}

fn thinking_config(model: &Model, effort: Option<Effort>, wire_id: &str) -> Option<Value> {
    if !model.reasoning {
        return None;
    }
    if wire_id != model.id {
        return Some(json!({"includeThoughts": true}));
    }
    let effort = effort.filter(|effort| !matches!(effort, Effort::Off))?;
    let level = crate::openai::mapped_effort(model, effort)?;
    Some(json!({"includeThoughts": true, "thinkingLevel": level}))
}

fn usage_of(raw: &Value, model: &Model) -> Usage {
    let prompt = raw
        .get("promptTokenCount")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let cached = raw
        .get("cachedContentTokenCount")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let candidates = raw
        .get("candidatesTokenCount")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let thoughts = raw.get("thoughtsTokenCount").and_then(Value::as_i64);
    let input = prompt.saturating_sub(cached);
    let mut usage = Usage::zero();
    usage.input = input;
    usage.cache_read = cached;
    usage.output = candidates.saturating_add(thoughts.unwrap_or(0));
    usage.reasoning = thoughts;
    usage.total_tokens = input.saturating_add(cached).saturating_add(usage.output);
    calculate_cost(model, &mut usage);
    usage.unknown = crate::request::nothing_reported(&usage);
    usage
}

fn stop_of(reason: &str, saw_tool: bool) -> (StopReason, Option<String>) {
    match reason {
        "STOP" | "FINISH_REASON_UNSPECIFIED" if saw_tool => (StopReason::ToolUse, None),
        "STOP" | "FINISH_REASON_UNSPECIFIED" => (StopReason::Stop, None),
        "MAX_TOKENS" => (StopReason::Length, None),
        other => (
            StopReason::Error,
            Some(format!("Provider finishReason: {other}")),
        ),
    }
}

pub struct Mapper {
    output: AgentMessage,
    model: Model,
    text_index: Option<usize>,
    thinking_index: Option<usize>,
    calls: usize,
    has_finish: bool,
}

impl Mapper {
    pub fn new(model: &Model) -> Self {
        Self {
            output: crate::request::empty_assistant(model),
            model: model.clone(),
            text_index: None,
            thinking_index: None,
            calls: 0,
            has_finish: false,
        }
    }

    pub fn start_event(&self) -> AssistantMessageEvent {
        AssistantMessageEvent::Start {
            partial: self.output.clone(),
        }
    }

    /// The host may answer bare or wrapped in `response`; both carry the same frame.
    pub fn push_frame(&mut self, frame: &Value) -> Vec<AssistantMessageEvent> {
        let mut events = Vec::new();
        let frame = frame.get("response").unwrap_or(frame);
        if let Some(error) = frame.get("error").filter(|error| error.is_object())
            && let AgentMessage::Assistant {
                stop_reason,
                raw_stop_reason,
                error_message,
                ..
            } = &mut self.output
        {
            let text = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("provider error");
            *stop_reason = StopReason::Error;
            *raw_stop_reason = Some(RAW_STOP_IN_BAND_ERROR.to_owned());
            *error_message = Some(text.to_owned());
            self.has_finish = true;
        }
        if let Some(usage) = frame.get("usageMetadata").filter(|value| value.is_object()) {
            let usage = usage_of(usage, &self.model);
            if let AgentMessage::Assistant {
                usage: output_usage,
                ..
            } = &mut self.output
            {
                *output_usage = usage;
            }
        }
        let Some(candidate) = frame
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|candidates| candidates.first())
        else {
            return events;
        };
        if let Some(parts) = candidate
            .get("content")
            .and_then(|content| content.get("parts"))
            .and_then(Value::as_array)
        {
            for part in parts {
                self.on_part(part, &mut events);
            }
        }
        if let Some(reason) = candidate.get("finishReason").and_then(Value::as_str) {
            let (stop_reason, error_message) = stop_of(reason, self.calls > 0);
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
            self.has_finish = true;
        }
        events
    }

    fn on_part(&mut self, part: &Value, events: &mut Vec<AssistantMessageEvent>) {
        if part.get("thought").and_then(Value::as_bool) == Some(true) {
            if let Some(text) = part.get("text").and_then(Value::as_str)
                && !text.is_empty()
            {
                self.on_thinking(text, events);
            }
            return;
        }
        if let Some(call) = part.get("functionCall") {
            self.on_call(part, call, events);
            return;
        }
        if let Some(text) = part.get("text").and_then(Value::as_str)
            && !text.is_empty()
        {
            self.on_text(text, events);
        }
    }

    fn on_text(&mut self, text: &str, events: &mut Vec<AssistantMessageEvent>) {
        crate::delta::push_text(&mut self.output, &mut self.text_index, text, events);
    }

    fn on_thinking(&mut self, text: &str, events: &mut Vec<AssistantMessageEvent>) {
        crate::delta::push_thinking(
            &mut self.output,
            &mut self.thinking_index,
            text,
            None,
            events,
        );
    }

    fn on_call(&mut self, part: &Value, call: &Value, events: &mut Vec<AssistantMessageEvent>) {
        let name = call.get("name").and_then(Value::as_str).unwrap_or("");
        if name.is_empty() {
            return;
        }
        let arguments = call
            .get("args")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let rendered = serde_json::to_string(&Value::Object(arguments.clone())).unwrap_or_default();
        let id = call
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("call_{}", self.calls));
        let signature = part
            .get("thoughtSignature")
            .or_else(|| call.get("thoughtSignature"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let content_index = push_assistant_block(
            &mut self.output,
            Content::ToolCall {
                id,
                name: name.to_owned(),
                arguments,
                thought_signature: signature,
                namespace: None,
            },
        );
        self.calls += 1;
        events.push(AssistantMessageEvent::ToolCallStart {
            content_index,
            name: Some(name.to_owned()),
        });
        events.push(AssistantMessageEvent::ToolCallDelta {
            content_index,
            delta: rendered,
        });
    }

    pub fn fail(&mut self, message: &str) -> AssistantMessageEvent {
        crate::request::fail_message(&mut self.output, message)
    }

    pub fn finish(mut self) -> Vec<AssistantMessageEvent> {
        let mut events = content_end_events(&mut self.output, |_| true);
        if !self.has_finish {
            events.push(crate::request::fail_message(
                &mut self.output,
                "Stream ended without finishReason",
            ));
            return events;
        }
        events.push(crate::request::terminal_event(self.output));
        events
    }
}

pub fn stream(
    model: &Model,
    context: &LlmContext,
    key: &str,
    project: Option<&str>,
    options: &CloudcodeOptions,
) -> Receiver<AssistantMessageEvent> {
    let body = build_body(model, context, project, options);
    let held = project.map(str::to_owned);
    crate::request::spawn_stream(
        |model, message| Mapper::new(model).fail(message),
        model,
        body,
        crate::request::WireOwned {
            api_key: key.to_owned(),
            proxy: options.proxy.clone(),
            stop: options.stop.clone(),
            extra: Vec::new(),
            codex_turn_state: None,
            codex_compress_body: false,
            oauth: options.oauth,
            settle: None,
        },
        move |model, body, wire, sender| match held.as_deref() {
            Some(_) => stream::run_request(model, body, wire, sender),
            None => {
                let mut mapper = Mapper::new(model);
                let event = mapper.fail(
                    "antigravity: this credential carries no Cloud Code project; run: yi login antigravity",
                );
                let _ = sender.blocking_send(event);
                Ok(())
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use yi_types::message::UserContent;
    use yi_types::model::{ModelCost, Reuse, Ttl};

    fn model() -> Model {
        Model {
            id: "gemini-4-carbon".to_owned(),
            name: "Gemini 4 Carbon".to_owned(),
            api: "cloudcode".to_owned(),
            provider: "antigravity".to_owned(),
            base_url: "https://cloudcode-pa.googleapis.com".to_owned(),
            reasoning: true,
            input: vec!["text".to_owned(), "image".to_owned()],
            cost: ModelCost::free(),
            context_window: 1_048_576,
            max_tokens: 32_768,
            compat: None,
            thinking_level_map: Some(json!({"off": null, "low": "LOW", "high": "HIGH"})),
            headers: None,
            read_timeout_secs: None,
        }
    }

    fn context() -> LlmContext {
        LlmContext {
            cache_ttl: Ttl::Min5,
            cache_tail: true,
            system_prompt: "be terse".to_owned(),
            messages: vec![AgentMessage::user_input(
                UserContent::Text("hi".to_owned()),
                0,
            )],
            transient: Vec::new(),
            schema: None,
            shared_through: None,
            reuse: Reuse::Loop,
            tools: Some(vec![ToolDef {
                name: "read".to_owned(),
                description: "read a file".to_owned(),
                parameters: json!({
                    "$schema": "https://json-schema.org/draft/2020-12/schema",
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {"path": {"type": "string"}},
                    "required": ["path"],
                }),
                freeform: None,
            }]),
            tool_choice: None,
        }
    }

    fn assistant(output: &AgentMessage) -> Result<&AgentMessage, String> {
        match output {
            message @ AgentMessage::Assistant { .. } => Ok(message),
            _ => Err("the turn is not an assistant message".to_owned()),
        }
    }

    fn usage_of_turn(output: &AgentMessage) -> Result<Usage, String> {
        match assistant(output)? {
            AgentMessage::Assistant { usage, .. } => Ok(usage.clone()),
            _ => Err("not an assistant turn".to_owned()),
        }
    }

    #[test]
    fn the_envelope_carries_the_project_the_model_and_the_instructions()
    -> Result<(), Box<dyn std::error::Error>> {
        let body = build_body(
            &model(),
            &context(),
            Some("yi-9f2c"),
            &CloudcodeOptions::default(),
        );
        let value: Value = serde_json::from_str(&body.to_string())?;
        assert_eq!(value["project"], json!("yi-9f2c"));
        assert_eq!(value["model"], json!("gemini-4-carbon"));
        assert_eq!(value["requestType"], json!("agent"));
        assert_eq!(value["userAgent"], json!("antigravity"));
        assert_eq!(
            value["request"]["systemInstruction"]["parts"][0]["text"],
            json!("be terse")
        );
        assert_eq!(value["request"]["contents"][0]["role"], json!("user"));
        assert_eq!(
            value["request"]["contents"][0]["parts"][0]["text"],
            json!("hi")
        );
        let declaration = &value["request"]["tools"][0]["functionDeclarations"][0];
        assert_eq!(declaration["name"], json!("read"));
        assert!(declaration["parameters"].get("$schema").is_none());
        assert!(
            declaration["parameters"]
                .get("additionalProperties")
                .is_none()
        );
        assert_eq!(
            declaration["parameters"]["properties"]["path"]["type"],
            json!("string")
        );
        Ok(())
    }

    #[test]
    fn a_tool_result_is_answered_by_name_in_the_same_user_turn()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut context = context();
        context.messages.push(AgentMessage::Assistant {
            content: vec![Content::ToolCall {
                id: "call_1".to_owned(),
                name: "read".to_owned(),
                arguments: json!({"path": "README.md"})
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
                thought_signature: Some("sig".to_owned()),
                namespace: None,
            }],
            api: "cloudcode".to_owned(),
            provider: "antigravity".to_owned(),
            model: "gemini-4-carbon".to_owned(),
            response_model: None,
            response_id: None,
            diagnostics: None,
            usage: Usage::zero(),
            stop_reason: StopReason::ToolUse,
            deferred: None,
            error_message: None,
            raw_stop_reason: None,
            end_turn: None,
            timestamp: 0,
        });
        context.messages.push(AgentMessage::ToolResult {
            tool_call_id: "call_1".to_owned(),
            tool_name: "read".to_owned(),
            content: vec![Content::Text {
                text: "the file".to_owned(),
                text_signature: None,
            }],
            details: None,
            usage: None,
            added_tool_names: None,
            is_error: false,
            timestamp: 0,
        });
        let body = build_body(
            &model(),
            &context,
            Some("yi-9f2c"),
            &CloudcodeOptions::default(),
        );
        let value: Value = serde_json::from_str(&body.to_string())?;
        let parts = &value["request"]["contents"][1]["parts"][0];
        assert_eq!(parts["functionCall"]["name"], json!("read"));
        assert_eq!(parts["thoughtSignature"], json!("sig"));
        let answer = &value["request"]["contents"][2];
        assert_eq!(answer["role"], json!("user"));
        assert_eq!(
            answer["parts"][0]["functionResponse"]["name"],
            json!("read")
        );
        assert_eq!(
            answer["parts"][0]["functionResponse"]["response"]["result"],
            json!("the file")
        );
        Ok(())
    }

    #[test]
    fn a_frame_streams_its_thought_then_its_text_and_books_the_usage()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut mapper = Mapper::new(&model());
        let events = mapper.push_frame(&json!({
            "candidates": [{"content": {"role": "model", "parts": [
                {"text": "weighing", "thought": true},
                {"text": "15"},
            ]}, "index": 0}],
            "usageMetadata": {
                "promptTokenCount": 100,
                "cachedContentTokenCount": 40,
                "candidatesTokenCount": 20,
                "thoughtsTokenCount": 5,
            },
        }));
        let names: Vec<&str> = events
            .iter()
            .filter_map(|event| match event {
                AssistantMessageEvent::ThinkingStart { .. } => Some("thinking-start"),
                AssistantMessageEvent::ThinkingDelta { .. } => Some("thinking-delta"),
                AssistantMessageEvent::TextStart { .. } => Some("text-start"),
                AssistantMessageEvent::TextDelta { .. } => Some("text-delta"),
                _ => None,
            })
            .collect();
        assert_eq!(
            names,
            [
                "thinking-start",
                "thinking-delta",
                "text-start",
                "text-delta"
            ]
        );
        let usage = usage_of_turn(&mapper.output)?;
        assert_eq!(
            (usage.input, usage.cache_read, usage.output),
            (60, 40, 25),
            "prompt minus cached, cached, candidates plus thoughts"
        );
        Ok(())
    }

    #[test]
    fn a_function_call_ends_the_turn_as_tool_use_with_its_arguments()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut mapper = Mapper::new(&model());
        mapper.push_frame(&json!({
            "candidates": [{"content": {"role": "model", "parts": [
                {"functionCall": {"name": "read", "args": {"path": "README.md"}},
                 "thoughtSignature": "sig"},
            ]}, "finishReason": "STOP"}],
        }));
        let events = mapper.finish();
        let call = events
            .iter()
            .find_map(|event| match event {
                AssistantMessageEvent::ToolCallEnd { tool_call, .. } => Some(tool_call.clone()),
                _ => None,
            })
            .ok_or("the turn ended without a tool call")?;
        match call {
            Content::ToolCall {
                name,
                arguments,
                thought_signature,
                ..
            } => {
                assert_eq!(name, "read");
                assert_eq!(
                    arguments.get("path").and_then(Value::as_str),
                    Some("README.md")
                );
                assert_eq!(thought_signature.as_deref(), Some("sig"));
            }
            _ => return Err("the ended call is not a tool call".into()),
        }
        let reason = events
            .iter()
            .find_map(|event| match event {
                AssistantMessageEvent::Done { reason, .. } => Some(reason.clone()),
                _ => None,
            })
            .ok_or("the turn never reported done")?;
        assert_eq!(reason, StopReason::ToolUse);
        Ok(())
    }

    #[test]
    fn a_max_tokens_finish_ends_the_turn_as_a_length_stop() -> Result<(), Box<dyn std::error::Error>>
    {
        let mut mapper = Mapper::new(&model());
        mapper.push_frame(&json!({
            "candidates": [{"content": {"role": "model", "parts": [{"text": "half a"}]},
                            "finishReason": "MAX_TOKENS"}],
        }));
        let reason = mapper
            .finish()
            .iter()
            .find_map(|event| match event {
                AssistantMessageEvent::Done { reason, .. } => Some(reason.clone()),
                _ => None,
            })
            .ok_or("the turn never reported done")?;
        assert_eq!(reason, StopReason::Length);
        Ok(())
    }

    #[test]
    fn parallel_calls_without_an_id_each_get_their_own() -> Result<(), Box<dyn std::error::Error>> {
        let mut mapper = Mapper::new(&model());
        mapper.push_frame(&json!({
            "candidates": [{"content": {"role": "model", "parts": [
                {"functionCall": {"name": "read", "args": {"path": "a"}}},
                {"functionCall": {"name": "read", "args": {"path": "b"}}},
                {"functionCall": {"name": "read", "args": {"path": "c"}}},
            ]}, "finishReason": "STOP"}],
        }));
        let ids: Vec<String> = mapper
            .finish()
            .iter()
            .filter_map(|event| match event {
                AssistantMessageEvent::ToolCallEnd {
                    tool_call: Content::ToolCall { id, .. },
                    ..
                } => Some(id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(ids, ["call_0", "call_1", "call_2"]);
        Ok(())
    }

    #[test]
    fn a_tiered_family_sends_its_tier_model_id_without_a_second_thinking_level()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut tiered = model();
        tiered.id = "gemini-4-neon".to_owned();
        tiered.thinking_level_map = Some(json!({
            "off": null,
            "minimal": null,
            "low": "gemini-4-neon-low",
            "medium": "gemini-4-neon-medium",
            "high": "gemini-4-neon-high",
            "xhigh": "gemini-4-neon-xhigh",
            "max": null,
        }));
        let options = CloudcodeOptions {
            effort: Some(Effort::High),
            ..CloudcodeOptions::default()
        };
        let body = build_body(&tiered, &context(), Some("yi-9f2c"), &options);
        let value: Value = serde_json::from_str(&body.to_string())?;
        assert_eq!(value["model"], json!("gemini-4-neon-high"));
        assert_eq!(
            value["request"]["generationConfig"]["thinkingConfig"],
            json!({"includeThoughts": true})
        );
        let fallback = build_body(
            &tiered,
            &context(),
            Some("yi-9f2c"),
            &CloudcodeOptions::default(),
        );
        let fallback_value: Value = serde_json::from_str(&fallback.to_string())?;
        assert_eq!(fallback_value["model"], json!("gemini-4-neon-medium"));
        Ok(())
    }
}
