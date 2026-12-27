use std::time::Instant;

use serde_json::{Value, json};
use yi_tui::{Reply, UiEvent};

use super::kind::DraftKind;
use super::{App, RequestKind};
use crate::client::Outbound;
use crate::model::SessionId;

impl App {
    pub(super) fn send_suggest(&mut self, outbound: &Outbound, session: &SessionId, ask: u64) {
        if !self.connected() {
            let outcome = Err("not connected to the daemon".to_owned());
            return self.answer_suggest(session, ask, outcome);
        }
        let params = json!({"sessionId": session.0});
        let kind = RequestKind::Suggest(session.clone(), ask);
        self.send_request(outbound, kind, "_yi/suggest", params);
    }

    pub(super) fn absorb_suggest(&mut self, session: &SessionId, ask: u64, reply: &Value) {
        let outcome = super::rewrite::side_outcome(reply, true);
        self.answer_suggest(session, ask, outcome);
    }

    pub(super) fn absorb_side(&mut self, kind: &RequestKind, reply: &Value) -> bool {
        if let RequestKind::Folders(dir) = kind {
            self.absorb_folders(dir, reply);
            return true;
        }
        if let RequestKind::Log(pane) = kind {
            self.absorb_log(*pane, reply);
            return true;
        }
        if let RequestKind::Draft(kind) = kind {
            match kind {
                DraftKind::Text(id) => self.draft_answered(*id, reply),
                DraftKind::Clashes(id) => self.settle_answered(*id, reply),
                DraftKind::Bring(session, ask) => self.brought(session, ask, reply),
            }
            return true;
        }
        if let RequestKind::History(id) = kind {
            self.past_answered(*id, reply);
            return true;
        }
        if let RequestKind::WhoWrote(id, line) = kind {
            self.told_who_wrote(*id, *line, reply);
            return true;
        }
        if let RequestKind::Code(id, ticket) = kind {
            self.code_answered(*id, ticket, reply, Instant::now());
            return true;
        }
        if let RequestKind::CodeChange(id) = kind {
            self.code_made(*id, Some(reply));
            return true;
        }
        if self.search_answered(kind, Some(reply)) {
            return true;
        }
        if let RequestKind::Tests(session, ask) = kind {
            self.tests_answered(session, *ask, reply);
            return true;
        }
        if let RequestKind::Debug(session, look) = kind {
            self.debug_answered(session, *look, reply);
            return true;
        }
        if let RequestKind::Commit(session, ask) = kind {
            self.commit_answered(session, ask, reply);
            return true;
        }
        if let RequestKind::Rewrite(session, ask) = kind {
            self.absorb_rewrite(session, *ask, reply);
            return true;
        }
        if let RequestKind::Suggest(session, ask) = kind {
            self.absorb_suggest(session, *ask, reply);
            return true;
        }
        if let RequestKind::Recap(session, ask) = kind {
            self.absorb_recap(session, *ask, reply);
            return true;
        }
        if let RequestKind::Steer(Some((session, text))) = kind {
            if reply.get("error").is_some() {
                self.fan_out(session, || UiEvent::Reply(Reply::Untaken(text.clone())));
            }
            return true;
        }
        if let RequestKind::SetRewriteLength(session) = kind {
            if let Some(error) = reply.pointer("/error/message").and_then(Value::as_str) {
                self.fan_out(session, || {
                    UiEvent::Reply(Reply::Notice(format!("improve: {error}")))
                });
            }
            return true;
        }
        false
    }

