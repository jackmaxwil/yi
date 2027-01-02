//! The thread list: titles, states, pins and what is unseen.

pub mod tree;

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use yi_types::entry::Entry;
use yi_types::event::AgentEvent;
use yi_types::subagent::ChildFlag;

use crate::address::uri::{Address, AddressError};
use crate::ids::{AgentId, ApprovalId, EntryId, Millis, ThreadId};
use crate::kind::Kind;
use crate::reduce::agents::{self, Agent};
use crate::reduce::state::Wire;
use crate::reduce::step::recap::Recap;
use crate::reduce::todos::Work;
use crate::reduce::turns::{CallId, Fact, Message, ToolState, Transcript};
use crate::reduce::usage::{Tokens, Usage};
use crate::wire::frame::{Kept, Replay};
use crate::wire::replay::Sync;
use crate::wire::request::RequestId;
use crate::wire::shapes::{AcpConfigOption, AcpStopReason};
use yi_types::acp_method::AcpPlanResult;
pub use yi_types::plan::doc::{Check, Plan, PlanTier};
pub use yi_types::status_mark::StatusMark;

pub use crate::reduce::step::rewrite::Rewritten;
pub use crate::reduce::step::suggest::Suggestion;
pub use yi_types::config::RewriteLength;

/// What the server says a thread is doing.
#[derive(Debug, Clone, PartialEq)]
pub enum Run {
    /// Nothing runs; `stop` is why the last run stopped, when this app saw it stop.
    Idle {
        stop: Option<AcpStopReason>,
    },
    Running,
    /// A permission ask blocks the run.
    NeedsYou,
    /// A state newer than this app, as written.
    Other(String),
}

impl Default for Run {
    fn default() -> Self {
        Self::Idle { stop: None }
    }
}

/// The stop reason Yi gives a run that failed.
const ERRORED: &str = "_yi/error";

/// A thread's state as the sidebar, the bell and the status items show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    NeedsYou,
    Working,
    /// It stopped on an error.
    Failed,
    /// It finished and the user has not looked.
    Done,
    Idle,
}

/// Where a thread's agent works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workdir {
    pub cwd: String,
    /// The lane worktree it runs in, when it has one.
    pub lane: Option<String>,
}

/// A line the server or a command said about a thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub at: Millis,
    pub text: String,
    /// A slash line's answer: shown in the chat whatever its kind.
    pub asked: bool,
}

/// Notes one thread keeps; the oldest go first.
pub const MAX_NOTES: usize = 64;
/// Kinds of update newer than this app that one thread keeps the last value of.
pub const MAX_EXTRAS: usize = 64;
/// Threads one answer to `session/list` may name.
pub const MAX_THREADS: usize = 10_000;

/// One thread: Yi's session.
#[derive(Debug, Clone, PartialEq)]
pub struct Thread {
    pub id: ThreadId,
    /// The folder the server runs it in: its project.
    pub cwd: String,
    pub title: Option<String>,
    pub state: Run,
    /// Changes of state the server counted while no client watched.
    pub(crate) unseen_listed: u64,
    /// Changes of state this app saw while no view showed the thread.
    pub(crate) unseen_here: u64,
    /// When it was pinned; the list shows pins first, in this order.
    pub pinned: Option<Millis>,
    pub last_activity: Millis,
    /// How many views show it.
    pub views: u32,
    /// When the last of them closed.
    pub(crate) left: Millis,
    /// The request that made it, for the view that asked for a new thread.
    pub born: Option<RequestId>,
    pub forked_from: Option<ThreadId>,
    /// Words to put back in the composer: a prompt a fork left out, or one the server never took.
    pub prefill: Option<String>,
    /// The prompt a rewind left out: for an empty box, as in the terminal; a draft in it stays.
    pub unsent: Option<String>,
    /// `prefill` is New chat's draft, to be rewritten as soon as the composer holds it.
    pub improve: bool,
    pub workdir: Option<Workdir>,
    /// The model, effort and mode options, each with its choices and its value.
    pub options: Vec<AcpConfigOption>,
    pub usage: Usage,
    pub transcript: Transcript,
    /// Every stored entry, branches a rewind left included: what `/tree` lists.
    pub entries: tree::Entries,
    /// The plan ledger `/plantree` asked for, as it last read.
    pub ledger: Option<Ledger>,
    pub work: Work,
    pub agents: Vec<Agent>,
    pub notes: Vec<Note>,
    /// The last update of each kind newer than this app, as written.
    pub extras: BTreeMap<String, Value>,
    pub sync: Sync,
    /// The store offset its own replays reached: a resume from it sends only entries after
    /// them. Entries committed live since may come again, and are taken once.
    pub cursor: u64,
    /// The length its composer's rewrite control holds; none without a rewriter model.
    pub rewriter: Option<RewriteLength>,
    /// The composer's improve control is off on this thread; a pick of a length clears it.
    pub rewrite_off: bool,
    /// Yi has a suggester model for it: a next prompt may be asked for once a turn ends.
    pub suggester: bool,
    pub suggestion: Suggestion,
    pub recap: Option<Recap>,
    /// When a recap is asked for unless someone acts first.
    pub recap_due: Option<Millis>,
    pub rewritten: Option<Rewritten>,
}

