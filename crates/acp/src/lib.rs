#![forbid(unsafe_code)]
#![deny(clippy::string_slice)]

mod asked;
mod attach;
pub mod cells;
mod check;
pub mod client_tools;
mod commit;
pub mod daemon;
mod debug;
mod draft;
mod fork;
mod forward;
mod history;
pub mod host;
mod launch;
mod owes;
pub use launch::{Admit, Admitted};
pub mod method;
pub mod pair;
mod parent;
mod quota;
mod read;
mod recap;
pub mod relay;
pub mod replay;
mod resident;
pub mod review;
mod rewrite;
mod search;
mod settle;
pub mod show;
mod shutdown;
mod stop;
mod suggest;
pub(crate) mod swap;
mod testing;
#[cfg(test)]
#[path = "../../types/tests/support/threads.rs"]
mod threads;
mod trial;
mod turn;
pub mod update;

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use agent_client_protocol_schema::v2 as acp;
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use yi_runtime::session_store::{JsonlRepo, SessionRepo, SharedSession, lock_session};
use yi_runtime::{AgentSession, Asker, Shower, SubagentHost};
use yi_types::acp::AcpMeta;
use yi_types::acp_method::{
    AcpChildAnswerParams, AcpChildParams, AcpHeartbeatParams, AcpRewindParams, AcpSessionParams,
    AcpSlashParams, AcpTrackedParams, REWRITE_LENGTH_METHOD,
};
use yi_types::subagent::ChildId;

use crate::forward::{Forward, Parent, forward_parent, session_name};
use crate::permission::PendingAsks;
use crate::update::{IdMap, PendingPrompts, config_options, update_notification};

pub const PROTOCOL_VERSION: u16 = 2;
pub const VERSION_MISMATCH_ERROR: &str =
    "Unsupported protocol version: this agent speaks ACP v2 or later";

const INVALID_PARAMS: i64 = -32602;
const METHOD_NOT_FOUND: i64 = -32601;
const INTERNAL_ERROR: i64 = -32603;
const REQUEST_CANCELLED: i64 = -32800;
/// Incident: a model that never answered held a blocking read the runtime's drop waited on, so a
/// worker told to stop mid-turn outlived its settle; past this grace it exits without the read.
const BLOCKING_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// Builds a session for a store id, so a lane is claimed under the id that resumes it.
pub type SessionBuilder = Arc<
    dyn Fn(
            Option<Asker>,
            Option<Shower>,
            Option<&str>,
            Option<&yi_types::acp_method::AcpLaunchWords>,
        ) -> Result<(AgentSession, Arc<SubagentHost>), String>
        + Send
        + Sync,
>;

/// Line sink for outgoing frames; injectable so the permission bridge and
/// mappers are testable without a real stdout.
pub type LineSink = Arc<dyn Fn(&Value) + Send + Sync>;

pub struct AcpOptions {
    pub session_dir: PathBuf,
    pub cwd: PathBuf,
    pub home: PathBuf,
    pub build: SessionBuilder,
    pub admit: Admit,
    pub agent_version: String,
    pub name: Option<String>,
    /// Asked once per new session, so a default saved since the worker started is the one shown.
    pub defaults: Arc<dyn Fn() -> Result<Option<SessionDefaults>, String> + Send + Sync>,
    /// Asked as each session opens: what it must say first about how this worker started.
    pub notice: Arc<dyn Fn() -> Option<String> + Send + Sync>,
}

pub struct SessionDefaults {
    pub model: yi_types::model::Model,
    pub effort: yi_types::model::Effort,
    pub mode: yi_runtime::PermissionMode,
}

pub fn stdout_sink() -> LineSink {
    Arc::new(|value: &Value| {
        let _span = yi_types::trace::span("acp.write_frame");
        // One write per frame: stdout's line buffer turned a 1.4 MB frame into 1 KB syscalls.
        let Ok(mut line) = serde_json::to_vec(value) else {
            return;
        };
        line.push(b'\n');
        let mut stdout = std::io::stdout().lock();
        let _stdout_gone_means_exit = stdout.write_all(&line);
        let _flush = stdout.flush();
    })
}

/// Design §17.2: v2 or later is served as v2; v1 gets the exact mismatch error.
pub fn negotiate(protocol_version: u64) -> Result<u16, String> {
    if protocol_version >= u64::from(PROTOCOL_VERSION) {
        Ok(PROTOCOL_VERSION)
    } else {
        Err(VERSION_MISMATCH_ERROR.to_owned())
    }
}

pub(crate) mod permission;

