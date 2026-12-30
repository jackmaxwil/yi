use std::sync::Arc;

use yi_loop::LoopConfig;
use yi_types::message::AgentMessage;

use super::{AgentSession, Shared, fill};

/// Why the run may not end yet, or none; it may block.
pub type FinishHook = dyn Fn() -> Option<String> + Send + Sync;

impl AgentSession {
    pub fn set_finish_hook(&self, hook: Arc<FinishHook>) {
        fill(&self.shared.finish, hook);
    }
}

/// The harness judges a run's end off the loop's thread. A question ends the turn with the work
/// still open, so it is owed at the next end instead.
pub(super) fn wire_finish(config: &mut LoopConfig, shared: &Arc<Shared>) {
    let Some(hook) = shared.finish.lock().ok().and_then(|slot| slot.clone()) else {
        return;
    };
    let shared = Arc::clone(shared);
    config.finish = Some(Box::new(move |collected| {
        let asked = (collected.iter().rev())
            .take_while(|message| matches!(message, AgentMessage::ToolResult { .. }))
            .any(|message| {
                matches!(message, AgentMessage::ToolResult { tool_name, .. } if tool_name == "ask_user")
            });
        let (hook, shared) = (Arc::clone(&hook), Arc::clone(&shared));
        Box::pin(async move {
            if asked || shared.last_word_due() {
                return None;
            }
            let refusal = tokio::task::spawn_blocking(move || hook()).await.ok()??;
            // The next reply is an answer of its own, below the one this sends back.
            *super::answer::state(&shared) = super::answer::Answering::Open;
            Some(AgentMessage::host_note(
                "harness",
                refusal,
                yi_session::now_ms(),
            ))
        })
    }));
}
