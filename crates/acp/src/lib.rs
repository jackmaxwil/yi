#![forbid(unsafe_code)]
#![deny(clippy::string_slice)]

mod attach;
pub mod cells;
mod check;
pub mod client_tools;
pub mod daemon;
mod fork;
mod forward;
pub mod host;
pub mod method;
mod quota;
pub mod replay;
mod resident;
pub mod review;
mod rewrite;
pub mod show;
mod suggest;
pub(crate) mod swap;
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
use yi_runtime::session_store::{
    CreateOptions, JsonlRepo, SessionRepo, SharedSession, lock_session,
};
use yi_runtime::{AgentSession, Asker, Shower, SubagentHost, pickable_models, select_model};
use yi_types::acp::AcpMeta;
use yi_types::acp_method::{
    AcpChildAnswerParams, AcpChildParams, AcpGoalParams, AcpHeartbeatParams, AcpPlanParams,
    AcpRewindParams, AcpSessionParams, AcpSlashParams, AcpSteerParams, AcpTrackedParams,
};
use yi_types::event::AgentEvent;
use yi_types::subagent::ChildId;

use crate::forward::{Forward, Parent, forward_parent, session_name};
use crate::permission::PendingAsks;
use crate::update::{IdMap, PendingPrompts, update_notification};

pub const PROTOCOL_VERSION: u16 = 2;
pub const VERSION_MISMATCH_ERROR: &str =
    "Unsupported protocol version: this agent speaks ACP v2 or later";

const INVALID_PARAMS: i64 = -32602;
const METHOD_NOT_FOUND: i64 = -32601;
const INTERNAL_ERROR: i64 = -32603;
const REQUEST_CANCELLED: i64 = -32800;

/// Builds a session for a store id, so a lane is claimed under the id that resumes it.
pub type SessionBuilder = Arc<
    dyn Fn(
            Option<Asker>,
            Option<Shower>,
            Option<&str>,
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
    pub build: SessionBuilder,
    pub agent_version: String,
    /// Asked once per new session, so a default saved since the worker started is the one shown.
    pub defaults: Arc<dyn Fn() -> Option<SessionDefaults> + Send + Sync>,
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
pub use crate::show::bridge_shower;
struct SessionHandle {
    session: Arc<AgentSession>,
    host: Arc<SubagentHost>,
    forwarder: JoinHandle<()>,
    prompts: PendingPrompts,
    last_active: Arc<AtomicU64>,
    running: Arc<AtomicBool>,
    checks: crate::check::Checks,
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
    building: HashMap<String, attach::Building>,
    failed: HashMap<String, String>,
    /// Incident: [`Self::ensure_loaded`] opened disk sessions after close, so cancel put them back.
    closed: HashSet<String>,
    /// The sessions a client opened saying it can show things: built with the `show` tool.
    shows: HashSet<String>,
    opened: crate::turn::Opened,
    lent: HashMap<String, Vec<yi_types::acp::AcpClientTool>>,
    wake: tokio::sync::mpsc::WeakUnboundedSender<attach::Incoming>,
    defaults: Arc<dyn Fn() -> Option<SessionDefaults> + Send + Sync>,
    build: SessionBuilder,
    sink: LineSink,
    pending: PendingAsks,
    agent_version: String,
    initialized: bool,
    cwd: PathBuf,
    prompt_serial: u64,
}

fn mode_value(mode: Option<yi_runtime::PermissionMode>) -> &'static str {
    mode.map_or("ask", yi_runtime::gate::mode_label)
}

fn config_options(session: &AgentSession) -> Vec<acp::SessionConfigOption> {
    options_for(
        &session.model(),
        session.effort(),
        mode_value(session.permission_broker().map(|broker| broker.mode())),
    )
}