pub use crate::permission::bridge_asker;
pub use crate::show::{bridge_passer, bridge_shower};
struct SessionHandle {
    session: Arc<AgentSession>,
    host: Arc<SubagentHost>,
    forwarder: JoinHandle<()>,
    prompts: PendingPrompts,
    last_active: Arc<AtomicU64>,
    /// Held by each draft ask until it is answered.
    drafting: Arc<()>,
    running: Arc<AtomicBool>,
    checks: crate::check::Checks,
    /// Each request id's first answer: the log's records at open, then this worker's own.
    answered: HashMap<yi_types::acp::PromptRequestId, yi_types::acp::AcpPromptResult>,
}

impl Drop for SessionHandle {
    fn drop(&mut self) {
        self.forwarder.abort();
        // Each running child is revoked under its own `parent_close`, its work kept.
        let _revoked = self.host.close();
        self.session.retire();
    }
}

struct AcpState {
    user_cells: crate::cells::UserCells,
    host_requests: crate::host::HostRequests,
    repo: JsonlRepo,
    schedules_root: std::path::PathBuf,
    sessions: HashMap<String, SessionHandle>,
    /// Sessions out of memory that still end their kernel, children and boxes.
    endings: tokio::task::JoinSet<()>,
    building: HashMap<String, attach::Building>,
    failed: HashMap<String, String>,
    /// Incident: [`Self::ensure_loaded`] opened disk sessions after close, so cancel put them back.
    closed: HashSet<String>,
    /// What a session loaded again says after its next resume's replay, which wipes the pane.
    reloaded: HashMap<String, String>,
    /// The sessions a client opened saying it can show things: built with the `show` tool.
    shows: HashSet<String>,
    opened: crate::turn::Opened,
    lent: HashMap<String, Vec<yi_types::acp::AcpClientTool>>,
    wake: tokio::sync::mpsc::WeakUnboundedSender<attach::Incoming>,
    defaults: Arc<dyn Fn() -> Result<Option<SessionDefaults>, String> + Send + Sync>,
    notice: Arc<dyn Fn() -> Option<String> + Send + Sync>,
    build: SessionBuilder,
    admit: Admit,
    /// Each session's launch words, held for this worker's life so every rebuild takes them.
    launched: HashMap<String, yi_types::acp_method::AcpLaunchWords>,
    /// The id of the `session/resume` being answered, which its replay frames carry.
    replay_to: Option<Value>,
    sink: LineSink,
    pending: PendingAsks,
    agent_version: String,
    name: Option<String>,
    initialized: bool,
    cwd: PathBuf,
    home: PathBuf,
    sessions_dir: PathBuf,
    prompt_serial: u64,
    /// Held by each merge that may write a folder, until what it did is recorded.
    merging: Arc<()>,
    /// Held so by each change to several files.
    changing: Arc<()>,
}

impl AcpState {
    fn adopt(&mut self, store: &SharedSession, built: attach::Built) -> Result<String, String> {
        let session_id = lock_session(store).metadata().id.clone();
        let answered = crate::turn::answered_in(store);
        let (session, host) = built?;
        let _attaching = yi_types::trace::span("acp.attach_store");
        session
            .attach_store(Arc::clone(store))
            .map_err(|error| error.to_string())?;
        if let Some(lane) = session.lane() {
            lane.reattach();
        }
        self.relend(&session_id, &session);
        (session.trial_slot()).set_swap(Some(self.swapper(&session_id)));
        session.set_passer(self.passer(&session_id));
        let session = Arc::new(session);
        if let Some(todos) = session.todos() {
            let sink = Arc::clone(&self.sink);
            let id = session_id.clone();
            todos.on_change(Arc::new(move |list| {
                (sink)(&update_notification(
                    &id,
                    crate::update::todo_update(Some(list)),
                ));
            }));
        }
        let events = session.subscribe();
        let context_window = session.model().context_window;
        let prompts = PendingPrompts::default();
        let last_active = Arc::new(AtomicU64::new(daemon::now_ms()));
        let mut parent = Parent::new(
            Forward {
                session_id: session_id.clone(),
                child: None,
                seq: Arc::new(AtomicU64::new(0)),
                sink: Arc::clone(&self.sink),
            },
            Arc::clone(&session),
            Arc::clone(&host),
            IdMap::with_prompts(context_window, Arc::clone(&prompts)),
            store,
            self.cwd.clone(),
            Arc::clone(&last_active),
        );
        parent.turns = self.opened.flag(&session_id);
        parent.watch_workdir();
        parent.watch_claims();
        parent.watch_plan();
        self.sessions.insert(
            session_id.clone(),
            SessionHandle {
                session,
                host,
                running: Arc::clone(&parent.running),
                checks: parent.checks.clone(),
                forwarder: tokio::spawn(forward_parent(events, parent)),
                prompts,
                last_active,
                drafting: Arc::default(),
                answered,
            },
        );
        self.evict_idle(&session_id);
        Ok(session_id)
    }