    pub(super) fn expired(&mut self, kind: &RequestKind) {
        let gone = || "the daemon did not answer".to_owned();
        if let RequestKind::Rewrite(session, ask) = kind {
            return self.answer_rewrite(session, *ask, Err(gone()));
        }
        if let RequestKind::Suggest(session, ask) = kind {
            return self.answer_suggest(session, *ask, Err(gone()));
        }
        if let RequestKind::Folders(dir) = kind {
            return self.absorb_folders(dir, &serde_json::json!({}));
        }
        if let RequestKind::Log(pane) = kind {
            return self.absorb_log(*pane, &serde_json::json!({}));
        }
        if let RequestKind::Recap(session, ask) = kind {
            return self.no_recap(session, *ask, &gone());
        }
        if let RequestKind::Draft(DraftKind::Text(id) | DraftKind::Clashes(id)) = kind {
            return self.lose_draft(*id);
        }
        if let RequestKind::Draft(DraftKind::Bring(session, _)) = kind {
            return self.lose_bring(session);
        }
        if let RequestKind::History(id) = kind {
            return self.lose_past(*id);
        }
        if let RequestKind::Code(id, ticket) = kind {
            return self.code_lost(*id, ticket, Instant::now());
        }
        if let RequestKind::CodeChange(id) = kind {
            return self.code_made(*id, None);
        }
        if self.search_answered(kind, None) {
            return;
        }
        if let RequestKind::Commit(session, ask) = kind {
            return self.commit_lost(session, ask);
        }
        if let RequestKind::SetRewriteLength(session) = kind {
            return self.fan_out(session, || {
                UiEvent::Reply(Reply::Notice(
                    "improve: the daemon did not answer".to_owned(),
                ))
            });
        }
        if let RequestKind::Watch(pane) = kind {
            return self.absorb_watch(*pane, &serde_json::json!({}));
        }
        self.note(&format!("request timed out: {kind:?}"));
    }

    pub(super) fn answer_suggest(
        &mut self,
        session: &SessionId,
        ask: u64,
        outcome: Result<Option<String>, String>,
    ) {
        self.fan_out(session, || {
            UiEvent::Reply(Reply::Suggested {
                ask,
                outcome: outcome.clone(),
            })
        });
    }

    pub(super) fn learn_suggester(&mut self, session: &SessionId) {
        self.state.suggesters.insert(session.clone());
        self.fan_out(session, || UiEvent::Reply(Reply::Suggester));
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use yi_tui::colors::{ColorTier, Theme};
    use yi_tui::{Reply, UiEvent};

    use super::super::App;
    use crate::model::{PaneContent, SessionId};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn app_with_chat() -> Result<(App, SessionId), Box<dyn std::error::Error>> {
        let mut app = App::new("/repo".to_owned(), Theme::new(ColorTier::TrueColor, true));
        let session = SessionId("s-suggest".to_owned());
        let pane = app.state.focused_pane_id().ok_or("a pane")?;
        let chat = app.make_chat(&session);
        if let Some(slot) = app.state.panes.get_mut(&pane) {
            slot.content = PaneContent::Session {
                session: Some(session.clone()),
                chat: Some(chat),
            };
        }
        Ok((app, session))
    }

    fn arrived(app: &mut App) -> Vec<(u64, Result<Option<String>, String>)> {
        let mut out = Vec::new();
        for pane in app.state.panes.values_mut() {
            if let PaneContent::Session {
                chat: Some(chat), ..
            } = &mut pane.content
            {
                while let Ok(event) = chat.events.1.try_recv() {
                    if let UiEvent::Reply(Reply::Suggested { ask, outcome }) = event {
                        out.push((ask, outcome));
                    }
                }
            }
        }
        out
    }

    #[test]
    fn the_daemons_three_answers_reach_the_chat_as_text_nothing_or_a_reason() -> TestResult {
        let (mut app, session) = app_with_chat()?;
        let replies = [
            (
                json!({"result": {"text": "Run the tests"}}),
                Ok(Some("Run the tests".to_owned())),
            ),
            (json!({"result": {"text": null}}), Ok(None)),
            (
                json!({"result": {"reason": "no suggester model is configured"}}),
                Err("no suggester model is configured".to_owned()),
            ),
            (
                json!({"error": {"message": "Method not found"}}),
                Err("Method not found".to_owned()),
            ),
        ];
        for (n, (reply, _)) in replies.iter().enumerate() {
            app.absorb_suggest(&session, n as u64, reply);
        }
        let got = arrived(&mut app);
        let want: Vec<_> = replies
            .into_iter()
            .enumerate()
            .map(|(n, (_, outcome))| (n as u64, outcome))
            .collect();
        assert_eq!(got, want);
        Ok(())
    }

    #[test]
    fn a_session_the_daemon_announced_gives_its_next_chat_the_suggester() -> TestResult {
        let (mut app, session) = app_with_chat()?;
        app.learn_suggester(&session);
        assert!(app.state.suggesters.contains(&session));
        let chat = app.make_chat(&session);
        let told = std::iter::from_fn(|| chat.events.1.try_recv().ok())
            .any(|event| matches!(event, UiEvent::Reply(Reply::Suggester)));
        assert!(told, "a chat built after the announcement was never told");
        Ok(())
    }
}
