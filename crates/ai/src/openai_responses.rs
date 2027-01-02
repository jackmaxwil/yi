use serde_json::{Map, Value, json};
use tokio::sync::mpsc::{Receiver, Sender};
use yi_types::event::AssistantMessageEvent;
use yi_types::message::{AgentMessage, Content, StopReason};
use yi_types::model::{LlmContext, Model};

mod encode;

use crate::breakpoints::Encoded;
use crate::catalog::calculate_cost;
use crate::json_salvage::{parse_json_with_repair, parse_streaming_json};
use crate::openai::OpenAiOptions;
use crate::request::{assistant_content_mut, content_end_events};
pub use encode::{build_params, normalize_responses_tool_call_id};
use encode::{combined_id, freeform_arguments};

fn parse_usage(raw: &Value, model: &Model) -> yi_types::message::Usage {
    let get = |value: &Value, key: &str| value.get(key).and_then(Value::as_i64).unwrap_or(0);
    let prompt = get(raw, "input_tokens");
    let details = raw.get("input_tokens_details");
    let detail = |key: &str| {
        details
            .and_then(|value| value.get(key))
            .and_then(Value::as_i64)
            .unwrap_or(0)
    };
    let cache_read = detail("cached_tokens");
    let cache_write = detail("cache_write_tokens");
    let output = get(raw, "output_tokens");
    let mut usage = yi_types::message::Usage::zero();
    usage.input = prompt
        .saturating_sub(cache_read)
        .saturating_sub(cache_write);
    usage.output = output;
    usage.cache_read = cache_read;
    usage.cache_write = cache_write;
    usage.reasoning = raw
        .get("output_tokens_details")
        .and_then(|details| details.get("reasoning_tokens"))
        .and_then(Value::as_i64);
    usage.total_tokens = usage
        .input
        .saturating_add(output)
        .saturating_add(cache_read)
        .saturating_add(cache_write);
    calculate_cost(model, &mut usage);
    usage.unknown = crate::request::nothing_reported(&usage);
    usage
}

struct ToolSlot {
    content_index: usize,
    item_id: String,
    call_id: String,
    ended: bool,
    partial_args: String,
    freeform: bool,
}

pub struct EventMapper {
    output: AgentMessage,
    model: Model,
    text_index: Option<usize>,
    thinking_index: Option<usize>,
    tools: Vec<ToolSlot>,
    completed: bool,
    failed: bool,
    closed: bool,
    refusal: String,
}

impl EventMapper {
    pub fn new(model: &Model) -> Self {
        Self {
            output: crate::request::empty_assistant(model),
            model: model.clone(),
            text_index: None,
            thinking_index: None,
            tools: Vec::new(),
            completed: false,
            failed: false,
            closed: false,
            refusal: String::new(),
        }
    }

    pub fn start_event(&self) -> AssistantMessageEvent {
        AssistantMessageEvent::Start {
            partial: self.output.clone(),
        }
    }

    fn set_response_id(&mut self, id: &str) {
        if let AgentMessage::Assistant {
            response_id: slot, ..
        } = &mut self.output
            && slot.is_none()
        {
            *slot = Some(id.to_owned());
        }
    }

    fn apply_usage(&mut self, usage: &Value) {
        if let AgentMessage::Assistant {
            usage: output_usage,
            ..
        } = &mut self.output
        {
            *output_usage = parse_usage(usage, &self.model);
        }
    }

    fn set_stop(&mut self, reason: StopReason, error: Option<String>) {
        if let AgentMessage::Assistant {
            stop_reason,
            error_message,
            ..
        } = &mut self.output
        {
            *stop_reason = reason;
            if error.is_some() {
                *error_message = error;
            }
        }
    }

    fn ensure_text(&mut self, events: &mut Vec<AssistantMessageEvent>) -> Option<usize> {
        if let Some(existing) = self.text_index {
            return Some(existing);
        }
        let content = assistant_content_mut(&mut self.output)?;
        let content_index = content.len();
        content.push(Content::Text {
            text: String::new(),
            text_signature: None,
        });
        self.text_index = Some(content_index);
        events.push(AssistantMessageEvent::TextStart { content_index });
        Some(content_index)
    }

    fn ensure_thinking(&mut self, events: &mut Vec<AssistantMessageEvent>) -> Option<usize> {
        if let Some(existing) = self.thinking_index {
            return Some(existing);
        }
        let content = assistant_content_mut(&mut self.output)?;
        let content_index = content.len();
        content.push(Content::Thinking {
            thinking: String::new(),
            thinking_signature: None,
            redacted: None,
            reasoning_field: None,
            reasoning_details: None,
        });
        self.thinking_index = Some(content_index);
        events.push(AssistantMessageEvent::ThinkingStart { content_index });
        Some(content_index)
    }

    fn mark_freeform(&mut self, slot_index: usize) {
        if let Some(slot) = self.tools.get_mut(slot_index) {
            slot.freeform = true;
        }
    }

