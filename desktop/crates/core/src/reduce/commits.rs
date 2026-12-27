//! A person's commits, a thread each: what is uncommitted in its folder, what of that is ticked,
//! the message, and how the last commit or push went. The host does the work; this asks for it.

pub mod stand_in;

use std::collections::BTreeMap;

use serde_json::{Value, json};
use yi_types::commit::{
    CHANGES_METHOD, COMMIT_MESSAGE_METHOD, COMMIT_METHOD, COMMIT_STOP_METHOD, CommitResult,
    PUSH_METHOD,
};
pub use yi_types::commit::{
    ChangedFile, ChangesResult, CommitRun, Doing, FileState, Picks, PushStep, PushTo, Tally, Tick,
};

use crate::ids::{Millis, ThreadId};
use crate::reduce::state::{Asked, Link, Wire};
use crate::wire::frame::Refusal;
use crate::wire::request::{REVERT_HUNK, Request};

/// How often a view on show asks whether the folder moved; one that did not answers `same`.
pub const LOOK: Millis = Millis(3_000);
/// JSON-RPC's "method not found", from a server that predates commits.
const UNKNOWN: i64 = -32601;

/// What an ask on its way to the host was for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitAsk {
    Changes,
    Draft,
    Commit,
    Push,
    PutBack,
    Stop,
}

impl CommitAsk {
    /// The ask a call of `method` makes; a revert that names no piece is the branch view's.
    pub(crate) fn of(method: &str, params: &Value) -> Option<Self> {
        Some(match method {
            CHANGES_METHOD => Self::Changes,
            COMMIT_MESSAGE_METHOD => Self::Draft,
            COMMIT_METHOD => Self::Commit,
            PUSH_METHOD => Self::Push,
            COMMIT_STOP_METHOD => Self::Stop,
            REVERT_HUNK if params.get("id").is_some() => Self::PutBack,
            _ => return None,
        })
    }
}

/// What a person does to a thread's uncommitted work.
#[derive(Debug, Clone, PartialEq)]
pub enum CommitAct {
    /// It shows, at this time: what changed is asked for once [`LOOK`] is past.
    Look(Millis),
    /// Ticks or unticks a piece of the file at this path, or with none all of it.
    Tick(String, Option<String>),
    /// The message is now this.
    Write(String),
    Draft,
    Commit {
        push: bool,
    },
    /// Yes, or no, to the push the question names.
    Confirm(bool),
    /// Puts the piece of the file at this path back as the last commit has it.
    PutBack(String, String),
    Stop,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Uncommitted {
    /// The last answer that carried its files; none until the host has given one.
    pub shown: Option<ChangesResult>,
    pub picks: Picks,
    pub message: String,
    /// The commit or push running in the folder, whichever app asked for it.
    pub run: Option<CommitRun>,
    /// How the last ask ended, and whether that was well.
    pub said: Option<(bool, String)>,
    /// What git and its hooks printed the last time.
    pub output: String,
    /// The branch a push waits to be confirmed for, by [`PushTo::question`].
    pub confirm: Option<String>,
    /// The commit is made, and only its push waits on [`Uncommitted::confirm`].
    owed: bool,
    /// The host answers no `_yi/changes`: it is an older Yi.
    pub older: bool,
    /// The words Yi drafted; the person's from their first change on.
    drafted: Option<String>,
    /// The message as a draft was asked for: words typed since are kept.
    before: Option<String>,
    /// The message the running commit was sent with.
    sent: String,
    /// A push follows the commit, to the main branch only by the name in it.
    push: Option<Option<String>>,
    /// This app's own commit or push is not answered yet: only its answer ends it here.
    mine: bool,
    asked: Option<Millis>,
    waiting: bool,
}

impl Uncommitted {
    pub fn files(&self) -> &[ChangedFile] {
        self.shown.as_ref().map_or(&[], |shown| &shown.files)
    }

    pub fn tally(&self) -> Tally {
        self.picks.tally(self.files())
    }

    /// Where a push would go.
    pub fn to(&self) -> Option<&PushTo> {
        self.shown.as_ref()?.push.as_ref()
    }

    pub fn drafting(&self) -> bool {
        self.before.is_some()
    }

