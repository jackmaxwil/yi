//! What is sent to a session as a prompt: kept until it is answered, sent again over a new link,
//! and its answer told by a sound.

use serde_json::{Value, json};
use yi_types::message::AgentMessage;

use super::{App, RequestKind};
use crate::client::Outbound;
use crate::model::SessionId;

/// Invariant: the reducer only asks; the terminal loop plays, so a test makes no sound.
#[derive(Default)]
pub struct Chime {
    pub due: bool,
    /// Prompts and steers typed here and not yet answered, the only runs that chime.
    pub(super) waiting: Vec<(SessionId, String, bool)>,
}

/// A prompt's params, kept to send again on the next link: its `requestId` makes that safe.
#[derive(Clone, PartialEq, Eq)]
pub struct Resend(Value);

impl std::fmt::Debug for Resend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Resend")
    }
}

impl App {
    pub(super) fn send_prompt(&mut self, outbound: &Outbound, mut params: Value) {
        if params.pointer("/_meta/yi/requestId").is_none() {
            let (pid, now) = (std::process::id(), yi_types::trace::now_us());
            let id = format!("console-{pid}-{now}-{}", self.next_request);
            params["_meta"] = json!({"yi": {"requestId": id}});
            if let (Some(session), Some(text)) = (
                params["sessionId"].as_str(),
                params["prompt"][0]["text"].as_str(),
            ) {
                self.expect_chime(session, text);
            }
        }
        let kind = RequestKind::Prompt(Resend(params.clone()));
        self.send_request(outbound, kind, "session/prompt", params);
    }

    pub(super) fn expect_chime(&mut self, session: &str, text: &str) {
        let waiting = (SessionId(session.to_owned()), text.to_owned(), false);
        self.chime.waiting.push(waiting);
    }

    /// Invariant: a wait outlives one run that did not carry it, since a steer the ending run
    /// never read opens the next; an aborted run ends its waits without a chime.
    pub(super) fn chime_for(
        &mut self,
        ended: &SessionId,
        messages: &[AgentMessage],
        aborted: bool,
    ) -> bool {
        let mut answered = false;
        self.chime.waiting.retain_mut(|(session, text, missed)| {
            if session != ended {
                return true;
            }
            let carried = messages.iter().any(|message| {
                matches!(message, AgentMessage::User { .. }) && message.plain_text() == *text
            });
            answered |= carried;
            !carried && !std::mem::replace(missed, true)
        });
        self.chime.due |= self.state.sound && answered && !aborted;
        answered
    }

    pub(super) fn park_prompts(&mut self) {
        self.lose_debug();
        self.lose_commits();
        (self.pending).retain(|_, pending| matches!(pending.kind, RequestKind::Prompt(_)));
        self.lose_drafts();
    }

    /// The prompts a lost link left unanswered, in send order, each under its first request id.
    pub(super) fn resend_prompts(&mut self, outbound: &Outbound) {
        let lost =
            (self.pending).extract_if(|_, pending| matches!(pending.kind, RequestKind::Prompt(_)));
        let mut lost: Vec<_> = lost.collect();
        lost.sort_by_key(|(id, _)| id.0);
        for (_, pending) in lost {
            if let RequestKind::Prompt(Resend(params)) = pending.kind {
                self.send_prompt(outbound, params);
            }
        }
    }
}

pub(super) fn prompt_images_params(
    id: &str,
    text: &str,
    images: &[yi_tui::clipboard::ClipImage],
) -> Value {
    let mut blocks = vec![json!({"type": "text", "text": text})];
    blocks.extend(images.iter().map(image_block));
    json!({"sessionId": id, "prompt": blocks})
}

pub(super) fn steer_images_params(
    id: &str,
    text: &str,
    images: &[yi_tui::clipboard::ClipImage],
) -> Value {
    json!({"sessionId": id, "text": text, "prompt": images.iter().map(image_block).collect::<Vec<_>>()})
}

fn image_block(image: &yi_tui::clipboard::ClipImage) -> Value {
    json!({"type": "image", "mimeType": image.mime_type, "data": image.data})
}
