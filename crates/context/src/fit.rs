use std::fmt;

use yi_types::message::{AgentMessage, Content, UserContent};

use crate::account::Tokens;
use crate::charge::Charge;
use crate::cut::is_cut_point;

pub const EXCERPT_READ: &str = "history://self/since/0";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverheadTooLarge {
    pub window: Tokens,
    pub output_cap: Tokens,
    pub scaffold: Tokens,
    pub minimum: Tokens,
}

impl fmt::Display for OverheadTooLarge {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "compaction cannot be sent: window {} tokens, output cap {}, fixed request {} tokens, minimum marker {} tokens",
            self.window.0, self.output_cap.0, self.scaffold.0, self.minimum.0
        )
    }
}

impl std::error::Error for OverheadTooLarge {}

pub fn budget_for(
    window: Tokens,
    output_cap: Tokens,
    scaffold: Tokens,
    minimum: Tokens,
) -> Result<Tokens, OverheadTooLarge> {
    let available = window.saturating_sub(output_cap).saturating_sub(scaffold);
    if available < minimum {
        return Err(OverheadTooLarge {
            window,
            output_cap,
            scaffold,
            minimum,
        });
    }
    Ok(available)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FitRules {
    pub previous_share: u64,
    pub pinned_share: u64,
    pub digest_share: u64,
}

impl Default for FitRules {
    fn default() -> Self {
        Self {
            previous_share: 25,
            pinned_share: 20,
            digest_share: 10,
        }
    }
}

impl FitRules {
    pub fn share(budget: Tokens, percent: u64) -> Tokens {
        Tokens(budget.0.saturating_mul(percent.min(100)) / 100)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Fitted {
    pub kept: Vec<AgentMessage>,
    pub dropped: usize,
    pub truncated: usize,
    pub total: usize,
    pub dropped_messages: Vec<AgentMessage>,
}
fn marker(kept_chars: usize, total_chars: usize, limit: Tokens) -> String {
    format!(
        "[… {kept_chars} of {total_chars} chars kept (cap {} tokens); the rest: read(\"{EXCERPT_READ}\")]",
        limit.0
    )
}

pub fn excerpt_text(text: &str, limit: Tokens, charge: Charge) -> Option<String> {
    if charge.text(text) <= limit {
        return Some(text.to_owned());
    }
    let total_chars = text.chars().count();
    let raw = limit
        .0
        .saturating_mul(1_000)
        .checked_div(charge.alpha_milli())
        .unwrap_or(0);
    let mut cap_bytes = usize::try_from(raw.saturating_mul(3)).ok()?;
    if cap_bytes < 24 {
        return None;
    }
    for _ in 0..12 {
        let provisional = marker(total_chars / 2, total_chars, limit);
        if cap_bytes <= provisional.len().saturating_add(2) {
            return None;
        }
        let keep = cap_bytes
            .saturating_sub(provisional.len())
            .saturating_sub(2);
        let head_bytes = keep / 2;
        let tail_bytes = keep.saturating_sub(head_bytes);
        let head_end = text.floor_char_boundary(head_bytes.min(text.len()));
        let tail_start = text.ceil_char_boundary(text.len().saturating_sub(tail_bytes));
        let tail_start = tail_start.max(head_end);
        let head = text.get(..head_end).unwrap_or_default();
        let tail = text.get(tail_start..).unwrap_or_default();
        let kept_chars = head.chars().count().saturating_add(tail.chars().count());
        let out = format!("{head}\n{}\n{tail}", marker(kept_chars, total_chars, limit));
        if charge.text(&out) <= limit {
            return Some(out);
        }
        cap_bytes = cap_bytes.saturating_mul(3).saturating_div(4);
        if cap_bytes < 24 {
            return None;
        }
    }
    None
}

fn content_text(content: &UserContent) -> String {
    match content {
        UserContent::Text(text) => text.clone(),
        UserContent::Blocks(blocks) => yi_types::message::join_text(blocks, "\n"),
    }
}

fn block_charge(block: &Content, charge: Charge) -> Tokens {
    match block {
        Content::Text { text, .. } => charge.text(text),
        Content::Thinking { thinking, .. } => charge.text(thinking),
        Content::ToolCall {
            id,
            name,
            arguments,
            ..
        } => {
            let args = serde_json::Value::Object(arguments.clone()).to_string();
            charge
                .text(id)
                .saturating_add(charge.text(name))
                .saturating_add(charge.text(&args))
        }
        Content::Image { .. } | Content::Other(_) => Tokens(0),
    }
}

fn excerpt_assistant(content: &[Content], limit: Tokens, charge: Charge) -> Option<Vec<Content>> {
    let blocks = content
        .iter()
        .filter(|block| !matches!(block, Content::Image { .. } | Content::Other(_)))
        .count();
    let mut scale = 100u64;
    for _ in 0..7 {
        let each = if blocks == 0 {
            Tokens(0)
        } else {
            Tokens(limit.0.saturating_mul(scale) / 100 / u64::try_from(blocks).ok()?)
        };
        let mut out = Vec::new();
        let mut ok = true;
        for block in content {
            match block {
                Content::Text {
                    text,
                    text_signature,
                } => match excerpt_text(text, each, charge) {
                    Some(text) => out.push(Content::Text {
                        text,
                        text_signature: text_signature.clone(),
                    }),
                    None => ok = false,
                },
                Content::Thinking {
                    thinking,
                    thinking_signature,
                    redacted,
                    reasoning_field,
                    reasoning_details,
                } => match excerpt_text(thinking, each, charge) {
                    Some(thinking) => out.push(Content::Thinking {
                        thinking,
                        thinking_signature: thinking_signature.clone(),
                        redacted: *redacted,
                        reasoning_field: reasoning_field.clone(),
                        reasoning_details: reasoning_details.clone(),
                    }),
                    None => ok = false,
                },
                Content::ToolCall {
                    id,
                    name,
                    arguments,
                    thought_signature,
                    namespace,
                } => {
                    let json = serde_json::Value::Object(arguments.clone()).to_string();
                    let arguments = if charge.text(&json) <= each {
                        arguments.clone()
                    } else {
                        let Some(short) = excerpt_text(&json, each, charge) else {
                            ok = false;
                            continue;
                        };
                        let mut map = serde_json::Map::new();
                        map.insert("_excerpt".to_owned(), serde_json::Value::String(short));
                        map
                    };
                    out.push(Content::ToolCall {
                        id: id.clone(),
                        name: name.clone(),
                        arguments,
                        thought_signature: thought_signature.clone(),
                        namespace: namespace.clone(),
                    });
                }
                Content::Image { .. } | Content::Other(_) => {}
            }
        }
        if ok {
            let cost = out
                .iter()
                .map(|block| block_charge(block, charge))
                .fold(Tokens(0), Tokens::saturating_add);
            if cost <= limit {
                return Some(out);
            }
        }
        scale = scale.saturating_mul(3).saturating_div(4);
        if scale == 0 {
            break;
        }
    }
    None
}

pub fn excerpt_message(
    message: &AgentMessage,
    limit: Tokens,
    charge: Charge,
) -> Option<AgentMessage> {
    if charge.message(message) <= limit {
        return Some(message.clone());
    }
    let mut current = limit;
    for _ in 0..8 {
        if current.0 == 0 {
            return None;
        }
        let out = build_excerpt(message, current, charge)?;
        let cost = charge.message(&out);
        if cost <= limit {
            return Some(out);
        }
        current = current
            .saturating_sub(cost.saturating_sub(limit).max(Tokens(1)))
            .saturating_sub(Tokens(1));
    }
    None
}

fn build_excerpt(message: &AgentMessage, limit: Tokens, charge: Charge) -> Option<AgentMessage> {
    let mut out = message.clone();
    match &mut out {
        AgentMessage::User { content, .. } | AgentMessage::Custom { content, .. } => {
            let text = content_text(content);
            let text = excerpt_text(&text, limit, charge)?;
            *content = UserContent::Text(text);
        }
        AgentMessage::ToolResult { content, .. } => {
            let text = yi_types::message::join_text(content, "\n");
            let text = excerpt_text(&text, limit, charge)?;
            *content = vec![Content::Text {
                text,
                text_signature: None,
            }];
        }
        AgentMessage::Assistant { content, .. } => {
            *content = excerpt_assistant(content, limit, charge)?;
        }
        AgentMessage::BashExecution {
            command, output, ..
        } => {
            let half = Tokens(limit.0 / 2);
            *command = excerpt_text(command, half, charge).unwrap_or_default();
            let left = limit.saturating_sub(charge.text(command));
            *output = excerpt_text(output, left, charge)?;
        }
        AgentMessage::BranchSummary { summary, .. }
        | AgentMessage::CompactionSummary { summary, .. } => {
            *summary = excerpt_text(summary, limit, charge)?;
        }
        AgentMessage::Other(_) => return None,
    }
    Some(out)
}

fn block_fit(
    call: &AgentMessage,
    pending: &[&AgentMessage],
    remaining: Tokens,
    charge: Charge,
) -> Option<(Vec<AgentMessage>, usize)> {
    let results: Vec<&AgentMessage> = pending.iter().rev().copied().collect();
    let call_cost = charge.message(call);
    let results_cost = results
        .iter()
        .map(|result| charge.message(result))
        .fold(Tokens(0), Tokens::saturating_add);
    if call_cost.saturating_add(results_cost) <= remaining {
        let mut block = Vec::with_capacity(results.len().saturating_add(1));
        block.push(call.clone());
        for result in results {
            block.push((*result).clone());
        }
        return Some((block, 0));
    }
    for percent in [100u64, 80, 60, 45, 30, 20, 12, 6] {
        let cap = Tokens(remaining.0.saturating_mul(percent) / 100);
        let call_ex = if call_cost <= cap {
            call.clone()
        } else {
            let Some(ex) = excerpt_message(call, Tokens(cap.0 / 2), charge) else {
                continue;
            };
            ex
        };
        let call_ex_cost = charge.message(&call_ex);
        if call_ex_cost > cap {
            continue;
        }
        let mut budget = cap.saturating_sub(call_ex_cost);
        let mut truncated = usize::from(call_ex_cost < call_cost || call_ex != *call);
        let mut out = Vec::with_capacity(results.len().saturating_add(1));
        out.push(call_ex);
        let mut ok = true;
        for (index, result) in results.iter().enumerate() {
            let left = u64::try_from(results.len().saturating_sub(index))
                .unwrap_or(1)
                .max(1);
            let share = if index.saturating_add(1) == results.len() {
                budget
            } else {
                Tokens(budget.0 / left)
            };
            let Some(ex) = excerpt_message(result, share, charge) else {
                ok = false;
                break;
            };
            let cost = charge.message(&ex);
            if cost > budget {
                ok = false;
                break;
            }
            budget = budget.saturating_sub(cost);
            if cost < charge.message(result) {
                truncated = truncated.saturating_add(1);
            }
            out.push(ex);
        }
        if !ok || out.len() != results.len().saturating_add(1) {
            continue;
        }
        let cost = out
            .iter()
            .map(|message| charge.message(message))
            .fold(Tokens(0), Tokens::saturating_add);
        if cost <= remaining {
            return Some((out, truncated));
        }
    }
    None
}

pub fn fit_window(
    messages: &[AgentMessage],
    budget: Tokens,
    charge: Charge,
    _rules: &FitRules,
) -> Fitted {
    let cleaned = crate::wrapper::drop_internal(messages);
    let all = cleaned.as_slice();
    let total = all.len();
    if budget.0 == 0 {
        return Fitted {
            kept: Vec::new(),
            dropped: total,
            truncated: 0,
            total,
            dropped_messages: all.to_vec(),
        };
    }
    let mut kept_rev: Vec<AgentMessage> = Vec::new();
    let mut pending: Vec<&AgentMessage> = Vec::new();
    let mut remaining = budget;
    let mut truncated = 0usize;
    let mut stopped = false;
    for message in all.iter().rev() {
        if stopped {
            break;
        }
        if matches!(message, AgentMessage::ToolResult { .. }) {
            pending.push(message);
            continue;
        }
        if !pending.is_empty() {
            match block_fit(message, &pending, remaining, charge) {
                Some((block, cut)) => {
                    for item in block.into_iter().rev() {
                        let cost = charge.message(&item);
                        remaining = remaining.saturating_sub(cost);
                        kept_rev.push(item);
                    }
                    truncated = truncated.saturating_add(cut);
                    pending.clear();
                    continue;
                }
                None => {
                    pending.clear();
                    break;
                }
            }
        }
        let cost = charge.message(message);
        if cost <= remaining {
            remaining = remaining.saturating_sub(cost);
            kept_rev.push(message.clone());
        } else if is_cut_point(message) {
            if kept_rev.is_empty()
                && let Some(ex) = excerpt_message(message, remaining, charge)
            {
                let ex_cost = charge.message(&ex);
                if ex_cost <= remaining {
                    remaining = remaining.saturating_sub(ex_cost);
                    kept_rev.push(ex);
                    truncated = truncated.saturating_add(1);
                }
            }
            stopped = true;
        } else {
            stopped = true;
        }
    }
    kept_rev.reverse();
    let dropped = total.saturating_sub(kept_rev.len());
    let dropped_messages = all.get(..dropped).unwrap_or_default().to_vec();
    Fitted {
        kept: kept_rev,
        dropped,
        truncated,
        total,
        dropped_messages,
    }
}