fn options_for(
    model: &yi_types::model::Model,
    effort: yi_types::model::Effort,
    mode: &str,
) -> Vec<acp::SessionConfigOption> {
    let choice = |value: String, name: String| acp::SessionConfigSelectOption::new(value, name);
    let mut offered = pickable_models(model);
    if offered.is_empty() {
        offered.push(model.clone());
    }
    let models: Vec<_> = offered
        .iter()
        .map(|candidate| {
            let value = format!("{}/{}", candidate.provider, candidate.id);
            choice(value, candidate.name.clone())
        })
        .collect();
    let modes: Vec<_> = ["ask", "auto", "yolo"]
        .iter()
        .map(|mode| choice((*mode).to_owned(), (*mode).to_owned()))
        .collect();
    let levels: Vec<_> = model
        .supported_efforts()
        .iter()
        .map(|level| choice(level.to_string(), level.to_string()))
        .collect();
    let select = acp::SessionConfigOption::select;
    vec![
        select(
            "model",
            "Model",
            format!("{}/{}", model.provider, model.id),
            models,
        ),
        select(
            "thought_level",
            "Thinking level",
            effort.to_string(),
            levels,
        ),
        select("mode", "Permission mode", mode.to_owned(), modes),
    ]
}

impl AcpState {
    fn attach(&mut self, store: &SharedSession) -> Result<String, String> {
        let session_id = lock_session(store).metadata().id.clone();
        let asker = bridge_asker(
            session_id.clone(),
            Arc::clone(&self.sink),
            Arc::clone(&self.pending),
        );
        let built = {
            let _span = yi_types::trace::span("acp.build_session");
            (self.build)(Some(asker), self.shower(&session_id), Some(&session_id))
        };
        self.adopt(store, built)
    }

