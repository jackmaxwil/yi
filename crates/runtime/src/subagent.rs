use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::args::Args;
use serde_json::{Map, Value, json};
use yi_types::event::AgentEvent;
use yi_types::message::{AgentMessage, Usage};
use yi_types::model::{Effort, Model};
pub use yi_types::subagent::{ChildActivity, ChildExit, ChildId, ChildStatus, ChildUpdate};

use crate::lease::off_executor;
use crate::mail::Draft;
use crate::mailbox::{ParentLink, timeout_of};
use crate::schedule::GateFn;
use crate::session::AgentSession;

pub(crate) use self::reader::Given;
use self::report::{child_entry, note};

mod build;
mod ending;
mod invoke;
mod memo;
pub(crate) mod tree;
pub use build::{Fork, Isolation};
use build::{parse_fork, parse_isolation};
pub mod models;
pub mod reader;
mod record;
mod remote;
mod reopen;
pub(crate) mod report;
mod retire;
mod runs;
pub(crate) mod service;
pub(crate) mod split;
pub(crate) mod trail;
pub(crate) use record::{AMBIGUOUS, Billing, INTERRUPTED, Step, preview};
pub use record::{ChildFeed, PARENT_CLOSED, PARENT_NAME};
pub use retire::Harvest;
pub(crate) use runs::schema_answer;
pub(crate) use service::Standing;

// A completed child holds its slot until closed: the parent reaps with rlm.delete_subagent.
// Admission is by host load, memory and disk; family ceilings are optional, 0 meaning none.

pub(crate) struct ChildRecord {
    /// A supervisor child's own host: its rows hold its run open.
    pub(crate) family: Option<std::sync::Weak<SubagentHost>>,
    pub(crate) session_name: String,
    session_dir: PathBuf,
    pub(crate) contract: yi_types::subagent::ChildContract,
    pub(crate) trail: Option<PathBuf>,
    spawned_by: Option<String>,
    pub(crate) worktree: Option<crate::lane::fork::ChildTree>,
    /// The container this child's bash runs in; it goes when the record does (D286).
    pub(crate) container: Option<crate::node::Container>,
    /// How the worktree goes at reap, once the engine has journaled it (plan section 6.6).
    pub(crate) disposition: Option<yi_types::plan::op::Choice>,
    /// Dispatched by the plan engine: its worktree goes through `submit` or a journaled
    /// disposition, never the kernel's merge or discard.
    pub(crate) managed: bool,
    /// A reader or a service stands outside the worker cap.
    pub(crate) standing: Standing,
    /// `None` while the run is live; every status, state and notice is read from it.
    pub(crate) exit: Option<ChildExit>,
    pub(crate) phase: crate::family::Phase,
    pub(crate) lease: yi_types::lease::Lease,
    pub(crate) parent_close: yi_types::lease::ParentClose,
    pub(crate) deadline_hit: bool,
    pub(crate) remote: bool,
    pub(crate) activity: ChildActivity,
    /// Where this incarnation's own turns start in the kept transcript: 0 for every child but
    /// a respawned service, whose predecessor's turns were billed to the lease that ended.
    pub(crate) billed_from: usize,
    tool_use_count: u64,
    pub(crate) spent: record::Billing,
    cost: f64,
    answer_preview: Option<String>,
    pub(crate) rows: record::ChildRows,
    pub(crate) error: Option<String>,
    /// L3: set makes this a protocol child — its answer must decode as a
    /// [`yi_types::subagent::ChildResult`] and this check must be green.
    pub(crate) check: Option<String>,
    pub(crate) replied: bool,
    pub(crate) changed_at_epoch: u64,
    pub(crate) cause: crate::family::Cause,
    pub(crate) seen: u64,
    /// Invariant: one reader concludes a run, [`SubagentHost::run_child`] or a resume reader.
    pub(crate) concluding: bool,
    pub(crate) concluded_runs: u64,
    /// The tool calls it had made when a run last went on by itself: none since, and it ends.
    carried_on_at: u64,
    pub(crate) session: Arc<AgentSession>,
}

/// One lock for the records and the epoch they move under, so the two are never seen apart.
#[derive(Default)]
pub(crate) struct Children {
    records: HashMap<String, ChildRecord>,
    pub(crate) epoch: u64,
    /// Children being built outside the lock; each holds a slot, its name and its tokens.
    building: Vec<(String, u64, bool)>,
    /// Removed names at their reap's epoch: a cursor from before the reap reads them as moved.
    removed: std::collections::VecDeque<(String, u64)>,
    forgotten: u64,
    /// Wakes a family wait on every epoch move and every published update.
    pub(crate) stirred: Arc<tokio::sync::Notify>,
}

const REMOVED_KEPT: usize = 64;