    fn session(&self, params: &Value) -> Result<(&SessionHandle, String), (i64, String)> {
        let id = Self::session_id(params)?;
        if let Some(error) = self.failed.get(&id) {
            return Err((INTERNAL_ERROR, error.clone()));
        }
        match self.sessions.get(&id) {
            Some(handle) => Ok((handle, id)),
            None => Err((INVALID_PARAMS, format!("unknown session {id}"))),
        }
    }

    fn session_options(&self, session_id: &str) -> Vec<acp::SessionConfigOption> {
        self.sessions
            .get(session_id)
            .map(|handle| config_options(&handle.session))
            .unwrap_or_default()
    }

    fn session_meta(&self, session_id: &str) -> AcpMeta {
        let mut meta = AcpMeta::default();
        meta.yi.name = self
            .store_of(session_id)
            .and_then(|store| session_name(&store));
        meta.yi.rewriter = self.rewriter_start(session_id);
        meta.yi.suggester = self.suggester_on(session_id);
        meta.yi.running = self
            .sessions
            .get(session_id)
            .is_some_and(|handle| handle.running.load(Ordering::SeqCst));
        meta.yi.launched = self.launched.contains_key(session_id);
        meta
    }

    fn session_result(&self, session_id: &str) -> acp::NewSessionResponse {
        acp::NewSessionResponse::new(session_id)
            .config_options(self.session_options(session_id))
            .meta(meta_map(&self.session_meta(session_id)))
    }

    fn ensure_loaded(&mut self, id: &str) {
        self.reload(id);
        if self.store_of(id).is_none() && !self.failed.contains_key(id) && !self.closed.contains(id)
        {
            let _missing_fails_in_session = self.open_later(id);
        }
        self.settle(id);
    }

    fn emit_config(&self, session_id: &str) {
        let Some(handle) = self.sessions.get(session_id) else {
            return;
        };
        let options = config_options(&handle.session)
            .into_iter()
            .map(|option| json!(option));
        let update = crate::update::config_update(
            options.collect(),
            handle.session.model().context_window,
            handle.session.rewriter().map(|rewriter| rewriter.length()),
            Some(self.suggester_on(session_id)),
        );
        (self.sink)(&update_notification(session_id, update));
    }

    /// Incident: a local engine loads for up to an hour, and the wait held every session here.
    fn choose_model(
        &self,
        handle: &SessionHandle,
        session_id: &str,
        provider: &str,
        model_id: &str,
    ) -> Result<(), String> {
        let route = format!("{provider}/{model_id}");
        let (sink, wake) = (Arc::clone(&self.sink), self.wake.clone());
        let (id, asked) = (session_id.to_owned(), route.clone());
        let chosen = handle
            .session
            .choose_model(provider, model_id, move |chosen| {
                let text = match chosen {
                    Ok(()) => format!("this session now uses {asked}"),
                    Err(error) => format!("{asked} was not chosen: {error}"),
                };
                (sink)(&update_notification(&id, crate::update::notice(text)));
                if let Some(wake) = wake.upgrade() {
                    let _the_worker_is_gone = wake.send(attach::Incoming::Chosen(id));
                }
            });
        chosen.unwrap_or_else(|| {
            let on = handle.session.model();
            let text = format!(
                "{route} is not loaded yet: it is started now, and this session stays on {}/{} until it answers",
                on.provider, on.id
            );
            (self.sink)(&update_notification(session_id, crate::update::notice(text)));
            Ok(())
        })
    }

    fn set_config_option(&mut self, params: &Value) -> Result<Value, (i64, String)> {
        let (handle, id) = self.session(params)?;
        let config_id = params.get("configId").and_then(Value::as_str).unwrap_or("");
        if params.get("type").and_then(Value::as_str) != Some("id") {
            let refused = format!("{config_id} is a select option: send \"type\": \"id\"");
            return Err((INVALID_PARAMS, refused));
        }
        let value = params.get("value").and_then(Value::as_str).unwrap_or("");
        match config_id {
            "model" => {
                let (provider, model_id) = value
                    .split_once('/')
                    .ok_or((INVALID_PARAMS, format!("unknown model {value}")))?;
                let chosen = self.choose_model(handle, &id, provider, model_id);
                chosen.map_err(|error| (INVALID_PARAMS, error))?;
            }
            "thought_level" => {
                let effort = value
                    .parse()
                    .map_err(|error: yi_types::model::UnknownEffort| {
                        (INVALID_PARAMS, error.to_string())
                    })?;
                handle.session.set_effort(effort);
            }
            "mode" => {
                let mode = yi_runtime::slash::parse_mode(value).map_err(|_| {
                    (
                        INVALID_PARAMS,
                        format!("unknown mode {value}; use ask|auto|yolo|noclip"),
                    )
                })?;
                handle
                    .session
                    .permission_broker()
                    .ok_or((
                        INTERNAL_ERROR,
                        "no permission broker is attached".to_owned(),
                    ))?
                    .set_mode_and_fragment(mode, &handle.session);
            }
            other => {
                return Err((
                    INVALID_PARAMS,
                    format!("unsupported config option in this build: {other}"),
                ));
            }
        }
        self.emit_config(&id);
        Ok(json!({"configOptions": self.session_result(&id).config_options}))
    }