/// The plan ledger as `_yi/plan` answered: the plan and the subplans its todos own.
#[derive(Debug, Clone, PartialEq)]
pub enum Ledger {
    Asked,
    Read(Box<AcpPlanResult>),
    /// The server's words for why there is none, such as no plan being open.
    Refused(String),
}

/// Why a thread wants the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Want {
    /// A queued permission ask.
    Approval(ApprovalId),
    /// The server says it needs the user, and this app holds no ask for it: opening it asks.
    NeedsYou,
    /// A child agent waits on an answer, or is stuck.
    Child(AgentId),
    Failed,
    Done,
}

/// One row of what needs the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub thread: ThreadId,
    pub want: Want,
    pub since: Millis,
    /// One line of what it wants or said, in the server's own words.
    pub detail: String,
}

/// What the bell, the dock badge and the status items read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Attention {
    /// What needs the user first, then what failed, then what finished; newest first in each.
    pub alerts: Vec<Alert>,
    /// Threads with an agent at work.
    pub working: Vec<ThreadId>,
}

impl Thread {
    pub fn new(id: ThreadId) -> Self {
        Self {
            id,
            cwd: String::new(),
            title: None,
            state: Run::default(),
            unseen_listed: 0,
            unseen_here: 0,
            pinned: None,
            last_activity: Millis::default(),
            views: 0,
            left: Millis::default(),
            born: None,
            forked_from: None,
            prefill: None,
            unsent: None,
            improve: false,
            workdir: None,
            options: Vec::new(),
            usage: Usage::default(),
            transcript: Transcript::default(),
            entries: tree::Entries::default(),
            ledger: None,
            work: Work::default(),
            agents: Vec::new(),
            notes: Vec::new(),
            extras: BTreeMap::new(),
            sync: Sync::default(),
            cursor: 0,
            rewriter: None,
            rewrite_off: false,
            suggester: false,
            suggestion: Suggestion::default(),
            recap: None,
            recap_due: None,
            rewritten: None,
        }
    }

    /// `yi://thread/<id>`: what a command aimed at this thread is given.
    pub fn address(&self) -> Result<Address, AddressError> {
        Address::new(Kind::Thread, self.id.as_str())
    }

    /// What the composer's improve control shows: none without a rewriter model, `None` when off.
    pub fn rewrite_position(&self) -> Option<Option<RewriteLength>> {
        let length = self.rewriter?;
        Some((!self.rewrite_off).then_some(length))
    }

    /// The git branch Yi gives the thread when it works in a checkout of its own.
    pub fn branch(&self) -> String {
        yi_types::lane::branch_for_session(self.id.as_str())
    }

    /// Changes of state nobody has looked at.
    pub fn unseen(&self) -> u64 {
        self.unseen_listed.saturating_add(self.unseen_here)
    }

    /// Dollars spent: the server's ledger plus the replies finished since it was read.
    pub fn cost(&self) -> f64 {
        let ledger = self.usage.ledger.as_ref();
        ledger.map_or(0.0, |ledger| ledger.cost_total) + self.transcript.since.cost
    }