impl Children {
    pub(crate) fn touch(&mut self, key: &str, cause: crate::family::Cause) -> u64 {
        self.epoch = self.epoch.saturating_add(1);
        self.stirred.notify_waiters();
        let epoch = self.epoch;
        if let Some(record) = self.records.get_mut(key) {
            record.changed_at_epoch = epoch;
            record.cause = cause;
        }
        epoch
    }

    pub(crate) fn take(&mut self, key: &str) -> Option<ChildRecord> {
        let record = self.records.remove(key)?;
        let moved = self.touch(key, crate::family::Cause::Reaped);
        if self.removed.len() >= REMOVED_KEPT
            && let Some((_, lost)) = self.removed.pop_front()
        {
            self.forgotten = self.forgotten.max(lost);
        }
        self.removed.push_back((record.session_name.clone(), moved));
        Some(record)
    }

    pub(crate) fn removed_since(&self, since: u64) -> (Vec<String>, bool) {
        let names = self.removed.iter().filter(|(_, moved)| *moved > since);
        let names = names.map(|(name, _)| name.clone()).collect();
        (names, since >= self.forgotten)
    }
}

impl std::ops::Deref for Children {
    type Target = HashMap<String, ChildRecord>;

    fn deref(&self) -> &Self::Target {
        &self.records
    }
}

impl std::ops::DerefMut for Children {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.records
    }
}

/// The feed is event-stream and store access; control goes through the host.
#[derive(Clone)]
pub struct ChildView {
    pub update: ChildUpdate,
    pub session: ChildFeed,
    /// The tool call id of the kernel cell running when the host admitted the child, if any.
    pub spawned_by: Option<String>,
}

pub struct ChildBuild<'a> {
    pub model: Model,
    pub thinking: Option<Effort>,
    pub session_dir: &'a Path,
    /// `Some` only for a worktree child (§11); otherwise the parent's own cwd.
    pub cwd: Option<&'a Path>,
    pub link: ParentLink,
    pub wall: crate::wall::Wall,
    /// The child's lease: its own clock and the tokens its own children may draw on.
    pub deadline: Option<std::time::Duration>,
    pub tokens: Option<u64>,
    pub reader: Option<reader::Reader>,
    /// Filled by a factory that gives the child a host of its own: a supervisor's rows hold
    /// its run open through it.
    pub family: &'a std::sync::OnceLock<std::sync::Weak<SubagentHost>>,
}

