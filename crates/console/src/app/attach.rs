//! A thing put on a prompt: a chat picked in the palette or the sidebar's menu, a review comment, or
//! a row of the findings panel, each one mark in the draft.

use crate::model::SessionId;

use super::App;

/// What the palette's query opens with to pick a chat to attach.
pub(crate) const ATTACH: &str = "attach ";

impl App {
    /// Sets a thing in the draft of the chat that holds `session`: its mark there, or why not.
    pub(super) fn attach(
        &mut self,
        session: &SessionId,
        label: &str,
        words: &str,
    ) -> Result<String, String> {
        let chat = self.state.chats_mut(session).into_iter().next();
        chat.ok_or("no open chat holds this session, so there is no prompt to add to")?
            .app
            .attach(label, words)
    }

    /// Sets a named thing in the draft, its mark short enough to read in one line.
    pub(super) fn attach_thing(
        &mut self,
        session: &SessionId,
        thing: &str,
        title: &str,
        words: &str,
    ) -> Result<String, String> {
        let short: String = title.chars().take(24).collect();
        let cut = if short == title { "" } else { "…" };
        let words = format!("Attached: {thing} · {title}\n{words}");
        self.attach(session, &format!("{thing} · {short}{cut}"), &words)
    }

    /// The chats `typed` names, all but the one they would go to.
    pub(super) fn attachable(&self, typed: &str) -> Vec<SessionId> {
        let here = self.state.focused_session();
        let mut chats = self.navigator_matches(typed.trim());
        chats.retain(|id| Some(id) != here.as_ref());
        chats
    }

    /// Invariant: the prompt carries the other chat's address, never its words: they may be long,
    /// and the address reads the chat as it stands when the prompt runs.
    pub(super) fn attach_chat(&mut self, other: &SessionId) {
        let Some(here) = self.state.focused_session() else {
            return self.note("open a chat first; the attached one goes in its prompt");
        };
        if here == *other {
            return self.note("that is the chat this prompt is in");
        }
        let row = self.state.sessions.get(other);
        let title = row.map_or_else(|| other.0.clone(), |row| row.seed().to_owned());
        let words = format!("read(\"history://{}\") is its transcript", other.0);
        match self.attach_thing(&here, "chat", &title, &words) {
            Ok(_) => self.state.focus_panes(),
            Err(why) => self.note(&why),
        }
        self.dirty = true;
    }
}