    /// The share of what the requests held that was read from cache, in whole percent, once a
    /// read happened; 0% where one was expected needs a cache price the server does not send.
    pub fn cached(&self) -> Option<u64> {
        let since = &self.transcript.since;
        let ledger = self.usage.ledger.as_ref();
        let wide = |n: i64| u64::try_from(n).unwrap_or(0);
        let (cached, uncached) =
            ledger.map_or((0, 0), |l| (wide(l.cached_tokens), wide(l.uncached_tokens)));
        let read = cached.saturating_add(uncached).saturating_add(since.read.0);
        let cached = cached.saturating_add(since.cached.0);
        (cached > 0).then(|| cached.saturating_mul(100).checked_div(read))?
    }

    /// Answers came and none reported usage: a provider that sends none gives zeros, and
    /// zero tokens at no cost is not what was spent.
    pub fn unreported(&self) -> bool {
        let spent = self.transcript.messages.iter().filter_map(Message::spent);
        let mut spent = spent.peekable();
        let answered = spent.peek().is_some();
        let none = spent.all(|spent| spent.output == 0 && spent.cost <= 0.0);
        answered && none && self.usage.used.0 == 0 && self.cost() <= 0.0
    }

    /// The child agent that made the tool call `call`, when it was not the thread itself:
    /// who an ask is from, which the server does not say.
    pub fn asker(&self, call: &CallId) -> Option<&Agent> {
        let made = |agent: &&Agent| agent.transcript.tools.contains_key(call);
        self.agents.iter().find(made)
    }

    /// The option `id`: `model`, `thought_level` or `mode`.
    pub fn option(&self, id: &str) -> Option<&AcpConfigOption> {
        self.options.iter().find(|option| option.config_id == id)
    }

    /// Whether the last run ended in an error: Yi's only word for it is this stop reason.
    pub fn failed(&self) -> bool {
        matches!(&self.state, Run::Idle { stop: Some(AcpStopReason::Other(why)) } if why == ERRORED)
    }

    /// Whether a step waits on an approval nobody can give any more: see [`ToolState::Lost`].
    pub fn lost(&self) -> bool {
        let tools = self.transcript.tools.values();
        tools.into_iter().any(|call| call.state == ToolState::Lost)
    }

    pub(crate) fn note(&mut self, at: Millis, text: String) {
        self.keep_note(Note {
            at,
            text,
            asked: false,
        });
    }

    /// What Yi answered a slash line or why it refused it.
    pub(crate) fn answer(&mut self, at: Millis, text: String) {
        let asked = true;
        self.keep_note(Note { at, text, asked });
    }

    fn keep_note(&mut self, note: Note) {
        if self.notes.len() >= MAX_NOTES {
            self.notes.remove(0);
        }
        self.notes.push(note);
    }

    /// Keeps the last update of a kind this build has no fold for.
    pub(crate) fn keep(&mut self, kind: String, fields: Value) {
        if self.extras.len() < MAX_EXTRAS || self.extras.contains_key(&kind) {
            self.extras.insert(kind, fields);
        }
    }

    /// Invariant: folds the stream's next event but leaves the sidebar's order alone: Yi lists
    /// state changes only for a thread no view shows, so a watched one must not move on more.
    pub(crate) fn event(&mut self, child: Option<AgentId>, event: Kept<AgentEvent>, at: Millis) {
        let event = match event {
            Kept::Known(event) => event,
            Kept::Raw(raw) => return self.transcript.keep(raw),
        };
        if let AgentEvent::ChildUpdate { update } = event {
            return agents::report(&mut self.agents, update, child, at);
        }
        if let AgentEvent::MessageEnd { message } = &event
            && let Some(told) = agents::told(message)
        {
            agents::ended(&mut self.agents, told);
        }
        // Invariant: a child's ask comes on the thread's own stream, with no child named.
        let (call, allowed) = match (&event, &child) {
            (AgentEvent::PermissionRequested { tool_call_id, .. }, None) => (tool_call_id, None),
            (
                AgentEvent::PermissionResolved {
                    tool_call_id,
                    allowed,
                },
                None,
            ) => (tool_call_id, Some(*allowed)),
            _ => return self.say(child, event, at),
        };
        if !self.transcript.gate(call, allowed, at) {
            let mut children = self.agents.iter_mut();
            children.any(|agent| agent.transcript.gate(call, allowed, at));
        }
    }