pub type ChildFactory = dyn Fn(ChildBuild<'_>) -> Result<AgentSession, String> + Send + Sync;
pub type NoticeFn = dyn Fn(&str, Option<crate::session::StillNews>) + Send + Sync;
pub type AttributeFn = dyn Fn(&Usage) + Send + Sync;
pub type FinishFn = dyn Fn(String, ChildExit, Option<String>) -> bool + Send + Sync;
pub type AdmissionFn =
    dyn Fn(&Path, usize) -> Result<Option<String>, crate::admission::Refusal> + Send + Sync;

pub struct SubagentHostOptions {
    pub depth: u8,
    pub max_depth: u8,
    pub max_children: usize,
    pub parent_session_dir: PathBuf,
    pub defaults: Arc<dyn Fn() -> (Model, Effort) + Send + Sync>,
    pub factory: Arc<ChildFactory>,
    pub provider: Arc<crate::provider::ProviderStream>,
    /// A host status notice, delivered as a user-role message.
    pub notice: Arc<NoticeFn>,
    /// The parent's bus: a child's status updates ride it, never the child's own.
    pub events: tokio::sync::broadcast::Sender<AgentEvent>,
    /// The parent's live history, read at spawn for a fork seed (§11).
    pub parent_messages: Arc<dyn Fn() -> Vec<AgentMessage> + Send + Sync>,
    /// Repository an isolated child branches its worktree from, and the directory a
    /// non-isolated child simply runs in — the wall is rooted here either way (§11).
    pub cwd: PathBuf,
    /// Where the lane pool lives (`~/.yi/lanes`), and how many slots it has.
    pub home: PathBuf,
    pub lane_slots: u8,
    /// A child's report (§12), injected into the parent's own transcript; `true` wakes it.
    pub report: Arc<dyn Fn(AgentMessage, bool) + Send + Sync>,
    /// Folds a child's billable usage onto the parent's last assistant message.
    pub attribute: Arc<AttributeFn>,
    /// The plan a discovery's named ancestor task is resolved against.
    pub store: crate::goal::StoreHandle,
    pub plans_dir: PathBuf,
    /// The sessions the family holds live right now, shared by every host in it (D165).
    pub family_live: Arc<crate::fetch::KernelServiceMap>,
    /// The name this session's own kernel is filed under, so a count of its children skips it.
    pub own_name: String,
}

pub struct SubagentHost {
    pub(crate) options: SubagentHostOptions,
    /// The split of the lane pool this host's workers draw on, shared with the plan engine's
    /// verification reserve so both shares are counted over one pool (section 7.6).
    pub(crate) capacity: Arc<crate::plan::capacity::Capacity>,
    /// The run's end (D177): every settle, merge and discard of a lane is bounded by it.
    pub(crate) deadline: Mutex<Option<crate::session::deadline::RunEnds>>,
    pub(crate) children: Mutex<Children>,
    /// Invariant: a reap pin names `history://<child>`, and a child's file lives
    /// under a `sub-*` directory no session repo scans, so it is kept by name here.
    pub(crate) reaped: trail::Kept,
    pub(crate) mail: Mutex<crate::mail::Desk>,
    reviving: Mutex<()>,
    /// Lock order: `mail`, then `children`, then `grant`, then a session store.
    pub(crate) grant: Mutex<crate::lease::Grant>,
    pub(crate) finished: Mutex<Option<Arc<FinishFn>>>,
    /// Endings one caller waits on by name: each is told there, and nowhere else.
    claims: Mutex<HashMap<String, Arc<FinishFn>>>,
    pub(crate) settling: std::sync::atomic::AtomicUsize,
    pub(crate) harvests: Mutex<std::collections::HashSet<String>>,
    pub(crate) waits: std::sync::atomic::AtomicU64,
    pub(crate) told: Mutex<Option<(String, u64)>>,
    pub(crate) stuck: Mutex<(crate::family::StuckLatch, Option<std::time::Instant>)>,
    /// The board a long reply is kept on: the wiring's, set once after construction (D242).
    pub(crate) family: std::sync::OnceLock<PathBuf>,
    pub(crate) resolver: std::sync::OnceLock<Arc<crate::fetch::Resolver>>,
    pub(crate) mailboxes: std::sync::OnceLock<PathBuf>,
    pub(crate) partitions: Mutex<HashMap<String, std::time::Instant>>,
    pub(crate) leads: Mutex<HashMap<String, tokio::sync::watch::Receiver<bool>>>,
    pub(crate) brief_reports: (report::Looked, Mutex<report::Held>),
    /// Invariant: a `check` runs `sh -c` on the host at `rlm.result`, so the host gate judges it
    /// at spawn, then again as the same attempt before it runs, since a rule can arrive between.
    pub(crate) check_gate: std::sync::OnceLock<(Arc<GateFn>, Arc<GateFn>)>,
    kernel: std::sync::OnceLock<std::sync::Weak<crate::kernel::KernelService>>,
    /// Invariant: unset, a spawn is admitted by [`crate::admission::check`], which reads the machine.
    admission: std::sync::OnceLock<Arc<AdmissionFn>>,
    checker: std::sync::OnceLock<crate::goal::Checker>,
}

pub(crate) fn random_suffix() -> Result<String, String> {
    yi_kernel::connection::random_hex(std::path::Path::new("/dev/urandom"), 4)
}

fn optional_string(kwargs: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match kwargs.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.to_owned()))
            }
        }
        Some(other) => Err(format!("{key} must be a string, got {other}")),
    }
}

/// Invariant: a chase turn answers the request, never the brief, so its text is no answer.
pub(crate) fn answer_text(messages: &[AgentMessage]) -> Option<String> {
    let mut answer = None;
    for message in messages.iter().rev() {
        match message {
            AgentMessage::Assistant { .. } if answer.is_none() => {
                answer = last_assistant_text(std::slice::from_ref(message));
            }
            AgentMessage::User { .. } if crate::mail::is_chase(message) => answer = None,
            AgentMessage::User { .. } | AgentMessage::Custom { .. } if answer.is_some() => break,
            _ => {}
        }
    }
    answer
}

pub(crate) fn last_assistant_text(messages: &[AgentMessage]) -> Option<String> {
    messages.iter().rev().find_map(|message| match message {
        AgentMessage::Assistant { content, .. } => {
            let text = yi_types::message::join_text(content, "\n");
            if text.is_empty() { None } else { Some(text) }
        }
        _ => None,
    })
}

impl SubagentHost {
    pub fn new(options: SubagentHostOptions) -> Self {
        Self {
            capacity: crate::plan::capacity::Capacity::for_slots(options.lane_slots),
            options,
            deadline: Mutex::new(None),
            children: Mutex::new(Children::default()),
            reaped: trail::Kept::default(),
            mail: Mutex::default(),
            reviving: Mutex::default(),
            grant: Mutex::default(),
            finished: Mutex::new(None),
            claims: Mutex::default(),
            settling: std::sync::atomic::AtomicUsize::new(0),
            harvests: Mutex::default(),
            waits: std::sync::atomic::AtomicU64::new(0),
            told: Mutex::new(None),
            stuck: Mutex::default(),
            family: std::sync::OnceLock::new(),
            resolver: std::sync::OnceLock::new(),
            mailboxes: std::sync::OnceLock::new(),
            partitions: Mutex::default(),
            brief_reports: (Mutex::default(), Mutex::default()),
            leads: Mutex::default(),
            check_gate: std::sync::OnceLock::new(),
            checker: std::sync::OnceLock::new(),
            kernel: std::sync::OnceLock::new(),
            admission: std::sync::OnceLock::new(),
        }
    }