    fn initialize(&mut self, params: &Value) -> Result<Value, (i64, String)> {
        let requested = params
            .get("protocolVersion")
            .and_then(Value::as_u64)
            .ok_or((INVALID_PARAMS, "missing protocolVersion".to_owned()))?;
        negotiate(requested).map_err(|message| (INVALID_PARAMS, message))?;
        self.initialized = true;
        let info = acp::Implementation::new("yi", self.agent_version.clone());
        let session = acp::SessionCapabilities::new().delete(acp::SessionDeleteCapabilities::new());
        let mut result = json!(
            acp::InitializeResponse::new(agent_client_protocol_schema::ProtocolVersion::V2, info)
                .capabilities(acp::AgentCapabilities::new().session(session))
        );
        if let Some(result) = result.as_object_mut() {
            result.insert("authMethods".to_owned(), json!([]));
        }
        Ok(result)
    }

    fn handle(&mut self, method: &str, params: &Value) -> Result<Value, (i64, String)> {
        if !matches!(
            method,
            "session/resume" | "session/close" | "session/delete"
        ) && let Some(id) = params.get("sessionId").and_then(Value::as_str)
        {
            let id = id.to_owned();
            self.ensure_loaded(&id);
        }
        match method {
            "initialize" => self.initialize(params),
            "session/new" => self.new_session(params),
            "session/cancel" => self.cancel(params),
            "session/list" => {
                let _listing = yi_types::trace::span("acp.repo_list");
                let listed =
                    (self.repo.list()).map_err(|error| (INTERNAL_ERROR, error.to_string()))?;
                let live =
                    |id: &str| self.sessions.contains_key(id) || self.building.contains_key(id);
                Ok(method::session_list_reply(method::session_list(
                    listed, &self.cwd, live,
                )))
            }
            "session/resume" => {
                let lent = client_tools::declared(params)?;
                let id = self.reopened(params)?;
                self.emit_start_notices(&id, params);
                let store = match self.store_of(&id) {
                    Some(store) => store,
                    None => self
                        .open_later(&id)
                        .map_err(|error| (INVALID_PARAMS, error))?,
                };
                let asked: AcpSessionParams = method::parse(params);
                let after = (asked.meta.yi.replay_after.as_deref())
                    .map(|entry| crate::replay::branch_after(&store, entry))
                    .transpose()?;
                self.lend_resumed(&id, lent)?;
                let mut meta = self.session_meta(&id);
                // v2 clients send `{"type": "start"}`; a bare number is the
                // entry-offset extension. Anything non-null replays.
                if let Some((from, keep)) = after {
                    let window = self.context_window(&id);
                    let total =
                        self.emit_replay_kept(&id, &store, from, Some(&keep), window, None)?;
                    meta.yi.replayed_to = Some(total);
                } else if !asked.replay_from.is_null() {
                    let from = asked.replay_from.as_u64().unwrap_or(0);
                    let window = self.context_window(&id);
                    let replayed = if asked.meta.yi.replay_updates {
                        Some(self.replay(&id, &store, from, window)?)
                    } else {
                        None
                    };
                    let total = self.emit_replay_from(&id, &store, from, window, None)?;
                    meta.yi.replayed_to = Some(replayed.unwrap_or(total));
                }
                // Incident: only the client attached as the session was built heard where it works,
                // so a second app opened the project's copy of a file typed into in the lane.
                if let Some(handle) = self.sessions.get(&id) {
                    let (cwd, lane) = forward::works_in(&handle.session, &self.cwd);
                    let update = crate::update::workdir_update(cwd, lane);
                    (self.sink)(&crate::update::update_notification(&id, update));
                }
                Ok(json!(
                    acp::ResumeSessionResponse::new()
                        .config_options(self.session_options(&id))
                        .meta(meta_map(&meta))
                ))
            }
            "session/close" => {
                let id = Self::session_id(params)?;
                if self.building.contains_key(&id) {
                    self.settle(&id);
                }
                let loaded = self.sessions.contains_key(&id);
                if !loaded {
                    self.release_parked(&id);
                    crate::resident::forget(&id);
                }
                self.closed(&id);
                self.host_requests.cancel(&id, &self.sink);
                self.drop_session(&id);
                self.opened.forget(&id);
                self.lent.remove(&id);
                self.reloaded.remove(&id);
                self.closed.insert(id);
                Ok(json!({}))
            }
            "session/delete" => {
                let id = Self::session_id(params)?;
                self.building.remove(&id);
                let loaded = self.sessions.contains_key(&id);
                self.host_requests.cancel(&id, &self.sink);
                self.drop_session(&id);
                self.opened.forget(&id);
                if !loaded {
                    self.release_parked(&id);
                }
                crate::resident::forget(&id);
                let _left = yi_runtime::discard_session_forks(&id);
                self.launched.remove(&id);
                self.closed.insert(id.clone());
                yi_runtime::retention::delete_session(&self.sessions_dir, &self.home, &id)
                    .map_err(|error| (INVALID_PARAMS, error))?;
                Ok(json!({}))
            }
            "session/set_config_option" => self.set_config_option(params),
            "_yi/unqueue" => {
                let asked: yi_types::acp_method::AcpUnqueueParams = method::parse(params);
                self.unqueue(params, Some(&asked.message_id))
            }
            "_yi/fork" => self.fork(params),
            "_yi/steer" | "_yi/unsteer" | "_yi/rewind" | "_yi/plan" | "_yi/todo" | "_yi/stats"
            | "_yi/child_replay" | "_yi/child_abort" | "_yi/child_answer" => {
                self.handle_control(method, params)
            }
            // Incident: a hand-kept list here missed `_yi/why`, so every review chain was refused.
            other if other.starts_with("_yi/") => self.handle_extension(method, params),
            other => Err((METHOD_NOT_FOUND, format!("unknown method {other}"))),
        }
    }

