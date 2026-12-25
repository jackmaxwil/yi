//! The keys, asks and answers of a review's uncommitted view.

use std::time::Duration;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::{Value, json};
use yi_types::commit::{
    CHANGES_METHOD, COMMIT_MESSAGE_METHOD, COMMIT_METHOD, COMMIT_STOP_METHOD, ChangesResult,
    CommitResult, CommitRun, Doing, PUSH_METHOD, Picks, PushStep,
};

use crate::client::Outbound;
use crate::commit::{Armed, Ask, Push, Uncommitted};
use crate::model::{PaneContent, ReviewScope, SessionId};

use super::{App, RequestKind};

/// How often a review on show asks whether the folder moved; a folder that did not answers `same`.
const LOOK: Duration = Duration::from_secs(3);

impl App {
    fn commit_mut(&mut self, session: &SessionId) -> &mut Uncommitted {
        &mut self.diff_mut(session).commit
    }

    /// The focused review's uncommitted view, for a key or a paste of its message.
    fn on_commit(&self) -> Option<SessionId> {
        match &self.state.focused_pane()?.content {
            PaneContent::SessionDiff {
                session,
                scope: ReviewScope::Uncommitted,
                ..
            } => Some(session.clone()),
            _ => None,
        }
    }

    pub(super) fn commit_paste(&mut self, text: &str) -> bool {
        let Some(session) = self.on_commit() else {
            return false;
        };
        let commit = self.commit_mut(&session);
        if commit.typing {
            let text = yi_tui::composer::normalize_newlines(text);
            commit.message.textarea.insert_str(text);
            commit.typed();
        }
        self.dirty = true;
        true
    }

    /// True when the uncommitted view took the key; the rest are every review's.
    pub(super) fn commit_key(&mut self, key: KeyEvent) -> bool {
        let Some(session) = self.on_commit() else {
            return false;
        };
        self.dirty = true;
        let commit = self.commit_mut(&session);
        let armed = commit.armed.take();
        if commit.typing {
            match key.code {
                KeyCode::Esc => commit.typing = false,
                _ => {
                    commit.message.input(key);
                    commit.typed();
                }
            }
            return true;
        }
        let running = commit.running().is_some();
        if key.code == KeyCode::Char('x') && (running || commit.drafting) {
            commit.ask(Ask::Stop);
            return true;
        }
        if !running && commit.act(key, armed) {
            return true;
        }
        let before = commit.at;
        let last = commit.stops().len().saturating_sub(1);
        match key.code {
            KeyCode::Up => commit.at = commit.at.min(last).saturating_sub(1),
            KeyCode::Down => commit.at = commit.at.saturating_add(1).min(last),
            KeyCode::Home => commit.at = 0,
            KeyCode::End => commit.at = last,
            KeyCode::Right | KeyCode::Left => commit.open_here(key.code == KeyCode::Right),
            _ => return false,
        }
        let at = commit.at;
        if at != before
            && let Some(PaneContent::SessionDiff { ui, .. }) =
                self.state.focused_pane_mut().map(|pane| &mut pane.content)
        {
            ui.jump = Some(at);
        }
        true
    }

    /// A press on a row puts the cursor on it; one on its box ticks it too.
    pub(super) fn commit_press(&mut self, session: &SessionId, at: usize, tick: bool) {
        let commit = self.commit_mut(session);
        (commit.at, commit.armed) = (at, None);
        if tick {
            commit.toggle();
        }
    }

