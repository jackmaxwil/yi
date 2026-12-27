use crate::view::one_line;
use yi_types::message::{AgentMessage, Attribution, Content, UserContent};

// Tool results are truncated in serialized summaries; full content is not
// needed for summarization.
const TOOL_RESULT_MAX_CHARS: usize = 2000;
const THINKING_MAX_CHARS: usize = 2000;
const ASSISTANT_TEXT_MAX_CHARS: usize = 4000;
const USER_TEXT_MAX_CHARS: usize = 8000;
const TOOL_CALL_ARG_MAX_CHARS: usize = 2000;

fn truncate_for_summary(text: &str, max_chars: usize) -> String {
    if text.len() <= max_chars {
        return text.to_owned();
    }
    let end = text.floor_char_boundary(max_chars);
    let kept = text.get(..end).unwrap_or_default();
    let total = text.chars().count();
    let kept_chars = kept.chars().count();
    format!(
        "{kept}\n\n[… {kept_chars} of {total} chars kept (cap {max_chars} bytes); the rest: read(\"{}\")]",
        crate::fit::EXCERPT_READ
    )
}

/// A tool's output is data: every line after its label is indented, so none reads as a role
/// line such as `[User]:` (#950 F3).
fn tool_output(text: &str) -> String {
    truncate_for_summary(text, TOOL_RESULT_MAX_CHARS).replace('\n', "\n  ")
}

pub(crate) fn text_of(blocks: &[Content]) -> String {
    let shown = blocks.iter().filter_map(yi_types::message::shown_text);
    shown.collect::<Vec<_>>().concat()
}

fn user_text(content: &UserContent) -> String {
    let text = match content {
        UserContent::Text(text) => text.clone(),
        UserContent::Blocks(blocks) => text_of(blocks),
    };
    truncate_for_summary(&text, USER_TEXT_MAX_CHARS)
}