    fn handle_control(&mut self, method: &str, params: &Value) -> Result<Value, (i64, String)> {
        let (handle, session_id) = self.session(params)?;
        match method {
            "_yi/steer" => crate::check::steer(handle, params),
            "_yi/unsteer" => crate::check::unsteer(handle, params),
            "_yi/rewind" => {
                let asked: AcpRewindParams = method::parse(params);
                let (rewound, restored) = if asked.files {
                    let (rewound, restored) =
                        crate::review::restore_before(&handle.session, &asked.entry_id, &self.cwd)?;
                    (rewound, Some(restored))
                } else {
                    let rewound = yi_runtime::rewind_to(&handle.session, &asked.entry_id)
                        .map_err(|error| (INVALID_PARAMS, error))?;
                    (rewound, None)
                };
                let summarizing = rewound.abandoned.is_some();
                if let Some(stub) = rewound.abandoned {
                    let session = Arc::clone(&handle.session);
                    tokio::spawn(async move {
                        yi_runtime::summarize_branch(&session, stub).await;
                    });
                }
                self.emit_replay(&session_id, 0, None)?;
                Ok(method::rewind(
                    rewound.leaf,
                    rewound.unsent,
                    summarizing,
                    restored,
                ))
            }
            "_yi/stats" => {
                let store =
                    (handle.session.store()).ok_or((INTERNAL_ERROR, "no store".to_owned()))?;
                Ok(method::stats(lock_session(&store).stats()))
            }
            "_yi/todo" => {
                let list = handle.session.todos().map(|store| store.list());
                Ok(method::todo(list))
            }
            "_yi/plan" => {
                let service = handle
                    .session
                    .plan_service()
                    .ok_or((INTERNAL_ERROR, "no plan service is attached".to_owned()))?;
                let plan = service
                    .read_plan()
                    .map_err(|error| (INVALID_PARAMS, error.to_string()))?;
                let subplans = yi_runtime::plan::subplans_of(&plan, service.plans_dir());
                Ok(method::plan(plan, subplans))
            }
            "_yi/child_answer" => {
                let asked: AcpChildAnswerParams = method::parse(params);
                let (child, question) = (&asked.child_id, &asked.question_id);
                Ok(method::text(handle.host.answer_told(
                    child,
                    question,
                    &asked.text,
                )))
            }
            "_yi/child_replay" | "_yi/child_abort" => {
                let child_id = ChildId(method::parse::<AcpChildParams>(params).child_id);
                let child = handle
                    .host
                    .children_view()
                    .into_iter()
                    .find(|child| child.update.id == child_id)
                    .ok_or((INVALID_PARAMS, format!("unknown child {}", child_id.0)))?;
                if method == "_yi/child_abort" {
                    let _stopped = handle.host.interrupt(&child_id.0);
                    return Ok(method::empty());
                }
                let store = child
                    .session
                    .store()
                    .ok_or((INTERNAL_ERROR, "the child has no store".to_owned()))?;
                let context_window = child.session.model().context_window;
                self.emit_replay_from(&session_id, &store, 0, context_window, Some(&child_id))?;
                Ok(method::empty())
            }
            other => Err((METHOD_NOT_FOUND, format!("unknown method {other}"))),
        }
    }

