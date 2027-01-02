//! A session no pane shows is let go: the daemon stops sending it, and its copy here is freed.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_types::acp_app::DETACH_METHOD;
use yi_types::subagent::ChildStatus;

use super::{App, RequestKind};
use crate::client::Outbound;
use crate::model::{ConsoleState, SessionId, SessionStatus};

/// How long after its last pane closed a session stays attached, so a look back costs nothing.
pub(crate) const LEFT: Duration = Duration::from_secs(600);
const UNKNOWN_METHOD: i64 = -32601;

/// The sessions this link asked for, by when the last pane that showed one went away.
#[derive(Default)]
pub(super) struct Held {
    since: HashMap<SessionId, Option<Instant>>,
    /// The daemon is older than the method: it is not asked again on this link.
    refused: bool,
}

/// Whether `id` is in use with no pane to show it: a run, an ask or a child of it is told here.
fn works(state: &ConsoleState, id: &SessionId) -> bool {
    let row = state.sessions.get(id);
    let mut children = state.children.get(id).into_iter().flatten();
    row.is_some_and(|row| matches!(row.status, SessionStatus::Working | SessionStatus::Blocked))
        || children.any(|child| matches!(child.status, ChildStatus::Running))
}

impl App {
    pub(super) fn hold(&mut self, session: &SessionId) {
        self.held.since.insert(session.clone(), None);
    }

    pub(super) fn forget_held(&mut self) {
        self.held = Held::default();
    }

    pub(super) fn let_go(&mut self, outbound: &Outbound, now: Instant) {
        if !self.connected() || self.held.refused {
            return;
        }
        let mut due = Vec::new();
        for (id, left) in &mut self.held.since {
            if self.state.session_visible(id) || works(&self.state, id) {
                *left = None;
            } else if now.saturating_duration_since(*left.get_or_insert(now)) >= LEFT {
                due.push(id.clone());
            }
        }
        for id in due {
            self.held.since.remove(&id);
            let params = json!({"sessionId": id.0});
            self.send_request(outbound, RequestKind::Detach(id), DETACH_METHOD, params);
        }
    }