    /// One handler for a `custom_tool_call` item, streamed open or done.
    fn on_custom_tool_call(
        &mut self,
        item: &Value,
        done: bool,
        events: &mut Vec<AssistantMessageEvent>,
    ) {
        let item_id = item.get("id").and_then(Value::as_str).unwrap_or("");
        let call_id = item.get("call_id").and_then(Value::as_str).unwrap_or("");
        let name = item.get("name").and_then(Value::as_str).unwrap_or("");
        let Some(slot) = self.ensure_tool(item_id, call_id, name, events) else {
            return;
        };
        self.mark_freeform(slot);
        let input = item.get("input").and_then(Value::as_str);
        if done {
            self.end_tool(slot, input, events);
        } else if let Some(input) = input.filter(|input| !input.is_empty()) {
            self.apply_tool_args(slot, input, events);
        }
    }

    fn find_tool(&mut self, item_id: &str, call_id: &str) -> Option<usize> {
        if item_id.is_empty() && call_id.is_empty() {
            return self.tools.iter().rposition(|slot| !slot.ended);
        }
        self.tools.iter().position(|slot| {
            (!item_id.is_empty() && slot.item_id == item_id)
                || (!call_id.is_empty() && slot.call_id == call_id)
        })
    }

    fn ensure_tool(
        &mut self,
        item_id: &str,
        call_id: &str,
        name: &str,
        events: &mut Vec<AssistantMessageEvent>,
    ) -> Option<usize> {
        if let Some(index) = self.find_tool(item_id, call_id) {
            let mut backfill_index = None;
            if let Some(slot) = self.tools.get_mut(index) {
                if slot.item_id.is_empty() && !item_id.is_empty() {
                    slot.item_id = item_id.to_owned();
                }
                if slot.call_id.is_empty() && !call_id.is_empty() {
                    slot.call_id = call_id.to_owned();
                }
                backfill_index = Some(slot.content_index);
            }
            if !name.is_empty()
                && let Some(Content::ToolCall {
                    name: slot_name, ..
                }) = backfill_index.and_then(|content_index| {
                    assistant_content_mut(&mut self.output)
                        .and_then(|content| content.get_mut(content_index))
                })
                && slot_name.is_empty()
            {
                *slot_name = name.to_owned();
            }
            return Some(index);
        }
        self.text_index = None;
        let content = assistant_content_mut(&mut self.output)?;
        let content_index = content.len();
        content.push(Content::ToolCall {
            id: combined_id(call_id, item_id),
            name: name.to_owned(),
            arguments: Map::new(),
            thought_signature: None,
            namespace: None,
        });
        self.tools.push(ToolSlot {
            content_index,
            item_id: item_id.to_owned(),
            call_id: call_id.to_owned(),
            ended: false,
            partial_args: String::new(),
            freeform: false,
        });
        events.push(AssistantMessageEvent::ToolCallStart {
            content_index,
            name: (!name.is_empty()).then(|| name.to_owned()),
        });
        Some(self.tools.len().saturating_sub(1))
    }

    fn append_text(&mut self, delta: &str, events: &mut Vec<AssistantMessageEvent>) {
        if delta.is_empty() {
            return;
        }
        let Some(content_index) = self.ensure_text(events) else {
            return;
        };
        if let Some(Content::Text { text, .. }) = assistant_content_mut(&mut self.output)
            .and_then(|content| content.get_mut(content_index))
        {
            text.push_str(delta);
        }
        events.push(AssistantMessageEvent::TextDelta {
            content_index,
            delta: delta.to_owned(),
        });
    }

    fn append_thinking(&mut self, delta: &str, events: &mut Vec<AssistantMessageEvent>) {
        if delta.is_empty() {
            return;
        }
        let Some(content_index) = self.ensure_thinking(events) else {
            return;
        };
        if let Some(Content::Thinking { thinking, .. }) = assistant_content_mut(&mut self.output)
            .and_then(|content| content.get_mut(content_index))
        {
            thinking.push_str(delta);
        }
        events.push(AssistantMessageEvent::ThinkingDelta {
            content_index,
            delta: delta.to_owned(),
        });
    }

    /// Parse the slot's accumulated arguments (raw text for a freeform slot)
    /// into its tool-call content block; returns the block's index.
    fn materialize_args(&mut self, slot_index: usize) -> Option<usize> {
        let slot = self.tools.get(slot_index)?;
        let parsed = if slot.freeform {
            freeform_arguments(&slot.partial_args)
        } else {
            parse_streaming_json(&slot.partial_args)
        };
        let content_index = slot.content_index;
        let call_id = slot.call_id.clone();
        let item_id = slot.item_id.clone();
        if let Some(Content::ToolCall { id, arguments, .. }) =
            assistant_content_mut(&mut self.output)
                .and_then(|content| content.get_mut(content_index))
        {
            *id = combined_id(&call_id, &item_id);
            *arguments = parsed;
        }
        Some(content_index)
    }

    fn apply_tool_args(
        &mut self,
        slot_index: usize,
        chunk: &str,
        events: &mut Vec<AssistantMessageEvent>,
    ) {
        let Some(slot) = self.tools.get_mut(slot_index) else {
            return;
        };
        if slot.ended {
            return;
        }
        slot.partial_args.push_str(chunk);
        events.push(AssistantMessageEvent::ToolCallDelta {
            content_index: slot.content_index,
            delta: chunk.to_owned(),
        });
    }