    /// `_yi/*` extension methods (§17.2). The session resolves per arm, so a method nothing
    /// handles answers METHOD_NOT_FOUND whatever its params name.
    fn handle_extension(&mut self, method: &str, params: &Value) -> Result<Value, (i64, String)> {
        let found = self
            .session(params)
            .map(|(handle, id)| (Arc::clone(&handle.session), id));
        match method {
            "_yi/kernel_execute" => {
                let (session, session_id) = found?;
                let cell = crate::cells::cell_code(params)?;
                if session.kernel_service().is_none() {
                    return Err((INTERNAL_ERROR, "no kernel is attached".to_owned()));
                }
                self.spawn_user_cell(session_id, session, cell)
            }
            "_yi/tracked" => {
                let asked: AcpTrackedParams = method::parse(params);
                if asked.paths.len() > 64 {
                    return Err((INVALID_PARAMS, "at most 64 paths per call".to_owned()));
                }
                let root = std::path::Path::new(&asked.root);
                Ok(method::tracked(yi_runtime::environment::tracked(
                    root,
                    &asked.paths,
                )))
            }
            yi_types::acp::JOB_OUTPUT_METHOD => {
                let (session, _) = found?;
                let asked: yi_types::acp::AcpJobOutputParams = method::parse(params);
                let output = yi_runtime::fetch::job_output(
                    asked.job,
                    asked.since,
                    Some(session.job_owner()),
                );
                let output = output.ok_or((INVALID_PARAMS, format!("no job {}", asked.job)))?;
                Ok(serde_json::to_value(output).unwrap_or(Value::Null))
            }
            yi_types::acp::HANDOFF_DONE_METHOD => {
                let (_, session_id) = found?;
                let done: yi_types::acp::AcpHandoffDone = method::parse(params);
                yi_runtime::handoff::done(&session_id, done)
                    .map_err(|error| (INVALID_PARAMS, error.to_string()))?;
                Ok(method::empty())
            }
            "_yi/branch_diff" => Ok(crate::review::branch_diff(&found?.0, &self.cwd, params)),
            yi_types::lane::REVERT_HUNK_METHOD => {
                let asked: yi_types::lane::RevertHunkParams = method::parse(params);
                let session = found?.0;
                let (home, root) = (&self.home, crate::review::root(&session, &self.cwd));
                let failed = |why| (INVALID_PARAMS, why);
                let back =
                    yi_runtime::environment::revert_hunk(home, &root, &asked.path, &asked.hunk);
                // One that failed may have changed the file by then.
                if let Some(lsp) = session.lsp_tool() {
                    lsp.service().changed(&root);
                }
                if let Some((store, back)) = session.store().zip(back.map_err(failed)?) {
                    back.record(home, &store).map_err(failed)?;
                }
                Ok(method::empty())
            }
            "_yi/slash" => {
                let (session, session_id) = found?;
                let asked: AcpSlashParams = method::parse(params);
                let line = asked.line.trim();
                let (command, args) = yi_runtime::slash::split(line);
                let before = (session.model().id, session.effort());
                let reply = match command {
                    "sessions" => self.sessions_text()?,
                    "undo" => yi_runtime::slash::undo(&session, &self.cwd),
                    // Routed through `_yi/heartbeat`, not `slash::run`, so the client keeps `_yi/heartbeat_changed` (C9).
                    "heartbeat" => {
                        return self.handle_extension(
                            "_yi/heartbeat",
                            &json!({"sessionId": session_id, "command": args}),
                        );
                    }
                    other => yi_runtime::slash::run(&session, other, args)
                        .ok_or((INVALID_PARAMS, format!("unknown command: /{other}")))?,
                };
                let after = self
                    .sessions
                    .get(&session_id)
                    .map(|handle| (handle.session.model().id, handle.session.effort()));
                if after.is_some_and(|after| after != before) {
                    self.emit_config(&session_id);
                }
                Ok(method::text(reply))
            }
            "_yi/heartbeat" => {
                let (session, session_id) = found?;
                let service = session
                    .heartbeat_service()
                    .ok_or((INTERNAL_ERROR, "no scheduler is attached".to_owned()))?;
                match service.run(&method::parse::<AcpHeartbeatParams>(params).command) {
                    Ok(reply) => {
                        self.emit_heartbeat_changed(&session_id, &reply);
                        Ok(method::text(reply))
                    }
                    Err(error) => Err((INVALID_PARAMS, error)),
                }
            }
            other => Err((METHOD_NOT_FOUND, format!("unknown method {other}"))),
        }
    }

    fn sessions_text(&mut self) -> Result<String, (i64, String)> {
        let listed = self
            .repo
            .list()
            .map_err(|error| (INTERNAL_ERROR, error.to_string()))?;
        Ok(yi_runtime::slash::sessions_listing(&listed))
    }

