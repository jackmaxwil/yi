//! What reaches the user through the terminal's own notice while they are somewhere else.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use yi_types::event::RunEnd;
use yi_types::message::{AgentMessage, Content, join_text};
use yi_types::subagent::{ChildFlag, ChildStatus, ChildUpdate};

use super::App;
use crate::model::{SessionId, SessionRow, SessionStatus};
use crate::notify::{NOTIFY_DELAY, escape};

#[derive(Default)]
pub(super) struct News {
    /// Only a terminal that reports focus ever sets it, so any other one says nothing new.
    pub away: bool,
    waiting: BTreeMap<SessionId, (Said, Instant)>,
    /// Chats prompted here whose finish has not been said: a goal's next step takes back the
    /// last one's finish, and the run that ends the goal carries no prompt of its own.
    owed: BTreeSet<SessionId>,
}

enum Said {
    /// The child that asks, when it is not the chat itself.
    Asks(Option<String>, String),
    Failed(String),
    Finished(String),
}

/// The words of the question a run ended on: a root's `ask_user` is the last thing it does.
fn question(messages: &[AgentMessage]) -> Option<String> {
    let Some(AgentMessage::ToolResult {
        tool_name,
        tool_call_id,
        is_error: false,
        ..
    }) = messages.last()
    else {
        return None;
    };
    let asked = messages
        .iter()
        .rev()
        .filter_map(|message| match message {
            AgentMessage::Assistant { content, .. } => Some(content),
            _ => None,
        })
        .flatten()
        .find_map(|block| match block {
            Content::ToolCall { id, arguments, .. } if id == tool_call_id => {
                arguments.get("question")?.as_str()
            }
            _ => None,
        });
    (tool_name == "ask_user").then(|| asked.unwrap_or_default().to_owned())
}

/// The first line of the last reply, or of what its request failed with.
fn last_words(messages: &[AgentMessage], failed: bool) -> String {
    let said = messages.iter().rev().find_map(|message| match message {
        AgentMessage::Assistant { error_message, .. } if failed => error_message.clone(),
        AgentMessage::Assistant { content, .. } => Some(join_text(content, "\n")),
        _ => None,
    });
    let said = said.unwrap_or_default();
    let line = said.lines().map(str::trim).find(|line| !line.is_empty());
    line.unwrap_or_default().to_owned()
}

fn labelled(what: &str, words: &str) -> String {
    match words {
        "" => what.to_owned(),
        words => format!("{what}: {words}"),
    }
}

impl News {
    fn hold(&mut self, session: &SessionId, said: Said, now: Instant) {
        self.waiting
            .insert(session.clone(), (said, now + NOTIFY_DELAY));
    }

    pub fn started(&mut self, session: &SessionId) {
        self.waiting.remove(session);
    }

    /// `answered` when the run carried a prompt typed here, the one the chime plays for.
    pub fn ended(
        &mut self,
        session: &SessionId,
        (messages, reason): (&[AgentMessage], Option<&RunEnd>),
        answered: bool,
        now: Instant,
    ) {
        if answered {
            self.owed.insert(session.clone());
        }
        match reason {
            Some(RunEnd::Aborted) => {
                self.owed.remove(session);
            }
            Some(RunEnd::Error) => {
                self.hold(session, Said::Failed(last_words(messages, true)), now)
            }
            _ => match question(messages) {
                Some(words) => self.hold(session, Said::Asks(None, words), now),
                None if self.owed.contains(session) => {
                    self.hold(session, Said::Finished(last_words(messages, false)), now);
                }
                None => {}
            },
        }
    }

    /// A child's question, once: `before` is the row this update replaces.
    pub fn child(
        &mut self,
        session: &SessionId,
        (before, row): (Option<&ChildUpdate>, &ChildUpdate),
        now: Instant,
    ) {
        let asks = |row: &ChildUpdate| match (&row.status, &row.flag) {
            (ChildStatus::Running, Some(ChildFlag::NeedsYou { note })) => Some(note.clone()),
            _ => None,
        };
        let Some(note) = asks(row) else {
            let asked = |(said, _): &mut (Said, Instant)| matches!(said, Said::Asks(Some(id), _) if *id == row.id.0);
            if self.waiting.get_mut(session).is_some_and(asked) {
                self.waiting.remove(session);
            }
            return;
        };
        if before.and_then(asks).as_ref() != Some(&note) {
            let words = note
                .split_once(": ")
                .map_or(note.as_str(), |(_, words)| words);
            let words = format!("{} · {words}", row.name);
            self.hold(session, Said::Asks(Some(row.id.0.clone()), words), now);
        }
    }
}