    /// Asks what changed for each review on show, and sends what its keys asked for.
    pub(super) fn ask_commits(&mut self, outbound: &Outbound) {
        if !self.connected() {
            return;
        }
        let now = self.clock.now();
        let shown: Vec<(SessionId, bool)> = (self.state.panes.values())
            .filter_map(|pane| match &pane.content {
                PaneContent::SessionDiff { session, scope, .. } => {
                    Some((session.clone(), *scope == ReviewScope::Uncommitted))
                }
                _ => None,
            })
            .collect();
        let mut sent = Vec::new();
        for (session, live) in shown {
            let out = RequestKind::Commit(session.clone(), Ask::Changes);
            let waiting = self.pending.values().any(|pending| pending.kind == out);
            let commit = &mut self.state.diffs.entry(session.clone()).or_default().commit;
            let rested = commit
                .asked
                .is_none_or(|at| live && now.saturating_duration_since(at) >= LOOK);
            if rested && !commit.older && !waiting {
                commit.ask(Ask::Changes);
            }
            for (ask, method, params) in std::mem::take(&mut commit.asks) {
                if ask == Ask::Changes {
                    commit.asked = Some(now);
                }
                sent.push((session.clone(), ask, method, params));
            }
        }
        for (session, ask, method, mut params) in sent {
            if let Some(params) = params.as_object_mut() {
                params.insert("sessionId".to_owned(), json!(session.0));
            }
            // A poll is no news: only what a person pressed makes a draw.
            let dirty = self.dirty || ask != Ask::Changes;
            self.send_request(outbound, RequestKind::Commit(session, ask), method, params);
            self.dirty = dirty;
        }
    }

    pub(super) fn commit_answered(&mut self, session: &SessionId, ask: &Ask, reply: &Value) {
        let error = reply.get("error");
        let older = error.is_some_and(|error| error.get("code") == Some(&json!(-32601)));
        let failed = error.map(|error| {
            let said = error.get("message").and_then(Value::as_str);
            said.unwrap_or("the host gave no reason").to_owned()
        });
        let result = || reply.get("result").cloned().unwrap_or(Value::Null);
        if *ask == Ask::Changes {
            let Ok(answer) = serde_json::from_value::<ChangesResult>(result()) else {
                if older {
                    self.commit_mut(session).older = true;
                    self.dirty = true;
                }
                return;
            };
            return self.changes(session, answer);
        }
        let commit = self.commit_mut(session);
        match ask {
            Ask::Draft => {
                commit.drafting = false;
                match super::rewrite::side_outcome(reply, true) {
                    Ok(Some(text)) if commit.message.text() == commit.before => {
                        commit.message.set_text(&text);
                        commit.drafted = Some(commit.message.text());
                    }
                    Ok(Some(_)) => {
                        let said = "You typed while Yi drafted, so your words were kept.";
                        commit.said = Some((false, said.to_owned()));
                    }
                    Ok(None) => commit.said = Some((false, "Yi drafted nothing.".to_owned())),
                    Err(why) => commit.said = Some((false, format!("No draft: {why}"))),
                }
            }
            Ask::Commit(_) | Ask::Push => match serde_json::from_value(result()) {
                Ok(answer) if failed.is_none() => commit.ended(ask, answer),
                _ => {
                    commit.run = None;
                    commit.said = Some((false, failed.unwrap_or_default()));
                }
            },
            Ask::PutBack | Ask::Stop => {
                commit.said = failed.map(|why| (false, why));
            }
            Ask::Changes => {}
        }
        commit.ask(Ask::Changes);
        self.dirty = true;
    }

    /// Whether a commit or push this app asked for has no answer yet. Incident: a look asked for
    /// before the press said that nothing ran, and a second press sent a second commit.
    fn commit_unanswered(&self, session: &SessionId) -> bool {
        let writes = |ask: &Ask| matches!(ask, Ask::Commit(_) | Ask::Push);
        let kept = self.state.diffs.get(session);
        kept.is_some_and(|diff| diff.commit.asks.iter().any(|(ask, ..)| writes(ask)))
            || self.pending.values().any(|pending| {
                matches!(&pending.kind, RequestKind::Commit(at, ask) if at == session && writes(ask))
            })
    }

