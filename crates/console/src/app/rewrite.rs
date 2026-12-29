use serde_json::{Value, json};
use yi_tui::{Reply, UiEvent};
use yi_types::config::RewriteLength;
use yi_types::settle::BringAsk;

use super::kind::DraftKind;
use super::{App, RequestKind};
use crate::client::Outbound;
use crate::commit::Ask;
use crate::layout::PaneId;
use crate::model::{PaneContent, SessionId};
use std::time::Duration;

/// A rewrite may take the rewriter's own 20 s deadline, so the console waits past it.
const REWRITE_DEADLINE: Duration = Duration::from_secs(30);
/// An MCP server has 90 s at the host to give a prompt, and a locked keychain asks its owner.
const LONG_DEADLINE: Duration = Duration::from_secs(120);
/// Incident: a first engine start downloads its model, 18 GB for Inkling, before it answers.
const LOCAL_DEADLINE: Duration = Duration::from_secs(60 * 60);
/// A drafted commit message has 60 s on the host, and a big folder's changes take their time.
const DRAFT_DEADLINE: Duration = Duration::from_secs(90);

pub(super) fn trace_answered(pending: &super::Pending) {
    if yi_types::trace::enabled() {
        let kind = format!("{:?}", pending.kind);
        let label = kind.split('(').next().unwrap_or_default();
        let name = format!("rpc {label}");
        yi_types::trace::complete(&name, pending.sent_us, serde_json::Map::new());
    }
}

/// None for what writes a folder, starts a program or runs a hook: it ends when it
/// is done, whether or not anybody waits, and only its answer says what it did.
pub(super) fn deadline_of(kind: &RequestKind) -> Option<Duration> {
    Some(match kind {
        RequestKind::Edits(_)
        | RequestKind::CodeChange(_)
        | RequestKind::Debug(..)
        | RequestKind::Tests(..)
        | RequestKind::Commit(_, Ask::Commit(_) | Ask::Push)
        | RequestKind::Draft(DraftKind::Bring(_, BringAsk::Finish)) => return None,
        RequestKind::Rewrite(..) => REWRITE_DEADLINE,
        RequestKind::Slash(_) | RequestKind::Secret(_) => LONG_DEADLINE,
        RequestKind::Settings(_, super::settings::Ask::Local) => LOCAL_DEADLINE,
        RequestKind::Commit(..) => DRAFT_DEADLINE,
        _ => super::REQUEST_DEADLINE,
    })
}

pub(super) fn side_outcome(reply: &Value, nullable: bool) -> Result<Option<String>, String> {
    let reason = reply.pointer("/result/reason");
    let text = reply.pointer("/result/text");
    if let Some(reason) = reason.filter(|_| nullable) {
        return Err(reason.as_str().unwrap_or("no reason given").to_owned());
    }
    if let Some(value) = text
        && (nullable || value.is_string())
    {
        return Ok(value.as_str().map(str::to_owned));
    }
    if let Some(reason) = reason.and_then(Value::as_str) {
        return Err(reason.to_owned());
    }
    let name = if nullable { "suggestion" } else { "rewrite" };
    Err(reply
        .pointer("/error/message")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("the daemon sent no {name}")))
}

impl App {
    /// A press on a position of a chat's improve control.
    pub(super) fn pick_rewrite(
        &mut self,
        outbound: &Outbound,
        pane: PaneId,
        position: Option<RewriteLength>,
    ) {
        let session = match self
            .state
            .panes
            .get_mut(&pane)
            .map(|pane| &mut pane.content)
        {
            Some(PaneContent::Session {
                session: Some(session),
                chat: Some(chat),
            }) => {
                chat.app.pick_rewrite(position);
                Some(session.clone())
            }
            _ => None,
        };
        if let (Some(session), Some(length)) = (session, position) {
            self.send_rewrite_length(outbound, &session, length);
        }
        self.dirty = true;
    }

    pub(super) fn send_rewrite_length(
        &mut self,
        outbound: &Outbound,
        session: &SessionId,
        length: RewriteLength,
    ) {
        self.state.rewriters.insert(session.clone(), length);
        if !self.connected() {
            return;
        }
        let params = json!({"sessionId": session.0, "length": length});
        self.send_request(
            outbound,
            RequestKind::SetRewriteLength(session.clone()),
            yi_types::acp_method::REWRITE_LENGTH_METHOD,
            params,
        );
    }

    pub(super) fn send_rewrite(
        &mut self,
        outbound: &Outbound,
        session: &SessionId,
        (ask, length, draft): (u64, RewriteLength, String),
    ) {
        if !self.connected() {
            let outcome = Err("not connected to the daemon".to_owned());
            return self.answer_rewrite(session, ask, outcome);
        }
        let params = json!({"sessionId": session.0, "length": length, "draft": draft});
        let kind = RequestKind::Rewrite(session.clone(), ask);
        self.send_request(outbound, kind, "_yi/rewrite", params);
    }

    pub(super) fn absorb_rewrite(&mut self, session: &SessionId, ask: u64, reply: &Value) {
        let outcome = side_outcome(reply, false)
            .and_then(|text| text.ok_or_else(|| "the daemon sent no rewrite".to_owned()));
        self.answer_rewrite(session, ask, outcome);
    }

    pub(super) fn answer_rewrite(
        &mut self,
        session: &SessionId,
        ask: u64,
        outcome: Result<String, String>,
    ) {
        self.fan_out(session, || {
            UiEvent::Reply(Reply::Rewritten {
                ask,
                outcome: outcome.clone(),
            })
        });
    }

