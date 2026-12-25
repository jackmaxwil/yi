use ratatui::crossterm::event::Event as CtEvent;
use yi_tui::Command;
use yi_tui::input::handle_terminal_event;

use super::App;
use crate::client::Outbound;
use crate::layout::PaneId;
use crate::model::{PaneContent, SessionId, SessionRow, SessionStatus};

impl App {
    /// The screen's new size, for the chat of every pane.
    pub(super) fn resized(&mut self, cols: u16, rows: u16) {
        for pane in self.state.panes.values_mut() {
            if let PaneContent::Session {
                chat: Some(chat), ..
            } = &mut pane.content
            {
                let resized = CtEvent::Resize(cols, rows);
                handle_terminal_event(&mut chat.app, &chat.commands.0, resized);
            }
        }
        self.avatars.forget();
        self.pending_clear = true;
        self.dirty = true;
    }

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