    /// Folds an event into the transcript of whoever it is from.
    fn say(&mut self, child: Option<AgentId>, event: AgentEvent, at: Millis) {
        match child {
            None => self.transcript.event(event, at),
            Some(id) => {
                if let Some(agent) = agents::agent(&mut self.agents, &id, at) {
                    agent.last_seen = at;
                    agent.transcript.child_event(event, at);
                }
            }
        }
    }

    /// Takes in entries the server just stored; gives the tool calls whose asks they answer.
    pub(crate) fn commit(&mut self, entries: Vec<Kept<Entry>>) -> Vec<CallId> {
        entries.iter().for_each(|entry| self.entries.take(entry));
        // The entry just stored comes last, after the ancestors it carried: the new leaf.
        if let Some(Kept::Known(entry)) = entries.last() {
            self.entries.leaf = Some(EntryId::new(entry.id()));
        }
        let facts: Vec<Fact> = entries
            .into_iter()
            .filter_map(|entry| self.transcript.absorb(entry, true))
            .collect();
        self.transcript.rejoin(false);
        self.facts(facts)
    }

    /// Takes in one replay frame; gives the tool calls whose asks its entries answer.
    pub(crate) fn replay(&mut self, replay: Replay) -> Vec<CallId> {
        let whole = replay.from == 0;
        let ends = replay.leaf.is_some() || replay.bare;
        let facts = match &replay.child {
            Some(child) => {
                let at = self.last_activity;
                let Some(agent) = agents::agent(&mut self.agents, child, at) else {
                    return Vec::new();
                };
                let facts = fold(&mut agent.transcript, replay.entries, whole);
                ended(&mut agent.transcript, ends);
                facts
            }
            None => {
                // Invariant: a replay of the thread's own stream follows a link that fell, so no
                // child's branch is known whole until its own replay names its end.
                for agent in &mut self.agents {
                    agent.transcript.lapsed();
                }
                if !self.sync.live() {
                    self.transcript.lose_stream();
                }
                self.sync = Sync::Live(None);
                self.title = replay.name.or(self.title.take());
                self.work.todos = replay.todos.or(self.work.todos.take());
                self.work.goal = replay.goal;
                self.usage.window = replay.window.map_or(self.usage.window, Tokens);
                if replay.stats.is_some() {
                    self.usage.ledger = replay.stats;
                }
                if whole {
                    self.entries.clear();
                }
                let len = u64::try_from(replay.entries.len()).unwrap_or(u64::MAX);
                self.cursor = replay.from.saturating_add(len);
                replay
                    .entries
                    .iter()
                    .for_each(|entry| self.entries.take(entry));
                if ends {
                    self.entries.leaf = replay.leaf;
                }
                let facts = fold(&mut self.transcript, replay.entries, whole);
                ended(&mut self.transcript, ends);
                if ends {
                    self.transcript.keep_branch(&self.entries);
                }
                self.transcript.rejoin(ends);
                facts
            }
        };
        for (part, raw) in replay.unread {
            self.keep(format!("_yi/replay.{part}"), raw);
        }
        self.facts(facts)
    }

    fn facts(&mut self, facts: Vec<Fact>) -> Vec<CallId> {
        let mut answered = Vec::new();
        for fact in facts {
            match fact {
                Fact::Permission(tool) => answered.push(tool),
                Fact::Child(trail, at) => agents::trail(&mut self.agents, *trail, at),
                Fact::Recap(recap) => self.recap = Some(*recap),
                Fact::Told(told) => agents::ended(&mut self.agents, *told),
            }
        }
        answered
    }
}

/// A replay frame into a transcript: from the branch's start it replaces what was there.
fn fold(transcript: &mut Transcript, entries: Vec<Kept<Entry>>, whole: bool) -> Vec<Fact> {
    if whole {
        return transcript.rebuild(entries);
    }
    entries
        .into_iter()
        .filter_map(|entry| transcript.absorb(entry, false))
        .collect()
}

/// Invariant: a from-zero frame of a replay the server split over frames is not the branch's
/// end; only the frame naming its leaf says the whole of it is in.
fn ended(transcript: &mut Transcript, ends: bool) {
    if ends {
        transcript.complete();
    }
}

