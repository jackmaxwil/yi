//! The keys, asks and answers of a review's uncommitted view.

use std::time::Duration;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::{Value, json};
use yi_types::commit::{
    CHANGES_METHOD, COMMIT_MESSAGE_METHOD, COMMIT_METHOD, COMMIT_STOP_METHOD, ChangesResult,
    CommitResult, CommitRun, Doing, PUSH_METHOD, Picks, PushStep, PushTo,
};

use crate::client::Outbound;
use crate::commit::{Armed, Ask, Push, Uncommitted};
use crate::model::{PaneContent, ReviewScope, SessionId};

use super::{App, RequestKind};

/// How often a review on show asks whether the folder moved; a folder that did not answers `same`.
const LOOK: Duration = Duration::from_secs(3);
/// Said of a key pressed with no host to ask: held back, it would go off by itself on the next one.
pub(super) const OFFLINE: &str =
    "not connected, so nothing was asked: press it again once Yi is back";
const LOST: &str = "The connection went away before the answer came. What shows here once it is back is how things stand.";
const PUSH_MOVED: &str = "A push goes somewhere else now, so nothing was pushed.";

impl App {
    fn commit_mut(&mut self, session: &SessionId) -> &mut Uncommitted {
        &mut self.diff_mut(session).commit
    }

    /// The focused review's uncommitted view, for a key or a paste of its message.
    pub(super) fn on_commit(&self) -> Option<SessionId> {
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
        if !commit.typing {
            self.note("press e first: a paste goes into the message");
            return true;
        }
        let text = yi_tui::composer::normalize_newlines(text);
        commit.message.textarea.insert_str(text);
        commit.typed();
        self.dirty = true;
        true
    }