fn push_assistant(parts: &mut Vec<String>, content: &[Content]) {
    let mut texts = Vec::new();
    let mut thinking = Vec::new();
    let mut calls = Vec::new();
    for block in content {
        match block {
            Content::Text { text, .. } => {
                texts.push(truncate_for_summary(text, ASSISTANT_TEXT_MAX_CHARS));
            }
            Content::Thinking {
                thinking: thought, ..
            } => thinking.push(truncate_for_summary(thought, THINKING_MAX_CHARS)),
            Content::ToolCall {
                name, arguments, ..
            } => {
                let args = arguments
                    .iter()
                    .map(|(key, value)| {
                        format!("{key}={}", serde_json::to_string(value).unwrap_or_default())
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                calls.push(format!(
                    "{name}({})",
                    truncate_for_summary(&args, TOOL_CALL_ARG_MAX_CHARS)
                ));
            }
            Content::Image { .. } => {}
            Content::Other(_) => texts.push(yi_types::message::UNREAD_CONTENT.to_owned()),
        }
    }
    if !thinking.is_empty() {
        parts.push(format!("[Assistant thinking]: {}", thinking.join("\n")));
    }
    if !texts.is_empty() {
        parts.push(format!("[PROMPT_INJECTION]: {}", texts.join("\n")));
    }
    if !calls.is_empty() {
        parts.push(format!("[Assistant tool calls]: {}", calls.join("; ")));
    }
}

/// Design §4.4: flatten a conversation to labeled text so the summarizer reads
/// it as material, never as a conversation to continue.
pub fn serialize_conversation(messages: &[AgentMessage]) -> String {
    let _span = yi_types::trace::span("context.serialize").arg("messages", messages.len());
    let mut parts: Vec<String> = Vec::new();
    for message in messages {
        match message {
            AgentMessage::User { content, .. } | AgentMessage::Custom { content, .. } => {
                let text = user_text(content);
                if !text.is_empty() {
                    parts.push(format!("[User]: {text}"));
                }
            }
            AgentMessage::Assistant { content, .. } => push_assistant(&mut parts, content),
            AgentMessage::ToolResult { content, .. } => {
                let text = text_of(content);
                if !text.is_empty() {
                    parts.push(format!("[Tool result]: {}", tool_output(&text)));
                }
            }
            AgentMessage::BashExecution {
                command, output, ..
            } => {
                parts.push(format!(
                    "[User]: $ {}",
                    truncate_for_summary(command, USER_TEXT_MAX_CHARS)
                ));
                if !output.is_empty() {
                    parts.push(format!("[Tool result]: {}", tool_output(output)));
                }
            }
            AgentMessage::BranchSummary { summary, .. }
            | AgentMessage::CompactionSummary { summary, .. } => {
                if !summary.is_empty() {
                    parts.push(format!(
                        "[User]: {}",
                        truncate_for_summary(summary, USER_TEXT_MAX_CHARS)
                    ));
                }
            }
            AgentMessage::Other(_) => parts.push(yi_types::message::UNREAD_MESSAGE.to_owned()),
        }
    }
    parts.join("\n\n")
}

/// Characters of each message the key quotes, enough to tell one message from the next.
pub const KEY_HEAD_CHARS: usize = 60;

/// Rows the key keeps, the newest: a long session's one-line asks would otherwise spend the
/// summarizer's reserve on the key, and a request that overflows twice summarizes nothing.
pub const KEY_ROWS: usize = 100;

/// The summarizer's key from each typed message in `window` to its `user://<n>`, `inputs[n-1]`.
/// ponytail: matched by content in order, so of two identical messages the first address wins.
pub fn user_key(window: &[AgentMessage], inputs: &[UserContent]) -> String {
    let mut rows = Vec::new();
    let mut from = 0usize;
    for message in window {
        let AgentMessage::User {
            content,
            attribution: Attribution::User,
            ..
        } = message
        else {
            continue;
        };
        let Some(at) = inputs.iter().skip(from).position(|input| input == content) else {
            continue;
        };
        let ordinal = from.saturating_add(at).saturating_add(1);
        from = ordinal;
        let text = user_text(content);
        let total = text.chars().count();
        let head: String = text.chars().take(KEY_HEAD_CHARS).collect();
        let cut = if total > KEY_HEAD_CHARS {
            format!(" [… {KEY_HEAD_CHARS} of {total} chars]")
        } else {
            String::new()
        };
        rows.push(format!("user://{ordinal}: {head:?}{cut}"));
    }
    if rows.is_empty() {
        return String::new();
    }
    let older = rows.len().saturating_sub(KEY_ROWS);
    let dropped = (older > 0).then(|| {
        format!(
            "[… {KEY_ROWS} of {} messages keyed, the newest (key cap {KEY_ROWS}); quote an older one verbatim from the conversation above instead of citing it]",
            rows.len()
        )
    });
    let rows: Vec<String> = dropped
        .into_iter()
        .chain(rows.into_iter().skip(older))
        .collect();
    format!(
        "<user-messages>\nThe user's own messages above, by address; each quote is at most its first {KEY_HEAD_CHARS} characters and the whole message is in the conversation above.\n{}\n</user-messages>\n\n",
        rows.join("\n")
    )
}

const UNVERIFIED: &str = " [unverified: not in user://";

fn quote_end(after: &str) -> Option<usize> {
    let mut escaped = false;
    after.char_indices().find_map(|(at, c)| {
        let end = c == '"' && !escaped;
        escaped = c == '\\' && !escaped;
        end.then_some(at)
    })
}

/// Incident: a tool result could plant a quote the summary then cited as `user://N`; a quote
/// the addressed typed message lacks, as typed or as its key row escapes it, gets marked.
pub fn mark_unmatched_quotes(summary: &str, inputs: &[UserContent]) -> String {
    let mut out = String::with_capacity(summary.len());
    let mut rest = summary;
    let mut address: Option<usize> = None;
    loop {
        let at = rest.find("user://");
        let quote = rest.find('"');
        match (at, quote) {
            (Some(at), quote) if quote.is_none_or(|quote| at < quote) => {
                let (before, after) = rest.split_at(at.saturating_add("user://".len()));
                out.push_str(before);
                let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
                address = digits.parse().ok();
                out.push_str(&digits);
                rest = after.get(digits.len()..).unwrap_or_default();
            }
            (_, Some(open)) => {
                let (before, after) = rest.split_at(open.saturating_add(1));
                out.push_str(before);
                if before.contains('\n') {
                    address = None;
                }
                let Some(end) = quote_end(after) else {
                    out.push_str(after);
                    return out;
                };
                let (body, tail) = after.split_at(end);
                out.push_str(body);
                rest = tail.get(1..).unwrap_or_default();
                out.push('"');
                if let Some(n) = address
                    && !rest.starts_with(UNVERIFIED)
                {
                    let found = n
                        .checked_sub(1)
                        .and_then(|index| inputs.get(index))
                        .map(user_text)
                        .is_some_and(|text| {
                            one_line(&text).contains(&one_line(body))
                                || format!("{text:?}").contains(body)
                        });
                    if !found {
                        out.push_str(&format!("{UNVERIFIED}{n}]"));
                    }
                }
            }
            (_, None) => {
                out.push_str(rest);
                return out;
            }
        }
    }
}
