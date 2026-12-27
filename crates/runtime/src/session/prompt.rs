use std::sync::{Arc, Mutex};

use yi_types::message::{AgentMessage, UserContent};

use super::{AgentSession, SessionError, Shared, task};
use crate::ext::Host;

impl AgentSession {
    /// Starts a turn whose visible prompt is the slash line; the fetched MCP
    /// prompt rides only the request tail and is never persisted as user text.
    /// `asked` is [`Self::abort_epoch`] as the prompt was asked for: a stop since ends its turn.
    pub fn prompt_mcp(
        &self,
        slash: &str,
        source: &str,
        body: &str,
        asked: u64,
    ) -> Result<(), SessionError> {
        let Ok(mut tail) = self.shared.mcp_tail.lock() else {
            return Err(SessionError::Busy);
        };
        if self.status() != crate::Status::Idle {
            return Err(SessionError::Busy);
        }
        *tail = Some(fenced_prompt(source, body));
        match self.prompt_requested(task(slash), Some(asked)) {
            Ok(()) => Ok(()),
            Err(error) => {
                *tail = None;
                Err(error)
            }
        }
    }
}
/// An MCP server is external content, so its body is capped before it rides the request tail: a
/// server that answers with megabytes would have them re-sent on every turn of the session.
const MCP_PROMPT_MAX_BYTES: usize = 16 * 1024;

fn fenced_prompt(source: &str, body: &str) -> String {
    let capped = if body.len() <= MCP_PROMPT_MAX_BYTES {
        body.to_owned()
    } else {
        let mut end = MCP_PROMPT_MAX_BYTES;
        while !body.is_char_boundary(end) {
            end -= 1;
        }
        let kept = body.get(..end).unwrap_or_default();
        format!(
            "{kept}\n[prompt body cut at {MCP_PROMPT_MAX_BYTES} bytes; the server sent {}]",
            body.len()
        )
    };
    crate::ext::fence(source, "untrusted", &crate::ext::sanitize(&capped), None)
}

pub(super) fn assembled_prompt(
    shared: &Arc<Shared>,
    fallback: &str,
    read: fn(&Host) -> String,
) -> String {
    let Some(host) = extensions_of(shared) else {
        return fallback.to_owned();
    };
    let assembled = host.lock().map(|host| read(&host)).unwrap_or_default();
    if assembled.is_empty() {
        fallback.to_owned()
    } else {
        assembled
    }
}

pub(super) fn carries_image(prompt: &AgentMessage) -> bool {
    matches!(prompt, AgentMessage::User { content: UserContent::Blocks(blocks), .. }
        if yi_types::message::has_image(blocks))
}

pub(super) fn prompt_text(prompt: &AgentMessage) -> String {
    match prompt {
        AgentMessage::User {
            content: UserContent::Text(text),
            ..
        } => text.clone(),
        AgentMessage::User {
            content: UserContent::Blocks(blocks),
            ..
        } => yi_types::message::join_text(blocks, "\n"),
        _ => String::new(),
    }
}

pub(super) fn extensions_of(shared: &Arc<Shared>) -> Option<Arc<Mutex<crate::ext::Host>>> {
    shared
        .ext
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().map(Arc::clone))
}

pub(super) fn store_of(shared: &Arc<Shared>) -> Option<yi_session::SharedSession> {
    shared
        .store
        .lock()
        .map(|handle| handle.clone())
        .unwrap_or_default()
}

pub(super) fn dispatch_ext(shared: &Arc<Shared>, event: &crate::ext::Event) {
    let Some(host) = extensions_of(shared) else {
        return;
    };
    let store = store_of(shared);
    if let Ok(mut host) = host.lock() {
        host.dispatch(event, store.as_ref());
    }
}

pub(super) fn start_ext(shared: &Arc<Shared>, prompt: &str) {
    let Some(host) = extensions_of(shared) else {
        return;
    };
    let store = store_of(shared);
    let resumed = shared
        .messages
        .lock()
        .map(|messages| !messages.is_empty())
        .unwrap_or(false);
    let event = {
        let Ok(mut host) = host.lock() else {
            return;
        };
        host.start(store.as_ref(), resumed);
        host.prompt_event(prompt)
    };
    dispatch_ext(shared, &event);
}