    /// Whether the message is Yi's as it was drafted.
    pub fn drafted(&self) -> bool {
        self.drafted.as_ref() == Some(&self.message)
    }

    /// Whether a draft can go into the message: it is empty, or Yi's own as drafted.
    pub fn draftable(&self) -> bool {
        self.drafted() || self.message.trim().is_empty()
    }

    /// Whether its view opens in place of the branch's: there is work, or an end to tell of.
    pub fn leads(&self) -> bool {
        self.shown.is_some()
            && (!self.files().is_empty() || self.said.is_some() || self.run.is_some())
    }

    fn fail(&mut self, why: impl Into<String>) {
        self.said = Some((false, why.into()));
    }

    fn began(&mut self, doing: Doing) {
        (self.said, self.mine) = (None, true);
        self.output.clear();
        self.run = Some(CommitRun {
            doing,
            running: true,
            ..CommitRun::default()
        });
    }

    fn over(&mut self) {
        (self.run, self.mine) = (None, false);
    }

    /// The branch that shows: the host refuses once the folder has left it.
    fn branch(&self) -> Option<&String> {
        self.shown.as_ref()?.branch.as_ref()
    }

    fn pieces(&mut self) -> Option<Value> {
        let pieces = self.picks.pieces(self.files());
        if pieces.is_empty() {
            self.fail("Nothing is ticked.");
            return None;
        }
        Some(json!(pieces))
    }

    /// The ask a press makes, or why it makes none. `push` is the push that follows: none, or
    /// one confirmed by the main branch's name.
    fn commit(&mut self, push: Option<Option<String>>) -> Option<(&'static str, Value)> {
        if self.run.is_some() {
            return None;
        }
        self.confirm = None;
        let owed = std::mem::take(&mut self.owed);
        if let Some(confirmed) = &push {
            let Some(to) = self.to().cloned() else {
                self.fail("There is nowhere to push from here.");
                return None;
            };
            let sure = confirmed.as_ref() == Some(&to.branch);
            match to.step(sure, owed && confirmed.is_some(), self.tally().picked) {
                PushStep::Ask => {
                    (self.confirm, self.said) = (Some(to.branch), None);
                    return None;
                }
                PushStep::Push => {
                    let params = json!({ "confirm": confirmed, "branch": self.branch() });
                    self.began(Doing::Push);
                    return Some((PUSH_METHOD, params));
                }
                PushStep::Commit => {}
            }
        }
        let pieces = self.pieces()?;
        if self.message.trim().is_empty() {
            self.fail("The commit needs a message. Write one, or have Yi draft it.");
            return None;
        }
        self.began(Doing::Commit);
        // The message a draft on its way was for goes with this commit.
        self.before = None;
        (self.push, self.sent) = (push, self.message.clone());
        Some((
            COMMIT_METHOD,
            json!({ "message": self.message, "pieces": pieces, "branch": self.branch() }),
        ))
    }

    /// Takes how a commit or push ended, and gives the push that follows it.
    fn ended(&mut self, answer: CommitResult) -> Option<Value> {
        self.over();
        self.output = answer.output;
        let follows = self.push.take();
        if let Some(branch) = answer.confirm {
            (self.confirm, self.owed) = (Some(branch), true);
        }
        // A commit that needs something done by hand still says so once its push is over.
        let before = self.said.clone().filter(|(well, _)| !well);
        let well = before.is_none() && answer.note.is_none();
        let tell = |said: String| {
            let before = before.into_iter().map(|(_, before)| before);
            let said: Vec<String> = before.chain([said]).chain(answer.note).collect();
            said.join(" ")
        };
        if let Some(why) = answer.refused {
            self.fail(tell(why));
            return None;
        }
        if let Some(to) = answer.pushed {
            self.said = Some((well, tell(format!("Pushed to {to}."))));
            return None;
        }
        let sha: String = answer.sha?.chars().take(8).collect();
        self.said = Some((well, tell(format!("Committed {sha}."))));
        // Words typed while a hook ran are the next message.
        if self.message == self.sent {
            self.message.clear();
        }
        follows.map(|confirm| json!({ "confirm": confirm, "branch": self.branch() }))
    }
}

/// Every thread's uncommitted work, as far as a view has asked.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Commits(BTreeMap<ThreadId, Uncommitted>);

impl Commits {
    pub fn get(&self, thread: &ThreadId) -> Option<&Uncommitted> {
        self.0.get(thread)
    }

