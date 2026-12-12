use std::collections::HashMap;
use std::sync::Arc;

use serde_json::json;
use yi_types::entry::Entry;
use yi_types::message::{AgentMessage, Attribution, Content, HostSource, UserContent};

use super::{Shared, persist_message};

pub(crate) const CUSTOM_TYPE: &str = "answer_projection";

#[derive(Clone)]
pub(crate) struct Candidate {
    target: String,
    base: String,
    text: String,
}

fn candidate_text(content: &[Content]) -> Option<String> {
    if content
        .iter()
        .any(|part| matches!(part, Content::ToolCall { .. }))
    {
        return None;
    }
    let text = yi_types::message::join_text(content, "\n");
    (!text.trim().is_empty()).then_some(text)
}

fn projection(target: &str, base: &str, candidate: &str, outcome: &str) -> AgentMessage {
    AgentMessage::Custom {
        custom_type: CUSTOM_TYPE.to_owned(),
        display: false,
        content: UserContent::Text(String::new()),
        details: Some(json!({
            "target": target,
            "base": base,
            "candidate": candidate,
            "outcome": outcome,
        })),
        timestamp: yi_session::now_ms(),
    }
}

fn remember_calls(shared: &Arc<Shared>, content: &[Content]) {
    let Ok(mut calls) = shared.projection_calls.lock() else {
        return;
    };
    for part in content {
        let Content::ToolCall {
            id,
            name,
            arguments,
            ..
        } = part
        else {
            continue;
        };
        let command = (name == "bash")
            .then(|| arguments.get("command").and_then(serde_json::Value::as_str))
            .flatten()
            .map(str::to_owned);
        calls.insert(id.clone(), command);
    }
}

pub(crate) fn note(
    shared: &Arc<Shared>,
    message: &AgentMessage,
    entry: Option<String>,
) -> Option<AgentMessage> {
    match message {
        AgentMessage::User { attribution, .. } => {
            let mut slot = shared.projection.lock().ok()?;
            if matches!(attribution, Attribution::Host(HostSource::Job)) {
                return None;
            }
            *slot = None;
            if let Ok(mut dirty) = shared.projection_dirty.lock() {
                *dirty = false;
            }
            None
        }
        AgentMessage::Custom { custom_type, .. } if custom_type == "heartbeat_prompt" => {
            let watched = message.plain_text().contains("<watcher");
            let mut slot = shared.projection.lock().ok()?;
            if !watched {
                *slot = None;
                if let Ok(mut dirty) = shared.projection_dirty.lock() {
                    *dirty = false;
                }
            }
            None
        }
        AgentMessage::Assistant { content, .. } => {
            if content
                .iter()
                .any(|part| matches!(part, Content::ToolCall { .. }))
            {
                remember_calls(shared, content);
                return None;
            }
            let id = entry?;
            let text = candidate_text(content)?;
            let dirty = {
                let mut flag = shared.projection_dirty.lock().ok()?;
                std::mem::take(&mut *flag)
            };
            let mut slot = shared.projection.lock().ok()?;
            let Some(current) = slot.as_mut() else {
                *slot = Some(Candidate {
                    target: id.clone(),
                    base: id.clone(),
                    text,
                });
                return Some(projection(&id, &id, &id, "candidate"));
            };
            if current.base == id {
                return None;
            }
            let unchanged = current.text.trim_end() == text.trim_end();
            if unchanged && dirty {
                return Some(projection(&current.target, &current.base, &id, "attention"));
            }
            let record = projection(
                &current.target,
                &current.base,
                &id,
                if unchanged { "unchanged" } else { "revised" },
            );
            if !unchanged {
                current.base = id;
                current.text = text;
            }
            Some(record)
        }
        AgentMessage::ToolResult {
            tool_call_id,
            tool_name,
            is_error,
            ..
        } => {
            let command = shared
                .projection_calls
                .lock()
                .ok()
                .and_then(|mut calls| calls.remove(tool_call_id))
                .flatten();
            if (*is_error || !crate::todo::coupling::quiet_call(tool_name, command.as_deref()))
                && let Ok(mut dirty) = shared.projection_dirty.lock()
            {
                *dirty = true;
            }
            None
        }
        _ => None,
    }
}

pub(crate) fn restore(shared: &Arc<Shared>, entries: &[Entry]) {
    let texts: HashMap<&str, String> = (entries.iter())
        .filter_map(|entry| match entry {
            Entry::Message {
                id,
                message: AgentMessage::Assistant { content, .. },
                ..
            } => candidate_text(content).map(|text| (id.as_str(), text)),
            _ => None,
        })
        .collect();
    let mut current: Option<Candidate> = None;
    for entry in entries {
        let Entry::Message { id, message, .. } = entry else {
            continue;
        };
        match message {
            AgentMessage::User { attribution, .. } => {
                if !matches!(attribution, Attribution::Host(HostSource::Job)) {
                    current = None;
                }
            }
            AgentMessage::Custom {
                custom_type,
                details: Some(data),
                ..
            } if custom_type == CUSTOM_TYPE => {
                let Some(candidate) = data.get("candidate").and_then(serde_json::Value::as_str)
                else {
                    continue;
                };
                let Some(text) = texts.get(candidate) else {
                    continue;
                };
                match data
                    .get("outcome")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                {
                    "candidate" => {
                        current = Some(Candidate {
                            target: candidate.to_owned(),
                            base: candidate.to_owned(),
                            text: text.clone(),
                        });
                    }
                    "revised" => {
                        if let Some(current) = current.as_mut() {
                            current.base = candidate.to_owned();
                            current.text = text.clone();
                        }
                    }
                    "unchanged" | "attention" => {}
                    _ => {}
                }
                let _ = id;
            }
            AgentMessage::Custom { custom_type, .. } if custom_type == "heartbeat_prompt" => {
                if !message.plain_text().contains("<watcher") {
                    current = None;
                }
            }
            _ => {}
        }
    }
    if let Ok(mut slot) = shared.projection.lock() {
        *slot = current;
    }
    if let Ok(mut dirty) = shared.projection_dirty.lock() {
        *dirty = false;
    }
    if let Ok(mut calls) = shared.projection_calls.lock() {
        calls.clear();
    }
}

pub(crate) fn emit(shared: &Arc<Shared>, message: AgentMessage) {
    persist_message(shared, &message, None);
    let _ = shared
        .events
        .send(yi_types::event::AgentEvent::MessageStart {
            message: message.clone(),
        });
    let _ = shared
        .events
        .send(yi_types::event::AgentEvent::MessageEnd { message });
}
