//! The state the thought-orb takes for a thread, in the order every client shares: read from
//! the newest turn alone, since a client's poll asks it every frame.

use yi_orb::{OrbState, Turn};
use yi_types::message::{AgentMessage, Content};

use crate::reduce::state::Wire;
use crate::reduce::threads::{Run, Thread};
use crate::reduce::turns::{Body, Message, ToolCall, ToolState};

#[cfg(test)]
mod tests;

fn name(call: &ToolCall) -> &str {
    &call.name
}

fn prompt(message: &Message) -> bool {
    matches!(&message.body, Body::Message(said) if matches!(**said, AgentMessage::User { .. }))
}

impl Thread {
    /// The orb's state for this thread, read from its newest turn into the order every client
    /// shares ([`OrbState::of_turn`]); none rests it as the `Yi` mark.
    pub fn orb(&self, wire: &Wire) -> Option<OrbState> {
        let transcript = &self.transcript;
        let turn = || transcript.messages.iter().rev().take_while(|m| !prompt(m));
        let calls = || {
            let blocks = turn().flat_map(|message| message.blocks().iter().rev());
            blocks.filter_map(|block| match block {
                Content::ToolCall { id, .. } => transcript.tools.get(id.as_str()),
                _ => None,
            })
        };
        let last = calls().next();
        let running = self.state == Run::Running;
        let streaming = transcript.messages.last().filter(|m| m.done.is_none());
        let block = streaming.and_then(|message| message.blocks().last());
        // The question card is up: the turn ended on an `ask_user` the person answers.
        let card =
            !running && last.is_some_and(|c| c.name == "ask_user" && c.state == ToolState::Done);
        // A step whose ask this app no longer holds waits on nobody, so the orb rests.
        let held = self.state == Run::NeedsYou && !self.lost();
        let state = Turn {
            asked: wire.waiting().any(|ask| ask.thread == self.id) || held || card,
            running,
            wait: transcript.wait.as_ref(),
            armed: false,
            running_tool: calls().find(|c| c.state == ToolState::Running).map(name),
            writing_tool: match block {
                Some(Content::ToolCall { name, .. }) => Some(name.as_str()),
                _ => None,
            },
            children: self.agents.iter().filter(|a| a.ended().is_none()).count(),
            composing: matches!(block, Some(Content::Text { .. })),
            thinking: matches!(block, Some(Content::Thinking { .. })),
            last_tool: last.map(name),
            todos: self.work.todos.as_deref(),
        };
        OrbState::of_turn(&state)
    }
}