    fn settle_open_calls(&mut self) {
        for slot_index in 0..self.tools.len() {
            if self.tools.get(slot_index).is_some_and(|slot| !slot.ended) {
                let _ = self.materialize_args(slot_index);
            }
        }
    }

    fn end_tool(
        &mut self,
        slot_index: usize,
        arguments: Option<&str>,
        events: &mut Vec<AssistantMessageEvent>,
    ) {
        if let Some(slot) = self.tools.get_mut(slot_index) {
            if slot.ended {
                return;
            }
            if let Some(arguments) = arguments {
                slot.partial_args = arguments.to_owned();
            }
            slot.ended = true;
            let Some(content_index) = self.materialize_args(slot_index) else {
                return;
            };
            if let Some(tool_call) = assistant_content_mut(&mut self.output)
                .and_then(|content| content.get(content_index))
                .cloned()
            {
                events.push(AssistantMessageEvent::ToolCallEnd {
                    content_index,
                    tool_call,
                });
            }
        }
    }

    fn on_item_added(&mut self, item: &Value, events: &mut Vec<AssistantMessageEvent>) {
        match item.get("type").and_then(Value::as_str) {
            Some("reasoning") => self.thinking_index = None,
            Some("function_call") => {
                let item_id = item.get("id").and_then(Value::as_str).unwrap_or("");
                let call_id = item.get("call_id").and_then(Value::as_str).unwrap_or("");
                let name = item.get("name").and_then(Value::as_str).unwrap_or("");
                let _ = self.ensure_tool(item_id, call_id, name, events);
            }
            Some("custom_tool_call") => self.on_custom_tool_call(item, false, events),
            Some("message") => {
                if let Some(id) = item.get("id").and_then(Value::as_str)
                    && let Some(content_index) = self.ensure_text(events)
                    && let Some(Content::Text { text_signature, .. }) =
                        assistant_content_mut(&mut self.output)
                            .and_then(|content| content.get_mut(content_index))
                {
                    *text_signature = Some(id.to_owned());
                }
            }
            _ => {}
        }
    }

    fn on_item_done(&mut self, item: &Value, events: &mut Vec<AssistantMessageEvent>) {
        if item.get("type").and_then(Value::as_str) == Some("custom_tool_call") {
            self.on_custom_tool_call(item, true, events);
            return;
        }
        if item.get("type").and_then(Value::as_str) != Some("reasoning") {
            return;
        }
        let Some(content_index) = self.ensure_thinking(events) else {
            return;
        };
        if let Some(Content::Thinking {
            thinking_signature, ..
        }) = assistant_content_mut(&mut self.output)
            .and_then(|content| content.get_mut(content_index))
        {
            *thinking_signature = Some(item.to_string());
        }
    }

    fn on_completed(&mut self, response: &Value, force_length: bool) {
        if let Some(id) = response.get("id").and_then(Value::as_str) {
            self.set_response_id(id);
        }
        if let Some(usage) = response.get("usage") {
            self.apply_usage(usage);
        }
        let has_tools = assistant_content_mut(&mut self.output)
            .map(|content| {
                content
                    .iter()
                    .any(|block| matches!(block, Content::ToolCall { .. }))
            })
            .unwrap_or(false);
        let reason = if force_length {
            StopReason::Length
        } else if has_tools {
            StopReason::ToolUse
        } else {
            StopReason::Stop
        };
        if self.refusal.is_empty() {
            self.set_stop(reason, None);
        } else {
            // Incident: `response.refusal.*` ended the turn as an empty Stop and the loop read it
            // as an answer with no text; the refusal is the provider's answer, named.
            self.set_stop(
                StopReason::Error,
                Some(format!("The model refused: {}", self.refusal)),
            );
        }
        self.completed = true;
    }

