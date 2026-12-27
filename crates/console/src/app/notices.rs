//! What reaches the user through the terminal's own notice while they are somewhere else.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use yi_types::event::RunEnd;
use yi_types::message::{AgentMessage, Content, join_text};
use yi_types::subagent::{ChildFlag, ChildStatus, ChildUpdate};

use super::App;
use crate::model::{SessionId, SessionRow, SessionStatus};
use crate::notify::{NOTIFY_DELAY, escape};

/// Invariant: Ghostty drops a notice within a second of the last, so many due together are said one
/// after another. It drops one equal to the last within five seconds too, and that one is lost.
const APART: Duration = Duration::from_millis(1_100);

#[derive(Default)]
pub(super) struct News {
    /// Only a terminal that reports focus ever sets it; a key puts it back, for one that says
    /// when it is left and not when it is come back to.
    pub away: bool,
    /// When the terminal takes the next notice.
    next: Option<Instant>,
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

/// The last reply, or what its request failed with.
fn last_words(messages: &[AgentMessage], failed: bool) -> String {
    let said = messages.iter().rev().find_map(|message| match message {
        AgentMessage::Assistant { error_message, .. } if failed => error_message.clone(),
        AgentMessage::Assistant { content, .. } => Some(join_text(content, "\n")),
        _ => None,
    });
    said.unwrap_or_default()
}

/// `what`, and the first line that says anything of `words`.
fn labelled(what: &str, words: &str) -> String {
    let mut lines = words.lines().map(str::trim);
    match lines.find(|line| !line.is_empty()) {
        None => what.to_owned(),
        Some(line) => format!("{what}: {line}"),
    }
}

impl News {
    /// The next to say: what waits for the user before what only ended, then the longest held.
    fn next_due(&mut self, now: Instant) -> Option<(SessionId, Said)> {
        let due = self.waiting.iter().filter(|(_, (_, at))| *at <= now);
        let first = due.min_by_key(|(_, (said, at))| {
            let rank = match said {
                Said::Asks(..) => 0,
                Said::Failed(_) => 1,
                Said::Finished(_) => 2,
            };
            (rank, *at)
        });
        let session = first?.0.clone();
        let (said, _) = self.waiting.remove(&session)?;
        Some((session, said))
    }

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
                // A child's question outlasts its parent's turn, which must not take its place.
                None if self.owed.contains(session)
                    && !matches!(self.waiting.get(session), Some((Said::Asks(..), _))) =>
                {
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
            let words = format!("{} · {}", row.name, words.trim_start());
            self.hold(session, Said::Asks(Some(row.id.0.clone()), words), now);
        }
    }
}

impl App {
    /// Says one notice that is due and still true, and leaves the rest where an answer takes them
    /// back. An approval in the pane the user looks at is not said; while away they look at none.
    pub(super) fn tick_notes(&mut self, now: Instant) {
        if self.news.next.is_some_and(|next| next > now) {
            return;
        }
        let focused = self.state.focused_session();
        while let Some(note) = self.notes.next_due(now) {
            let here = focused.as_ref() == Some(&note.session);
            let row = self.state.sessions.get(&note.session);
            let still = row.is_some_and(|row| row.status == note.status);
            if !still || note.status != SessionStatus::Blocked || (here && !self.news.away) {
                continue;
            }
            let body = "needs your approval";
            let short = self.tell(&note.session, body, now);
            if !here {
                self.note(&format!("{short} {body}"));
            }
            return;
        }
        while let Some((session, said)) = self.news.next_due(now) {
            let finished = matches!(said, Said::Finished(_));
            if finished {
                self.news.owed.remove(&session);
            }
            if !self.news.away || (finished && !self.state.sound) {
                continue;
            }
            let body = match &said {
                Said::Asks(_, words) => labelled("asks", words),
                Said::Failed(words) => labelled("failed", words),
                Said::Finished(words) => labelled("finished", words),
            };
            self.tell(&session, &body, now);
            return;
        }
    }

    /// Sends the terminal its notice and returns the chat's name.
    fn tell(&mut self, session: &SessionId, body: &str, now: Instant) -> String {
        let row = self.state.sessions.get(session);
        let short = row.map_or_else(|| session.0.chars().take(12).collect(), SessionRow::label);
        if let Some(seq) = escape(self.osc_flavor, &format!("yi: {short}"), body) {
            self.news.next = Some(now + APART);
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
        let after = later + APART;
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
        assert_eq!(told(&mut app, after), ["\u{1b}]9;yi: s1: failed\u{7}"]);
    }

    /// Dies with chats that end together lost to a terminal that takes one notice a second, a
    /// question said behind them or once answered, or any of it said after the user is back.
    #[test]
    fn chats_that_end_together_are_said_one_after_another_until_the_user_is_back() {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::Ansi16, true);
        let mut app = App::new("/repo".to_owned(), theme);
        app.osc_flavor = crate::notify::OscFlavor::Osc9;
        app.state.sound = true;
        let start = Instant::now();
        let end = |app: &mut App| {
            app.news.away = true;
            for n in 1..=5 {
                let session = SessionId(format!("s{n}"));
                app.news.ended(&session, (&[], None), true, start);
            }
        };
        end(&mut app);
        let mut now = start + NOTIFY_DELAY;
        let mut said = told(&mut app, now);
        assert_eq!(told(&mut app, now + Duration::from_secs(1)), [""; 0]);
        // Asked while the finishes are being said: one is answered before its turn comes.
        for (id, words) in [("s6", "which port?"), ("s7", "answered")] {
            let asks = Said::Asks(None, words.to_owned());
            app.news.hold(&SessionId(id.to_owned()), asks, start);
        }
        app.news.started(&SessionId("s7".to_owned()));
        for _ in 0..7 {
            now += APART;
            said.extend(told(&mut app, now));
        }
        let want = [
            "s1: finished",
            "s6: asks: which port?",
            "s2: finished",
            "s3: finished",
            "s4: finished",
            "s5: finished",
        ];
        assert_eq!(said, want.map(|words| format!("\u{1b}]9;yi: {words}\u{7}")));
        end(&mut app);
        assert_eq!(told(&mut app, now).len(), 1);
        app.news.away = false;
        assert_eq!(told(&mut app, now + APART), [""; 0]);
        app.news.away = true;
        assert_eq!(told(&mut app, now + APART), [""; 0]);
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
        news.ended(&session, (&[], None), true, now);
        let held = news.waiting.get(&session);
        assert!(
            matches!(held, Some((Said::Asks(..), _))),
            "a finish took its place"
        );
        news.child(&session, (Some(&asks), &answered), now);
        assert!(news.waiting.is_empty());
        news.child(&session, (Some(&asks), &asks), now);
        assert!(news.waiting.is_empty(), "the same question again");
        Ok(())
    }
}
