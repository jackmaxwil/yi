use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Direction;
use serde_json::Value;
use yi_tui::port::SessionPort;

use crate::client::Outbound;
use crate::keys::Action;
use crate::layout::PaneId;
use crate::model::{PaneContent, SessionId, SessionStatus};
use crate::records::{self, List, Pick, Records, Row};

use super::{App, RequestKind};

/// How often an open lists pane reads the session again; a key or a click reads it at once.
const REFRESH: Duration = Duration::from_millis(250);

impl App {
    fn records_mut(&mut self, pane: PaneId) -> Option<&mut Records> {
        match &mut self.state.panes.get_mut(&pane)?.content {
            PaneContent::Records(records) => Some(records),
            _ => None,
        }
    }

    pub(super) fn on_records(&self) -> bool {
        let pane = self.state.focused_pane();
        pane.is_some_and(|pane| matches!(pane.content, PaneContent::Records(_)))
    }

    /// Opens the lists beside the focused chat, on the findings; from the lists it closes them.
    pub(super) fn toggle_records(&mut self, outbound: &Outbound) {
        if self.on_records() {
            return self.apply_action(outbound, Action::ClosePane);
        }
        let Some(session) = self.state.focused_session().or_else(|| self.on_review()) else {
            return self.note("open a chat first; the lists are of one chat's work");
        };
        let shown = (self.state.tab().into_iter())
            .flat_map(|tab| tab.layout.pane_ids())
            .find(|id| {
                let pane = self.state.panes.get(id).map(|pane| &pane.content);
                matches!(pane, Some(PaneContent::Records(records)) if records.session == session)
            });
        match shown {
            Some(pane) => self.focus_pane(pane),
            None => {
                self.split_share(Direction::Horizontal, 0.5);
                if let Some(pane) = self.state.focused_pane_mut() {
                    pane.content = PaneContent::Records(Box::new(Records::new(session)));
                    pane.scroll_from_bottom = crate::panes::TOP;
                }
            }
        }
        self.dirty = true;
    }

    fn rows_of(
        &self,
        session: &SessionId,
        list: List,
        log: Option<&Result<String, String>>,
    ) -> Vec<Row> {
        let Some(chat) = self.state.chat(session) else {
            return vec![Row {
                text: "This session's chat is closed. Open it again to read its lists.".to_owned(),
                ..Row::default()
            }];
        };
        match list {
            List::Findings => {
                let claims = chat.port.claims(false).unwrap_or_default();
                let todos = chat.port.todo_list();
                let goal = chat.port.goal_record();
                records::findings(todos.as_ref(), goal.as_ref(), &claims, chat.app.cwd())
            }
            List::Trace => {
                let status = self.state.sessions.get(session).map(|row| row.status);
                let live = match status {
                    Some(SessionStatus::Blocked) => Some("waiting on you"),
                    Some(SessionStatus::Working) => Some("running"),
                    _ => None,
                };
                records::trace(&chat.port.drawn(), live, crate::model::now_ms())
            }
            List::Logs => records::logs(&chat.port.drawn(), log),
        }
    }

    pub(super) fn tick_records(&mut self, outbound: &Outbound, now: Instant) {
        let due: Vec<PaneId> = (self.state.panes.iter())
            .filter(|(_, pane)| {
                matches!(&pane.content, PaneContent::Records(records)
                    if records.built.is_none_or(|at| now.saturating_duration_since(at) >= REFRESH))
            })
            .map(|(id, _)| *id)
            .collect();
        for pane in due {
            let content = self.state.panes.get(&pane).map(|pane| &pane.content);
            let Some(PaneContent::Records(records)) = content else {
                continue;
            };
            let rows = self.rows_of(&records.session, records.list, records.log.as_ref());
            let Some(records) = self.records_mut(pane) else {
                continue;
            };
            records.built = Some(now);
            let changed = records.take(rows);
            let ask = std::mem::take(&mut records.read).then(|| records.session.clone());
            self.dirty |= changed;
            if let Some(session) = ask {
                self.send_request(
                    outbound,
                    RequestKind::Log(pane),
                    yi_types::acp_method::READ_METHOD,
                    serde_json::json!({"sessionId": session.0, "address": "log://worker"}),
                );
            }
        }
    }

    /// The log's text, or the refusal in the host's words; a reply with neither says it was late.
    pub(super) fn absorb_log(&mut self, pane: PaneId, reply: &Value) {
        let text = reply.pointer("/result/text").and_then(Value::as_str);
        let why = reply.pointer("/error/message").and_then(Value::as_str);
        if let Some(records) = self.records_mut(pane) {
            records.log = Some(match text {
                Some(text) => Ok(text.to_owned()),
                None => Err(why.unwrap_or("the daemon did not answer").to_owned()),
            });
            records.built = None;
        }
    }

    pub(super) fn records_key(&mut self, key: KeyEvent) {
        let Some(pane) = self.state.focused_pane_id() else {
            return;
        };
        let Some(records) = self.records_mut(pane) else {
            return;
        };
        let last = records.rows.len().saturating_sub(1);
        records.follow = true;
        match key.code {
            KeyCode::Up => records.at = records.at.saturating_sub(1),
            KeyCode::Down => records.at = records.at.saturating_add(1).min(last),
            KeyCode::Enter => records.toggle(records.at),
            KeyCode::Char('s') => {
                let next = records.list.next();
                return self.records_pick(pane, Pick::List(next));
            }
            KeyCode::Char('r') if records.list == List::Logs => {
                records.read = true;
                records.built = None;
            }
            KeyCode::Char('a') => return self.attach_row(pane),
            _ => {}
        }
        self.dirty = true;
    }

    pub(super) fn records_pick(&mut self, pane: PaneId, pick: Pick) {
        self.focus_pane(pane);
        if let Some(records) = self.records_mut(pane) {
            match pick {
                Pick::List(list) => records.show(list),
                Pick::Row(at) => records.toggle(at),
            }
        }
        if matches!(pick, Pick::List(_))
            && let Some(open) = self.state.panes.get_mut(&pane)
        {
            open.scroll_from_bottom = crate::panes::TOP;
        }
        self.dirty = true;
    }

    /// `a` puts the picked row in its chat's draft; the lists keep the focus, so more can follow.
    fn attach_row(&mut self, pane: PaneId) {
        let Some(records) = self.records_mut(pane) else {
            return;
        };
        let thing = records.list.thing();
        let row = records.rows.get(records.at);
        let Some((text, words)) = row.and_then(|row| Some((row.text.clone(), row.words.clone()?)))
        else {
            return self.note("this row says a list was cut; pick another to attach");
        };
        let session = records.session.clone();
        let said = match self.attach_thing(&session, thing, &text, &words) {
            Ok(mark) => format!("{mark} is in the chat's draft"),
            Err(why) => why,
        };
        self.note(&said);
    }
}