    /// The host may be another one now, or have lost what was running: all is asked again.
    pub(crate) fn again(&mut self) {
        for commit in self.0.values_mut() {
            (commit.asked, commit.waiting, commit.older) = (None, false, false);
        }
    }
}

impl Wire {
    pub(crate) fn commit(&mut self, thread: &ThreadId, act: CommitAct, out: &mut Vec<Request>) {
        if let CommitAct::Look(now) = act {
            // A look is no news from the host, so it never moves the wire's clock.
            return self.look(thread, now, out);
        }
        let commit = self.commits.0.entry(thread.clone()).or_default();
        let ask = match act {
            CommitAct::Look(_) => None,
            CommitAct::Tick(path, piece) => {
                let files = commit.shown.as_ref().map_or(&[][..], |shown| &shown.files);
                match piece {
                    Some(id) => commit.picks.toggle_hunk(files, &path, &id),
                    None => commit.picks.toggle_file(files, &path),
                }
                None
            }
            CommitAct::Write(text) => {
                commit.message = text;
                None
            }
            CommitAct::Draft if commit.drafting() => None,
            CommitAct::Draft if !commit.draftable() => {
                commit.fail("The message is yours: clear it, and Yi drafts one.");
                None
            }
            CommitAct::Draft => commit.pieces().map(|pieces| {
                (commit.before, commit.said) = (Some(commit.message.clone()), None);
                (COMMIT_MESSAGE_METHOD, json!({ "pieces": pieces }))
            }),
            CommitAct::Commit { push } => commit.commit(push.then_some(None)),
            CommitAct::Confirm(yes) => {
                let named = commit.confirm.take().filter(|_| yes);
                commit.owed &= yes;
                named.and_then(|branch| commit.commit(Some(Some(branch))))
            }
            CommitAct::PutBack(path, id) => Some((REVERT_HUNK, json!({ "path": path, "id": id }))),
            CommitAct::Stop => Some((COMMIT_STOP_METHOD, json!({}))),
        };
        if let Some((method, params)) = ask {
            self.commit_ask(thread, method, params, self.seen, out);
        }
    }

    fn commit_ask(
        &mut self,
        thread: &ThreadId,
        method: &str,
        mut params: Value,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        if let Some(params) = params.as_object_mut() {
            params.insert("sessionId".to_owned(), json!(thread.as_str()));
        }
        if method == COMMIT_MESSAGE_METHOD {
            // An earlier draft's answer may still come, and is not this one's.
            let earlier = Asked::Commit(thread.clone(), CommitAsk::Draft);
            self.pending.retain(|_, pending| pending.asked != earlier);
        }
        self.call(method, params, at, out);
    }

    /// How long until a view of `thread` on show may ask what changed: none while an ask is out,
    /// or none can be made.
    pub fn look_due(&self, thread: &ThreadId, now: Millis) -> Option<Millis> {
        let up = matches!(self.link, Link::Up { .. });
        let live = self.threads.get(thread).is_some_and(|t| t.sync.live());
        if !up || !live {
            return None;
        }
        let Some(commit) = self.commits.get(thread) else {
            return Some(Millis(0));
        };
        let due = |at: Millis| Millis(at.0.saturating_add(LOOK.0).saturating_sub(now.0));
        let free = !commit.waiting && !commit.older;
        free.then(|| commit.asked.map_or(Millis(0), due))
    }

    fn look(&mut self, thread: &ThreadId, now: Millis, out: &mut Vec<Request>) {
        if self.look_due(thread, now) != Some(Millis(0)) {
            return;
        }
        let commit = self.commits.0.entry(thread.clone()).or_default();
        (commit.asked, commit.waiting) = (Some(now), true);
        let seen = commit.shown.as_ref().map(|shown| shown.id.clone());
        let params = seen.map_or_else(|| json!({}), |seen| json!({ "seen": seen }));
        self.commit_ask(thread, CHANGES_METHOD, params, now, out);
    }