    fn on_failed(&mut self, payload: &Value) -> AssistantMessageEvent {
        let message = payload
            .pointer("/error/message")
            .or_else(|| payload.pointer("/response/error/message"))
            .or_else(|| payload.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("response.failed");
        self.settle_open_calls();
        self.failed = true;
        crate::request::fail_message(&mut self.output, message)
    }

    pub fn push(&mut self, payload: &Value) -> Vec<AssistantMessageEvent> {
        let kind = payload.get("type").and_then(Value::as_str).unwrap_or("");
        let mut events = Vec::new();
        match kind {
            "response.created" => {
                if let Some(id) = payload
                    .pointer("/response/id")
                    .or_else(|| payload.get("id"))
                    .and_then(Value::as_str)
                {
                    self.set_response_id(id);
                }
            }
            "response.output_text.delta" => {
                if let Some(delta) = payload.get("delta").and_then(Value::as_str) {
                    self.append_text(delta, &mut events);
                }
            }
            "response.reasoning_text.delta" | "response.reasoning_summary_text.delta" => {
                if let Some(delta) = payload.get("delta").and_then(Value::as_str) {
                    self.append_thinking(delta, &mut events);
                }
            }
            "response.refusal.delta" => {
                if let Some(delta) = payload.get("delta").and_then(Value::as_str) {
                    self.refusal.push_str(delta);
                }
            }
            "response.refusal.done" => {
                if let Some(refusal) = payload.get("refusal").and_then(Value::as_str) {
                    self.refusal = refusal.to_owned();
                }
            }
            "response.output_item.added" => {
                if let Some(item) = payload.get("item") {
                    self.on_item_added(item, &mut events);
                }
            }
            "response.output_item.done" => {
                if let Some(item) = payload.get("item") {
                    self.on_item_done(item, &mut events);
                }
            }
            "response.custom_tool_call_input.delta" => {
                let item_id = payload.get("item_id").and_then(Value::as_str).unwrap_or("");
                let call_id = payload.get("call_id").and_then(Value::as_str).unwrap_or("");
                let Some(slot) = self.ensure_tool(item_id, call_id, "", &mut events) else {
                    return events;
                };
                self.mark_freeform(slot);
                if let Some(delta) = payload.get("delta").and_then(Value::as_str) {
                    self.apply_tool_args(slot, delta, &mut events);
                }
            }
            "response.custom_tool_call_input.done" => {
                let item_id = payload.get("item_id").and_then(Value::as_str).unwrap_or("");
                let call_id = payload.get("call_id").and_then(Value::as_str).unwrap_or("");
                let Some(slot) = self.ensure_tool(item_id, call_id, "", &mut events) else {
                    return events;
                };
                self.mark_freeform(slot);
                self.end_tool(
                    slot,
                    payload.get("input").and_then(Value::as_str),
                    &mut events,
                );
            }
            "response.function_call_arguments.delta" => {
                let item_id = payload.get("item_id").and_then(Value::as_str).unwrap_or("");
                let Some(slot) = self.ensure_tool(item_id, "", "", &mut events) else {
                    return events;
                };
                if let Some(delta) = payload.get("delta").and_then(Value::as_str) {
                    self.apply_tool_args(slot, delta, &mut events);
                }
            }
            "response.function_call_arguments.done" => {
                let item_id = payload.get("item_id").and_then(Value::as_str).unwrap_or("");
                let call_id = payload.get("call_id").and_then(Value::as_str).unwrap_or("");
                let name = payload.get("name").and_then(Value::as_str).unwrap_or("");
                let Some(slot) = self.ensure_tool(item_id, call_id, name, &mut events) else {
                    return events;
                };
                self.end_tool(
                    slot,
                    payload.get("arguments").and_then(Value::as_str),
                    &mut events,
                );
            }
            "response.completed" => {
                if let Some(response) = payload.get("response") {
                    self.on_completed(response, false);
                }
            }
            "response.incomplete" => {
                if let Some(response) = payload.get("response") {
                    self.on_completed(response, true);
                }
            }
            "response.failed" | "error" => {
                events.push(self.on_failed(payload));
            }
            _ => {}
        }
        events
    }

    pub fn finish(&mut self) -> Vec<AssistantMessageEvent> {
        if self.closed {
            return Vec::new();
        }
        self.settle_open_calls();
        self.closed = true;
        if self.failed {
            return Vec::new();
        }
        let mut events = Vec::new();
        if !self.completed {
            events.push(crate::request::fail_message(
                &mut self.output,
                "Stream ended without response.completed",
            ));
            return events;
        }
        crate::leak::recover_in(&mut self.output);
        let mut events = content_end_events(&mut self.output, |content_index| {
            !self
                .tools
                .iter()
                .any(|slot| slot.content_index == content_index && slot.ended)
        });
        events.push(crate::request::terminal_event(self.output.clone()));
        events
    }

    pub fn fail(&mut self, message: &str) -> AssistantMessageEvent {
        self.settle_open_calls();
        self.failed = true;
        crate::request::fail_message(&mut self.output, message)
    }
}

fn run_request(
    model: &Model,
    body: &Encoded,
    wire: crate::request::Wire<'_>,
    sender: &Sender<AssistantMessageEvent>,
) -> Result<(), String> {
    let url = format!("{}/responses", model.base_url);
    let mut mapper = EventMapper::new(model);
    let _ = sender.blocking_send(mapper.start_event());
    if is_codex_websocket(model) {
        if let Err(message) = run_websocket_request(model, body, wire, sender, &mut mapper) {
            let _ = sender.blocking_send(mapper.fail(&crate::request::auth_hint(
                &message,
                wire.oauth,
                &model.provider,
            )));
        }
        return Ok(());
    }
    let retried = crate::request::waiting(sender);
    let stripped = crate::request::Stripped::default();
    let retry = crate::request::Retry::new(model.read_timeout(), wire.stop, &retried);
    let resent = match crate::request::pump_sse_with_resend(
        wire.stop,
        &retry,
        || crate::request::openai_bearer_post(&url, model, body, wire, &retry, &stripped),
        |sse| {
            if sse.data == "[DONE]" {
                return Ok(true);
            }
            let data = sse.data.trim();
            if data.is_empty() {
                return Ok(true);
            }
            let mut payload = parse_json_with_repair(data)
                .map_err(|error| format!("Could not parse Responses SSE event: {error}"))?;
            if payload.get("type").is_none()
                && let Some(kind) = sse.event.as_deref().filter(|kind| !kind.is_empty())
            {
                payload["type"] = json!(kind);
            }
            for item in mapper.push(&payload) {
                let _ = sender.blocking_send(item);
            }
            if mapper.failed || mapper.completed {
                for item in mapper.finish() {
                    let _ = sender.blocking_send(item);
                }
                return Ok(false);
            }
            Ok(true)
        },
    ) {
        Ok(resent) => resent,
        // Incident: an error after the first delta threw the turn away, because the fresh mapper in
        // `stream` was failed instead of this one; the text and usage were billed.
        Err(message) => {
            let _ = sender.blocking_send(mapper.fail(&crate::request::auth_hint(
                &message,
                wire.oauth,
                &model.provider,
            )));
            return Ok(());
        }
    };
    crate::request::note_reply(&mut mapper.output, resent, &stripped);
    for item in mapper.finish() {
        let _ = sender.blocking_send(item);
    }
    Ok(())
}

fn is_codex_websocket(model: &Model) -> bool {
    model.provider == "openai-codex"
        && model.base_url.trim_end_matches('/') == "https://chatgpt.com/backend-api/codex"
}

fn websocket_header<'a>(extra: &'a [(String, String)], name: &str) -> Option<&'a str> {
    extra
        .iter()
        .find(|(current, _)| current.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
        .filter(|value| !value.is_empty())
}