fn text(row: &Value, key: &str) -> Option<String> {
    row.get(key).and_then(Value::as_str).map(str::to_owned)
}

impl Wire {
    /// A thread's state for a dot: what needs the user wins, then work, then how it ended.
    pub fn status(&self, id: &ThreadId) -> Status {
        let Some(thread) = self.threads.get(id) else {
            return Status::Idle;
        };
        let asked = self.waiting().any(|ask| &ask.thread == id);
        let flagged = thread.agents.iter().any(|agent| agent.flagged.is_some());
        let clashing = self.drafts.clashing(id).next().is_some();
        if asked || flagged || clashing {
            return Status::NeedsYou;
        }
        match &thread.state {
            Run::NeedsYou if thread.lost() => Status::Idle,
            Run::NeedsYou => Status::NeedsYou,
            Run::Running => Status::Working,
            Run::Idle { .. } if thread.failed() => Status::Failed,
            Run::Idle { .. } if thread.unseen() > 0 => Status::Done,
            Run::Idle { .. } | Run::Other(_) => Status::Idle,
        }
    }

    /// What the bell, the dock badge and the status items show, derived from the threads.
    pub fn attention(&self) -> Attention {
        let mut attention = Attention::default();
        for ask in self.waiting() {
            let detail = ask.description.as_ref().unwrap_or(&ask.title).clone();
            attention.alerts.push(Alert {
                thread: ask.thread.clone(),
                want: Want::Approval(ask.id.clone()),
                since: ask.at,
                detail,
            });
        }
        for (id, thread) in &self.threads {
            let alert = |want, since, detail| Alert {
                thread: id.clone(),
                want,
                since,
                detail,
            };
            for agent in &thread.agents {
                let (Some(since), Some(flag)) = (agent.flagged, &agent.update.flag) else {
                    continue;
                };
                let detail = match flag {
                    ChildFlag::NeedsYou { note } | ChildFlag::Stuck { note } => note.clone(),
                    ChildFlag::Other => String::new(),
                };
                let want = Want::Child(agent.id.clone());
                attention.alerts.push(alert(want, since, detail));
            }
            // An ask held here, answered or not, already says what the thread waits on.
            let held = self.asks.iter().any(|ask| &ask.thread == id);
            match &thread.state {
                Run::NeedsYou if !held && !thread.lost() => {
                    let alert = alert(Want::NeedsYou, thread.last_activity, String::new());
                    attention.alerts.push(alert);
                }
                Run::Running => attention.working.push(id.clone()),
                Run::Idle { .. } if thread.unseen() > 0 => {
                    let want = if thread.failed() {
                        Want::Failed
                    } else {
                        Want::Done
                    };
                    let words = thread.transcript.last_words().unwrap_or_default();
                    attention
                        .alerts
                        .push(alert(want, thread.last_activity, words));
                }
                Run::NeedsYou | Run::Idle { .. } | Run::Other(_) => {}
            }
        }
        let rank = |want: &Want| match want {
            Want::Approval(_) | Want::NeedsYou => 0,
            Want::Child(_) => 1,
            Want::Failed => 2,
            Want::Done => 3,
        };
        attention
            .alerts
            .sort_by(|a, b| (rank(&a.want), b.since).cmp(&(rank(&b.want), a.since)));
        attention
    }

    /// The threads in the order a list shows them: pins first, in the order they were
    /// pinned, then the most recently active.
    pub fn listed(&self) -> Vec<&Thread> {
        let mut threads: Vec<&Thread> = self.threads.values().collect();
        threads.sort_by(|a, b| listed_order(a, b));
        threads
    }