    fn adopt(&mut self, store: &SharedSession, built: attach::Built) -> Result<String, String> {
        let session_id = lock_session(store).metadata().id.clone();
        let (session, host) = built?;
        let _attaching = yi_types::trace::span("acp.attach_store");
        session
            .attach_store(Arc::clone(store))
            .map_err(|error| error.to_string())?;
        if let Some(lane) = session.lane() {
            lane.reattach();
        }
        self.relend(&session_id, &session);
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
            },
        );
        self.evict_idle(&session_id);
        Ok(session_id)
    }

    fn spawn_user_cell(
        &mut self,
        session_id: String,
        service: Arc<yi_runtime::kernel::KernelService>,
        events: tokio::sync::broadcast::Sender<AgentEvent>,
        code: String,
    ) -> Result<Value, (i64, String)> {
        let call_id = self.user_cells.admit(&session_id)?;
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag: Arc<dyn Fn() -> bool + Send + Sync> = {
            let cancelled = Arc::clone(&cancelled);
            Arc::new(move || cancelled.load(std::sync::atomic::Ordering::SeqCst))
        };
        let start = AgentEvent::ToolExecutionStart {
            tool_call_id: call_id.clone(),
            tool_name: "ipython".to_owned(),
            args: json!({ "code": code }),
        };
        if events.send(start).is_err() {
            return Err((INTERNAL_ERROR, "the session is closed".to_owned()));
        }
        let id = call_id.clone();
        let task = tokio::spawn(async move {
            let output = service.execute_user_cell(&code, &flag).await;
            let end = AgentEvent::ToolExecutionEnd {
                tool_call_id: id.clone(),
                tool_name: "ipython".to_owned(),
                result: output.result,
                is_error: output.is_error,
            };
            if events.send(end).is_err() {
                eprintln!("user cell {id}: the session closed before its output");
            }
        });
        self.user_cells
            .track(&session_id, crate::cells::UserCell { cancelled, task });
        Ok(method::kernel_execute(call_id))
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
            handle.session.rewriter().map(|rewriter| rewriter.start()),
            Some(self.suggester_on(session_id)),
        );
        (self.sink)(&update_notification(session_id, update));
    }

    fn emit_goal(&self, session_id: &str, goal: &Value) {
        let update = crate::update::goal_update(goal.clone());
        (self.sink)(&update_notification(session_id, update));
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
                let model =
                    select_model(provider, model_id).map_err(|error| (INVALID_PARAMS, error))?;
                handle.session.set_model(model);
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
                        format!("unknown mode {value}; use ask|auto|yolo"),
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
            "session/new" => {
                let lent = client_tools::declared(params)?;
                let creating = yi_types::trace::span("acp.repo_create");
                let store = self
                    .repo
                    .create(CreateOptions::default())
                    .map_err(|error| (INTERNAL_ERROR, error.to_string()))?;
                drop(creating);
                self.note_shows(&lock_session(&store).metadata().id.clone(), params);
                let Some(defaults) = (self.defaults)() else {
                    let session_id = self
                        .attach(&store)
                        .map_err(|error| (INTERNAL_ERROR, error))?;
                    self.lend_new(&session_id, lent)?;
                    self.emit_servers_notice(&session_id, params);
                    return Ok(json!(self.session_result(&session_id)));
                };
                let options = options_for(
                    &defaults.model,
                    defaults.model.clamp_effort(defaults.effort),
                    mode_value(Some(defaults.mode)),
                );
                let session_id = self.attach_later(&store);
                self.lend_new(&session_id, lent)?;
                self.emit_servers_notice(&session_id, params);
                let mut result = self.session_result(&session_id);
                result.config_options = options;
                Ok(json!(result))
            }
            "session/cancel" => {
                self.unqueue(params, None)?;
                let (handle, id) = self.session(params)?;
                handle.checks.halt(None);
                handle.session.abort();
                self.host_requests.cancel(&id, &self.sink);
                Ok(json!({}))
            }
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
                self.emit_servers_notice(&id, params);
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
                self.user_cells.close(&id);
                self.host_requests.cancel(&id, &self.sink);
                self.drop_session(&id);
                self.opened.forget(&id);
                self.lent.remove(&id);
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
                self.closed.insert(id.clone());
                self.repo
                    .delete(&id)
                    .map_err(|error| (INVALID_PARAMS, error.to_string()))?;
                Ok(json!({}))
            }
            "session/set_config_option" => self.set_config_option(params),
            "_yi/unqueue" => {
                let asked: yi_types::acp_method::AcpUnqueueParams = method::parse(params);
                self.unqueue(params, Some(&asked.message_id))
            }
            "_yi/fork" => self.fork(params),
            "_yi/steer" | "_yi/rewind" | "_yi/plan" | "_yi/todo" | "_yi/stats"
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
            "_yi/steer" => {
                handle.checks.steer(&handle.session)?;
                let (_, images) = crate::replay::prompt_parts(params);
                let steer: AcpSteerParams = method::parse(params);
                let prompt =
                    yi_types::message::AgentMessage::user_input_with_images(&steer.text, images);
                handle.session.steer_message(prompt);
                Ok(method::empty())
            }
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
                if method::parse::<AcpPlanParams>(params).action == "submit" {
                    return submit_plan(&service, params);
                }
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
                let code = crate::cells::cell_code(params)?;
                let service = session
                    .kernel_service()
                    .ok_or((INTERNAL_ERROR, "no kernel is attached".to_owned()))?;
                let events = session.events_sender();
                self.spawn_user_cell(session_id, service, events, code)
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
            "_yi/why" => {
                let (session, _) = found?;
                Ok(crate::review::why(&session, &self.cwd, params))
            }
            "_yi/branch_diff" => {
                let (session, _) = found?;
                let root = crate::review::root(&session, &self.cwd);
                let value = serde_json::to_value(yi_runtime::environment::branch_diff(&root));
                Ok(value.unwrap_or(Value::Null))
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
            "_yi/goal" => {
                let (session, session_id) = found?;
                let service = session
                    .goal_service()
                    .ok_or((INTERNAL_ERROR, "no goal service is attached".to_owned()))?;
                // Blocks dispatch up to the check timeout — same class as
                // the ACP permission bridge's synchronous wait.
                let outcome = service.act(params.as_object().unwrap_or(&serde_json::Map::new()));
                match outcome {
                    Ok(goal) => {
                        if method::parse::<AcpGoalParams>(params).action != "get" {
                            self.emit_goal(&session_id, &goal);
                        }
                        Ok(method::goal(goal))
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
            .or_else(|| (self.defaults)().map(|defaults| defaults.model.context_window))
            .unwrap_or(0)
    }
}

/// Invariant: the daemon fans this worker's asks out to every attached client, so a submit
/// carries no principal and is never confirmed here: an administrative op is `NoConfirmer`.
fn submit_plan(
    service: &yi_runtime::plan::PlanService,
    params: &Value,
) -> Result<Value, (i64, String)> {
    let payload = params
        .as_object()
        .ok_or((INVALID_PARAMS, "params must be an object".to_owned()))?;
    yi_runtime::plan::authority::submit_request(service, payload, None)
        .map_err(|error| (INVALID_PARAMS, error))
}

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

pub fn run_acp(options: AcpOptions, runtime: tokio::runtime::Runtime) -> i32 {
    let schedules_root = yi_runtime::schedule::schedules_root(&options.session_dir);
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
        building: HashMap::new(),
        failed: HashMap::new(),
        closed: HashSet::new(),
        shows: HashSet::new(),
        opened: crate::turn::Opened::default(),
        lent: HashMap::new(),
        wake: line_tx.downgrade(),
        defaults: options.defaults,
        build: options.build,
        sink: Arc::clone(&sink),
        pending: Arc::clone(&pending),
        agent_version: options.agent_version,
        initialized: false,
        cwd: options.cwd,
        prompt_serial: 0,
    };
    runtime.block_on(async move {
        std::thread::spawn(move || {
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
                    let sender =
                        (pending.lock().ok()).and_then(|map| map.as_ref()?.get(id).cloned());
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
            // Incident: a bash ask in flight when stdin closed waited forever on a reply, and the
            // runtime's drop waited on that blocking task, so `yi acp` never exited (Linux asks).
            if let Ok(mut map) = pending.lock() {
                *map = None;
            }
        });
        while let Some(incoming) = line_rx.recv().await {
            let line = match incoming {
                attach::Incoming::Line(line) => line,
                attach::Incoming::Built(session_id) => {
                    state.reload(&session_id);
                    state.settle(&session_id);
                    continue;
                }
            };
            let frame = serde_json::from_str::<Value>(&line).ok();
            let Some(method) = frame
                .as_ref()
                .and_then(|frame| frame.get("method")?.as_str())
                .map(str::to_owned)
            else {
                respond(
                    &sink,
                    Value::Null,
                    Err((-32700, "parse error: not a JSON-RPC frame".to_owned())),
                );
                continue;
            };
            let params = frame
                .as_ref()
                .and_then(|frame| frame.get("params").cloned())
                .unwrap_or(Value::Null);
            let id = frame
                .as_ref()
                .and_then(|frame| frame.get("id").cloned())
                .filter(|id| !id.is_null());
            match id {
                Some(id) => {
                    let _span = yi_types::trace::span(format!("acp {method}"));
                    // The worker keeps serving after a prepared answer: the supervisor retires it by
                    // closing stdin, so a refusal it already sent stays true.
                    let outcome = match method.as_str() {
                        "session/prompt" => state.prompt(id.clone(), &params, false),
                        "_yi/queue" => state.prompt(id.clone(), &params, true),
                        "_yi/prepare_replace" => Some(Ok(state.prepare_replace().await)),
                        "_yi/restore" => Some(Ok(state.restore(&params))),
                        "_yi/rewrite" => state.rewrite(id.clone(), &params),
                        "_yi/suggest" => state.suggest(id.clone(), &params),
                        "_yi/slash" => state.slash(id.clone(), &params),
                        "_yi/host" => state.host(id.clone(), &params),
                        _ => Some(state.handle(&method, &params)),
                    };
                    if let Some(outcome) = outcome {
                        respond(&sink, id, outcome);
                    }
                }
                None if method == "session/cancel" => {
                    let _ = state.handle("session/cancel", &params);
                }
                None if method == yi_types::acp::TOOLS_WITHDRAWN_METHOD => {
                    state.withdraw(&params);
                }
                None if method == yi_types::acp_method::HOST_RELEASE_METHOD => {
                    state.host_requests.release(&params, &sink);
                }
                None => {}
            }
        }
        for handle in state.sessions.values() {
            handle.session.abort();
        }
        0
    })
}