    /// Gives the host its gate, once. Incident: a test root read the machine it ran on, and a load
    /// average of 120 on 16 processors refused four commits whose diffs it said nothing about.
    pub fn admit_with(&self, admission: Arc<AdmissionFn>) {
        self.admission.get_or_init(|| admission);
    }

    /// The lane split, shared with the plan engine so verification and workers count one pool.
    pub fn set_resolver(&self, resolver: Arc<crate::fetch::Resolver>) {
        let _first_wins = self.resolver.set(resolver);
    }

    pub fn resolver(&self) -> Option<Arc<crate::fetch::Resolver>> {
        self.resolver.get().cloned()
    }

    pub fn capacity(&self) -> Arc<crate::plan::capacity::Capacity> {
        Arc::clone(&self.capacity)
    }

    pub(crate) fn checker(&self) -> crate::goal::Checker {
        self.checker.get().cloned().unwrap_or_default()
    }

    /// Incident: a wait on an empty family exempted a repeated failing call from the breaker.
    pub(crate) fn waited_on(&self, live: bool) {
        if live || self.busy() {
            self.waits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    pub fn children_view(&self) -> Vec<ChildView> {
        let states = self.states();
        self.children
            .lock()
            .map(|children| {
                let mut view: Vec<ChildView> = children
                    .iter()
                    .map(|(id, record)| ChildView {
                        update: crate::family::flagged(record.update(id), &states),
                        session: ChildFeed::of(Arc::clone(&record.session)),
                        spawned_by: record.spawned_by.clone(),
                    })
                    .collect();
                view.sort_by(|left, right| left.update.id.cmp(&right.update.id));
                view
            })
            .unwrap_or_default()
    }

    pub(crate) fn publish(&self, child_id: &str) {
        let update = self.children.lock().ok().and_then(|children| {
            children.stirred.notify_waiters();
            children.get(child_id).map(|record| record.update(child_id))
        });
        if let Some(update) = update {
            let views = self.member_states(Some(&update.name));
            let update = crate::family::flagged(update, &views);
            let _ = self.options.events.send(AgentEvent::ChildUpdate { update });
        }
    }

    /// Whether the child `id` still runs in `session`; no record says yes, for a deleted child's
    /// last events reach nothing.
    pub(super) fn runs_in(&self, id: &str, session: *const AgentSession) -> bool {
        let Ok(children) = self.children.lock() else {
            return true;
        };
        children.get(id).is_none_or(|record| record.runs(session))
    }

    fn watch(self: &Arc<Self>, child_id: String, session: &Arc<AgentSession>) {
        let host = Arc::clone(self);
        let (mut events, watched) = (session.subscribe(), Arc::downgrade(session));
        tokio::spawn(async move {
            loop {
                // A continued child keeps its id, so a dead session's last events are not its own.
                let own = || host.runs_in(&child_id, watched.as_ptr());
                match events.recv().await {
                    Ok(event) => {
                        if matches!(event, AgentEvent::AgentStart) && own() {
                            host.resume(&child_id);
                        }
                        let moved = host
                            .children
                            .lock()
                            .ok()
                            .and_then(|mut children| {
                                children
                                    .get_mut(&child_id)
                                    .filter(|record| record.runs(watched.as_ptr()))
                                    .map(|record| record.step(Step::Event(&event)))
                            })
                            .unwrap_or(false);
                        if moved {
                            host.publish(&child_id);
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        if own() && host.refold(&child_id) {
                            host.resume(&child_id);
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }

    fn admit(
        self: &Arc<Self>,
        prompt: String,
        kwargs: Map<String, Value>,
        standing: Standing,
        given: Option<Given>,
    ) -> Result<Map<String, Value>, String> {
        build::require_kwargs(&kwargs)?;
        let mut kwargs = kwargs;
        if matches!(standing, Standing::Worker) && !kwargs.contains_key("role") {
            kwargs.insert("role".to_owned(), Value::from("reader"));
        }
        let reader = reader::parse(&kwargs)?;
        let role = reader.as_ref().map(|reader| reader.role);
        let standing = match (role, standing) {
            (Some(reader::Role::Reader), Standing::Worker) => Standing::Reader,
            (_, standing) => standing,
        };
        if role == Some(reader::Role::Reader) {
            reader::walls_writes(&mut kwargs);
        }
        let requested_name = optional_string(&kwargs, "name")?;
        let description = optional_string(&kwargs, "description")?;
        let fork = parse_fork(&kwargs)?;
        let dest = remote::admits(&kwargs, role, fork != Fork::None)?;
        let isolation = build::under_image(parse_isolation(&kwargs)?, self.held_wall().image);
        let check = optional_string(&kwargs, "check")?;
        let context = crate::mailbox::context_block(&kwargs)?;
        let ask = crate::lease::Ask::from_kwargs(&kwargs)?;
        let overrides =
            optional_string(&kwargs, "model")?.or(optional_string(&kwargs, "thinking")?);
        let shape = (fork != Fork::None, isolation != Isolation::None);
        reader::admits(role, shape, self.options.depth, self.options.max_depth)?;
        if fork == Fork::All && overrides.is_some() {
            return Err(
                "fork=all inherits the parent's model and thinking; drop the override".to_owned(),
            );
        }
        let loaded = self.admits_one(check.as_deref())?;
        let picked = given.as_ref().and_then(|given| given.model.clone());
        let mut cast = self.cast(&kwargs, &isolation, picked)?;
        let (mut seed, prompt) = reader::brief(self, &kwargs, prompt, &mut cast)?;
        if let (Some(given), Some(reader)) = (given, cast.3.as_mut()) {
            (seed, reader.voice) = (Some(given.seed), Some(given.voice));
        }
        let model = cast.0.clone();
        let contract = self.contract(&kwargs, &cast);
        let (mut spawn_dir, child_id) = build::create_child_dir(&self.children_dir())?;
        let session_name = requested_name.unwrap_or_else(|| {
            let said = description.as_deref().unwrap_or(&prompt);
            build::default_session_name(said, &child_id)
        });
        let (reserved, lease) = self.reserve(&session_name, &ask, &standing)?;
        let deadline_ms = lease.deadline_ms;
        let placement = remote::place(self, dest, &kwargs, &session_name, &lease, &cast.2)?;
        let remote_child = placement.is_some();
        let stagger = reader::share(self, &kwargs, seed.as_ref(), &mut cast);
        if let Isolation::Container(image) = &isolation {
            crate::node::placeable(&self.options.home, image)?;
        }
        let (worktree, left_out) = match isolation {
            Isolation::None => (None, None),
            Isolation::Worktree | Isolation::Container(_) => {
                let in_image = matches!(isolation, Isolation::Container(_));
                let (tree, rows) = self.fork_child_tree(&child_id, &kwargs, in_image, &mut cast)?;
                (Some(tree), (!rows.is_empty()).then(|| rows.join("\n")))
            }
        };
        let cwd = worktree.as_ref().map(|lane| lane.path());
        let container = self.contain(&isolation, cwd)?;
        cast.2.container = (container.as_ref().map(|up| up.name().to_owned())).or(cast.2.container);
        let (child, family) =
            self.build(cast, &session_name, spawn_dir.path(), cwd, &lease, None)?;
        reader::shape_root(&child, &kwargs);
        let (trail, rows) = self.trail_admission(
            (&session_name, &child_id, &child),
            (&prompt, description.as_deref()),
            (role, &standing),
            &contract,
        );

        let forked = reader::seed_for_fork(&*self.options.parent_messages, fork, &model);
        reader::seed(&child, forked, seed);
        let session = Arc::new(child);
        self.options.family_live.enroll(&session);
        let lead = stagger.and_then(|stagger| stagger.arm(&session));
        if matches!(standing, Standing::Service(_)) {
            service::watch_kernel(&session);
        }
        // Invariant: read before the record is listed, so every abort a client can ask for
        // from here on carries a later epoch and admission cannot clear it.
        let requested = session.abort_epoch();
        let dir = spawn_dir.path().to_path_buf();
        let mut record = ChildRecord::new(
            &session_name,
            dir,
            (contract, lease),
            standing,
            rows,
            &session,
        );
        (record.trail, record.spawned_by) = (trail, self.spawning_cell());
        (record.worktree, record.container, record.family) = (worktree, container, family);
        (record.parent_close, record.check) = (ask.parent_close, check);
        record.remote = remote_child;
        self.enter(&child_id, record)?;
        spawn_dir.keep();
        drop(reserved);
        self.schedule_deadline(deadline_ms);
        self.watch(child_id.clone(), &session);
        let host = Arc::clone(self);
        let task_child_id = child_id.clone();
        let task_name = session_name.clone();
        // Invariant: the spawn reply resolves at admission, and blocking here
        // would abort the turn whose cell awaits it.
        tokio::spawn(async move {
            reader::follow(lead).await;
            host.run_child(
                task_child_id,
                task_name,
                prompt,
                context,
                session,
                (requested, placement),
            )
            .await;
        });
        self.publish(&child_id);
        let mut reply = service::handle(&child_id, &session_name, spawn_dir.path(), &model);
        if let Some(left_out) = left_out {
            (self.options.notice)(&format!("{session_name}: {left_out}"), None);
            note(&mut reply, &left_out, true);
        }
        if let Some(text) = loaded {
            note(&mut reply, &text, false);
        }
        Ok(reply)
    }

    /// Whether the family, this machine and the depth have room for one child more; a note when
    /// the machine is only nearly full.
    fn admits_one(&self, check: Option<&str>) -> Result<Option<String>, String> {
        let family_cap = crate::levers::get().family_cap();
        let live = self.options.family_live.children(&self.options.own_name);
        if let Some(family_cap) = family_cap
            && live >= family_cap.get()
        {
            return Err(format!(
                "the family holds {live} live sessions, at its configured family.cap of {}; reap one with rlm.delete_subagent before spawning",
                family_cap.get()
            ));
        }
        let loaded = match self.admission.get() {
            Some(admit) => admit(&self.options.home, live),
            None => crate::admission::check(&self.options.home, live),
        };
        let loaded = loaded.map_err(|refusal| refusal.to_string())?;
        if self.options.depth >= self.options.max_depth {
            return Err(format!(
                "RLM recursion depth limit reached (RLM_DEPTH={}, RLM_MAX_DEPTH={})",
                self.options.depth, self.options.max_depth
            ));
        }
        let gate = self.check_gate.get().map(|gates| &gates.0);
        if let Some(refused) = check.and_then(|check| gate?(check)) {
            return Err(format!(
                "the check is refused before it runs on the host: {refused}"
            ));
        }
        Ok(loaded)
    }

    fn contain(
        &self,
        isolation: &Isolation,
        tree: Option<&std::path::Path>,
    ) -> Result<Option<crate::node::Container>, String> {
        let (Isolation::Container(image), Some(tree)) = (isolation, tree) else {
            return Ok(None);
        };
        let notice = |text: &str| (self.options.notice)(text, None);
        crate::node::Container::up(image, tree, &notice).map(Some)
    }

    fn enter(&self, child_id: &str, record: ChildRecord) -> Result<(), String> {
        let mut children = (self.children.lock()).map_err(|_| "subagent state poisoned")?;
        let name = record.session_name.clone();
        children.insert(child_id.to_owned(), record);
        // The record now carries the lease: a build still listed would reserve it twice,
        // and a spawn racing this one would be refused tokens nobody holds.
        children.release_build(&name);
        children.touch(child_id, crate::family::Cause::Spawned);
        Ok(())
    }

    /// every child's state as its own records show it (D165).
    pub fn states(&self) -> Vec<crate::family::MemberView> {
        self.member_states(None)
    }

    fn member_states(&self, only: Option<&str>) -> Vec<crate::family::MemberView> {
        let now = yi_session::now_ms();
        let asking = self
            .mail
            .lock()
            .map(|desk| desk.asking())
            .unwrap_or_default();
        self.children
            .lock()
            .map(|children| {
                let mut views: Vec<crate::family::MemberView> = children
                    .values()
                    .filter(|record| only.is_none_or(|name| record.session_name == name))
                    .map(|record| {
                        let recent = record
                            .session
                            .store()
                            .map(|store| crate::family::recent_entries(&store))
                            .unwrap_or_default();
                        let (mut state, mut note, idle_s) = crate::family::state_from_records(
                            (record.exit, record.phase),
                            record.error.as_deref(),
                            &recent,
                            now,
                        );
                        let asks = asking
                            .get(&record.session_name)
                            .filter(|_| record.exit.is_none());
                        if let Some(asks) = asks {
                            (state, note) =
                                (crate::family::MemberState::NeedsYou, Some(asks.clone()));
                        }
                        if let Some(next) = record.next_call() {
                            let said = note.map(|note| format!("{note}; {next}"));
                            note = said.or(Some(next));
                        }
                        crate::family::MemberView {
                            name: record.session_name.clone(),
                            state,
                            note,
                            tools: record.tool_use_count,
                            tokens: record.spent.tokens,
                            cost: record.cost,
                            idle_s,
                            worktree: record
                                .worktree
                                .as_ref()
                                .map(|lane| lane.path().to_string_lossy().into_owned()),
                        }
                    })
                    .collect();
                views.sort_by(|left, right| left.name.cmp(&right.name));
                views
            })
            .unwrap_or_default()
    }

    pub fn status(&self) -> Map<String, Value> {
        self.status_of(None)
    }

    fn status_read(&self, payload: &Map<String, Value>) -> Map<String, Value> {
        let reply = self.status_of(payload.str_of("name"));
        self.shown_by(reply, payload)
    }

    pub(crate) fn shown_by(
        &self,
        reply: Map<String, Value>,
        ask: &Map<String, Value>,
    ) -> Map<String, Value> {
        let quiet = ask.bool_of("quiet") == Some(true);
        let notes = match (reply.get("members"), reply.get("notes")) {
            (Some(Value::Array(members)), _) => {
                members.iter().filter_map(|m| m.get("note")).collect()
            }
            (_, Some(Value::Object(notes))) => notes.values().collect(),
            _ => Vec::new(),
        };
        if !quiet && let Ok(mut desk) = self.mail.lock() {
            desk.show(notes.into_iter().filter_map(Value::as_str));
        }
        reply
    }

    fn status_of(&self, name: Option<&str>) -> Map<String, Value> {
        let name = name.map(|name| self.member_name(name));
        let name = name.as_deref();
        self.saw(name);
        let members: Vec<Value> = self
            .states()
            .into_iter()
            .filter(|view| name.is_none_or(|name| view.name == name))
            .map(|view| {
                let incarnation = self.incarnation_of(&view.name);
                json!({
                    "service": incarnation.is_some(),
                    "incarnation": incarnation,
                    "name": view.name,
                    "state": view.state.as_str(),
                    "note": view.note,
                    "tools": view.tools,
                    "tokens": view.tokens,
                    "cost": view.cost,
                    "idle_s": view.idle_s,
                    "worktree": view.worktree,
                })
            })
            .collect();
        let mut reply = Map::new();
        reply.insert("members".to_owned(), Value::Array(members));
        reply
    }

    pub fn list(&self) -> Map<String, Value> {
        let entries: Vec<Value> = self
            .children
            .lock()
            .map(|children| {
                let mut entries: Vec<(String, Value)> = children
                    .iter()
                    .map(|(id, record)| (id.clone(), child_entry(id, record)))
                    .collect();
                entries.sort_by(|left, right| left.0.cmp(&right.0));
                entries.into_iter().map(|(_, entry)| entry).collect()
            })
            .unwrap_or_default();
        let mut reply = Map::new();
        reply.insert("subagents".to_owned(), Value::Array(entries));
        reply
    }

    pub(crate) fn key_of(
        children: &HashMap<String, ChildRecord>,
        target: &str,
    ) -> Result<String, String> {
        if let Some((id, _)) = children
            .iter()
            .find(|(id, record)| id.as_str() == target || record.session_name == target)
        {
            return Ok(id.clone());
        }
        let suffix = format!("/{target}");
        let mut named: Vec<(&String, &str)> = children
            .iter()
            .filter(|(_, record)| !target.contains('/') && record.session_name.ends_with(&suffix))
            .map(|(id, record)| (id, record.session_name.as_str()))
            .collect();
        named.sort_unstable_by_key(|(_, name)| *name);
        match named.as_slice() {
            [(id, _)] => Ok((*id).clone()),
            [] => {
                let mut known: Vec<&str> =
                    children.values().map(|r| r.session_name.as_str()).collect();
                known.sort_unstable();
                if known.is_empty() {
                    known.push("none");
                }
                let known = known.join(", ");
                Err(format!(
                    "No RLM child matches \"{target}\"; the children are: {known}"
                ))
            }
            many => {
                let names: Vec<&str> = many.iter().map(|(_, name)| *name).collect();
                Err(format!("\"{target}\" {AMBIGUOUS} {}", names.join(", ")))
            }
        }
    }

    pub fn transcript(&self, target: &str) -> Option<yi_session::SharedSession> {
        let children = self.children.lock().ok()?;
        let key = Self::key_of(&children, target).ok()?;
        children.get(&key)?.session.store()
    }

    /// a member's checkout for `tree://<agent>/<path>`: the parent's own cwd, or the (D164)
    /// worktree an isolated child holds.
    pub fn cwd_of(&self, target: &str) -> Option<PathBuf> {
        if target == "main" {
            return Some(self.options.cwd.clone());
        }
        let children = self.children.lock().ok()?;
        let key = Self::key_of(&children, target).ok()?;
        let child = children.get(&key)?;
        Some(child.worktree.as_ref().map_or_else(
            || self.options.cwd.clone(),
            |lane| lane.path().to_path_buf(),
        ))
    }

    /// Invariant: a reap asks that a child no longer run, so a host holding no such child has
    /// answered it; the caller skips rather than refuses, keeping a cascade retryable.
    pub fn holds(&self, target: &str) -> bool {
        self.children.lock().is_ok_and(|children| {
            children
                .iter()
                .any(|(id, record)| id == target || record.session_name == target)
        })
    }

    pub fn register(self: &Arc<Self>, registry: &mut crate::kernel::HostRegistry) {
        let host = Arc::clone(self);
        registry.register("agent_message.send", move |payload| {
            let host = Arc::clone(&host);
            // A letter to another session walks the sessions directory, off the reactor.
            Box::pin(async move {
                tokio::task::spawn_blocking(move || host.send(PARENT_NAME, &payload))
                    .await
                    .map_err(|error| error.to_string())?
            })
        });
        let host = Arc::clone(self);
        registry.register("agent_message.request", move |payload| {
            let host = Arc::clone(&host);
            Box::pin(async move {
                let (target, draft) = Draft::from_payload(&payload)?;
                let timeout = timeout_of(&payload)?;
                host.request(PARENT_NAME, &target, &draft.text, timeout)
                    .await
            })
        });
        let host = Arc::clone(self);
        registry.register("agent_message.list_agents", move |_payload| {
            let reply = host.roster();
            Box::pin(async move { Ok(reply) })
        });
        let host = Arc::clone(self);
        let seen = Arc::new(std::sync::atomic::AtomicU64::new(0));
        registry.register("rlm.wait", move |payload| {
            let timeout = timeout_of(&payload);
            let kept = seen.load(std::sync::atomic::Ordering::Relaxed);
            let given = payload.u64_of("cursor");
            let cursor = given.or((kept > 0).then_some(kept));
            let (host, seen) = (Arc::clone(&host), Arc::clone(&seen));
            Box::pin(async move {
                let reply = host.wait_for(timeout?, cursor, given.is_none()).await?;
                let epoch = reply.get("cursor").and_then(Value::as_u64).unwrap_or(0);
                if given.is_none() {
                    seen.fetch_max(epoch, std::sync::atomic::Ordering::Relaxed);
                }
                Ok(host.shown_by(reply, &payload))
            })
        });
        self.register_stops(registry);
        self.register_service(registry);
        self.register_memo(registry);
        let host = Arc::clone(self);
        registry.register("rlm.result", move |payload| {
            let target = payload.str_of("target").map(str::to_owned);
            let schema = payload
                .get("schema")
                .cloned()
                .filter(|value| !value.is_null());
            let host = Arc::clone(&host);
            Box::pin(async move {
                let target = target.ok_or("rlm.result requires a target")?;
                // A protocol child's result runs checks; keep them off the executor.
                off_executor("rlm.result", move || host.result(&target, schema.as_ref())).await
            })
        });
        let host = Arc::clone(self);
        registry.register("rlm.run", move |payload| {
            let prompt = payload.str_of("prompt").map(str::to_owned);
            let kwargs = payload
                .get("kwargs")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let host = Arc::clone(&host);
            Box::pin(async move {
                let prompt = prompt.ok_or("rlm.run requires a prompt")?;
                off_executor("rlm.run", move || host.spawn_counted(prompt, kwargs)).await
            })
        });
        let host = Arc::clone(self);
        registry.register("rlm.list_subagents", move |_payload| {
            let reply = host.list();
            Box::pin(async move { Ok(reply) })
        });
        let host = Arc::clone(self);
        registry.register("rlm.status", move |payload| {
            let reply = host.status_read(&payload);
            Box::pin(async move { Ok(reply) })
        });
        let host = Arc::clone(self);
        registry.register("rlm.delete_subagent", move |payload| {
            let target = payload.str_of("target").map(str::to_owned);
            let host = Arc::clone(&host);
            Box::pin(async move {
                let target = target.ok_or("rlm.delete_subagent requires a target")?;
                off_executor("rlm.delete_subagent", move || host.delete(&target)).await
            })
        });
        for (method, merges) in [
            ("rlm.merge_worktree", true),
            ("rlm.discard_worktree", false),
        ] {
            let host = Arc::clone(self);
            registry.register(method, move |payload| {
                let target = payload.str_of("target").map(str::to_owned);
                let check = optional_string(&payload, "check");
                let force = payload.bool_of("force").unwrap_or(false);
                let host = Arc::clone(&host);
                Box::pin(async move {
                    let target = target.ok_or_else(|| format!("{method} requires a target"))?;
                    let check = check?;
                    off_executor(method, move || {
                        if merges {
                            host.merge_worktree(&target, check.as_deref())
                        } else {
                            host.discard_worktree(&target, force)
                        }
                    })
                    .await
                })
            });
        }
        let host = Arc::clone(self);
        registry.register("rlm.find_models", move |payload| {
            let query = payload.str_of("query");
            let limit = payload
                .u64_of("limit")
                .map(|limit| usize::try_from(limit).unwrap_or(8))
                .unwrap_or(8);
            let reply = host.find_models(query.unwrap_or_default(), limit);
            Box::pin(async move { Ok(reply) })
        });
        let defaults = Arc::clone(&self.options.defaults);
        registry.register("model.info", move |_payload| {
            let (model, effort) = defaults();
            let reply = json!({
                "provider": model.provider,
                "id": model.id,
                "name": model.name,
                "selector": format!("{}/{}", model.provider, model.id),
                "input": model.input,
                "thinking": effort.to_string(),
            })
            .as_object()
            .cloned()
            .unwrap_or_default();
            Box::pin(async move { Ok(reply) })
        });
    }
}