    /// Merges the server's list of sessions into the threads. A thread the list no longer
    /// names goes, unless this app follows it, shows it, or holds an ask for it.
    pub(crate) fn merge(&mut self, result: &Value, folder: Option<&str>) {
        let Some(rows) = result.get("sessions").and_then(Value::as_array) else {
            return;
        };
        let (mut named, mut over, mut waits) = (BTreeSet::new(), BTreeSet::new(), Vec::new());
        for row in rows.iter().take(MAX_THREADS) {
            let Some(id) = text(row, "sessionId").map(ThreadId::new) else {
                continue;
            };
            let thread = self
                .threads
                .entry(id.clone())
                .or_insert_with(|| Thread::new(id.clone()));
            named.insert(id);
            if let Some(cwd) = text(row, "cwd") {
                thread.cwd = cwd;
            }
            thread.title = text(row, "title").or(thread.title.take());
            // A child made by another client is known only from the list: nest it too.
            let parent = row.pointer("/_meta/yi/parentSessionId");
            let parent = parent.or_else(|| row.get("parentSessionId"));
            let parent = parent.and_then(Value::as_str).map(ThreadId::new);
            let parent = parent.filter(|parent| parent != &thread.id);
            thread.forked_from = parent.or(thread.forked_from.take());
            let Some(meta) = row.pointer("/_meta/yi") else {
                continue;
            };
            let number = |key| meta.get(key).and_then(Value::as_u64);
            thread.unseen_listed = number("unseen").unwrap_or(0);
            // Incident: a folder's list names no pin, and read as one it unpinned every row.
            if folder.is_none() {
                thread.pinned = number("pinnedMs").map(Millis);
            }
            let last = number("lastEventMs").map_or(thread.last_activity, Millis);
            thread.last_activity = thread.last_activity.max(last);
            // Incident: a project's list names no state, and its silence read as idle.
            let said = meta
                .get("lastState")
                .and_then(Value::as_str)
                .map(|state| match state {
                    "running" => Run::Running,
                    "requires_action" => Run::NeedsYou,
                    "idle" => Run::Idle { stop: None },
                    other => Run::Other(other.to_owned()),
                });
            // A thread followed live knows its state better than a list, once it heard one.
            let heard = thread.sync.live() && thread.state != Run::Idle { stop: None };
            if let Some(said) = said.filter(|_| !heard) {
                thread.state = said;
                let id = thread.id.clone();
                match &thread.state {
                    Run::Idle { .. } => {
                        thread.transcript.forget_cut();
                        over.insert(id);
                    }
                    Run::NeedsYou if thread.sync.live() => waits.push(id),
                    Run::Running | Run::NeedsYou | Run::Other(_) => {}
                }
            }
        }
        // A run the server says is over waits on nothing: a kept ask of it is moot.
        self.asks.retain(|ask| !over.contains(&ask.thread));
        waits.iter().for_each(|id| self.lose(id));
        let asked: BTreeSet<&ThreadId> = self.asks.iter().map(|ask| &ask.thread).collect();
        let mut missed = BTreeMap::new();
        // Invariant: a list speaks only for its own folder; without one, for the folders
        // that are not listed on their own.
        let folders = &self.folders;
        let spoken = |cwd: &str| folder.map_or(!folders.iter().any(|f| f == cwd), |f| f == cwd);
        self.gone.retain(|id| !named.contains(id));
        // Invariant: a folder the server cannot find is answered with no rows, and proves nothing.
        let whole = folder.is_some() && !rows.is_empty() && rows.len() <= MAX_THREADS;
        self.threads.retain(|id, thread| {
            let held = thread.views > 0 || matches!(thread.sync, Sync::Live(_) | Sync::Resuming);
            let kept = named.contains(id) || held || asked.contains(id) || !spoken(&thread.cwd);
            if !kept && whole {
                missed.insert(id.clone(), thread.cwd.clone());
            }
            kept
        });
        // Incident: a list passes over a session whose file it cannot read, so one is not enough.
        let threads = &self.threads;
        let back = |id: &ThreadId| named.contains(id) || threads.contains_key(id);
        let told = |id: &ThreadId, cwd: &mut String| back(id) || (whole && spoken(cwd));
        let again = self.missed.extract_if(.., told).map(|(id, _)| id);
        self.gone.extend(again.filter(|id| !back(id)));
        self.missed.extend(missed);
        self.forget();
    }

    /// Lets go of what was held for a deleted thread, but never of a file's words no server has.
    fn forget(&mut self) {
        let gone = &self.gone;
        self.searches.forget(gone);
        self.benches.of.retain(|id, _| !gone.contains(id));
        self.debugs.0.retain(|id, _| !gone.contains(id));
        self.commits.0.retain(|id, _| !gone.contains(id));
        self.brings.retain(|id, _| !gone.contains(id));
        self.merges.retain(|id, _| !gone.contains(id));
        self.drafts.forget(gone);
    }
}

