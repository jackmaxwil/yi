//! The state the thought-orb takes for a thread, by the TUI's order: read from the newest turn
//! alone, since a client's poll asks it every frame.

use yi_orb::OrbState;
use yi_types::event::Wait;
use yi_types::message::{AgentMessage, Content};

use crate::reduce::approvals::Ask;
use crate::reduce::threads::{Run, Thread};
use crate::reduce::turns::{Body, Message, ToolCall, ToolState};

#[cfg(test)]
mod tests;

/// An answer's blocks, newest last; none for any other kind of message.
fn blocks(message: &Message) -> &[Content] {
    match &message.body {
        Body::Message(said) => match said.as_ref() {
            AgentMessage::Assistant { content, .. } => content,
            _ => &[],
        },
        Body::Raw(_) => &[],
    }
}

fn prompt(message: &Message) -> bool {
    matches!(&message.body, Body::Message(said) if matches!(**said, AgentMessage::User { .. }))
}

impl Thread {
    /// None while nothing runs and nothing is asked: the orb rests as the `Yi` mark.
    pub fn orb(&self, asks: &[Ask]) -> Option<OrbState> {
        let transcript = &self.transcript;
        let asked = asks
            .iter()
            .any(|ask| ask.answer.is_none() && ask.thread == self.id);
        if asked || self.state == Run::NeedsYou {
            return Some(OrbState::Listening);
        }
        let running = self.state == Run::Running;
        match transcript.wait {
            // Incident: `/compact` in an idle session runs no turn, and drawing nothing until it
            // finished made a slow compaction look like a dropped command.
            Some(Wait::Compaction { .. }) => return Some(OrbState::Condensing),
            Some(Wait::Retry { .. }) if running => return Some(OrbState::Stalled),
            Some(Wait::KernelBoot { .. }) if running => return Some(OrbState::KernelBoot),
            _ => {}
        }
        let turn = || transcript.messages.iter().rev().take_while(|m| !prompt(m));
        let calls = || {
            let blocks = turn().flat_map(|message| blocks(message).iter().rev());
            blocks.filter_map(|block| match block {
                Content::ToolCall { id, .. } => transcript.tools.get(id.as_str()),
                _ => None,
            })
        };
        let tool = |name: &str| {
            OrbState::of_tool(name, || {
                let progress = self.work.todos.as_ref().map(|todos| todos.progress());
                progress.map_or((0, 0), |p| (p.done, p.total))
            })
        };
        let last = calls().next();
        if !running {
            // The question card is up: the turn ended on an `ask_user` the person answers.
            let asking = last.is_some_and(|c| c.name == "ask_user" && c.state == ToolState::Done);
            return asking.then_some(OrbState::Listening);
        }
        if let Some(call) = calls().find(|call| call.state == ToolState::Running) {
            return Some(tool(&call.name));
        }
        let streaming = transcript.messages.last().filter(|m| m.done.is_none());
        let block = streaming.and_then(|message| blocks(message).last());
        if let Some(Content::ToolCall { name, .. }) = block {
            return Some(tool(name));
        }
        let children = self.agents.iter().filter(|a| a.ended().is_none()).count();
        if children > 0 {
            let children = u8::try_from(children).unwrap_or(u8::MAX);
            return Some(OrbState::Delegating { children });
        }
        match block {
            Some(Content::Text { .. }) => Some(OrbState::Composing),
            Some(Content::Thinking { .. }) => Some(OrbState::Thinking),
            // Incident: a read ends in milliseconds, far inside one exit's lead, so its state
            // never showed; the last tool holds the orb until the model streams again.
            _ => Some(last.map_or(OrbState::Awaiting, |call: &ToolCall| tool(&call.name))),
        }
    }
}
