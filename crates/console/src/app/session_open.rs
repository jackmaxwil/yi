use yi_tui::Command;

use super::App;
use crate::client::Outbound;
use crate::layout::PaneId;
use crate::model::{SessionId, SessionRow, SessionStatus};

impl App {
    pub(crate) fn open_session_action(
        &mut self,
        outbound: &Outbound,
        pane_id: PaneId,
        action: yi_tui::hits::SessionAction,
    ) {
        let session = SessionId(action.id.clone());
        if let Some(cwd) = action.cwd.clone() {
            self.state
                .sessions
                .entry(session.clone())
                .or_insert_with(|| SessionRow {
                    id: session.clone(),
                    root: cwd,
                    status: SessionStatus::Idle,
                    attached: false,
                    name: Some(action.title.clone()),
                    created_ms: 0,
                    last_ms: 0,
                    pinned: None,
                });
        }
        if let Some(prompt) = action.prompt {
            self.pending_prompts.insert(session.clone(), prompt);
        }
        self.resume_into(outbound, pane_id, &session);
        self.dirty = true;
    }
    pub(super) fn send_prompt_text(
        &mut self,
        outbound: &Outbound,
        session: &SessionId,
        text: String,
    ) {
        self.send_command(outbound, session, Command::Prompt(text));
    }
}
