use std::collections::HashMap;
use std::sync::Arc;

use serde_json::json;
use yi_types::entry::Entry;
use yi_types::message::{AgentMessage, Attribution, Content, HostSource, UserContent};

use super::{Shared, persist_message};

pub(crate) const CUSTOM_TYPE: &str = "answer_projection";

/// The answer the user has: the entry it is drawn at, the newest one it was edited in, its text.
#[derive(Clone)]
pub(crate) struct Candidate {
    target: String,
    base: String,
    text: String,
    /// Invariant: a turn a job or watcher opened edits this answer or leaves it.
    woken: bool,
    edited: bool,
}

impl Candidate {
    fn new(id: &str, text: String) -> Self {
        Self {
            target: id.to_owned(),
            base: id.to_owned(),
            text,
            woken: false,
            edited: false,
        }
    }
}

/// A job's or a watcher's result: news about work the delivered answer already speaks of.
fn wakes(message: &AgentMessage) -> bool {
    match message {
        AgentMessage::User { attribution, .. } => {
            matches!(attribution, Attribution::Host(HostSource::Job))
        }
        AgentMessage::Custom { custom_type, .. } => {
            custom_type == "heartbeat_prompt" && message.plain_text().contains("<watcher")
        }
        _ => false,
    }
}

/// Whether what `message` asks gets an answer of its own.
fn asks(message: &AgentMessage) -> bool {
    match message {
        AgentMessage::User { .. } => !wakes(message),
        AgentMessage::Custom { custom_type, .. } => {
            custom_type == "heartbeat_prompt" && !wakes(message)
        }
        _ => false,
    }
}

/// A host's note on the turn it lands in.
fn noted(message: &AgentMessage) -> bool {
    matches!(
        message.attribution(),
        Attribution::Host(HostSource::Notice | HostSource::Deadline)
    )
}

/// Whether `message` ends a woken turn's hold on the answer, so that the reply shows below it.
pub(super) fn reopens(message: &AgentMessage) -> bool {
    let news = matches!(message, AgentMessage::Custom { custom_type, .. }
        if yi_types::notice::is_news(custom_type));
    news || (asks(message) && !noted(message))
}

fn lets_go(current: Option<&Candidate>, message: &AgentMessage) -> bool {
    let woken = current.is_some_and(|current| current.woken);
    asks(message) && !(woken && noted(message))
}

/// The delivered answer a turn opened by `opening` may only edit. Incident: the reply to a
/// worker's message was recorded over it, so any turn that is no wake lets go of it.
pub(super) fn wake(shared: &Shared, opening: &[&AgentMessage]) -> Option<String> {
    let mut slot = shared.projection.lock().ok()?;
    let woken = opening.iter().any(|message| wakes(message))
        && !opening.iter().any(|message| reopens(message));
    if !woken {
        *slot = None;
    }
    let current = slot.as_mut()?;
    (current.woken, current.edited) = (true, false);
    Some(current.text.clone())
}

/// Lets go of the delivered answer, so the next reply is one of its own.
pub(super) fn release(shared: &Shared) {
    if let Ok(mut slot) = shared.projection.lock() {
        *slot = None;
    }
}

pub(super) fn edited(shared: &Shared) {
    if let Ok(mut slot) = shared.projection.lock()
        && let Some(current) = slot.as_mut()
    {
        current.edited = true;
    }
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

fn projection(current: &Candidate, candidate: &str, outcome: &str) -> AgentMessage {
    let mut details = json!({
        "target": current.target,
        "base": current.base,
        "candidate": candidate,
        "outcome": outcome,
    });
    // Clients keep the first answer once a job or watcher spoke, unless a revision says it edits.
    if outcome == "revised" {
        details["edited"] = json!(true);
    }
    AgentMessage::Custom {
        custom_type: CUSTOM_TYPE.to_owned(),
        display: false,
        content: UserContent::Text(String::new()),
        details: Some(details),
        timestamp: yi_session::now_ms(),
    }
}

/// Incident: a wake's one-line note was drawn over the answer it followed, and the user lost the
/// answer; in a woken turn only a patched answer takes its place.
pub(crate) fn note(
    shared: &Arc<Shared>,
    message: &AgentMessage,
    entry: Option<String>,
) -> Option<AgentMessage> {
    let mut slot = shared.projection.lock().ok()?;
    let AgentMessage::Assistant { content, .. } = message else {
        if lets_go(slot.as_ref(), message) {
            *slot = None;
        }
        return None;
    };
    let (id, text) = (entry?, candidate_text(content)?);
    let Some(current) = slot.as_mut() else {
        let current = slot.insert(Candidate::new(&id, text));
        return Some(projection(current, &id, "candidate"));
    };
    if current.base == id {
        return None;
    }
    let same = current.text.trim_end() == text.trim_end();
    if same || (current.woken && !current.edited) {
        return Some(projection(current, &id, "unchanged"));
    }
    let record = projection(current, &id, "revised");
    (current.base, current.text, current.edited) = (id, text, false);
    Some(record)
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
        let Entry::Message { message, .. } = entry else {
            continue;
        };
        match message {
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
                    "candidate" => current = Some(Candidate::new(candidate, text.clone())),
                    "revised" => {
                        if let Some(current) = current.as_mut() {
                            current.base = candidate.to_owned();
                            if !current.woken || data.get("edited").is_some() {
                                current.text = text.clone();
                            }
                        }
                    }
                    _ => {}
                }
            }
            message if lets_go(current.as_ref(), message) => current = None,
            message if wakes(message) => {
                if let Some(current) = current.as_mut() {
                    current.woken = true;
                }
            }
            _ => {}
        }
    }
    if let Ok(mut slot) = shared.projection.lock() {
        *slot = current;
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
