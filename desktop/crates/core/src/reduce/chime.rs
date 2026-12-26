//! The finished-turn chime: which run's end answers words sent from this app.

use serde_json::Value;
use yi_types::event::{AgentEvent, RunEnd};

use crate::ids::ThreadId;
use crate::reduce::state::{Asked, Wire};
use crate::reduce::turns::words_of;
use crate::settings::yi;

/// Yi's own setting for it, which the terminal reads too.
const SOUND: &str = "console.sound";

/// Words sent from here whose run has not ended.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Typed {
    thread: ThreadId,
    /// The whole message as the server stores it, what was attached included.
    text: String,
    /// One run has ended without them.
    missed: bool,
}

/// The one text the server stores for a prompt's blocks (`prompt_parts` in `crates/acp`).
fn stored(params: &Value) -> Option<String> {
    let mut text = String::new();
    for block in params.get("prompt")?.as_array()? {
        let field = |name: &str| block.get(name).and_then(Value::as_str);
        let (sep, part) = match (field("text"), field("uri")) {
            (Some(part), _) => ('\n', part),
            (_, Some(uri)) => (' ', uri),
            _ => continue,
        };
        if !text.is_empty() && !text.ends_with(char::is_whitespace) {
            text.push(sep);
        }
        text.push_str(part);
    }
    Some(text)
}

/// Whether a stored message is `sent` and nothing more, but for the server's own row on an
/// attachment it could not take.
fn is(said: &str, sent: &str) -> bool {
    let rest = said.strip_prefix(sent);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with("\n[…] prompt block "))
}

impl Wire {
    fn sound(&self) -> bool {
        yi::on(&self.settings, SOUND)
    }

    /// Whether a run's end will chime: words sent from here are not answered yet, with sound on.
    pub fn chimes(&self) -> bool {
        !self.typed.is_empty() && self.sound()
    }

    /// Remembers a prompt or a steer this app sends, from the request that carries it.
    pub(crate) fn typed(&mut self, asked: &Asked, params: &Value) {
        let (Asked::Prompt { thread, text } | Asked::Steer { thread, text }) = asked else {
            return;
        };
        self.typed.push(Typed {
            thread: thread.clone(),
            text: stored(params).unwrap_or_else(|| text.clone()),
            missed: false,
        });
    }

    pub(crate) fn untyped(&mut self, thread: &ThreadId, text: &str) {
        let mut typed = self.typed.iter();
        if let Some(at) = typed.rposition(|one| one.thread == *thread && one.text == text) {
            self.typed.remove(at);
        }
    }

    /// Invariant: words outlive one run that did not carry them, since a steer the ending run
    /// never read opens the next; a run that was stopped ends their wait without a chime.
    pub(crate) fn rung(&mut self, ended: &ThreadId, event: &AgentEvent) {
        let AgentEvent::AgentEnd {
            messages, reason, ..
        } = event
        else {
            return;
        };
        let mut answered = false;
        self.typed.retain_mut(|one| {
            if one.thread != *ended {
                return true;
            }
            let carried = messages
                .iter()
                .any(|message| words_of(message).is_some_and(|said| is(&said, &one.text)));
            answered |= carried;
            !carried && !std::mem::replace(&mut one.missed, true)
        });
        if answered && *reason != Some(RunEnd::Aborted) && self.sound() {
            self.finished.push(ended.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{is, stored};

    /// The server's own text for these blocks, taken from `prompt_parts` run over them.
    #[test]
    fn a_prompt_with_things_attached_is_known_by_its_whole_text() {
        let blocks = json!({"prompt": [
            {"type": "text", "text": "ok"},
            {"type": "resource_link", "uri": "/tmp/größe.md", "name": "größe.md"},
            {"type": "image", "mimeType": "image/heic", "data": ""},
            {"type": "text", "text": "\n[attached: a.heic\n"},
        ]});
        let sent = stored(&blocks).unwrap_or_default();
        assert_eq!(sent, "ok /tmp/größe.md\n\n[attached: a.heic\n");
        assert!(is(&sent, &sent));
        let cut = format!("{sent}\n[…] prompt block 3 of 4 (image) was dropped: too big");
        assert!(is(&cut, &sent));
        assert!(!is("ok, go on", "ok") && !is("ok\n", "ok"));
    }
}