    pub(crate) fn commit_answered(
        &mut self,
        thread: &ThreadId,
        ask: CommitAsk,
        answer: Result<Value, &Refusal>,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        let commit = self.commits.0.entry(thread.clone()).or_default();
        let older = matches!(&answer, Err(Refusal::Server { code: UNKNOWN, .. }));
        let answer = answer.map_err(|why| match why {
            Refusal::Server { message, .. } => message.clone(),
            Refusal::Lost => "The connection went away before the answer came. What shows here once it is back is how things stand.".to_owned(),
            other => other.to_string(),
        });
        if ask == CommitAsk::Changes {
            (commit.waiting, commit.older) = (false, older);
            let shown = answer.ok().and_then(|v| serde_json::from_value(v).ok());
            if let Some(shown) = shown as Option<ChangesResult> {
                // A phone's feed of the branch reads only as it is told to, and a commit moves it.
                let was = commit.shown.as_ref().map(|was| &was.id);
                self.changed |= !shown.same && was != Some(&shown.id);
                commit.told(shown);
            }
            return;
        }
        // Whatever it did, the folder is looked at again at once.
        commit.asked = None;
        let mut follows = None;
        match (ask, answer) {
            (CommitAsk::Draft, answer) => commit.draft(answer),
            (CommitAsk::Commit | CommitAsk::Push, Ok(result)) => {
                match serde_json::from_value(result) {
                    Ok(answer) => follows = commit.ended(answer),
                    Err(why) => {
                        commit.over();
                        commit.fail(format!("The host's answer did not read: {why}"));
                    }
                }
            }
            (CommitAsk::Commit | CommitAsk::Push, Err(why)) => {
                commit.over();
                commit.push = None;
                commit.fail(why);
            }
            (_, Err(why)) => commit.fail(why),
            (_, Ok(_)) => commit.said = None,
        }
        if let Some(params) = follows {
            let said = commit.said.take();
            commit.began(Doing::Push);
            commit.said = said;
            self.commit_ask(thread, PUSH_METHOD, params, at, out);
        }
    }

    /// The host's word on a commit or push in the thread's folder, whichever app asked for it.
    pub(crate) fn commit_told(
        &mut self,
        thread: &ThreadId,
        run: CommitRun,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        if !run.running {
            // It moves no file on disk, so nothing else says that a timeline has a new row.
            self.look_pasts(Some(thread), at, out);
        }
        if let Some(commit) = self.commits.0.get_mut(thread) {
            commit.asked = None;
            if run.running || !commit.mine {
                commit.run = run.running.then_some(run);
            }
        }
    }
}

impl Uncommitted {
    fn told(&mut self, shown: ChangesResult) {
        if shown.running.is_some() || !self.mine {
            self.run.clone_from(&shown.running);
        }
        if !shown.same || self.shown.is_none() {
            // What a person left out stays out of the next commit, until nothing is left.
            if shown.files.is_empty() && shown.refused.is_none() {
                self.picks = Picks::default();
            }
            let goes = |shown: Option<&ChangesResult>| Some(shown?.push.as_ref()?.name());
            // A refusal says nothing of where a push goes.
            let told = shown.refused.is_none();
            let moved = told && goes(self.shown.as_ref()) != goes(Some(&shown));
            let was = self.shown.replace(shown);
            // The host may have asked by a branch the last look had not shown, or had refused to.
            let blind = self.owed || was.is_some_and(|was| was.refused.is_some());
            let named = blind && self.to().map(|to| &to.branch) == self.confirm.as_ref();
            if moved && !named && self.confirm.take().is_some() {
                self.owed = false;
                self.fail("A push goes somewhere else now, so nothing was pushed.");
            }
        }
    }

    fn draft(&mut self, answer: Result<Value, String>) {
        let Some(before) = self.before.take() else {
            return;
        };
        let text = |field: &str| {
            let answer = answer.as_ref().ok()?;
            let text = answer.get(field)?.as_str()?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        };
        let why = answer.as_ref().err().cloned().or_else(|| text("reason"));
        match (text("text"), why) {
            (Some(_), _) if before != self.message => {
                self.fail("You typed while Yi drafted, so your words were kept.");
            }
            (Some(text), _) => {
                self.message.clone_from(&text);
                self.drafted = Some(text);
            }
            (None, Some(why)) => self.fail(format!("No draft: {why}")),
            (None, None) => self.fail("Yi drafted nothing."),
        }
    }
}

#[cfg(test)]
mod tests;