    fn changes(&mut self, session: &SessionId, answer: ChangesResult) {
        let mine = self.commit_unanswered(session);
        let first = self.state.diffs.get(session);
        let first = first.is_none_or(|diff| diff.commit.shown.is_none());
        let commit = &mut self.state.diffs.entry(session.clone()).or_default().commit;
        if answer.running.is_some() || !mine {
            self.dirty |= commit.run != answer.running;
            commit.run = answer.running.clone();
        }
        if answer.same && !first {
            return;
        }
        let any = !answer.files.is_empty();
        let commit = self.commit_mut(session);
        if !any {
            // What a person unticked stays out of every later commit until the folder is clean.
            commit.picks = Picks::default();
        }
        commit.shown = Some(answer);
        self.dirty = true;
        if !(first && any) {
            return;
        }
        // Work that is not committed yet is what a review opens on, until a person chooses.
        for pane in self.state.panes.values_mut() {
            if let PaneContent::SessionDiff {
                session: bound,
                scope,
                ui,
                ..
            } = &mut pane.content
                && bound == session
                && !ui.touched
            {
                *scope = ReviewScope::Uncommitted;
            }
        }
    }

    /// The host says how a commit or push stands, whichever app asked for it.
    pub(super) fn commit_changed(&mut self, session: &SessionId, run: CommitRun) {
        if !run.running {
            self.refresh_branch(session);
            self.past_reread(session);
        }
        let mine = self.commit_unanswered(session);
        let commit = self.commit_mut(session);
        if run.running || !mine {
            commit.run = run.running.then_some(run);
        }
        self.dirty = true;
    }

    pub(super) fn commit_lost(&mut self, session: &SessionId, ask: &Ask) {
        let commit = self.commit_mut(session);
        commit.drafting &= *ask != Ask::Draft;
        if *ask != Ask::Changes {
            commit.said = Some((false, "the daemon did not answer".to_owned()));
        }
        self.dirty = true;
    }
}

impl Uncommitted {
    /// The words are the person's from their first change on.
    fn typed(&mut self) {
        let text = self.message.text();
        self.drafted = self.drafted.take().filter(|drafted| *drafted == text);
    }

    fn open_here(&mut self, open: bool) {
        let Some(id) = self.here().map(|(_, id)| id.to_owned()) else {
            return;
        };
        if open {
            self.open.insert(id);
        } else {
            self.open.remove(&id);
        }
    }

