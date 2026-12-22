use yi_tui::Command;

use super::App;
use crate::client::Outbound;
use crate::layout::PaneId;
use crate::model::{PaneContent, SessionId};

impl App {
    pub(crate) fn open(&mut self, outbound: &Outbound, from: PaneId, child: &str) {
        let Some((_, session, created)) = self.place_child(from, child) else {
            return;
        };
        if created {
            self.send_command(outbound, &session, Command::ChildHistory(child.to_owned()));
        }
    }

    /// Invariant: a child transcript opens once per window, so a second Enter focuses the pane
    /// already showing it instead of splitting the tab again.
    fn place_child(&mut self, from: PaneId, child: &str) -> Option<(PaneId, SessionId, bool)> {
        let session = match self.state.panes.get(&from).map(|pane| &pane.content) {
            Some(PaneContent::Child { session, .. }) => session.clone(),
            Some(PaneContent::Session {
                session: Some(session),
                ..
            }) => session.clone(),
            _ => return None,
        };
        let (name, of, total) = match self.state.panes.get(&from).map(|pane| &pane.content) {
            Some(PaneContent::Session {
                chat: Some(chat), ..
            }) => chat.app.child_spot(child),
            Some(PaneContent::Child { name, .. }) => (name.clone(), 1, 1),
            _ => (child.to_owned(), 1, 1),
        };
        let existing = self
            .state
            .panes
            .iter()
            .find_map(|(id, pane)| match &pane.content {
                PaneContent::Child { child: name, .. } if name == child => Some(*id),
                _ => None,
            });
        if let Some(id) = existing {
            self.focus_pane(id);
            self.dirty = true;
            return Some((id, session, false));
        }
        self.focus_pane(from);
        if let Some(PaneContent::Session {
            chat: Some(chat), ..
        }) = self
            .state
            .panes
            .get_mut(&from)
            .map(|pane| &mut pane.content)
        {
            chat.app.pin_child(child, true);
        }
        let _ = self
            .state
            .split_focused_at(ratatui::layout::Direction::Horizontal, 0.5);
        let new = self.state.focused_pane_id().filter(|id| *id != from)?;
        let mut chat = self.make_chat(&session);
        chat.app.bind_child(child, &name, of, total);
        let pane = self.state.panes.get_mut(&new)?;
        pane.scroll_from_bottom = 0;
        pane.content = PaneContent::Child {
            session: session.clone(),
            child: child.to_owned(),
            name,
            chat,
        };
        self.focus_pane(new);
        self.dirty = true;
        Some((new, session, true))
    }

    /// One subagent's events reach only its own pane, never its parent's transcript.
    pub(super) fn fan_out_child(
        &mut self,
        session: &SessionId,
        child: &str,
        make: impl Fn() -> yi_tui::UiEvent,
    ) {
        for pane in self.state.panes.values_mut() {
            if let PaneContent::Child {
                session: bound,
                child: id,
                name: _,
                chat,
            } = &mut pane.content
                && bound == session
                && id == child
            {
                let _ = chat.events.0.send(make());
                self.dirty = true;
            }
        }
    }

    /// Enter on a picked row of the focused chat opens that child beside it.
    pub(super) fn take_pick_child(&mut self) -> Option<String> {
        let id = self.state.focused_pane_id()?;
        let pane = self.state.panes.get_mut(&id)?;
        let PaneContent::Session {
            chat: Some(chat), ..
        } = &mut pane.content
        else {
            return None;
        };
        chat.app.open_picked_child()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::PaneContent;

    #[test]
    fn opening_the_same_child_twice_keeps_one_pane() -> Result<(), Box<dyn std::error::Error>> {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/r".to_owned(), theme);
        let session = SessionId("s-a".to_owned());
        let chat = app.make_chat(&session);
        let home = app.state.focused_pane_id().ok_or("a pane")?;
        app.state.panes.get_mut(&home).ok_or("the pane")?.content = PaneContent::Session {
            session: Some(session),
            chat: Some(chat),
        };
        let before = app.state.panes.len();
        app.place_child(home, "c1");
        let split = app.state.panes.len();
        app.place_child(home, "c1");
        assert_eq!(
            split,
            before.saturating_add(1),
            "the first Enter split beside"
        );
        assert_eq!(app.state.panes.len(), split, "the second Enter reused it");
        let home_pane = app.state.panes.get(&home).ok_or("the home pane")?;
        if let PaneContent::Session {
            chat: Some(chat), ..
        } = &home_pane.content
        {
            assert!(
                chat.app.is_child_pinned("c1"),
                "opening a child pane pins it"
            );
        }
        app.state.close_focused_pane();
        let home_pane = app.state.panes.get(&home).ok_or("the home pane")?;
        if let PaneContent::Session {
            chat: Some(chat), ..
        } = &home_pane.content
        {
            assert!(
                !chat.app.is_child_pinned("c1"),
                "closing the child pane unpins it"
            );
        }
        Ok(())
    }
}