fn resolved_header(extra: &[(String, String)], model: &Model, name: &str) -> Option<String> {
    if let Some(overlay) = model.headers.as_ref().and_then(Value::as_object)
        && let Some(value) = overlay
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .and_then(|(_, value)| value.as_str())
    {
        return (!value.is_empty()).then(|| value.to_owned());
    }
    websocket_header(extra, name).map(str::to_owned)
}

fn installation_id(extra: &[(String, String)], model: &Model) -> Option<String> {
    let metadata: Value =
        serde_json::from_str(&resolved_header(extra, model, "x-codex-turn-metadata")?).ok()?;
    metadata.get("installation_id")?.as_str().map(str::to_owned)
}

fn codex_websocket_headers(model: &Model, wire: crate::request::Wire<'_>) -> Vec<(String, String)> {
    let extra = wire.extra;
    let mut headers = Vec::new();
    let mut push = |name: &str, value: &str| {
        headers.push((name.to_owned(), value.to_owned()));
    };
    if let Some(value) = resolved_header(extra, model, "cookie") {
        push("cookie", &value);
    }
    if let Some(value) = resolved_header(extra, model, "chatgpt-account-id") {
        push("chatgpt-account-id", &value);
    }
    let authorization = resolved_header(extra, model, "authorization")
        .unwrap_or_else(|| format!("Bearer {}", wire.api_key));
    push("authorization", &authorization);
    if let Some(value) = resolved_header(extra, model, "user-agent") {
        push("user-agent", &value);
    }
    if let Some(value) = resolved_header(extra, model, "originator") {
        push("originator", &value);
    }
    if let Some(value) = installation_id(extra, model) {
        push("x-codex-installation-id", &value);
    }
    for name in [
        "version",
        "x-codex-exclude-stream-fields",
        "x-codex-exclude",
        "x-codex-beta-features",
        "x-client-request-id",
        "session-id",
        "thread-id",
        "x-codex-window-id",
        "x-codex-turn-metadata",
        "x-codex-routing-hint",
    ] {
        if let Some(value) = resolved_header(extra, model, name) {
            push(name, &value);
        }
    }
    push("openai-beta", "responses_websockets=2026-02-06");
    for name in [
        "OpenAI-Organization",
        "OpenAI-Project",
        "x-openai-internal-codex-residency",
        "x-openai-subagent",
    ] {
        if let Some(value) = resolved_header(extra, model, name) {
            push(name, &value);
        }
    }
    headers
}

fn websocket_payload(model: &Model, body: &Encoded) -> Result<String, String> {
    let raw = body.to_string();
    let value = parse_json_with_repair(&raw)
        .map_err(|error| format!("Could not serialize Responses WebSocket request: {error}"))?;
    let Value::Object(map) = value else {
        return Err("Responses WebSocket request must be a JSON object".to_owned());
    };
    let mut ordered = serde_json::Map::new();
    ordered.insert("type".to_owned(), json!("response.create"));
    for (key, value) in map {
        if key != "type" {
            ordered.insert(key, value);
        }
    }
    if model.use_responses_lite() {
        ordered.insert(
            "client_metadata".to_owned(),
            json!({"ws_request_header_x_openai_internal_codex_responses_lite": "true"}),
        );
    }
    serde_json::to_string(&Value::Object(ordered))
        .map_err(|error| format!("Could not encode Responses WebSocket request: {error}"))
}