    /// A schedule mutation is a fact the client cannot infer from the
    /// method reply alone, since a heartbeat also fires without one.
    fn emit_heartbeat_changed(&self, session_id: &str, reply: &str) {
        let update = crate::update::heartbeat_changed(reply.to_owned());
        (self.sink)(&update_notification(session_id, update));
    }

    fn context_window(&self, session_id: &str) -> u64 {
        self.sessions
            .get(session_id)
            .map(|handle| handle.session.model().context_window)
            .or_else(|| {
                (self.defaults)()
                    .ok()
                    .flatten()
                    .map(|defaults| defaults.model.context_window)
            })
            .unwrap_or(0)
    }
}

/// Invariant: the daemon fans this worker's asks out to every attached client, so a submit
/// carries no principal and is never confirmed here: an administrative op is `NoConfirmer`.
pub(crate) fn meta_map(meta: &AcpMeta) -> acp::Meta {
    match serde_json::to_value(meta) {
        Ok(Value::Object(map)) => map,
        _ => acp::Meta::new(),
    }
}

fn respond(sink: &LineSink, id: Value, outcome: Result<Value, (i64, String)>) {
    let frame = match outcome {
        Ok(result) => update::result_envelope(id, result),
        Err((code, message)) => {
            let code = i32::try_from(code).unwrap_or(-32603);
            json!({"jsonrpc": "2.0", "id": id, "error": acp::Error::new(code, message)})
        }
    };
    sink(&frame);
}

fn read_stdin(line_tx: tokio::sync::mpsc::UnboundedSender<attach::Incoming>, pending: PendingAsks) {
    let reading = std::thread::Builder::new().spawn(move || {
        use std::io::BufRead;
        let stdin = std::io::stdin();
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            // Permission responses are routed here, off the executor:
            // the asker blocks the current-thread runtime while waiting.
            if let Ok(value) = serde_json::from_str::<Value>(trimmed)
                && value.get("method").is_none()
                && let Some(id) = value.get("id").and_then(Value::as_str)
            {
                let sender = (pending.lock().ok()).and_then(|map| map.as_ref()?.get(id).cloned());
                if let Some(sender) = sender {
                    let _ = sender.send(value);
                    continue;
                }
            }
            if line_tx
                .send(attach::Incoming::Line(trimmed.to_owned()))
                .is_err()
            {
                break;
            }
        }
        yi_runtime::stop::worker_ends();
        // Incident: a bash ask in flight when stdin closed waited forever on a reply, and the
        // runtime's drop waited on that blocking task, so `yi acp` never exited (Linux asks).
        if let Ok(mut map) = pending.lock() {
            *map = None;
        }
    });
    if let Err(error) = reading {
        eprintln!("error: this worker cannot read what it is asked, so it ends: {error}");
    }
}