    /// The session's chats learn their composer control from its open result; a chat built
    /// after that is told by [`App::make_chat`].
    pub(super) fn learn_rewriter(&mut self, session: &SessionId, start: RewriteLength) {
        let changed = self.state.rewriters.get(session) != Some(&start);
        self.state.rewriters.insert(session.clone(), start);
        if changed {
            self.fan_out(session, || UiEvent::Reply(Reply::Rewriter(start)));
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use yi_tui::colors::{ColorTier, Theme};

    use super::super::{App, MouseKind};
    use crate::present;

    fn painted(terminal: &Terminal<ratatui::backend::TestBackend>) -> String {
        let buffer = terminal.backend().buffer();
        let width = usize::from(buffer.area.width);
        let cells: Vec<&str> = buffer.content().iter().map(|cell| cell.symbol()).collect();
        cells.chunks(width).map(|row| row.concat() + "\n").collect()
    }

    /// The control is drawn by the chat and clicked through the console's hit table: a press
    /// on a position's rectangle picks it, and the next paint marks that one.
    #[test]
    fn a_press_on_a_position_of_the_improve_control_picks_it()
    -> Result<(), Box<dyn std::error::Error>> {
        use yi_types::config::RewriteLength;
        let theme = Theme::new(ColorTier::TrueColor, true);
        let mut app = App::new("/repo".to_owned(), theme);
        let session = crate::model::SessionId("s-improve".to_owned());
        let pane = app.state.focused_pane_id().ok_or("a pane")?;
        let mut chat = app.make_chat(&session);
        chat.app
            .apply(yi_tui::Reply::Rewriter(RewriteLength::Medium));
        if let Some(slot) = app.state.panes.get_mut(&pane) {
            slot.content = crate::model::PaneContent::Session {
                session: Some(session),
                chat: Some(chat),
            };
        }
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 30))?;
        let mut paint = |app: &mut App| -> Result<String, Box<dyn std::error::Error>> {
            let mut out = Vec::new();
            let mut cache = std::collections::HashMap::new();
            present(app, &mut terminal, &theme, &mut cache, &mut out)?;
            Ok(painted(&terminal))
        };
        let before = paint(&mut app)?;
        assert!(before.contains("improve: off \u{b7} short \u{b7} [medium] \u{b7} long"));

        let hits = app.hits.as_ref().ok_or("no hits")?;
        let long = hits.controls.iter().find_map(|(rect, hit)| {
            matches!(
                hit,
                crate::render::Hit::Improve(_, Some(RewriteLength::Long))
            )
            .then_some(*rect)
        });
        let long = long.ok_or("the long position is not a control")?;
        let (events, _received) = crate::client::events();
        let socket = std::env::temp_dir().join("yi-improve-click-no-daemon.sock");
        let (outbound, _threads) = crate::client::spawn(socket, events);
        app.handle_mouse(&outbound, MouseKind::Down, long.x, long.y);
        outbound.shutdown();
        let after = paint(&mut app)?;
        assert!(
            after.contains("improve: off \u{b7} short \u{b7} medium \u{b7} [long]"),
            "{after}"
        );
        Ok(())
    }

    /// The pick reaches the session and a config frame with the same length leaves the chat's
    /// pick alone; a frame with a new length moves it.
    #[test]
    fn a_length_pick_is_saved_per_session_and_an_unchanged_frame_keeps_it()
    -> Result<(), Box<dyn std::error::Error>> {
        use yi_types::config::RewriteLength;
        let theme = Theme::new(ColorTier::TrueColor, true);
        let mut app = App::new("/repo".to_owned(), theme);
        let session = crate::model::SessionId("s-improve-sticky".to_owned());
        let pane = app.state.focused_pane_id().ok_or("a pane")?;
        let mut chat = app.make_chat(&session);
        chat.app
            .apply(yi_tui::Reply::Rewriter(RewriteLength::Medium));
        if let Some(slot) = app.state.panes.get_mut(&pane) {
            slot.content = crate::model::PaneContent::Session {
                session: Some(session.clone()),
                chat: Some(chat),
            };
        }
        let (events, _received) = crate::client::events();
        let socket = std::env::temp_dir().join("yi-improve-sticky-no-daemon.sock");
        let (outbound, _threads) = crate::client::spawn(socket, events);
        app.pick_rewrite(&outbound, pane, Some(RewriteLength::Long));
        assert_eq!(
            app.state.rewriters.get(&session),
            Some(&RewriteLength::Long),
            "the pick is stored per session"
        );
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 30))?;
        let mut paint = |app: &mut App| -> Result<String, Box<dyn std::error::Error>> {
            let mut out = Vec::new();
            let mut cache = std::collections::HashMap::new();
            present(app, &mut terminal, &theme, &mut cache, &mut out)?;
            Ok(painted(&terminal))
        };
        assert!(paint(&mut app)?.contains("[long]"));
        app.learn_rewriter(&session, RewriteLength::Long);
        app.pump_chats(&outbound);
        assert!(
            paint(&mut app)?.contains("[long]"),
            "an unrelated frame with the same length keeps the pick"
        );
        app.learn_rewriter(&session, RewriteLength::Short);
        app.pump_chats(&outbound);
        assert!(
            paint(&mut app)?.contains("[short]"),
            "a frame with a new length moves the control"
        );
        outbound.shutdown();
        Ok(())
    }

    /// Dies with a replace of a large folder said to be lost while it runs, its undo dropped.
    #[test]
    fn a_replace_is_waited_for_and_a_search_is_given_up() {
        assert_eq!(super::deadline_of(&crate::app::RequestKind::Edits(1)), None);
        let rename = crate::app::RequestKind::CodeChange(1);
        assert_eq!(super::deadline_of(&rename), None);
        assert!(super::deadline_of(&crate::app::RequestKind::Search(1, 1)).is_some());
    }
}