    /// True when the uncommitted view took the key; the rest are every review's.
    pub(super) fn commit_key(&mut self, key: KeyEvent) -> bool {
        let Some(session) = self.on_commit() else {
            return false;
        };
        self.dirty = true;
        let connected = self.connected();
        let commit = self.commit_mut(&session);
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
        let armed = match key.code {
            KeyCode::Char('y' | 'p') => commit.armed.take(),
            _ => None,
        };
        let running = commit.running().is_some();
        let stops = running || commit.drafting;
        let asks = match key.code {
            KeyCode::Char('c' | 'p' | 'u' | 'd') => true,
            KeyCode::Char('x') => stops,
            KeyCode::Char('y') => armed.is_some(),
            _ => false,
        };
        if asks && !connected && (key.modifiers - KeyModifiers::SHIFT).is_empty() {
            self.note(OFFLINE);
            return true;
        }
        if key.code == KeyCode::Char('x') && stops {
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
        commit.at = at;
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
        }
        // A push follows its commit whether or not the review is still on show.
        for (session, diff) in &mut self.state.diffs {
            let commit = &mut diff.commit;
            for (ask, method, params) in std::mem::take(&mut commit.asks) {
                if ask == Ask::Changes {
                    commit.asked = Some(now);
                }
                sent.push((session.clone(), ask, method, params));
            }
        }
        for (session, ask, method, mut params) in sent {
            if ask == Ask::Draft {
                // An earlier draft's answer may still come, and is not this one's.
                let earlier = RequestKind::Commit(session.clone(), Ask::Draft);
                self.pending.retain(|_, pending| pending.kind != earlier);
            }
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
            // A commit made since took the message the draft was for.
            Ask::Draft if !commit.drafting => {}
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
        if answer.refused.is_none()
            && let Some(Armed::Push(asked) | Armed::Owed(asked)) = &commit.armed
            && commit.push().map(PushTo::name) != answer.push.as_ref().map(PushTo::name)
            && answer.push.as_ref().map(PushTo::name) != Some(asked.name())
        {
            commit.armed = None;
            commit.said = Some((false, PUSH_MOVED.to_owned()));
        }
        if !any && answer.refused.is_none() {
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

    pub(super) fn commit_lost(&mut self, session: &SessionId, ask: &Ask, why: &str) {
        let commit = self.commit_mut(session);
        commit.drafting &= *ask != Ask::Draft;
        if matches!(ask, Ask::Commit(_) | Ask::Push) {
            commit.run = None;
        }
        if *ask != Ask::Changes {
            commit.said = Some((false, why.to_owned()));
        }
        self.dirty = true;
    }

    /// What was asked for goes with the connection: a press is never sent on a later one.
    pub(super) fn lose_commits(&mut self) {
        let mut lost = Vec::new();
        self.pending.retain(|_, one| {
            let RequestKind::Commit(session, ask) = &one.kind else {
                return true;
            };
            lost.push((session.clone(), ask.clone()));
            false
        });
        for (session, diff) in &mut self.state.diffs {
            let waits = std::mem::take(&mut diff.commit.asks).into_iter();
            lost.extend(waits.map(|(ask, ..)| (session.clone(), ask)));
        }
        for (session, ask) in lost {
            self.commit_lost(&session, &ask, LOST);
        }
    }
}

impl Uncommitted {
    /// The words are the person's from their first change on.
    fn typed(&mut self) {
        let text = self.message.text();
        self.drafted = self.drafted.take().filter(|drafted| *drafted == text);
    }

    fn open_here(&mut self, open: bool) {
        let Some((file, id)) = self.here() else {
            return;
        };
        // A file's own row stands for each of its pieces.
        let ids = match id == file.id && !file.hunks.is_empty() {
            true => file.hunks.clone(),
            false => vec![id.to_owned()],
        };
        for id in ids {
            if open {
                self.open.insert(id);
            } else {
                self.open.remove(&id);
            }
        }
    }

    /// One of the view's own keys, `armed` the question that the press before it left on show.
    fn act(&mut self, key: KeyEvent, armed: Option<Armed>) -> bool {
        if !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            return false;
        }
        match key.code {
            KeyCode::Char(' ') => self.toggle(),
            KeyCode::Char('a') => {
                let free = self.files().iter().filter(|file| !file.editing);
                let free: Vec<_> = free.cloned().collect();
                self.picks.toggle_all(&free);
            }
            KeyCode::Char('e') => (self.typing, self.said) = (true, None),
            KeyCode::Char('d') if !self.draftable() => {
                let said = "The message is yours: clear it, and d has Yi draft one.";
                self.said = Some((false, said.to_owned()));
            }
            KeyCode::Char('d') if !self.drafting && self.picked() => {
                (self.drafting, self.said) = (true, None);
                self.before = self.message.text();
                self.ask(Ask::Draft);
            }
            KeyCode::Char('c') => self.commit(None),
            KeyCode::Char('p') => self.commit_and_push(armed),
            KeyCode::Char('u') => {
                if let Some(id) = self.here().map(|(_, id)| id.to_owned()) {
                    self.arm(Armed::PutBack(id));
                }
            }
            KeyCode::Char('y') => match armed {
                Some(Armed::PutBack(id)) if self.here().is_some_and(|(_, now)| now == id) => {
                    self.ask(Ask::PutBack);
                }
                Some(Armed::PutBack(_)) => {
                    let said = "That piece changed, so nothing was put back.";
                    self.said = Some((false, said.to_owned()));
                }
                Some(push) => self.commit_and_push(Some(push)),
                None => return false,
            },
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
        self.drafting = false;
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

    /// What may be the main branch is asked about first, by its name; with nothing ticked the branch
    /// goes as it stands.
    fn commit_and_push(&mut self, armed: Option<Armed>) {
        let Some(push) = self.push().cloned() else {
            let why = self.shown.as_ref().and_then(|shown| shown.refused.clone());
            let why = why.unwrap_or_else(|| "There is nowhere to push from here.".to_owned());
            self.said = Some((false, why));
            return;
        };
        let owed = matches!(armed, Some(Armed::Owed(_)));
        let confirm = armed.and_then(|armed| match armed {
            Armed::Push(to) | Armed::Owed(to) => Some(to.branch),
            _ => None,
        });
        let picked = self.picks.tally(self.files()).picked;
        match push.step(confirm.is_some(), owed, picked) {
            PushStep::Ask => {
                self.arm(Armed::Push(push));
                self.said = None;
            }
            PushStep::Push => {
                self.confirm = confirm;
                self.began(Doing::Push);
                self.ask(Ask::Push);
            }
            PushStep::Commit => self.commit(Some(confirm)),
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
        if let (Some(branch), Some(push)) = (answer.confirm, self.push()) {
            let push = PushTo {
                branch,
                ..push.clone()
            };
            self.arm(Armed::Owed(push));
        }
    }
}

#[cfg(test)]
mod tests;
