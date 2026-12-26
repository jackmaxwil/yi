//! The session port: every touch the chat makes on its session, answered now by the
//! in-process session or later by whatever hosts the chat over a wire.

use std::collections::HashMap;
use std::sync::Arc;

use yi_runtime::session_store::{
    BranchBounds, CreateOptions, EntryOrder, EntryQuery, JsonlRepo, SessionRepo, lock_session,
};
use yi_runtime::{AgentSession, BranchStub};
use yi_types::entry::Entry;
use yi_types::model::{Effort, Model};
use yi_types::plan::doc::Plan;

use crate::app::App;
use crate::cell::{Cell, ToolCell, ToolStatus};
use crate::hud::GoalView;
use crate::plantree::PlanTreeView;
use crate::transcript::{card_head, user_text};
use crate::tree::{TreeFilter, TreeView};
use serde_json::Value;
use yi_types::message::{AgentMessage, Attribution, Content, HostSource};

pub enum Answer {
    Now(Box<Reply>),
    Later,
}

impl Answer {
    pub fn now(reply: Reply) -> Self {
        Self::Now(Box::new(reply))
    }
}

pub enum Reply {
    History(Vec<Entry>),
    Entries {
        entries: Vec<Entry>,
        leaf: Option<String>,
    },
    Rewound {
        entries: Vec<Entry>,
        unsent: Option<String>,
        abandoned: Option<BranchStub>,
    },
    Fresh {
        name: String,
    },
    Selected {
        model: Model,
        effort: Effort,
    },
    Plan {
        plan: Plan,
        subplans: Vec<Plan>,
    },
    ChildHistory {
        child_id: String,
        entries: Vec<Entry>,
    },
    Notice(String),
    Advisory(&'static str, String),
    Hosts {
        note: Option<String>,
        state: Box<yi_types::place_state::PlaceState>,
    },
    /// A take-back the runtime refused: the box still holds the words of a message that stays queued.
    Untaken(String),
    SecretOutcome {
        ok: bool,
        text: String,
    },
    Rewriter(yi_types::config::RewriteLength),
    Rewritten {
        ask: u64,
        outcome: Result<String, String>,
    },
    /// `ask` is [`crate::app::Command::Recap`]'s, or `None` for a recap the host asked on return.
    Recap {
        ask: Option<u64>,
        result: yi_types::recap::AcpRecapResult,
    },
    Suggester,
    Suggested {
        ask: u64,
        outcome: Result<Option<String>, String>,
    },
    /// The command that resumes this session, after `/update` installed a new build or a
    /// `/reload` only a server runs; then why that command alone loses the session's system text.
    Resume(&'static str, &'static str, Option<&'static str>),
}

pub trait SessionPort {
    fn history(&mut self) -> Answer;
    fn entries(&mut self) -> Answer;
    fn rewind(&mut self, entry_id: &str) -> Answer;
    fn new_session(&mut self, session_dir: &str, cwd: &str) -> Answer;
    fn open_session(
        &mut self,
        _session_dir: &str,
        _cwd: &str,
        _id: &str,
        _prompt: Option<String>,
    ) -> Answer {
        Answer::now(Reply::Notice(
            "opening sessions is not supported in this view".to_owned(),
        ))
    }
    fn undo(&mut self, cwd: &str) -> Answer;
    fn slash(&mut self, line: &str, session_dir: &str, cwd: &str) -> Answer;
    fn select(&mut self, model: Model, effort: Effort) -> Answer;
    fn plan(&mut self) -> Answer;
    fn goal(&self) -> Option<GoalView>;
    /// The open plan's checklist count for the HUD; a port with no plan service shows none.
    fn plan_progress(&self) -> Option<crate::hud::PlanProgress> {
        None
    }
    /// The session's live todo list for the HUD block; a port with no store shows none.
    fn todo_list(&self) -> Option<yi_types::todo::TodoList> {
        None
    }
    fn memory(&self) -> Option<Arc<yi_runtime::memory::Activity>> {
        None
    }
    fn claims(&self, _list_changed: bool) -> Option<Vec<yi_types::todo::Claim>> {
        None
    }
    /// The store's folded totals; a port that replays them in-band answers none.
    fn ledger(&self) -> Option<yi_types::wire::SessionStats> {
        None
    }
}

/// The status row's branch, from the runtime's HEAD reader: a file read, never a git process.
pub(crate) fn git_branch(cwd: &str) -> Option<String> {
    yi_runtime::lane::head(std::path::Path::new(cwd))
        .ok()
        .map(|head| head.label())
}

/// The work tree's changed-path count, read off the render thread. A request that arrives
/// while a read runs replaces it, so a count is never shown beside another directory's branch.
#[derive(Default)]
pub struct Dirty {
    count: std::sync::atomic::AtomicU32,
    read_while_idle: std::sync::atomic::AtomicBool,
    reading: std::sync::Mutex<Reading>,
}

#[derive(Default)]
struct Reading {
    running: bool,
    wanted: Option<std::path::PathBuf>,
}

impl Dirty {
    pub fn get(&self) -> u32 {
        self.count.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The first idle draw after a turn starts one `git status`, so twenty tool rounds cost one.
    pub fn count(self: &Arc<Self>, running: bool, lane: bool, cwd: &str) -> u32 {
        use std::sync::atomic::Ordering::Relaxed;
        if running {
            self.read_while_idle.store(false, Relaxed);
        } else if !self.read_while_idle.swap(true, Relaxed) {
            self.refresh(lane, cwd);
        }
        self.get()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Reading> {
        self.reading
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// An unanswered read leaves the badge off rather than claiming a clean tree. A lane's row
    /// has no badge, so it reads nothing and counts 0.
    pub fn refresh(self: &Arc<Self>, lane: bool, cwd: &str) {
        if lane {
            self.count.store(0, std::sync::atomic::Ordering::Relaxed);
            return;
        }
        let mut reading = self.lock();
        reading.wanted = Some(std::path::PathBuf::from(cwd));
        if std::mem::replace(&mut reading.running, true) {
            return;
        }
        drop(reading);
        let cell = Arc::clone(self);
        std::thread::spawn(move || cell.serve());
    }

    fn serve(&self) {
        loop {
            let cwd = {
                let mut reading = self.lock();
                match reading.wanted.take() {
                    Some(cwd) => cwd,
                    None => {
                        reading.running = false;
                        return;
                    }
                }
            };
            let count = yi_runtime::environment::git_summary(&cwd)
                .map_or(0, |(_, modified, untracked)| {
                    modified.saturating_add(untracked)
                });
            let mut reading = self.lock();
            if reading.wanted.is_none() {
                let count = u32::try_from(count).unwrap_or(u32::MAX);
                self.count
                    .store(count, std::sync::atomic::Ordering::Relaxed);
                reading.running = false;
                return;
            }
        }
    }
}

pub(crate) fn child_of(
    host: &yi_runtime::SubagentHost,
    child_id: &str,
) -> Option<yi_runtime::ChildView> {
    host.children_view()
        .into_iter()
        .find(|child| child.update.id.as_str() == child_id)
}

/// A lane verb may wait on git or the forge, so it runs on its own thread and comes back
/// as a notice; the render thread never waits on it.
pub(crate) fn slash_off_thread(
    session: &Arc<AgentSession>,
    host: &Arc<yi_runtime::SubagentHost>,
    line: String,
    reply_tx: &std::sync::mpsc::Sender<crate::app::UiEvent>,
) {
    let (session, host) = (Arc::clone(session), Arc::clone(host));
    let reply_tx = reply_tx.clone();
    // Incident: a verb that starts a turn (`/queue` on an idle session) spawns it, and a plain
    // thread has no runtime, so it panicked with "there is no reactor running".
    let runtime = tokio::runtime::Handle::current();
    let ask = yi_runtime::slash::mcp_prompt(&session, &line);
    std::thread::spawn(move || {
        let (command, args) = yi_runtime::slash::split(&line);
        if command == "host"
            && let Some(home) = std::env::var_os("HOME")
        {
            let note = yi_runtime::place::switch(&session, args);
            let state = yi_runtime::place::snapshot(std::path::Path::new(&home), &session);
            let state = Box::new(state);
            let _ = reply_tx.send(crate::app::UiEvent::Reply(Reply::Hosts { note, state }));
            return;
        }
        let text = if command == "compact" {
            Some(runtime.block_on(yi_runtime::slash::compact(&session, args)))
        } else if matches!(command, "update" | "reload") {
            let said = |reply: Reply| {
                let _shown = reply_tx.send(crate::app::UiEvent::Reply(reply));
            };
            said(solo(command, args, session.reload_refused(), &said));
            return;
        } else {
            let _entered = runtime.enter();
            ask.map(|ask| ask.run(&host))
                .or_else(|| yi_runtime::slash::run(&session, command, args))
        }
        .unwrap_or_else(|| format!("unknown command: /{command}"));
        let _ = reply_tx.send(crate::app::UiEvent::Reply(Reply::Notice(text)));
    });
}

/// `/update` and `/reload` with no server: `/update` runs this program's own `update` and shows
/// each line it prints; neither restarts this process, since a restart would drop its flags.
fn solo(command: &str, args: &str, kept: Option<&'static str>, said: &dyn Fn(Reply)) -> Reply {
    let boot = yi_runtime::image::boot();
    let reload = |word: &str| matches!(word, "project" | "all" | "--accept-kernel-loss");
    let failed = |why: String, last: &[String]| {
        Reply::Notice(format!("/update failed ({why}): {}", last.join(" / ")))
    };
    match (command, args) {
        ("update", "status") => Reply::Notice(match boot.stale() {
            Some(_) => format!(
                "{} was replaced since this TUI started",
                boot.path.display()
            ),
            None => format!(
                "{} is still the file this TUI started from",
                boot.path.display()
            ),
        }),
        ("update", "") => {
            let within = yi_runtime::image::UPDATE_MAX;
            let shown = |line: String| said(Reply::Notice(line));
            let ran = yi_runtime::image::update(&boot.path, false, within, shown);
            match ran.status {
                _ if boot.stale().is_some() => Reply::Resume(
                    "/update installed a new build",
                    "to continue this session on it",
                    kept,
                ),
                Ok(status) if status.success() => Reply::Notice(
                    "/update: nothing new was installed; this session keeps running".to_owned(),
                ),
                Ok(status) => failed(status.to_string(), &ran.last),
                Err(why) => failed(why, &ran.last),
            }
        }
        ("reload", words) if words.split_whitespace().all(reload) => Reply::Resume(
            "/reload runs through the server (yi console), and this TUI has none",
            "to load this session again from disk",
            kept,
        ),
        _ => Reply::Notice(yi_runtime::image::USAGE.to_owned()),
    }
}

/// The active branch only: the whole tree is for the tree view, and a transcript built
/// from it leaves rewound turns on screen.
pub fn branch_of(session: &AgentSession) -> Vec<Entry> {
    branch_in(session.store())
}

pub(crate) fn branch_in(store: Option<yi_runtime::session_store::SharedSession>) -> Vec<Entry> {
    let Some(store) = store else {
        return Vec::new();
    };
    lock_session(&store)
        .find_entries_on_branch(
            "main",
            &EntryQuery {
                order: EntryOrder::OldestFirst,
                ..EntryQuery::default()
            },
            &BranchBounds::default(),
        )
        .unwrap_or_default()
}

fn entries_of(session: &AgentSession) -> (Vec<Entry>, Option<String>) {
    let Some(store) = session.store() else {
        return (Vec::new(), None);
    };
    let locked = lock_session(&store);
    let entries = locked
        .find_entries(&EntryQuery {
            order: EntryOrder::OldestFirst,
            ..EntryQuery::default()
        })
        .unwrap_or_default();
    let leaf = locked.leaf_id("main").ok().flatten();
    (entries, leaf)
}

fn sessions_listing(session_dir: &str, cwd: &str) -> String {
    let mut repo = JsonlRepo::new(std::path::PathBuf::from(session_dir), cwd.to_owned());
    match repo.list() {
        Err(error) => format!("/sessions: {error}"),
        Ok(listed) => yi_runtime::slash::sessions_listing(&listed),
    }
}

impl SessionPort for Arc<AgentSession> {
    fn history(&mut self) -> Answer {
        Answer::now(Reply::History(branch_of(self)))
    }

    fn ledger(&self) -> Option<yi_types::wire::SessionStats> {
        self.store().map(|store| lock_session(&store).stats())
    }

    fn entries(&mut self) -> Answer {
        let (entries, leaf) = entries_of(self);
        Answer::now(Reply::Entries { entries, leaf })
    }

    fn rewind(&mut self, entry_id: &str) -> Answer {
        Answer::now(match yi_runtime::rewind_to(self, entry_id) {
            Ok(rewound) => Reply::Rewound {
                entries: branch_of(self),
                unsent: rewound.unsent,
                abandoned: rewound.abandoned,
            },
            Err(error) => Reply::Notice(format!("rewind failed: {error}")),
        })
    }

    fn new_session(&mut self, session_dir: &str, cwd: &str) -> Answer {
        let mut repo = JsonlRepo::new(std::path::PathBuf::from(session_dir), cwd.to_owned());
        let store = match repo.create(CreateOptions::default()) {
            Ok(store) => store,
            Err(error) => return Answer::now(Reply::Notice(format!("/new failed: {error}"))),
        };
        let name = lock_session(&store).metadata().id.clone();
        self.reset();
        Answer::now(match self.attach_store(store) {
            Ok(_) => Reply::Fresh { name },
            Err(error) => Reply::Notice(format!("/new failed: {error}")),
        })
    }

    fn open_session(
        &mut self,
        session_dir: &str,
        cwd: &str,
        id: &str,
        prompt: Option<String>,
    ) -> Answer {
        let mut repo = JsonlRepo::new(std::path::PathBuf::from(session_dir), cwd.to_owned());
        let store = match repo.open(id) {
            Ok(store) => store,
            Err(error) => return Answer::now(Reply::Notice(format!("open session: {error}"))),
        };
        let entries = lock_session(&store).entries().cloned().collect::<Vec<_>>();
        self.reset();
        if let Err(error) = self.attach_store(store) {
            return Answer::now(Reply::Notice(format!("open session: {error}")));
        }
        if let Some(prompt) = prompt
            && let Err(error) = self.prompt(&prompt)
        {
            return Answer::now(Reply::Notice(format!("open session: {error}")));
        }
        Answer::now(Reply::History(entries))
    }

    fn undo(&mut self, cwd: &str) -> Answer {
        Answer::now(Reply::Notice(yi_runtime::slash::undo(
            self,
            std::path::Path::new(cwd),
        )))
    }

    fn slash(&mut self, line: &str, session_dir: &str, cwd: &str) -> Answer {
        let (command, args) = yi_runtime::slash::split(line);
        let text = match command {
            "sessions" if args.is_empty() || args == "list" => sessions_listing(session_dir, cwd),
            "sessions" => "/sessions — listing only; show and rm stay on `yi sessions`".to_owned(),
            other => yi_runtime::slash::run(self, other, args)
                .unwrap_or_else(|| format!("unknown command: /{other}")),
        };
        Answer::now(Reply::Notice(text))
    }

    fn select(&mut self, model: Model, effort: Effort) -> Answer {
        self.set_model(model);
        let effort = self.set_effort(effort);
        Answer::now(Reply::Selected {
            model: self.model(),
            effort,
        })
    }

    fn plan(&mut self) -> Answer {
        let Some(service) = self.plan_service() else {
            return Answer::now(Reply::Notice(
                "/plantree: no plan service is attached to this session".to_owned(),
            ));
        };
        Answer::now(match service.read_plan() {
            Err(error) => Reply::Notice(format!("/plantree: {error}")),
            Ok(plan) => {
                let subplans = yi_runtime::plan::subplans_of(&plan, service.plans_dir());
                Reply::Plan { plan, subplans }
            }
        })
    }

    fn plan_progress(&self) -> Option<crate::hud::PlanProgress> {
        let plan = self.plan_service()?.read_plan().ok()?;
        let progress = yi_types::plan::doc::progress(&plan.todos);
        Some(crate::hud::PlanProgress {
            done: progress.done,
            total: progress.total,
            running: progress.running.map(|label| label.to_string()),
        })
    }

    fn todo_list(&self) -> Option<yi_types::todo::TodoList> {
        AgentSession::todos(self.as_ref()).map(|store| store.list())
    }

    fn claims(&self, list_changed: bool) -> Option<Vec<yi_types::todo::Claim>> {
        list_changed.then(|| yi_runtime::todo::claims::session_claims(self))
    }

    fn memory(&self) -> Option<Arc<yi_runtime::memory::Activity>> {
        AgentSession::memory(self.as_ref())
    }

    fn goal(&self) -> Option<GoalView> {
        let store = self.store()?;
        let goal = lock_session(&store).goal()?;
        Some(GoalView {
            objective: goal.objective,
            status: goal.status.as_str().to_owned(),
            tokens_used: goal.tokens_used,
            token_budget: goal.token_budget,
        })
    }
}

/// Invariant: only what the human typed draws as theirs; the host's words draw as a notice.
pub(crate) fn user_cell(
    history: &crate::history::History,
    text: String,
    typed: bool,
    attribution: &Attribution,
) -> Cell {
    let job = *attribution == Attribution::Host(HostSource::Job);
    if let Some(card) = crate::waitcard::arrival(history, &text).filter(|_| job && !typed) {
        return card;
    }
    let source = match attribution {
        _ if typed => return Cell::User { text },
        Attribution::Host(HostSource::Mail) => "mail",
        Attribution::Host(HostSource::Deadline) => "deadline",
        _ => return Cell::Notice { text },
    };
    let source = source.to_owned();
    Cell::Advisory { source, text }
}

impl App {
    pub fn said(&self, index: usize) -> Option<(crate::transcript::Said, &str)> {
        self.history.said(index)
    }

    /// The entry that drew transcript cell `index`, from `drawn` in drawing order: the n-th entry
    /// saying what the n-th identical cell says, so a repeated "yes" still finds its own turn.
    pub fn locate<'e>(&self, index: usize, drawn: &[&'e Entry]) -> Option<&'e Entry> {
        let (said, source) = self.said(index)?;
        let nth = (0..index)
            .filter(|earlier| self.said(*earlier) == Some((said, source)))
            .count();
        drawn
            .iter()
            .copied()
            .filter(|entry| {
                crate::transcript::said_in(entry)
                    .iter()
                    .any(|(kind, text)| *kind == said && text == source)
            })
            .nth(nth)
    }

    /// Every typed prompt of the branch, oldest first, so up arrow reaches past this process.
    pub fn seed_history(&mut self, entries: &[Entry]) {
        for entry in entries {
            let Entry::Message {
                message:
                    AgentMessage::User {
                        content,
                        attribution,
                        ..
                    },
                timestamp,
                ..
            } = entry
            else {
                continue;
            };
            if attribution.reads_as_typed(*timestamp) {
                self.composer.seed_history(&user_text(content));
            }
        }
    }

    pub fn replay_entries(&mut self, entries: &[Entry]) {
        let _span = yi_types::trace::span("tui.replay_entries").arg("entries", entries.len());
        let mut calls: HashMap<&str, Value> = HashMap::new();
        let last_user = entries.iter().rposition(|entry| {
            matches!(
                entry,
                Entry::Message {
                    message: AgentMessage::User { .. },
                    ..
                }
            )
        });
        self.resume_quiet = self.resume_tail && last_user.is_some();
        for (index, entry) in entries.iter().enumerate() {
            if Some(index) == last_user {
                self.resume_quiet = false;
            }
            if let Entry::Custom {
                custom_type,
                data: Some(data),
                ..
            } = entry
            {
                self.replay_custom(custom_type, data);
                continue;
            }
            let Entry::Message {
                message,
                timestamp,
                terminate,
                ..
            } = entry
            else {
                continue;
            };
            let typed = matches!(message, AgentMessage::User { attribution, .. } if attribution.reads_as_typed(*timestamp));
            self.saved_at(Some(*timestamp), typed);
            match message {
                AgentMessage::User {
                    content,
                    attribution,
                    ..
                } => {
                    if typed {
                        self.open_user_turn();
                    } else if matches!(attribution, Attribution::Host(HostSource::Job)) {
                        self.answer.reconcile();
                        continue;
                    } else {
                        self.answer.seal();
                    }
                    let cell = user_cell(&self.history, user_text(content), typed, attribution);
                    self.commit_cell(&cell);
                }
                AgentMessage::Custom {
                    custom_type,
                    content,
                    display,
                    details,
                    ..
                } => crate::app::projection::custom_message(
                    self,
                    custom_type,
                    content,
                    *display,
                    details.as_ref(),
                ),
                AgentMessage::Assistant {
                    content,
                    usage,
                    response_id,
                    ..
                } => {
                    // Saved, an appended answer is the reply no provider sent: no id, no usage.
                    let appended = usage.unknown && response_id.is_none();
                    let repeated = self.answer.open_message(appended);
                    self.take_back(&repeated);
                    for block in content {
                        match block {
                            Content::Thinking {
                                thinking, redacted, ..
                            } if *redacted != Some(true) && !thinking.trim().is_empty() => {
                                self.hold_thought(thinking.clone(), None);
                            }
                            Content::ToolCall { id, arguments, .. } => {
                                calls.insert(id, Value::Object(arguments.clone()));
                            }
                            _ => {}
                        }
                    }
                    let text = crate::transcript::prose_of(content);
                    if !text.is_empty() {
                        self.open_answer(content);
                        let before = self.history.len();
                        self.commit_cell(&Cell::Assistant { markdown: text });
                        self.answer.wrote(before, self.history.len());
                    }
                    self.answer.close_message(message);
                }
                AgentMessage::ToolResult {
                    tool_name,
                    is_error,
                    ..
                } if tool_name == crate::transcript::ANSWER_TOOL => self.answer.refused(*is_error),
                AgentMessage::ToolResult {
                    tool_call_id,
                    tool_name,
                    content,
                    is_error,
                    details,
                    ..
                } => {
                    let args = calls.get(tool_call_id.as_str()).unwrap_or(&Value::Null);
                    let mut called = crate::waitcard::called(&self.history, tool_name, args);
                    // A worker's folder, and a console chat's checkout, are not known at replay.
                    if self.focused.is_none() && !self.pane {
                        crate::links::name_targets(&mut called, tool_name, args, self.cwd());
                    }
                    let cell = ToolCell {
                        name: tool_name.clone(),
                        call_id: tool_call_id.clone(),
                        status: ToolStatus::Running,
                        summary: card_head(tool_name, args),
                        digest: None,
                        preview: Vec::new(),
                        elapsed_ms: 0,
                        calls: 1,
                        details: called,
                        pictures: Vec::new(),
                    };
                    let details = details.clone().unwrap_or(Value::Null);
                    let terminate = *terminate == Some(true);
                    self.settle_tool(cell, content, *is_error, details, terminate);
                }
                _ => {}
            }
        }
        self.resume_quiet = false;
        self.saved_at(None, false);
    }

    /// The one writer for whatever a port answers, now or later.
    pub fn apply(&mut self, reply: Reply) {
        match reply {
            Reply::History(entries) => {
                self.seed_context(&entries);
                self.seed_history(&entries);
                self.replay_entries(&entries);
            }
            Reply::Entries { entries, leaf } => {
                if entries.is_empty() {
                    self.notice("no session store attached — tree unavailable");
                } else {
                    self.tree = Some(TreeView::new(
                        &entries,
                        leaf.as_deref(),
                        TreeFilter::Default,
                    ));
                }
            }
            Reply::Rewound {
                entries,
                unsent,
                abandoned,
            } => {
                self.pending_summary = abandoned;
                self.pending_clear = true;
                self.reset_transcript();
                self.context_used = 0;
                self.seed_context(&entries);
                self.seed_history(&entries);
                self.replay_entries(&entries);
                if let Some(text) = unsent
                    && self.composer.is_empty()
                {
                    self.composer.set_text(&text);
                }
                if !self.pane && self.pending_summary.is_some() {
                    self.notice(
                        "conversation rewound; files stay as the abandoned branch left them; /undo restores the last turn's edits",
                    );
                }
            }
            Reply::Fresh { name } => {
                self.options.session_name = name;
                self.spent = crate::status::Money::default();
                self.session_tokens = crate::status::TokenTally::default();
                self.requests = 0;
                self.context_used = 0;
                self.pending_clear = true;
                self.reset_transcript();
            }
            Reply::Selected { model, effort } => {
                let label = format!("{}/{}", model.provider, model.id);
                if model.context_window > 0 {
                    self.set_context_window(model.context_window);
                }
                self.selection.model = model;
                self.selection.effort = effort;
                self.notice(if effort == Effort::Off {
                    format!("model {label}")
                } else {
                    format!("model {label} · reasoning {effort}")
                });
            }
            Reply::Plan { plan, subplans } => {
                self.plan_tree = Some(PlanTreeView::new(&plan, &subplans));
            }
            Reply::ChildHistory { child_id, entries } => {
                if self.focused.as_deref() == Some(child_id.as_str()) {
                    self.replay_entries(&entries);
                }
            }
            Reply::Notice(text) => self.notice(text),
            Reply::Advisory(source, text) => self.advisory(source, text),
            Reply::Hosts { note, state } => {
                self.commit_cell(&Cell::Hosts { state, note });
                self.scheduler.request();
            }
            Reply::Untaken(text) => {
                if self.composer.text() == text {
                    self.composer.set_text("");
                }
                self.notice("that message could not be taken back, so it stays as sent".to_owned());
            }
            Reply::SecretOutcome { ok, text } => self.secret_outcome(ok, &text),
            Reply::Rewriter(start) => self.composer.rewrite.learn(start),
            Reply::Rewritten { ask, outcome } => {
                let held = self.composer.text();
                match self.composer.rewrite.answer(ask, outcome, &held) {
                    Some(Ok(rewrite)) => self.composer.set_text(&rewrite),
                    Some(Err(reason)) => self.notice(format!(
                        "no rewrite: {reason} · enter sends your draft as typed"
                    )),
                    None => {}
                }
            }
            Reply::Recap { ask, result } => self.recapped(ask, result),
            Reply::Suggester => self.composer.suggest.enable(),
            Reply::Suggested { ask, outcome } => self.suggested(ask, outcome),
            Reply::Resume(lead, then, kept) => {
                let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
                let default = home.map(|home| home.join(".yi/sessions"));
                let dir = &self.options.session_dir;
                let given = default.is_none_or(|default| default.as_os_str() != dir.as_str());
                let dir = if given {
                    format!(" --session-dir {dir}")
                } else {
                    String::new()
                };
                let name = &self.options.session_name;
                let kept = kept.map(|why| format!("; {why}")).unwrap_or_default();
                self.notice(format!(
                    "{lead}; quit and run `yi tui --session {name}{dir}` {then}{kept}"
                ));
            }
        }
        self.scheduler.request();
    }

    pub fn load_history(&mut self, port: &mut dyn SessionPort) {
        if let Answer::Now(reply) = port.history() {
            self.apply(*reply);
        }
        if let Some(stats) = port.ledger() {
            self.seed_ledger(&stats);
        }
    }

    /// Invariant: the ledger's fold replaces the row's totals, so a second replay never adds.
    pub fn seed_ledger(&mut self, stats: &yi_types::wire::SessionStats) {
        self.spent = crate::status::Money::of_ledger(stats);
        self.session_tokens = crate::status::TokenTally::of_ledger(stats);
        self.scheduler.request();
    }

    /// Every pending flag a key raised, settled against the port in one place.
    pub fn settle(&mut self, port: &mut dyn SessionPort) {
        let (session_dir, cwd) = (self.options.session_dir.clone(), self.options.cwd.clone());
        let mut answers = Vec::new();
        if std::mem::take(&mut self.pending_open_tree) {
            answers.push(port.entries());
        }
        if std::mem::take(&mut self.pending_open_plan_tree) {
            answers.push(port.plan());
        }
        if let Some(entry_id) = self.pending_rewind.take() {
            answers.push(port.rewind(&entry_id));
        }
        if std::mem::take(&mut self.pending_new) {
            if self.running {
                self.notice("/new: the current turn is still running (Esc Esc to stop it)");
            } else {
                answers.push(port.new_session(&session_dir, &cwd));
            }
        }
        if std::mem::take(&mut self.pending_undo) {
            if self.running {
                self.notice("/undo: the current turn is still running (Esc Esc to stop it)");
            } else {
                answers.push(port.undo(&cwd));
            }
        }
        if let Some((model, effort)) = self.selection.pending.take() {
            answers.push(port.select(model, effort));
        }
        if let Some(action) = self.pending_open_session.take() {
            let cwd = action.cwd.clone().unwrap_or_else(|| cwd.clone());
            answers.push(port.open_session(&session_dir, &cwd, &action.id, action.prompt));
        }
        if let Some(line) = self.pending_command.take() {
            answers.push(port.slash(&line, &session_dir, &cwd));
        }
        for answer in answers {
            if let Answer::Now(reply) = answer {
                self.apply(*reply);
            }
        }
    }
}

/// One turn of the loop every host shares: drain what arrived, then settle what a key asked.
pub fn tick(
    app: &mut App,
    port: &mut dyn SessionPort,
    events: &std::sync::mpsc::Receiver<crate::app::UiEvent>,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<crate::app::Command>,
) {
    app.poll_assist();
    app.poll_manage();
    app.poll_suggest(cmd_tx);
    app.poll_recap(cmd_tx);
    app.poll_quota();
    app.poll_model_picker();
    app.sweep_finished(app.clock.now());
    app.pacing.receive(events);
    while let Some(ui_event) = app.pacing.held.pop_front() {
        // The end waits behind the reveal, and everything after it waits too, so a tool row
        // never commits above prose the reader has not seen yet.
        if app.reveal_behind()
            && matches!(
                ui_event,
                crate::app::UiEvent::Agent(yi_types::event::AgentEvent::MessageEnd { .. })
            )
        {
            app.pacing.drain();
            app.pacing.held.push_front(ui_event);
            break;
        }
        match ui_event {
            crate::app::UiEvent::Agent(event) => app.reduce_agent(event),
            crate::app::UiEvent::Child { child_id, event } => app.reduce_child(&child_id, event),
            crate::app::UiEvent::Children(children) => app.sync_children(&children),
            crate::app::UiEvent::ChildUpdates(updates) => {
                for update in &updates {
                    app.adopt(update, None, None);
                }
            }
            crate::app::UiEvent::Ask(ask) => app.open_approval(ask),
            crate::app::UiEvent::Reply(reply) => app.apply(reply),
        }
    }
    for text in port
        .memory()
        .map(|feed| feed.take_lines())
        .unwrap_or_default()
    {
        app.commit_cell(&Cell::Footer { text });
    }
    app.step_reveal(app.clock.now());
    app.settle(port);
    if let Some(stub) = app.pending_summary.take() {
        let _ = cmd_tx.send(crate::app::Command::SummarizeBranch(stub));
    }
    if let Some(line) = app.pending_slash.take() {
        let _ = cmd_tx.send(crate::app::Command::Slash(line));
    }
    if let Some(child_id) = app.pending_stop.take() {
        let _ = cmd_tx.send(crate::app::Command::StopChild(child_id));
    }
    if let Some(child_id) = app.pending_focus.take() {
        let _ = cmd_tx.send(crate::app::Command::ChildHistory(child_id));
    }
}

impl App {
    pub fn set_model_selector(
        &mut self,
        model: yi_types::model::Model,
        effort: yi_types::model::Effort,
    ) {
        self.selection.model = model;
        self.selection.effort = effort;
        self.scheduler.request();
    }

    pub fn set_draft_if_empty(&mut self, text: &str) -> bool {
        let empty = self.composer.is_empty();
        if empty {
            self.composer.set_text(text);
            self.scheduler.request();
        }
        empty
    }

    pub fn set_pane(&mut self) {
        self.pane = true;
    }

    pub fn take_pending_editor(&mut self) -> bool {
        std::mem::take(&mut self.pending_editor)
    }

    pub fn orb_animating(&self) -> bool {
        self.kitty && self.orb_placement.is_some() && !self.orb.at_rest(self.orb_state())
    }
}

impl crate::app::App {
    pub fn set_workdir(&mut self, cwd: String, lane: Option<String>) {
        if self.options.cwd == cwd && self.options.lane == lane {
            return;
        }
        self.branch = git_branch(&cwd);
        self.dirty.refresh(lane.is_some(), &cwd);
        self.options.cwd = cwd;
        self.options.lane = lane;
        self.scheduler.request();
    }
}