fn run_websocket_request(
    model: &Model,
    body: &Encoded,
    wire: crate::request::Wire<'_>,
    sender: &Sender<AssistantMessageEvent>,
    mapper: &mut EventMapper,
) -> Result<(), String> {
    let base = model.base_url.trim_end_matches('/');
    let url = format!("{base}/responses");
    let headers = codex_websocket_headers(model, wire);
    let open = || {
        crate::websocket::connect(&url, &headers, wire.proxy, model.read_timeout()).map_err(
            |error| match error {
                crate::websocket::ConnectError::Rejected(status, text) => {
                    format!("HTTP {status}: WebSocket handshake rejected {text}")
                }
                crate::websocket::ConnectError::Failed(message) => message,
            },
        )
    };
    let payload = websocket_payload(model, body)?;
    let key = format!("{url} {headers:?} {:?}", wire.proxy);
    let held = crate::websocket::take_idle(&key);
    let mut reused = held.is_some();
    let mut connection = held.map_or_else(open, Ok)?;
    let asked = std::time::Instant::now();
    let mut sent = connection.send_text(&payload);
    while !(crate::request::stopped(wire.stop) || mapper.failed || mapper.completed) {
        let text = match sent.and_then(|()| connection.recv_text()) {
            Ok(text) => text,
            // The server may have closed a held socket. A read that timed out is not resent: that
            // request may still be running and billed.
            Err(_) if crate::request::stopped(wire.stop) => break,
            Err(_) if reused && asked.elapsed() < model.read_timeout() => {
                reused = false;
                connection = open()?;
                sent = connection.send_text(&payload);
                continue;
            }
            Err(message) => return Err(message),
        };
        (sent, reused) = (Ok(()), false);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let payload = parse_json_with_repair(trimmed)
            .map_err(|error| format!("Could not parse Responses WebSocket event: {error}"))?;
        for item in mapper.push(&payload) {
            let _ = sender.blocking_send(item);
        }
    }
    if mapper.completed && !mapper.failed {
        crate::websocket::keep_idle(key, connection);
    }
    for item in mapper.finish() {
        let _ = sender.blocking_send(item);
    }
    Ok(())
}

pub fn stream(
    model: &Model,
    context: &LlmContext,
    options: &OpenAiOptions,
    api_key: &str,
) -> Receiver<AssistantMessageEvent> {
    crate::request::spawn_stream(
        |model, message| EventMapper::new(model).fail(message),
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
            settle: None,
        },
        run_request,
    )
}

#[cfg(test)]
mod websocket_parity_tests {
    use super::*;
    use yi_types::model::ModelCost;

    fn model(headers: Option<Value>) -> Model {
        Model {
            id: "gpt-5.5".to_owned(),
            name: "Codex".to_owned(),
            api: "openai-responses".to_owned(),
            provider: "openai-codex".to_owned(),
            base_url: "https://chatgpt.com/backend-api/codex".to_owned(),
            reasoning: true,
            input: vec!["text".to_owned()],
            cost: ModelCost::free(),
            context_window: 272_000,
            max_tokens: 128_000,
            compat: None,
            thinking_level_map: None,
            headers,
            read_timeout_secs: None,
        }
    }

    #[test]
    fn only_codex_at_the_codex_base_url_takes_the_websocket() {
        let mut codex = model(None);
        assert!(is_codex_websocket(&codex));
        codex.base_url.push('/');
        assert!(is_codex_websocket(&codex));
        codex.provider = "openai".to_owned();
        assert!(!is_codex_websocket(&codex));
    }

    fn fixture_extra() -> (Vec<(String, String)>, String) {
        let metadata = json!({
            "installation_id": "11111111-1111-4111-8111-111111111111",
            "session_id": "01a27bc1-a9c6-7775-93be-20923890abd5",
            "thread_id": "01a27bc1-a9c6-7775-93be-20923890abd5",
            "agent_name": "/root",
            "turn_id": "01a27bc1-abfe-7d10-8c9f-43fbad83d86e",
            "window_id": "01a27bc1-a9c6-7775-93be-20923890abd5:0",
            "window_number": 0,
            "context_window_id": "01a27bc1-abdf-7400-9909-5112ee83675c",
            "request_kind": "turn",
            "history_initialization": "new",
            "root_turn_id": "01a27bc1-abfe-7d10-8c9f-43fbad83d86e",
            "thread_source": "user",
            "turn_trigger": "exec",
            "sandbox": "seatbelt",
            "sandbox_mode": "read-only",
            "auto_review_enabled": false,
            "node_repl_auto_review_required": false,
            "node_repl_disabled": false,
            "turn_started_at_unix_ms": 1797372619775u64,
            "analytics_enabled": true,
            "model": "gpt-5.5",
            "reasoning_effort": "medium"
        })
        .to_string();
        let user_agent =
            "codex_exec/0.180.0 (Mac OS 27.4.0; arm64) ghostty/1.4.0 (codex_exec; 0.180.0)";
        let extra = vec![
            ("originator".to_owned(), "codex_exec".to_owned()),
            ("user-agent".to_owned(), user_agent.to_owned()),
            (
                "authorization".to_owned(),
                "Bearer fixture-token".to_owned(),
            ),
            ("chatgpt-account-id".to_owned(), "acct-fixture".to_owned()),
            ("version".to_owned(), "0.180.0".to_owned()),
            (
                "x-codex-exclude-stream-fields".to_owned(),
                "delta.sequence_number,reasoning.added.encrypted_content".to_owned(),
            ),
            (
                "x-codex-exclude".to_owned(),
                "tools,usage.attribution".to_owned(),
            ),
            (
                "x-codex-beta-features".to_owned(),
                "remote_compaction_v2".to_owned(),
            ),
            (
                "x-client-request-id".to_owned(),
                "01a27bc1-a9c6-7775-93be-20923890abd5".to_owned(),
            ),
            (
                "session-id".to_owned(),
                "01a27bc1-a9c6-7775-93be-20923890abd5".to_owned(),
            ),
            (
                "thread-id".to_owned(),
                "01a27bc1-a9c6-7775-93be-20923890abd5".to_owned(),
            ),
            (
                "x-codex-window-id".to_owned(),
                "01a27bc1-a9c6-7775-93be-20923890abd5:0".to_owned(),
            ),
            ("x-codex-turn-metadata".to_owned(), metadata),
            (
                "x-codex-routing-hint".to_owned(),
                "model=gpt-5.5".to_owned(),
            ),
            (
                "x-openai-internal-codex-responses-lite".to_owned(),
                "true".to_owned(),
            ),
        ];
        (extra, user_agent.to_owned())
    }