    /// Frees the copy of a session let go, all but one whose composer still holds words: a parked
    /// draft lives nowhere else.
    pub(super) fn detached(&mut self, session: &SessionId, reply: &Value) {
        if let Some(error) = reply.get("error") {
            self.held.refused |= error.get("code").and_then(Value::as_i64) == Some(UNKNOWN_METHOD);
            return;
        }
        let writes = |chat: &crate::model::Chat| !chat.app.composer_text().trim().is_empty();
        if self.held.since.contains_key(session) || self.state.chat(session).is_some_and(writes) {
            return;
        }
        self.state.parked.remove(session);
        self.state.diffs.remove(session);
        self.state.notebooks.remove(session);
        self.state.children.remove(session);
        self.state.children_evicted.remove(session);
        self.resume_offsets.remove(session);
        self.replay_parts.retain(|(id, _), _| id != session);
        if let Some(row) = self.state.sessions.get_mut(session) {
            row.attached = false;
        }
        self.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use super::*;
    use crate::client::ClientEvent;
    use crate::model::{PaneContent, SessionRow};

    type Check = Result<(), Box<dyn std::error::Error>>;

    fn row(id: &SessionId, status: SessionStatus) -> SessionRow {
        SessionRow {
            id: id.clone(),
            root: "/r".to_owned(),
            status,
            attached: true,
            name: None,
            created_ms: 0,
            last_ms: 0,
            pinned: None,
        }
    }

    fn opened(sessions: usize, outbound: &Outbound) -> Result<App, Box<dyn std::error::Error>> {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/r".to_owned(), theme);
        app.reduce_client(outbound, ClientEvent::Connected);
        let pane = app.state.focused_pane_id().ok_or("no pane")?;
        for n in 0..sessions {
            let id = SessionId(format!("s{n}"));
            app.state.upsert_row(row(&id, SessionStatus::Idle));
            app.resume_into(outbound, pane, &id);
            app.state.notebooks.entry(id).or_default();
        }
        Ok(app)
    }

    fn asked(sent: &Receiver<String>) -> Vec<(Value, String)> {
        let frames = sent
            .try_iter()
            .filter_map(|line| serde_json::from_str::<Value>(&line).ok());
        let detach = frames.filter(|frame| frame["method"] == DETACH_METHOD);
        detach
            .map(|frame| {
                let session = frame["params"]["sessionId"].as_str().unwrap_or_default();
                (frame["id"].clone(), session.to_owned())
            })
            .collect()
    }

    fn answer(app: &mut App, outbound: &Outbound, asked: &[(Value, String)], reply: &Value) {
        for (id, _) in asked {
            let mut frame = reply.clone();
            frame["id"] = id.clone();
            app.reduce_client(outbound, ClientEvent::Frame(frame));
        }
    }

    /// Dies with every session ever opened kept whole and still streamed for as long as the
    /// console runs, or with one that still works or was being written to dropped.
    #[test]
    fn sessions_no_pane_shows_are_let_go_after_ten_minutes() -> Check {
        let (outbound, sent) = Outbound::capture();
        let mut app = opened(20, &outbound)?;
        let (shown, runs, draft) = ("s19", "s7", "s18");
        (app.state).set_session_status(&SessionId(runs.to_owned()), SessionStatus::Working);
        for chat in app.state.chats_mut(&SessionId(draft.to_owned())) {
            chat.app.set_draft_if_empty("half a thought");
        }
        let start = Instant::now();
        app.let_go(&outbound, start);
        app.let_go(&outbound, start + Duration::from_secs(60));
        assert_eq!(asked(&sent), [], "left for a minute");
        app.let_go(&outbound, start + LEFT);
        let gone = asked(&sent);
        assert_eq!(gone.len(), 18, "one is shown and one works: {gone:?}");
        for kept in [shown, runs] {
            assert!(!gone.iter().any(|(_, id)| id == kept), "{kept} was let go");
        }
        let done = json!({"jsonrpc": "2.0", "result": {}});
        answer(&mut app, &outbound, &gone, &done);
        let left: Vec<&str> = app.state.notebooks.keys().map(|id| id.0.as_str()).collect();
        assert_eq!(left, [draft, shown, runs], "the copies kept");
        assert_eq!(
            app.state
                .parked
                .keys()
                .map(|id| id.0.as_str())
                .collect::<Vec<_>>(),
            [draft, runs],
            "the chats kept"
        );
        let pane = app.state.focused_pane_id().ok_or("no pane")?;
        app.resume_into(&outbound, pane, &SessionId("s3".to_owned()));
        let content = app.state.panes.get(&pane).map(|pane| &pane.content);
        assert!(matches!(
            content,
            Some(PaneContent::Session { chat: Some(_), .. })
        ));
        Ok(())
    }

    /// Dies with an older daemon's "method not found" said in the chat, or asked for again on
    /// every pass.
    #[test]
    fn a_daemon_without_detach_is_asked_once_and_says_nothing() -> Check {
        let (outbound, sent) = Outbound::capture();
        let mut app = opened(3, &outbound)?;
        app.tick(&outbound);
        for left in app.held.since.values_mut() {
            *left = left.and_then(|at| at.checked_sub(LEFT));
        }
        app.tick(&outbound);
        let (first, start) = (asked(&sent), Instant::now());
        assert_eq!(first.len(), 2);
        let old = json!({"jsonrpc": "2.0",
            "error": {"code": UNKNOWN_METHOD, "message": "method not found: _yi/detach"}});
        app.dirty = false;
        answer(&mut app, &outbound, &first, &old);
        assert!(!app.dirty, "an older daemon's refusal was said");
        app.hold(&SessionId("s0".to_owned()));
        app.let_go(&outbound, start + LEFT);
        app.let_go(&outbound, start + LEFT + LEFT);
        assert_eq!(asked(&sent), [], "asked again");
        assert_eq!(
            app.state.notebooks.len(),
            3,
            "a copy the daemon still feeds was freed"
        );
        Ok(())
    }
}