pub fn run_acp(options: AcpOptions, runtime: tokio::runtime::Runtime) -> i32 {
    let mut stop = yi_runtime::stop::Stop::worker();
    let pool = shutdown::hold_a_thread(&runtime);
    let schedules_root = yi_runtime::schedule::schedules_root(&options.session_dir);
    let sessions_dir = options.session_dir.clone();
    let repo = JsonlRepo::new(options.session_dir, options.cwd.display().to_string());
    let sink = stdout_sink();
    let pending: PendingAsks = Arc::new(Mutex::new(Some(HashMap::new())));
    let (line_tx, mut line_rx) = tokio::sync::mpsc::unbounded_channel::<attach::Incoming>();
    let mut state = AcpState {
        user_cells: crate::cells::UserCells::default(),
        host_requests: crate::host::HostRequests::default(),
        repo,
        schedules_root,
        sessions: HashMap::new(),
        endings: tokio::task::JoinSet::new(),
        building: HashMap::new(),
        failed: HashMap::new(),
        closed: HashSet::new(),
        reloaded: HashMap::new(),
        shows: HashSet::new(),
        opened: crate::turn::Opened::default(),
        lent: HashMap::new(),
        wake: line_tx.downgrade(),
        defaults: options.defaults,
        notice: options.notice,
        build: options.build,
        admit: options.admit,
        home: options.home,
        sessions_dir,
        launched: HashMap::new(),
        replay_to: None,
        sink: Arc::clone(&sink),
        pending: Arc::clone(&pending),
        agent_version: options.agent_version,
        name: options.name,
        initialized: false,
        cwd: options.cwd,
        prompt_serial: 0,
        merging: Arc::default(),
        changing: Arc::default(),
    };
    let code = runtime.block_on(async move {
        read_stdin(line_tx, pending);
        let mut tick = resident::lifecycle();
        loop {
            let Some(line) = state.next(&mut line_rx, &mut stop, &mut tick).await else {
                break;
            };
            let frame = serde_json::from_str::<Value>(&line).ok();
            let taken = |key: &str| frame.as_ref()?.get(key).cloned();
            let Some(Value::String(method)) = taken("method") else {
                respond(
                    &sink,
                    Value::Null,
                    Err((-32700, "parse error: not a JSON-RPC frame".to_owned())),
                );
                continue;
            };
            let params = taken("params").unwrap_or(Value::Null);
            match taken("id").filter(|id| !id.is_null()) {
                Some(id) => {
                    if let Some(refused) = launch::refused_request(&method, &line, &params) {
                        respond(&sink, id, Err((INVALID_PARAMS, refused)));
                        continue;
                    }
                    let _span = yi_types::trace::span(format!("acp {method}"));
                    state.used(&method, &params);
                    if state.reads_settled(&method, &params) {
                        state.writes_settled().await;
                    }
                    // The worker keeps serving after a prepared answer: the supervisor retires it by
                    // closing stdin, so a refusal it already sent stays true.
                    let outcome = match method.as_str() {
                        "session/prompt" => state.prompt(id.clone(), &params, false),
                        "_yi/queue" => state.prompt(id.clone(), &params, true),
                        "_yi/prepare_replace" => {
                            let asked = |key: &str| params.get(key) == Some(&Value::Bool(true));
                            let (inventory, loss) = (asked("inventory"), asked("acceptKernelLoss"));
                            Some(Ok(state
                                .prepare_replace(inventory, loss, asked("carryInput"))
                                .await))
                        }
                        yi_types::acp_app::PREPARE_EXIT_METHOD => {
                            Some(Ok(state.prepare_exit().await))
                        }
                        "_yi/restore" => Some(Ok(state.restore(&params))),
                        "_yi/rewrite" => state.rewrite(id.clone(), &params),
                        REWRITE_LENGTH_METHOD => state.set_rewrite_length(&params),
                        "_yi/suggest" => state.suggest(id.clone(), &params),
                        "_yi/recap" => state.recap(id.clone(), &params),
                        yi_types::acp_method::READ_METHOD => state.read(id.clone(), &params),
                        yi_types::debug::DEBUG_METHOD => state.debug(id.clone(), &params),
                        yi_types::draft::DRAFT_METHOD => state.draft(id.clone(), &params),
                        yi_types::search::SEARCH_METHOD => state.search(id.clone(), &params),
                        yi_types::edits::EDITS_METHOD => state.edits(id.clone(), &params),
                        yi_types::testing::TESTS_METHOD => state.tests(id.clone(), &params),
                        yi_types::lane::COMMITS_METHOD => state.commits(id.clone(), &params),
                        yi_types::settle::SETTLE_METHOD => state.settle_file(id.clone(), &params),
                        yi_types::settle::BRING_METHOD => state.bring(id.clone(), &params),
                        yi_types::lane::MERGE_METHOD => state.merge(id.clone(), &params),
                        yi_types::history::HISTORY_METHOD => state.history(id.clone(), &params),
                        "_yi/why" => state.why(id.clone(), &params),
                        yi_types::commit::CHANGES_METHOD
                        | yi_types::commit::COMMIT_METHOD
                        | yi_types::commit::COMMIT_MESSAGE_METHOD
                        | yi_types::commit::COMMIT_STOP_METHOD
                        | yi_types::commit::PUSH_METHOD => {
                            state.commit_verb(id.clone(), &method, &params)
                        }
                        yi_types::lane::REVERT_HUNK_METHOD if params.get("id").is_some() => {
                            state.commit_verb(id.clone(), &method, &params)
                        }
                        "_yi/slash" => state.slash(id.clone(), &params).await,
                        "_yi/secret" | "_yi/quota" => state.aside(id.clone(), &method, &params),
                        "_yi/host" => state.host(id.clone(), &params),
                        "_yi/goal" | "_yi/plan" => state.asked(id.clone(), &method, &params),
                        "session/resume" => Some(state.resume_for(&id, &params)),
                        _ => state.handled(id.clone(), &method, &params),
                    };
                    if let Some(outcome) = outcome {
                        respond(&sink, id, outcome);
                    }
                }
                None if method == "session/cancel" => drop(state.handle("session/cancel", &params)),
                None if method == yi_types::acp::TOOLS_WITHDRAWN_METHOD => state.withdraw(&params),
                None if method == yi_types::acp_method::HOST_RELEASE_METHOD => {
                    state.host_requests.release(&params, &sink);
                }
                None if method == yi_types::subagent::PING_METHOD => parent::pinged(),
                None => state.page_told(&method, &params),
            }
        }
        tokio::select! {
            () = state.settle_all() => 0,
            forced = stop.next() => forced,
        }
    });
    drop(pool);
    runtime.shutdown_timeout(BLOCKING_GRACE);
    code
}
