//! The event ramps every SSE wire shares: one text block and one thinking block per turn, with
//! each delta appended to the block the first one opened.

use yi_types::event::AssistantMessageEvent;
use yi_types::message::{AgentMessage, Content};

use crate::request::{assistant_block_mut, push_assistant_block};

pub(crate) fn push_text(
    output: &mut AgentMessage,
    slot: &mut Option<usize>,
    text: &str,
    events: &mut Vec<AssistantMessageEvent>,
) {
    if text.is_empty() {
        return;
    }
    let content_index = match *slot {
        Some(existing) => existing,
        None => {
            let index = push_assistant_block(
                output,
                Content::Text {
                    text: String::new(),
                    text_signature: None,
                },
            );
            *slot = Some(index);
            events.push(AssistantMessageEvent::TextStart {
                content_index: index,
            });
            index
        }
    };
    if let Some(Content::Text { text: existing, .. }) = assistant_block_mut(output, content_index) {
        existing.push_str(text);
    }
    events.push(AssistantMessageEvent::TextDelta {
        content_index,
        delta: text.to_owned(),
    });
}

/// `field` is the wire's own name for the stream, kept on the block so a replay sends it back
/// under the name it arrived with.
pub(crate) fn push_thinking(
    output: &mut AgentMessage,
    slot: &mut Option<usize>,
    text: &str,
    field: Option<&str>,
    events: &mut Vec<AssistantMessageEvent>,
) {
    if text.is_empty() {
        return;
    }
    let content_index = match *slot {
        Some(existing) => existing,
        None => {
            let index = push_assistant_block(
                output,
                Content::Thinking {
                    thinking: String::new(),
                    thinking_signature: field.map(str::to_owned),
                    redacted: None,
                    reasoning_field: field.map(str::to_owned),
                    reasoning_details: None,
                },
            );
            *slot = Some(index);
            events.push(AssistantMessageEvent::ThinkingStart {
                content_index: index,
            });
            index
        }
    };
    if let Some(Content::Thinking { thinking, .. }) = assistant_block_mut(output, content_index) {
        thinking.push_str(text);
    }
    events.push(AssistantMessageEvent::ThinkingDelta {
        content_index,
        delta: text.to_owned(),
    });
}
