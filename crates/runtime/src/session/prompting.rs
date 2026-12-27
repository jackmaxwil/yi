use super::task;
use super::{
    AgentMessage, AgentSession, Arc, Attribution, RunParts, Status, UserContent, prompt_text, run,
    start_ext,
};
use crate::SessionError;

impl AgentSession {
    pub fn prompt(&self, text: &str) -> Result<(), SessionError> {
        self.clear_mcp_tail();
        self.prompt_message(task(text))
    }

    pub fn prompt_message(&self, prompt: AgentMessage) -> Result<(), SessionError> {
        self.prompt_requested(prompt, None)
    }

    pub fn prompt_requested(
        &self,
        prompt: AgentMessage,
        requested: Option<u64>,
    ) -> Result<(), SessionError> {
        crate::secret::heard(&prompt);
        let prompt = match prompt {
            AgentMessage::User {
                content: UserContent::Text(text),
                timestamp,
                attribution: Attribution::User,
            } => AgentMessage::user_input(
                UserContent::Text(
                    self.capture_secrets(&text)
                        .map_err(SessionError::SecretUnsafe)?,
                ),
                timestamp,
            ),
            other => other,
        };
        crate::web_search::rebind(self);
        if self.status() == Status::Idle {
            start_ext(&self.shared, &prompt_text(&prompt));
        }
        run::spawn_run(self.parts(), prompt, requested)
    }

    pub(super) fn parts(&self) -> RunParts {
        RunParts {
            shared: Arc::clone(&self.shared),
            provider: Arc::clone(&self.provider),
            system_prompt: self.prompt_source(),
            tool_execution: self.config.tool_execution,
            compactor: self.compactor.clone(),
            on_compacted: self.on_compacted.lock().ok().and_then(|slot| slot.clone()),
            tool_cwd: self.tool_cwd.lock().ok().and_then(|slot| slot.clone()),
            permission: self.permission_broker(),
            wall: self.wall(),
        }
    }

    pub fn reset(&self) {
        if let Some(broker) = self.permission_broker() {
            broker.forget_rules();
        }
        if let Ok(mut messages) = self.shared.messages.lock() {
            messages.clear();
        }
        if let Ok(mut store) = self.shared.store.lock() {
            *store = None;
        }
        if let Ok(mut slot) = self.shared.store_error.lock() {
            *slot = None;
        }
        if let Ok(mut slot) = self.shared.save_failure.lock() {
            *slot = None;
        }
    }

    pub(crate) fn runs(&self) -> (u64, u64) {
        let running = self
            .shared
            .status
            .lock()
            .is_ok_and(|status| *status == Status::Running);
        let started = self.shared.runs.load(std::sync::atomic::Ordering::SeqCst);
        (started, started.saturating_sub(u64::from(running)))
    }
}
