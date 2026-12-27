//! A draft rewritten before it is sent (`_yi/rewrite`), as the terminal's composer asks: the
//! answer is kept with the draft it was asked about.

use serde_json::{Value, json};
use yi_types::config::RewriteLength;

use crate::ids::ThreadId;
use crate::reduce::state::{Asked, Wire};
use crate::reduce::threads::Thread;

/// A rewrite's answer and the draft it was asked about: the composer takes it only while it
/// still holds that draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rewritten {
    pub draft: String,
    pub outcome: Result<String, String>,
}

/// The text of a REWRITE command: the length word, a space, then the draft.
pub fn rewrite_text(length: RewriteLength, draft: &str) -> String {
    format!("{} {draft}", word(length))
}

pub fn word(length: RewriteLength) -> &'static str {
    match length {
        RewriteLength::Short => "short",
        RewriteLength::Medium => "medium",
        RewriteLength::Long => "long",
    }
}

/// `_yi/rewrite_length`'s params from a REWRITE_LENGTH command's text, the length checked.
pub(crate) fn rewrite_length_params(thread: &ThreadId, text: &str) -> Option<Value> {
    let length = serde_json::from_value::<RewriteLength>(Value::from(text.trim())).ok()?;
    Some(json!({"sessionId": thread, "length": word(length)}))
}

/// `_yi/rewrite`'s params from a REWRITE command's text, the length checked.
pub(crate) fn rewrite_params(thread: &ThreadId, text: &str) -> Option<Value> {
    let (length, draft) = text.split_once(' ')?;
    serde_json::from_value::<RewriteLength>(Value::from(length)).ok()?;
    Some(json!({"sessionId": thread, "draft": draft, "length": length}))
}

/// The rewrite length a new or resumed thread's rewriter model starts at.
pub(crate) fn meta(thread: &mut Thread, result: &Value) {
    let length = result.pointer("/_meta/yi/rewriter").cloned();
    thread.rewriter = length.and_then(|length| serde_json::from_value(length).ok());
    thread.rewrite_off = false;
}

impl Wire {
    /// `_yi/rewrite`'s answer, or its refusal, for the composer still holding `draft`.
    pub(crate) fn rewrote(
        &mut self,
        id: &ThreadId,
        draft: String,
        outcome: Result<&Value, String>,
    ) {
        let outcome = match outcome {
            Ok(result) => match (
                result.get("text").and_then(Value::as_str),
                result.get("reason"),
            ) {
                (Some(text), _) => Ok(text.to_owned()),
                (None, reason) => Err(reason
                    .and_then(Value::as_str)
                    .unwrap_or("no text came back")
                    .to_owned()),
            },
            Err(why) => Err(why),
        };
        self.thread(id).rewritten = Some(Rewritten { draft, outcome });
    }
}

impl Asked {
    /// A rewrite's draft, read from its params.
    pub(crate) fn rewrite(thread: ThreadId, params: &Value) -> Self {
        let draft = params
            .get("draft")
            .and_then(Value::as_str)
            .unwrap_or_default();
        Self::Rewrite {
            thread,
            draft: draft.to_owned(),
        }
    }
}