impl App {
    /// Delay then re-validate: a note fires only when the session still holds the armed status
    /// and is not the pane the user is looking at, which nothing is while they are away.
    pub(super) fn tick_notes(&mut self, now: Instant) {
        if self.notes.is_empty() && self.news.waiting.is_empty() {
            return;
        }
        let focused = self.state.focused_session();
        for note in self.notes.due(now) {
            let here = focused.as_ref() == Some(&note.session);
            let row = self.state.sessions.get(&note.session);
            let still = row.is_some_and(|row| row.status == note.status);
            if !still || note.status != SessionStatus::Blocked || (here && !self.news.away) {
                continue;
            }
            let body = "needs your approval";
            let short = self.tell(&note.session, body);
            if !here {
                self.note(&format!("{short} {body}"));
            }
        }
        let due = |_: &SessionId, held: &mut (Said, Instant)| held.1 <= now;
        for (session, (said, _)) in self.news.waiting.extract_if(.., due).collect::<Vec<_>>() {
            let finished = matches!(said, Said::Finished(_));
            if finished {
                self.news.owed.remove(&session);
            }
            if !self.news.away || (finished && !self.state.sound) {
                continue;
            }
            self.tell(
                &session,
                &match &said {
                    Said::Asks(_, words) => labelled("asks", words),
                    Said::Failed(words) => labelled("failed", words),
                    Said::Finished(words) => labelled("finished", words),
                },
            );
        }
    }

    /// Sends the terminal its notice and returns the chat's name.
    fn tell(&mut self, session: &SessionId, body: &str) -> String {
        let row = self.state.sessions.get(session);
        let short = row.map_or_else(|| session.0.chars().take(12).collect(), SessionRow::label);
        if let Some(seq) = escape(self.osc_flavor, &format!("yi: {short}"), body) {
            self.osc_out.push(seq);
            self.dirty = true;
        }
        short
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(app: &mut App, now: Instant) -> Vec<String> {
        app.tick_notes(now);
        std::mem::take(&mut app.osc_out)
    }

    /// Dies with a goal's end said once a step, or never: only the first of its runs carries the
    /// prompt; and with `console.sound: false` leaving a finish or taking a failure with it.
    #[test]
    fn a_finish_is_said_once_when_the_work_rests_and_only_with_the_sound_on() {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::Ansi16, true);
        let mut app = App::new("/repo".to_owned(), theme);
        app.osc_flavor = crate::notify::OscFlavor::Osc9;
        app.news.away = true;
        let session = SessionId("s1".to_owned());
        let start = Instant::now();
        let later = start + NOTIFY_DELAY * 2;
        let finished = ["\u{1b}]9;yi: s1: finished\u{7}"];
        for (sound, want) in [(true, finished.as_slice()), (false, &[])] {
            app.state.sound = sound;
            app.news.ended(&session, (&[], None), true, start);
            app.news.started(&session);
            assert_eq!(told(&mut app, later), [""; 0], "the goal went on");
            app.news.ended(&session, (&[], None), false, start);
            assert_eq!(told(&mut app, start), [""; 0], "not held yet");
            assert_eq!(told(&mut app, later), want, "sound {sound}");
            app.news.ended(&session, (&[], None), false, start);
            assert_eq!(told(&mut app, later), [""; 0], "a tick nobody typed");
        }
        let failed = (&[][..], Some(&RunEnd::Error));
        app.news.ended(&session, failed, false, start);
        assert_eq!(told(&mut app, later), ["\u{1b}]9;yi: s1: failed\u{7}"]);
    }

    /// Dies with the user called back for a question the parent answered in the meantime.
    #[test]
    fn a_childs_question_answered_within_the_second_is_not_said() -> Result<(), serde_json::Error> {
        let row = |flag: serde_json::Value| {
            serde_json::from_value::<ChildUpdate>(serde_json::json!({
                "id": "c1", "name": "scout", "status": "running", "activity": "executing",
                "toolUseCount": 2, "tokenCount": 100, "flag": flag}))
        };
        let asks = row(serde_json::json!({"state": "needs_you", "note": "asks r1: which port?"}))?;
        let answered = row(serde_json::Value::Null)?;
        let (session, now) = (SessionId("s1".to_owned()), Instant::now());
        let mut news = News::default();
        news.child(&session, (None, &asks), now);
        assert_eq!(news.waiting.len(), 1);
        news.child(&session, (Some(&asks), &answered), now);
        assert!(news.waiting.is_empty());
        news.child(&session, (Some(&asks), &asks), now);
        assert!(news.waiting.is_empty(), "the same question again");
        Ok(())
    }
}