    /// One of the view's own keys, `armed` what the press before it asked to be told twice.
    fn act(&mut self, key: KeyEvent, armed: Option<Armed>) -> bool {
        if !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            return false;
        }
        match key.code {
            KeyCode::Char(' ') => self.toggle(),
            KeyCode::Char('a') => {
                let files = self.shown.as_ref().map_or(&[][..], |shown| &shown.files);
                self.picks.toggle_all(files);
            }
            KeyCode::Char('e') => (self.typing, self.said) = (true, None),
            KeyCode::Char('d') if !self.drafting && self.picked() => {
                (self.drafting, self.said) = (true, None);
                self.before = self.message.text();
                self.ask(Ask::Draft);
            }
            KeyCode::Char('c') => self.commit(None),
            KeyCode::Char('p') => self.commit_and_push(armed),
            KeyCode::Char('u') => self.put_back(armed),
            _ => return false,
        }
        true
    }

    /// Whether anything is ticked, said when nothing is.
    fn picked(&mut self) -> bool {
        let picked = !self.picks.pieces(self.files()).is_empty();
        if !picked {
            self.said = Some((false, "Nothing is ticked. space ticks a piece.".to_owned()));
        }
        picked
    }

    fn commit(&mut self, push: Option<Push>) {
        if !self.picked() {
            return;
        }
        if self.message.is_empty() {
            let said = "The commit needs a message: e writes it, d has Yi draft it.";
            self.said = Some((false, said.to_owned()));
            return;
        }
        self.began(Doing::Commit);
        self.ask(Ask::Commit(push));
    }

    fn began(&mut self, doing: Doing) {
        self.said = None;
        self.output.clear();
        self.run = Some(CommitRun {
            doing,
            running: true,
            ..CommitRun::default()
        });
    }

    /// What may be the main branch is asked for twice, by its name; with nothing ticked the branch
    /// goes as it stands.
    fn commit_and_push(&mut self, armed: Option<Armed>) {
        let Some(push) = self.push() else {
            let said = "There is nowhere to push from here.";
            self.said = Some((false, said.to_owned()));
            return;
        };
        let question = push.question();
        let owed = armed == Some(Armed::Owed(question.clone()));
        let sure = owed || armed == Some(Armed::Push(question.clone()));
        let confirm = sure.then(|| push.branch.clone());
        match push.step(sure, owed, self.picks.tally(self.files()).picked) {
            PushStep::Ask => (self.armed, self.said) = (Some(Armed::Push(question)), None),
            PushStep::Push => {
                self.confirm = confirm;
                self.began(Doing::Push);
                self.ask(Ask::Push);
            }
            PushStep::Commit => self.commit(Some(confirm)),
        }
    }

    fn put_back(&mut self, armed: Option<Armed>) {
        let Some(id) = self.here().map(|(_, id)| id.to_owned()) else {
            return;
        };
        if armed == Some(Armed::PutBack(id.clone())) {
            self.ask(Ask::PutBack);
        } else {
            self.armed = Some(Armed::PutBack(id));
        }
    }

    pub(super) fn ask(&mut self, ask: Ask) {
        let (method, params) = self.request(&ask);
        self.asks.push((ask, method, params));
    }

    fn request(&self, ask: &Ask) -> (&'static str, Value) {
        let pieces = || json!(self.picks.pieces(self.files()));
        let branch = self.shown.as_ref().and_then(|shown| shown.branch.as_ref());
        match ask {
            Ask::Changes => {
                let seen = self.shown.as_ref().map(|shown| shown.id.as_str());
                (CHANGES_METHOD, json!({ "seen": seen }))
            }
            Ask::Draft => (COMMIT_MESSAGE_METHOD, json!({ "pieces": pieces() })),
            Ask::Commit(_) => {
                let message = self.message.expand_markers(&self.message.text());
                (
                    COMMIT_METHOD,
                    json!({ "message": message, "pieces": pieces(), "branch": branch }),
                )
            }
            Ask::Push => (
                PUSH_METHOD,
                json!({ "confirm": self.confirm, "branch": branch }),
            ),
            Ask::Stop => (COMMIT_STOP_METHOD, json!({})),
            Ask::PutBack => {
                let (path, id) = self.here().map_or(("", ""), |(file, id)| (&file.path, id));
                let method = yi_types::lane::REVERT_HUNK_METHOD;
                (method, json!({ "path": path, "id": id }))
            }
        }
    }

    fn ended(&mut self, ask: &Ask, answer: CommitResult) {
        (self.run, self.output) = (None, answer.output);
        // A commit that needs something done by hand still says so once its push is over.
        let before = self.said.clone().filter(|(well, _)| !well);
        let well = before.is_none() && answer.note.is_none();
        let tell = |said: String| {
            let before = before.iter().map(|(_, before)| before.clone());
            let said: Vec<String> = before.chain([said]).chain(answer.note.clone()).collect();
            said.join("\n")
        };
        if let Some(sha) = &answer.sha {
            let short: String = sha.chars().take(8).collect();
            self.said = Some((well, tell(format!("Committed {short}."))));
            self.message.set_text("");
            (self.drafted, self.at) = (None, 0);
            if let Ask::Commit(Some(confirm)) = ask {
                self.confirm = confirm.clone();
                self.ask(Ask::Push);
            }
        }
        if let Some(to) = &answer.pushed {
            self.said = Some((well, tell(format!("Pushed to {to}."))));
        }
        if let Some(why) = &answer.refused {
            self.said = Some((false, tell(why.clone())));
        }
        // The branch became the project's main one since the last look: it is asked for by name.
        if let (Some(_), Some(push)) = (&answer.confirm, self.push()) {
            self.armed = Some(Armed::Owed(push.question()));
        }
    }
}

#[cfg(test)]
mod tests;