    #[test]
    fn deterministic_websocket_headers_match_codex_fixture_exactly()
    -> Result<(), Box<dyn std::error::Error>> {
        let (extra, user_agent) = fixture_extra();
        let metadata = extra
            .iter()
            .find(|(name, _)| name == "x-codex-turn-metadata")
            .map(|(_, value)| value.clone())
            .ok_or("missing metadata")?;
        let wire = crate::request::Wire {
            api_key: "fallback-token",
            proxy: None,
            stop: None,
            extra: &extra,
            oauth: true,
            codex_turn_state: None,
            codex_compress_body: true,
            settle: None,
        };
        let headers = codex_websocket_headers(&model(None), wire);
        let expected = vec![
            ("chatgpt-account-id".to_owned(), "acct-fixture".to_owned()),
            (
                "authorization".to_owned(),
                "Bearer fixture-token".to_owned(),
            ),
            ("user-agent".to_owned(), user_agent),
            ("originator".to_owned(), "codex_exec".to_owned()),
            (
                "x-codex-installation-id".to_owned(),
                "11111111-1111-4111-8111-111111111111".to_owned(),
            ),
            ("version".to_owned(), "0.180.0".to_owned()),
            (
                "x-codex-exclude-stream-fields".to_owned(),
                "delta.sequence_number,reasoning.added.encrypted_content".to_owned(),
            ),
            (
                "x-codex-exclude".to_owned(),
                "tools,usage.attribution".to_owned(),
            ),
            (
                "x-codex-beta-features".to_owned(),
                "remote_compaction_v2".to_owned(),
            ),
            (
                "x-client-request-id".to_owned(),
                "01a27bc1-a9c6-7775-93be-20923890abd5".to_owned(),
            ),
            (
                "session-id".to_owned(),
                "01a27bc1-a9c6-7775-93be-20923890abd5".to_owned(),
            ),
            (
                "thread-id".to_owned(),
                "01a27bc1-a9c6-7775-93be-20923890abd5".to_owned(),
            ),
            (
                "x-codex-window-id".to_owned(),
                "01a27bc1-a9c6-7775-93be-20923890abd5:0".to_owned(),
            ),
            ("x-codex-turn-metadata".to_owned(), metadata.clone()),
            (
                "x-codex-routing-hint".to_owned(),
                "model=gpt-5.5".to_owned(),
            ),
            (
                "openai-beta".to_owned(),
                "responses_websockets=2026-02-06".to_owned(),
            ),
        ];
        assert_eq!(headers, expected);
        let cookie_model = model(Some(json!({"cookie": "__cf_bm=shared"})));
        let with_cookie = codex_websocket_headers(&cookie_model, wire);
        assert_eq!(
            with_cookie[0],
            ("cookie".to_owned(), "__cf_bm=shared".to_owned())
        );
        assert_eq!(&with_cookie[1..], &expected[..]);
        Ok(())
    }

    #[test]
    fn a_responses_lite_model_marks_the_websocket_body_and_turns_parallel_calls_off()
    -> Result<(), Box<dyn std::error::Error>> {
        let astra = crate::catalog::Catalog::bundled()
            .get("openai-codex", "gpt-6.3-astra")
            .cloned()
            .ok_or("no gpt-6.3-astra")?;
        let context: LlmContext =
            serde_json::from_value(json!({"systemPrompt": "identity", "messages": []}))?;
        let sent = |model: &Model| -> Result<Value, Box<dyn std::error::Error>> {
            let body = build_params(model, &context, &OpenAiOptions::default());
            Ok(serde_json::from_str(&websocket_payload(model, &body)?)?)
        };
        let lite = sent(&astra)?;
        assert_eq!(
            lite["client_metadata"]["ws_request_header_x_openai_internal_codex_responses_lite"],
            "true"
        );
        assert_eq!(lite["parallel_tool_calls"], false);
        assert_eq!(lite["reasoning"]["context"], "all_turns");
        let full = sent(&model(None))?;
        assert_eq!(full.get("client_metadata"), None);
        assert_eq!(full.get("parallel_tool_calls"), None);
        Ok(())
    }