/// Where `a` stands against `b` in [`Wire::listed`]: pins first, in the order they were
/// pinned, then the most recently active.
pub fn listed_order(a: &Thread, b: &Thread) -> Ordering {
    match (a.pinned, b.pinned) {
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => b.last_activity.cmp(&a.last_activity),
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;
    use crate::model::Model;
    use crate::wire::replay::play;

    /// A real thread and the child it started: the parent's whole replay, then the child's.
    const CHILD: &str = include_str!("../../../../fixtures/wire/child-turn.jsonl");
    const CHILD_ID: &str = "sub-cbcfaa6f";
    /// The lines that settle what each set point of a transcript's freshness is worth.
    const PARENT_REPLAY: usize = 79;
    const CHILD_LIVE: usize = 130;
    const CHILD_REPLAY: usize = 140;
    const CHILD_MORE: usize = 148;

    fn played(to: usize) -> Result<Model, Box<dyn Error>> {
        let lines: Vec<&str> = CHILD.lines().take(to).collect();
        let mut model = Model::default();
        play(&mut model, &lines.join("\n")).map_err(|error| format!("line {}", error.line))?;
        Ok(model)
    }

    fn id(model: &Model) -> Result<ThreadId, Box<dyn Error>> {
        let thread = model.wire.threads.values().next().ok_or("no thread")?;
        Ok(thread.id.clone())
    }

    fn thread(model: &Model) -> Result<&Thread, Box<dyn Error>> {
        let id = id(model)?;
        model
            .wire
            .threads
            .get(&id)
            .ok_or_else(|| "no thread".into())
    }

    fn child(model: &Model) -> Result<&Transcript, Box<dyn Error>> {
        let agent = thread(model)?
            .agents
            .iter()
            .find(|a| a.id.as_str() == CHILD_ID);
        Ok(&agent.ok_or("no child")?.transcript)
    }

    /// A resume of the thread's own stream, as the reducer takes one.
    fn resume(model: &mut Model, replay: Replay) -> Result<(), Box<dyn Error>> {
        let id = id(model)?;
        let thread = model.wire.threads.get_mut(&id).ok_or("no thread")?;
        thread.replay(replay);
        Ok(())
    }

    #[test]
    fn a_transcript_is_whole_only_once_a_replay_named_the_branchs_end() -> Result<(), Box<dyn Error>>
    {
        assert!(
            thread(&played(PARENT_REPLAY)?)?.transcript.fresh.whole,
            "a whole replay"
        );
        let live = child(&played(CHILD_LIVE)?)?.fresh;
        assert!(!live.whole, "streamed events are not a whole branch");
        assert!(live.revision > 0, "each event moved it: {live:?}");
        let replayed = child(&played(CHILD_REPLAY)?)?.fresh;
        assert!(replayed.whole, "its own replay named its leaf");
        assert!(replayed.revision > live.revision, "the replay moved it too");
        let after = child(&played(CHILD_MORE)?)?.fresh;
        assert!(after.whole, "a live event keeps it whole");
        assert!(
            after.revision > replayed.revision,
            "and moves it: {replayed:?} then {after:?}"
        );
        Ok(())
    }

    #[test]
    fn a_resume_lapses_a_childs_branch_until_a_frame_names_the_end() -> Result<(), Box<dyn Error>> {
        let mut model = played(CHILD_MORE)?;
        resume(&mut model, Replay::default())?;
        assert!(
            !child(&model)?.fresh.whole,
            "the link fell, so the child's branch was not read"
        );
        let mut from = Replay {
            child: Some(AgentId::new(CHILD_ID)),
            from: 3,
            ..Replay::default()
        };
        resume(&mut model, from.clone())?;
        assert!(
            !child(&model)?.fresh.whole,
            "a frame from past zero names no end"
        );
        from.leaf = Some(EntryId::new("c-leaf"));
        resume(&mut model, from)?;
        assert!(
            child(&model)?.fresh.whole,
            "the frame naming its leaf says the whole of it is in"
        );
        Ok(())
    }
}