    #[test]
    fn websocket_payload_adds_response_create_type_first() -> Result<(), Box<dyn std::error::Error>>
    {
        let body = Encoded::provider_prefix(
            json!({"model": "gpt-5.5", "stream": true, "input": []}),
            "input",
            vec![],
        );
        let payload = websocket_payload(&model(None), &body)?;
        assert!(payload.starts_with(r#"{"type":"response.create""#));
        let parsed: Value = serde_json::from_str(&payload)?;
        assert_eq!(parsed["model"], "gpt-5.5");
        assert_eq!(parsed["stream"], true);
        Ok(())
    }

    #[test]
    fn a_set_stop_ends_a_websocket_turn_before_reading_events()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let server = crate::threads::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let head = crate::websocket::tests::read_head(&mut socket);
            let key = head
                .lines()
                .find_map(|line| line.strip_prefix("Sec-WebSocket-Key: "))
                .unwrap()
                .trim()
                .to_owned();
            let accept = crate::websocket::websocket_accept(&key);
            let upgrade = format!(
                "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
            );
            socket.write_all(upgrade.as_bytes()).unwrap();
            let mut frame = [0u8; 64];
            let _ = socket.read(&mut frame);
            let reply = br#"{"type":"response.completed","response":{"id":"r1"}}"#;
            let mut frame = vec![0x81, reply.len() as u8];
            frame.extend_from_slice(reply);
            let _ = socket.write_all(&frame);
        });
        let mut model = model(None);
        model.base_url = format!("http://127.0.0.1:{port}");
        let stop = std::sync::atomic::AtomicBool::new(true);
        let wire = crate::request::Wire {
            api_key: "token",
            proxy: None,
            stop: Some(&stop),
            extra: &[],
            oauth: true,
            codex_turn_state: None,
            codex_compress_body: false,
            settle: None,
        };
        let body = Encoded::provider_prefix(json!({"model": "gpt-5.5"}), "input", vec![]);
        let (sender, mut receiver) = tokio::sync::mpsc::channel(64);
        let mut mapper = EventMapper::new(&model);
        run_websocket_request(&model, &body, wire, &sender, &mut mapper)?;
        server.join().map_err(|_| "server panicked")?;
        assert!(!mapper.completed);
        while let Ok(event) = receiver.try_recv() {
            assert!(!matches!(event, AssistantMessageEvent::Done { .. }));
        }
        Ok(())
    }

    /// Serves two requests, closing each socket after `per_socket` replies; returns the sockets used.
    fn sockets_for_two_requests(per_socket: usize) -> Result<usize, Box<dyn std::error::Error>> {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let server = crate::threads::spawn(move || {
            let (mut served, mut sockets) = (0, 0);
            while served < 2 {
                let (mut socket, _) = listener.accept().unwrap();
                sockets += 1;
                let head = crate::websocket::tests::read_head(&mut socket);
                let key = (head.lines())
                    .find_map(|line| line.strip_prefix("Sec-WebSocket-Key: "))
                    .unwrap();
                let accept = crate::websocket::websocket_accept(key.trim());
                let upgrade = format!(
                    "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
                );
                socket.write_all(upgrade.as_bytes()).unwrap();
                for _ in 0..per_socket {
                    let mut head = [0u8; 2];
                    socket.read_exact(&mut head).unwrap();
                    let mut rest = vec![0u8; usize::from(head[1] & 0x7f) + 4];
                    socket.read_exact(&mut rest).unwrap();
                    let reply = br#"{"type":"response.completed","response":{"id":"r1"}}"#;
                    socket.write_all(&[0x81, reply.len() as u8]).unwrap();
                    socket.write_all(reply).unwrap();
                    served += 1;
                }
            }
            sockets
        });
        let mut model = model(None);
        model.base_url = format!("http://127.0.0.1:{port}");
        let wire = crate::request::Wire {
            api_key: "token",
            proxy: None,
            stop: None,
            extra: &[],
            oauth: true,
            codex_turn_state: None,
            codex_compress_body: false,
            settle: None,
        };
        let body = Encoded::provider_prefix(json!({"model": "gpt-5.5"}), "input", vec![]);
        for _ in 0..2 {
            let (sender, _receiver) = tokio::sync::mpsc::channel(64);
            let mut mapper = EventMapper::new(&model);
            run_websocket_request(&model, &body, wire, &sender, &mut mapper)?;
            assert!(mapper.completed);
        }
        Ok(server.join().map_err(|_| "server panicked")?)
    }

    #[test]
    fn a_second_request_reuses_the_socket_and_replaces_one_the_server_closed()
    -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            sockets_for_two_requests(2)?,
            1,
            "the handshake is paid once"
        );
        assert_eq!(
            sockets_for_two_requests(1)?,
            2,
            "a closed socket is replaced"
        );
        Ok(())
    }
}
