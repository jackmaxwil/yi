use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::process::Stdio;

use serde_json::{Value, json};
use tokio::process::{Child, ChildStdin};
use tokio::sync::mpsc;
use yi_runtime::post::Waiting;
use yi_runtime::slash::daemon_ledger_path;
use yi_types::acp::{DaemonLedger, DaemonLedgerEntry};
use yi_types::mail::Envelope;

use crate::method::params_of;
use yi_types::acp_method::AcpPinParams;

mod client;
pub(crate) mod handover;
mod host;
mod lend;
mod mail;
mod manage;
mod page;
mod peer;
mod pending;
mod pty;
mod push;
mod replay;
use client::{Origin, spawn_client};
mod settings;
mod show;
mod turns;
use mail::SUPERVISOR;
use turns::{opt_in, readers, without_turn};
pub struct DaemonOptions {
    pub socket: PathBuf,
    /// Arguments forwarded to every worker after `acp` (model, session-dir,
    /// yolo — the serve invocation's own surface).
    pub worker_args: Vec<String>,
    pub agent_version: String,
    /// Where the `config.json` the settings page reads and saves lives.
    pub home: PathBuf,
    /// Where the sessions and their `channels/` mailboxes live; the daemon polls the mailboxes.
    pub session_dir: PathBuf,
    /// `serve --adopt`: the listening socket is stdin, passed on by the server this one replaces.
    pub adopt: bool,
    /// The server runs the installed binary, so a client connecting after that file was replaced
    /// starts a handover onto it; a development build upgrades only when asked.
    pub upgrade_when_stale: bool,
    pub relay: Option<String>,
}

/// Invariant: a worker is served only when the daemon named in the variable is its parent; a
/// shell holding the variable, or any process the worker started, is a launcher.
pub fn served_worker() -> bool {
    let named = std::env::var(yi_types::SERVED_WORKER_VAR).ok();
    named.and_then(|pid| pid.parse::<u32>().ok()) == Some(std::os::unix::process::parent_id())
}

pub(crate) type ClientId = u64;

const CLIENT_QUEUE: usize = 4096;

pub(crate) enum Input {
    Client(ClientId, mpsc::Sender<String>, Origin),
    ClientLine(ClientId, Value),
    ClientClosed(ClientId),
    WorkerLine(String, u64, Value, String),
    WorkerNotification(String, u64, String, Option<String>, String),
    WorkerReply(String, Value),
    WorkerClosed(String, u64),
    SwapTimeout(String, u64, crate::swap::Stage),
    Mail(Vec<Waiting>),
    Answer(ClientId, String),
    PushDue(String, u64),
    Upgrade(handover::Trigger),
    Shutdown,
}

/// Asks parked for a detached session; past this the worker is refused
/// rather than left waiting.
const PARKED_MAX: usize = 8;

struct ClientRequest {
    client: ClientId,
    original: Value,
    root: String,
    resumed: Option<String>,
    /// The session a blocking `_yi/host` request holds a slot on, counted toward its client's cap.
    blocking: Option<String>,
    /// What a `session/new` or `session/resume` asked of the turn record, for its client alone.
    turns: Option<bool>,
    /// The session a prompt naming a schema went to: its run's record is its client's.
    schema: Option<String>,
    lends: Option<Value>,
}

pub(crate) struct Worker {
    pub(crate) child: Child,
    pub(crate) stdin: ChildStdin,
    pub(crate) generation: u64,
}

/// Per-session routing plus the unseen ledger (in-memory, survives detach not restart).
/// Attachment is a set, so one session can be watched from any number of terminals.
pub(crate) struct SessionEntry {
    pub(crate) root: String,
    pub(crate) attached: std::collections::HashSet<ClientId>,
    /// The attached clients that asked for turn records; every other one reads the old idle bytes.
    turns: HashSet<ClientId>,
    /// Each schema prompt the worker took, by message id, oldest first: its run's record goes
    /// to its client.
    schemas: std::collections::VecDeque<(String, ClientId)>,
    pub(crate) unseen: u64,
    pub(crate) last_state: Option<String>,
    pub(crate) last_event_ms: u64,
    pub(crate) name: Option<String>,
    pub(crate) pinned_ms: Option<u64>,
    /// Invariant: true only for a row the pre-attach path invented so a resume's replay
    /// could route. The worker's result confirms it; an unconfirmed row dies with its client.
    pub(crate) provisional: bool,
    /// Invariant: true only while the daemon started this session for a mailed request and no
    /// client has attached since, so its asks are refused instead of parked for nobody.
    headless: bool,
    owed: Vec<Envelope>,
    /// Invariant: true only while a live worker holds the session, never for a ledger row.
    loaded: bool,
}

impl SessionEntry {
    fn provisional(root: String) -> Self {
        Self {
            provisional: true,
            ..Self::new(root, None)
        }
    }

    pub(crate) fn new(root: String, attached: Option<ClientId>) -> Self {
        Self {
            root,
            attached: attached.into_iter().collect(),
            turns: HashSet::new(),
            schemas: std::collections::VecDeque::new(),
            unseen: 0,
            last_state: None,
            last_event_ms: 0,
            name: None,
            pinned_ms: None,
            provisional: false,
            headless: false,
            owed: Vec::new(),
            loaded: false,
        }
    }

    /// Invariant: no worker survives the daemon, so a stored `running` or
    /// `requires_action` is a turn that died; it reloads as idle.
    pub(crate) fn from_stored(stored: DaemonLedgerEntry) -> Self {
        Self {
            last_state: stored.last_state.map(|_| "idle".to_owned()),
            unseen: stored.unseen,
            last_event_ms: stored.last_event_ms,
            name: stored.name,
            pinned_ms: stored.pinned_ms,
            ..Self::new(stored.cwd, None)
        }
    }

    fn to_stored(&self) -> DaemonLedgerEntry {
        DaemonLedgerEntry {
            cwd: self.root.clone(),
            unseen: self.unseen,
            last_state: self.last_state.clone(),
            last_event_ms: self.last_event_ms,
            name: self.name.clone(),
            pinned_ms: self.pinned_ms,
            extra: BTreeMap::new(),
        }
    }
}
const PIN_USAGE: &str = "_yi/pin takes a sessionId and a bool pinned";

pub fn stopped_marker(socket: &std::path::Path) -> PathBuf {
    socket.with_extension("stopped")
}

fn invocation_marker(socket: &std::path::Path) -> PathBuf {
    socket.with_extension("invocation")
}

pub fn record_invocation(socket: &std::path::Path, worker_args: &[String]) -> std::io::Result<()> {
    std::fs::write(invocation_marker(socket), worker_args.join("\n"))
}

/// Invariant: only a deliberate stop refuses the restart; a console pinning nothing reuses the
/// dead daemon's recorded `serve_flags`, and one pinning other flags restarts under its own.
pub fn restart_flags(socket: &std::path::Path, flags: &[String]) -> Option<Vec<String>> {
    if stopped_marker(socket).exists() {
        return None;
    }
    match std::fs::read_to_string(invocation_marker(socket)) {
        Ok(recorded) if flags.is_empty() => Some(recorded.lines().map(str::to_owned).collect()),
        _ => Some(flags.to_vec()),
    }
}

fn spawn_ledger_writer(
    path: PathBuf,
) -> (
    std::sync::mpsc::Sender<DaemonLedger>,
    std::thread::JoinHandle<()>,
) {
    let (sender, snapshots) = std::sync::mpsc::channel::<DaemonLedger>();
    let writer = std::thread::spawn(move || {
        while let Ok(mut ledger) = snapshots.recv() {
            while let Ok(newer) = snapshots.try_recv() {
                ledger = newer;
            }
            if let Ok(text) = serde_json::to_string(&ledger) {
                let _written = yi_runtime::replace_file(&path, text.as_bytes());
            }
        }
    });
    (sender, writer)
}

fn load_ledger(
    socket: &std::path::Path,
    session_dir: &std::path::Path,
) -> HashMap<String, SessionEntry> {
    crate::ledger::load(socket, session_dir)
}

fn prompt_title(frame: &Value) -> Option<String> {
    let text = frame
        .pointer("/params/prompt")?
        .as_array()?
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join(" ");
    yi_runtime::session_store::session_title(&text)
}

#[expect(
    clippy::disallowed_methods,
    reason = "the ledger's timestamp is the job: when the last unattended update landed"
)]
pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Routes ACP v2 between clients (unix socket) and one worker per root (`yi acp` over
/// stdio). Workers outlive client connections, so schedulers fire with nobody attached.
pub(crate) struct Supervisor {
    pub(crate) options: DaemonOptions,
    ledger: std::sync::mpsc::Sender<DaemonLedger>,
    pub(crate) workers: HashMap<String, Worker>,
    pub(crate) clients: HashMap<ClientId, mpsc::Sender<String>>,
    origins: HashMap<ClientId, Origin>,
    pub(crate) sessions: HashMap<String, SessionEntry>,
    woken: HashSet<(String, String)>,
    requests: HashMap<u64, ClientRequest>,
    worker_requests: HashMap<String, pending::Held>,
    lenders: HashMap<String, (ClientId, Value)>,
    /// Worker-originated requests that arrived with no attached client, flushed on the next
    /// attach; without this the worker's synchronous asker blocks on an unseen answer.
    parked: HashMap<String, Vec<Value>>,
    next_request: u64,
    pub(crate) swap: crate::swap::Swaps,
    pub(crate) input: mpsc::UnboundedSender<Input>,
    settings_tail: Option<tokio::task::JoinHandle<()>>,
    cwd_from_disk: HashMap<String, Option<String>>,
    peers: Option<peer::Peers>,
    pushes: push::Pushes,
    terminals: pty::Terminals,
}
pub(crate) fn error_frame(id: Value, code: i64, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}).to_string()
}
pub(crate) fn result_frame(id: Value, result: Value) -> String {
    crate::update::result_envelope(id, result).to_string()
}

impl Supervisor {
    fn persist(&self) {
        let ledger = DaemonLedger {
            sessions: self
                .sessions
                .iter()
                .filter(|(_, entry)| !entry.provisional)
                .map(|(id, entry)| (id.clone(), entry.to_stored()))
                .collect(),
        };
        let _ = self.ledger.send(ledger);
    }

    fn pin(&mut self, client: ClientId, id: Option<Value>, frame: &Value) {
        let Some(id) = id else { return };
        let asked: AcpPinParams = crate::method::parse(params_of(frame));
        let answer = match asked.pinned {
            Some(pinned) => self.set_pin(frame, Some(pinned)),
            None => Err(PIN_USAGE),
        };
        let frame = match answer {
            Ok(at) => result_frame(id, crate::method::pin(at)),
            Err(why) => error_frame(id, -32602, why),
        };
        self.send_client(client, frame);
    }

    /// A session only the worker listed has no entry yet, so a pin's `cwd` makes one; `None`
    /// flips the pin, which is what `/pin` asks. The answer is when it was pinned, if it is.
    pub(crate) fn set_pin(
        &mut self,
        frame: &Value,
        pinned: Option<bool>,
    ) -> Result<Option<u64>, &'static str> {
        let asked: AcpPinParams = crate::method::parse(params_of(frame));
        let session_id = asked.session_id.ok_or(PIN_USAGE)?;
        if pinned != Some(false)
            && let Some(cwd) = asked.cwd
        {
            self.sessions
                .entry(session_id.clone())
                .or_insert_with(|| SessionEntry::new(cwd, None));
        } else {
            let _adopted = self.ensure_session(frame);
        }
        let entry = self
            .sessions
            .get_mut(&session_id)
            .ok_or("unknown sessionId")?;
        let pinned = pinned.unwrap_or(entry.pinned_ms.is_none());
        entry.pinned_ms = pinned.then(|| entry.pinned_ms.unwrap_or_else(now_ms));
        let at = entry.pinned_ms;
        self.persist();
        Ok(at)
    }

    async fn worker_for(&mut self, root: &str) -> Result<(), String> {
        if let Some(refused) = self.swap_refusal(root) {
            return Err(refused);
        }
        if self.workers.contains_key(root) {
            return Ok(());
        }
        self.spawn_worker(root)
    }

    async fn forward_to_worker(
        &mut self,
        root: &str,
        client: ClientId,
        id: Option<Value>,
        mut frame: Value,
    ) {
        if let Some((code, refused)) = self.refusal(root, &frame) {
            if let Some(original) = id {
                self.send_client(client, error_frame(original, code, &refused));
            }
            return;
        }
        if let Some(original) = id {
            self.next_request = self.next_request.wrapping_add(1);
            let rewritten = self.next_request;
            let resumed = (frame["method"] == "session/resume")
                .then(|| frame.pointer("/params/sessionId").and_then(Value::as_str))
                .flatten()
                .map(str::to_owned);
            let (turns, schema) = self.turn_asks(client, resumed.as_ref(), &mut frame);
            let lends = self.lend_through(client, &mut frame);
            let request = ClientRequest {
                client,
                original,
                root: root.to_owned(),
                resumed,
                blocking: host::blocking_session(&frame),
                turns,
                schema,
                lends,
            };
            self.requests.insert(rewritten, request);
            if let Some(map) = frame.as_object_mut() {
                map.insert("id".to_owned(), json!(format!("sup_{rewritten}")));
            }
        }
        if !self.write_worker(root, frame.to_string()).await {
            self.handle_worker_closed(root.to_owned());
        }
    }

    async fn handle_client_line(&mut self, client: ClientId, frame: Value) {
        let id = frame.get("id").cloned();
        let method = frame
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        // A frame with an id and no method is a response to a
        // worker-originated request (the permission bridge).
        if method.is_empty() {
            if let Some(request_id) = id.as_ref().and_then(Value::as_str) {
                let shown = ["show_", "handoff_"]
                    .iter()
                    .any(|kind| request_id.starts_with(kind));
                let held = self.worker_requests.get(request_id);
                let foreign = held
                    .and_then(|held| held.only)
                    .is_some_and(|only| only != client);
                let asked = if (frame.get("error").is_some() && shown) || foreign {
                    None
                } else {
                    self.worker_requests.remove(request_id)
                };
                if let Some(held) = asked {
                    self.forward_response_to_worker(&held.root, frame).await;
                }
            }
            return;
        }
        match method.as_str() {
            "initialize" => {
                let Some(id) = id else { return };
                // Invariant: a probe is a read-only health check (`yi doctor`) and moves nothing.
                let probe = frame.pointer("/params/_meta/yi/probe") == Some(&Value::Bool(true));
                let stays = probe || self.swap.pending.is_some();
                if self.options.upgrade_when_stale && !stays && self.swap.image.stale().is_some() {
                    let connect = handover::Trigger::Connect(client, id, frame);
                    let _queued = self.input.send(Input::Upgrade(connect));
                    return;
                }
                self.initialize(client, id, &frame);
            }
            "session/new" | "session/resume" => {
                if let Some(refused) = self.lease_refusal(client, &frame) {
                    if let Some(id) = id {
                        self.send_client(client, error_frame(id, -32602, refused));
                    }
                    return;
                }
                let root = frame
                    .pointer("/params/cwd")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| self.root_of(&frame));
                let Some(root) = root else {
                    if let Some(id) = id {
                        self.send_client(
                            client,
                            error_frame(id, -32602, "missing cwd and unknown sessionId"),
                        );
                    }
                    return;
                };
                if method == "session/new" && self.refuses_missing(client, id.as_ref(), &root) {
                    return;
                }
                if let Err(error) = self.worker_for(&root).await {
                    if let Some(id) = id {
                        self.send_client(client, error_frame(id, -32603, &error));
                    }
                    return;
                }
                // Attach BEFORE forwarding: a resume's replay notifications stream ahead of
                // its response and must route here, not into the unseen ledger.
                if let Some(session_id) = frame
                    .pointer("/params/sessionId")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                {
                    self.sessions
                        .entry(session_id.clone())
                        .or_insert_with(|| SessionEntry::provisional(root.clone()))
                        .attached
                        .insert(client);
                    self.flush_parked(&session_id, client);
                }
                self.forward_to_worker(&root, client, id, frame).await;
            }
            "session/list" => {
                // A row whose file went is dropped, unless a worker, a client or a resume still
                // holds the session: the deferred open has no file yet and must keep routing.
                let present = yi_runtime::session_files::ids(&self.options.session_dir);
                let before = self.sessions.len();
                self.sessions.retain(|id, entry| {
                    present.contains(id)
                        || entry.loaded
                        || entry.provisional
                        || !entry.attached.is_empty()
                });
                if self.sessions.len() != before {
                    self.persist();
                }
                // With a cwd the list is the worker's persisted repo; without
                // one it is the daemon's live map plus the unseen ledger.
                if let Some(root) = frame
                    .pointer("/params/cwd")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                {
                    if let Err(error) = self.worker_for(&root).await {
                        if let Some(id) = id {
                            self.send_client(client, error_frame(id, -32603, &error));
                        }
                        return;
                    }
                    self.forward_to_worker(&root, client, id, frame).await;
                    return;
                }
                let Some(id) = id else { return };
                let list = crate::method::daemon_session_list(crate::method::daemon_listed(
                    &self.sessions,
                ));
                self.send_client(client, result_frame(id, list));
            }
            "_yi/shutdown" => {
                if let Some(id) = id {
                    self.send_client(client, result_frame(id, crate::method::empty()));
                }
                let _ = std::fs::write(stopped_marker(&self.options.socket), b"");
                let _ = self.input.send(Input::Shutdown);
            }
            "_yi/pending" => self.pending(client, id, &frame),
            "_yi/seen" => self.mark_seen(client, id, &frame),
            "_yi/pin" => self.pin(client, id, &frame),
            "_yi/settings" | "_yi/set_default" => self.settings(client, id, &method, &frame),
            "_yi/ext_list" | "_yi/ext_act" => self.manage(client, id, &method, &frame),
            "_yi/local" => self.local(client, id, &frame),
            yi_types::workspace::WORKSPACES_METHOD => self.workspaces(client, id, &frame),
            yi_types::workspace::FOLDERS_METHOD => self.folders(client, id, &frame),
            "_yi/open" => self.open(client, id, &frame),
            "_yi/worker_replace" => self.replace(client, id, &frame, false).await,
            "_yi/pair_code" | "_yi/relay_status" => self.relay_request(client, id, &frame),
            "_yi/unpair" => self.unpair(client, id, &frame),
            "_yi/push_register" | "_yi/push_forget" => {
                self.push_request(client, id, &method, &frame);
            }
            method if self.pty(client, id.as_ref(), method, &frame) => {}
            "_yi/slash" if self.app_slash(client, id.as_ref(), &frame).await => {}
            "_yi/host" => self.host(client, id, frame).await,
            verb if page::VERBS.contains(&verb) => self.page(client, id, &method, frame).await,
            // The worker's own ids name what it releases; a client's release is not the daemon's.
            yi_types::acp_method::HOST_RELEASE_METHOD => {}
            yi_types::acp::TOOLS_WITHDRAWN_METHOD => self.refuse_withdrawal(client, id),
            _ => self.route_session_frame(client, id, &method, frame).await,
        }
    }

    /// One event of the main loop; a handover pumps the same events through here.
    pub(crate) async fn step(&mut self, event: Input) {
        match event {
            Input::Client(client, sink, origin) => self.register(client, sink, origin),
            Input::ClientLine(client, _) if !self.clients.contains_key(&client) => {}
            Input::ClientLine(client, frame) => {
                let _span = yi_types::trace::span(format!(
                    "daemon client {}",
                    frame
                        .get("method")
                        .and_then(Value::as_str)
                        .unwrap_or("response")
                ));
                self.handle_client_line(client, frame).await;
            }
            Input::ClientClosed(client) => self.handle_client_closed(client).await,
            Input::WorkerLine(root, generation, frame, line) => {
                if !self.serves(&root, generation) {
                    return;
                }
                let _span = yi_types::trace::span(format!(
                    "daemon worker {}",
                    frame
                        .get("method")
                        .and_then(Value::as_str)
                        .unwrap_or("response")
                ));
                if crate::swap::is_reply(&frame) {
                    self.swap_reply(&root, &frame).await;
                } else {
                    self.handle_worker_line(root, frame, line);
                }
            }
            Input::WorkerNotification(root, generation, session_id, to, line) => {
                if self.serves(&root, generation) {
                    let _span = yi_types::trace::span("daemon worker session/update");
                    self.relay_notification(root, session_id, to, line);
                }
            }
            Input::WorkerReply(root, frame) => {
                self.forward_response_to_worker(&root, frame).await;
            }
            Input::WorkerClosed(root, generation) => {
                if self.swap_closing(&root, generation) {
                    self.swap_exited(&root).await;
                } else if self.swap_restoring(&root, generation) {
                    self.fall_back(&root, "it exited before restoring").await;
                } else if self.serves(&root, generation) {
                    self.handle_worker_closed(root);
                }
            }
            Input::SwapTimeout(root, id, stage) => self.swap_timeout(&root, id, stage).await,
            Input::Mail(waiting) => self.wake(waiting).await,
            Input::Answer(client, line) => self.send_client(client, line),
            Input::PushDue(session_id, number) => self.push_due(session_id, number),
            Input::Upgrade(_) | Input::Shutdown => {}
        }
    }

    async fn route_session_frame(
        &mut self,
        client: ClientId,
        id: Option<Value>,
        method: &str,
        frame: Value,
    ) {
        let Some(root) = self.ensure_session(&frame) else {
            if let Some(id) = id {
                self.send_client(client, error_frame(id, -32602, "unknown sessionId"));
            }
            return;
        };
        if let Err(error) = self.worker_for(&root).await {
            if let Some(id) = id {
                self.send_client(client, error_frame(id, -32603, &error));
            }
            return;
        }
        if let Some(session_id) = frame
            .pointer("/params/sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned)
            && let Some(entry) = self.sessions.get_mut(&session_id)
        {
            entry.attached.insert(client);
            turns::closing(entry, client, method);
            if entry.name.is_none() && method == "session/prompt" {
                entry.name = prompt_title(&frame);
                self.persist();
            }
            self.flush_parked(&session_id, client);
        }
        self.forward_to_worker(&root, client, id, frame).await;
    }

    fn root_of(&mut self, frame: &Value) -> Option<String> {
        let session_id = frame.pointer("/params/sessionId").and_then(Value::as_str)?;
        if let Some(root) = self
            .sessions
            .get(session_id)
            .map(|entry| entry.root.clone())
        {
            return Some(root);
        }
        if let Some(cached) = self.cwd_from_disk.get(session_id) {
            return cached.clone();
        }
        let found = yi_runtime::history::session_cwd(&self.options.session_dir, session_id)
            .map(|cwd| cwd.to_string_lossy().into_owned());
        self.cwd_from_disk
            .insert(session_id.to_owned(), found.clone());
        found
    }

    /// Invariant: a stored session absent from the ledger gets a row before its updates stream.
    fn ensure_session(&mut self, frame: &Value) -> Option<String> {
        let root = self.root_of(frame)?;
        if let Some(id) = frame.pointer("/params/sessionId").and_then(Value::as_str)
            && !self.sessions.contains_key(id)
        {
            self.sessions
                .insert(id.to_owned(), SessionEntry::new(root.clone(), None));
            self.persist();
        }
        Some(root)
    }

    async fn forward_response_to_worker(&mut self, root: &str, frame: Value) {
        if self.swap_refusal(root).is_some() {
            return;
        }
        if !self.write_worker(root, frame.to_string()).await {
            self.handle_worker_closed(root.to_owned());
        }
    }

    fn handle_worker_line(&mut self, root: String, mut frame: Value, line: String) {
        let method = frame
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if method.is_empty() {
            let Some(rewritten) = frame
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| id.strip_prefix("sup_"))
                .and_then(|id| id.parse::<u64>().ok())
            else {
                return;
            };
            let Some(ClientRequest {
                client,
                original,
                root: request_root,
                resumed,
                turns,
                schema,
                lends,
                ..
            }) = self.requests.remove(&rewritten)
            else {
                return;
            };
            let answered = frame.get("result").is_some();
            self.schema_taken(&frame, schema, client);
            let viewer = (client != SUPERVISOR).then_some(client);
            if client == SUPERVISOR && !answered {
                return self.forget_failed_wake(resumed, &frame);
            }
            if let Some(session_id) = frame
                .pointer("/result/sessionId")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or(resumed.filter(|_| answered))
            {
                let name = frame
                    .pointer("/result/_meta/yi/name")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                match self.sessions.get_mut(&session_id) {
                    Some(entry) => {
                        entry.root = request_root;
                        entry.attached.extend(viewer);
                        opt_in(entry, viewer, turns);
                        entry.provisional = false;
                        entry.loaded = true;
                        entry.name = name.or(entry.name.take());
                    }
                    None => {
                        let mut entry = SessionEntry::new(request_root, viewer);
                        (entry.name, entry.loaded) = (name, true);
                        opt_in(&mut entry, viewer, turns);
                        self.sessions.insert(session_id.clone(), entry);
                    }
                }
                self.persist();
                self.lent(client, &session_id, lends);
                // Anything the worker said between attaching and answering waited for this.
                if client != SUPERVISOR {
                    self.flush_parked(&session_id, client);
                }
            }
            if let Some(map) = frame.as_object_mut() {
                map.insert("id".to_owned(), original);
            }
            self.send_client(client, frame.to_string());
            return;
        }
        // A show is relayed or refused here and now; any other request is held until a client
        // answers it or the worker closes it.
        if self.page_note(&method, &frame, &line) || self.worker_asked(&root, &frame, &line) {
            return;
        }
        self.hold_request(&root, &method, &frame);
        let session_id = frame
            .pointer("/params/sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let Some(session_id) = session_id else { return };
        let state = frame
            .pointer("/params/update")
            .filter(|update| {
                update.get("sessionUpdate").and_then(Value::as_str) == Some("state_update")
            })
            .and_then(|update| update.get("state"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let Some(entry) = self.sessions.get_mut(&session_id) else {
            if frame.get("id").is_none() {
                let queue = self.parked.entry(session_id).or_default();
                if queue.len() < PARKED_MAX {
                    queue.push(frame);
                }
            }
            return;
        };
        let transition = state.is_some();
        let turned = push::turned(entry.last_state.as_deref(), &frame);
        let owed = mail::owed_by_ask(entry, &method, &frame, state.as_deref());
        if let Some(state) = state {
            entry.last_event_ms = now_ms();
            entry.last_state = Some(state);
        }
        let named = frame
            .pointer("/params/update")
            .filter(|update| {
                update.get("sessionUpdate").and_then(Value::as_str) == Some("_yi/name")
            })
            .and_then(|update| update.get("name"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let renamed = named.is_some();
        if named.is_some() {
            entry.name = named;
        }
        if transition && entry.attached.is_empty() {
            entry.unseen = entry.unseen.saturating_add(1);
        }
        let watchers: Vec<ClientId> = entry.attached.iter().copied().collect();
        turns::dropped(entry, &frame);
        let bare = without_turn(&frame).map(|bare| (bare.to_string(), readers(entry, &frame)));
        if transition || renamed {
            self.persist();
        }
        self.arm_push(&session_id, turned);
        if let Some(owed) = owed {
            return self.refuse_ask(root, &session_id, &frame, &owed);
        }
        if watchers.is_empty() {
            return;
        }
        // Fan out to every watcher; for a worker-originated request the first answer wins
        // and the stale ids of the rest fall out of `worker_requests` with it.
        self.mark_sent(frame.get("id").and_then(Value::as_str), &watchers);
        for client in watchers {
            match &bare {
                Some((bare, turns)) if !turns.contains(&client) => {
                    self.send_client(client, bare.clone());
                }
                _ => self.send_client(client, line.clone()),
            }
        }
    }

    fn handle_worker_closed(&mut self, root: String) {
        if let Some(mut worker) = self.workers.remove(&root) {
            let _reap = worker.child.start_kill();
        }
        let dead: Vec<u64> = self
            .requests
            .iter()
            .filter(|(_, request)| request.root == root)
            .map(|(id, _)| *id)
            .collect();
        for id in dead {
            if let Some(request) = self.requests.remove(&id) {
                let exited = error_frame(request.original, -32603, "worker exited");
                self.send_client(request.client, exited);
            }
        }
        self.tell_exited(&root);
        self.worker_requests.retain(|_, held| held.root != root);
        let sessions = &self.sessions;
        (self.lenders).retain(|id, _| sessions.get(id).is_some_and(|entry| entry.root != root));
        // Invariant: a pin outlives its worker, or the next persist writes the ledger without it.
        self.sessions
            .retain(|_, entry| entry.root != root || entry.pinned_ms.is_some());
        for entry in self.sessions.values_mut().filter(|e| e.root == root) {
            entry.attached.clear();
            entry.turns.clear();
            entry.schemas.clear();
            entry.loaded = false;
            entry.last_state = entry.last_state.take().map(|_| "idle".to_owned());
        }
        self.parked
            .retain(|id, _| self.sessions.get(id).is_some_and(|e| e.root != root));
        self.abandon_swap(&root, "the worker exited");
    }

    async fn handle_client_closed(&mut self, client: ClientId) {
        self.clients.remove(&client);
        self.page_left(client).await;
        self.swap.versions.remove(&client);
        self.lender_left(client);
        for entry in self.sessions.values_mut() {
            entry.attached.remove(&client);
            turns::forget(entry, client);
        }
        self.drop_unconfirmed();
        let mut gone: Vec<(u64, ClientRequest)> = (self.requests)
            .extract_if(|_, request| request.client == client)
            .collect();
        gone.sort_unstable_by_key(|(id, _)| *id);
        self.release_host(gone).await;
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "the daemon is the one place the CLI forks itself; the console only connects"
)]
pub fn spawn_detached(socket: &std::path::Path, worker_args: &[String]) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    std::process::Command::new(std::env::current_exe()?)
        .arg("serve")
        .arg("--socket")
        .arg(socket)
        .args(worker_args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(drop)
}

pub fn run_daemon(options: DaemonOptions, runtime: tokio::runtime::Runtime) -> i32 {
    runtime.block_on(async move {
        let listener = match handover::listen(&options) {
            Ok(listener) => listener,
            Err(running) if running.is_empty() => {
                eprintln!("daemon already running at {}", options.socket.display());
                return 0;
            }
            Err(error) => {
                eprintln!("{error}");
                return 1;
            }
        };
        let _stopped = std::fs::remove_file(stopped_marker(&options.socket));
        let _recorded = record_invocation(&options.socket, &options.worker_args);
        let (input_tx, mut input_rx) = mpsc::unbounded_channel::<Input>();
        let (ledger, ledger_writer) = spawn_ledger_writer(daemon_ledger_path(&options.socket));
        let adopt = options.adopt;
        let mut supervisor = Supervisor {
            sessions: load_ledger(&options.socket, &options.session_dir),
            woken: HashSet::new(),
            cwd_from_disk: HashMap::new(),
            options,
            ledger,
            workers: HashMap::new(),
            clients: HashMap::new(),
            origins: HashMap::new(),
            requests: HashMap::new(),
            worker_requests: HashMap::new(),
            lenders: HashMap::new(),
            parked: HashMap::new(),
            settings_tail: None,
            next_request: 0,
            swap: crate::swap::Swaps::default(),
            peers: None,
            pushes: push::Pushes::default(),
            terminals: pty::Terminals::default(),
            input: input_tx.clone(),
        };
        supervisor
            .swap
            .image
            .pin(&supervisor.options.socket, !adopt);
        let mut served = handover::Served::new(listener, ledger_writer);
        supervisor.peers = peer::Peers::start(&supervisor.options, &served.next_client, &input_tx);
        handover::adopt(&mut supervisor, &mut input_rx, adopt).await;
        mail::poll(&supervisor.options.session_dir, input_tx.clone());
        if let Err(error) = served.accept(input_tx.clone()) {
            eprintln!(
                "error: cannot accept on {}: {error}",
                supervisor.options.socket.display()
            );
            return 1;
        }
        let (mut handed_over, mut stop) = (false, crate::stop::Stop::listen());
        loop {
            let event = tokio::select! {
                event = input_rx.recv() => event,
                _ = stop.next() => {
                    let _ = std::fs::write(stopped_marker(&supervisor.options.socket), b"");
                    None
                }
            };
            let Some(event) = event else { break };
            match event {
                Input::Upgrade(trigger) => {
                    let upgrade =
                        handover::upgrade(&mut supervisor, &mut input_rx, &mut served, trigger);
                    if upgrade.await {
                        handed_over = true;
                        break;
                    }
                }
                Input::Shutdown => break,
                event => supervisor.step(event).await,
            }
        }
        supervisor.clients.clear();
        let workers = supervisor.workers.drain().map(|(_, worker)| worker.child);
        let settle = if handed_over {
            std::time::Duration::ZERO
        } else {
            crate::stop::SETTLE
        };
        let code = crate::stop::settle(workers.collect(), settle, &mut stop).await;
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let socket = supervisor.options.socket.clone();
        supervisor.swap.image.unpin();
        drop(supervisor);
        if let Some(writer) = served.writer.take() {
            let _flushed = writer.join();
        }
        // Invariant: after a handover the path and the socket are the successor's.
        if !handed_over {
            let _ = std::fs::remove_file(&socket);
        }
        code
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;
    use yi_runtime::post::Waiting;

    #[test]
    fn the_ledger_writer_lands_the_newest_snapshot_and_flushes_on_close() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("yi-ledger-writer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let path = dir.join("daemon.ledger.json");
        let (ledger, writer) = spawn_ledger_writer(path.clone());
        for unseen in 0..200 {
            let entry = DaemonLedgerEntry {
                cwd: "/repo".to_owned(),
                unseen,
                last_state: None,
                last_event_ms: 0,
                name: None,
                pinned_ms: None,
                extra: BTreeMap::new(),
            };
            let sessions = std::iter::once(("s1".to_owned(), entry)).collect();
            ledger
                .send(DaemonLedger { sessions })
                .map_err(|error| error.to_string())?;
        }
        drop(ledger);
        writer.join().map_err(|_| "writer panicked".to_owned())?;
        let text = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
        let stored: DaemonLedger =
            serde_json::from_str(&text).map_err(|error| error.to_string())?;
        assert_eq!(
            stored.sessions.get("s1").map(|entry| entry.unseen),
            Some(199)
        );
        assert!(
            !path.with_extension("json.tmp").exists(),
            "the temp file was renamed"
        );
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// Dies with a list naming a conversation whose file a shell deleted, or dropping one whose
    /// file is still there.
    #[test]
    fn only_a_stored_row_whose_file_is_still_there_reloads() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("yi-ledger-load-{}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let socket = dir.join("daemon.sock");
        let sessions = dir.join("sessions");
        std::fs::create_dir_all(sessions.join("proj")).map_err(|error| error.to_string())?;
        std::fs::write(sessions.join("proj/1_kept.jsonl"), "")
            .map_err(|error| error.to_string())?;
        let (ledger, writer) = spawn_ledger_writer(daemon_ledger_path(&socket));
        let entry = |cwd: &str| DaemonLedgerEntry {
            cwd: cwd.to_owned(),
            unseen: 0,
            last_state: None,
            last_event_ms: 0,
            name: None,
            pinned_ms: None,
            extra: BTreeMap::new(),
        };
        ledger
            .send(DaemonLedger {
                sessions: [
                    ("kept".to_owned(), entry("/repo")),
                    ("gone".to_owned(), entry("/repo")),
                ]
                .into_iter()
                .collect(),
            })
            .map_err(|error| error.to_string())?;
        drop(ledger);
        writer.join().map_err(|_| "writer panicked".to_owned())?;
        let rows = crate::ledger::load(&socket, &sessions);
        assert_eq!(rows.keys().collect::<Vec<_>>(), ["kept"]);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// A supervisor with no worker, its pinned and unpinned `/repo` rows mid-turn for client 7.
    pub(super) fn supervisor_with_rows() -> Supervisor {
        let (ledger, _stored) = std::sync::mpsc::channel();
        let (input, _inputs) = mpsc::unbounded_channel();
        let mut supervisor = Supervisor {
            options: DaemonOptions {
                socket: PathBuf::new(),
                worker_args: Vec::new(),
                agent_version: String::new(),
                home: PathBuf::new(),
                session_dir: PathBuf::new(),
                adopt: false,
                upgrade_when_stale: false,
                relay: None,
            },
            ledger,
            workers: HashMap::new(),
            clients: HashMap::new(),
            origins: HashMap::new(),
            sessions: HashMap::new(),
            woken: HashSet::new(),
            cwd_from_disk: HashMap::new(),
            requests: HashMap::new(),
            worker_requests: HashMap::new(),
            lenders: HashMap::new(),
            parked: HashMap::new(),
            settings_tail: None,
            next_request: 0,
            swap: crate::swap::Swaps::default(),
            peers: None,
            pushes: push::Pushes::default(),
            terminals: pty::Terminals::default(),
            input,
        };
        for (id, pinned_ms) in [("pinned", Some(1)), ("loose", None)] {
            let mut entry = SessionEntry::new("/repo".to_owned(), Some(7));
            (entry.last_state, entry.pinned_ms) = (Some("running".to_owned()), pinned_ms);
            supervisor.sessions.insert(id.to_owned(), entry);
        }
        supervisor
    }
    async fn failure_letter(channels: &std::path::Path, request: &str) -> Result<Value, String> {
        let mailbox = yi_runtime::schedule::channel::Channel::at(channels.join("mail-asker.jsonl"));
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if let Some(letter) = mailbox
                    .entries()
                    .into_iter()
                    .map(|entry| entry.data)
                    .find(|data| data["inReplyTo"] == request)
                {
                    return letter;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .map_err(|_| format!("no failure letter answered {request}"))
    }

    /// A client sees a worker's update as the worker wrote it; a re-serialized relay would
    /// reorder keys and respace the line.
    #[test]
    fn a_plain_update_reaches_an_attached_client_byte_for_byte() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        let (sink, mut seen) = mpsc::channel(4);
        supervisor.clients.insert(7, sink);
        let line = r#"{"params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"text":"h\u00e9 "}},"sessionId":"pinned"},"jsonrpc":"2.0", "method":"session/update"}"#;
        supervisor.relay_notification(
            "/repo".to_owned(),
            "pinned".to_owned(),
            None,
            line.to_owned(),
        );
        assert_eq!(seen.try_recv().map_err(|e| e.to_string())?, line);
        Ok(())
    }

    /// Dies with a client that asked for no turn record reading anything but the bytes the worker
    /// wrote for an idle update with no record, while the client that asked reads the record.
    #[test]
    fn only_the_client_that_asked_reads_the_turn_record() -> Result<(), String> {
        use yi_types::event::AgentEvent;
        let mut supervisor = supervisor_with_rows();
        let (asked, mut asked_seen) = mpsc::channel(4);
        let (plain, mut plain_seen) = mpsc::channel(4);
        supervisor.clients.extend([(7, asked), (8, plain)]);
        if let Some(entry) = supervisor.sessions.get_mut("pinned") {
            entry.attached.insert(8);
            entry.turns.insert(7);
        }
        let end = AgentEvent::AgentEnd {
            messages: Vec::new(),
            reason: None,
        };
        let idle = || crate::update::to_updates(&end, &mut crate::update::IdMap::default());
        let old = (idle().pop()).map(|update| crate::update::update_notification("pinned", update));
        let mut updates = idle();
        let line: Value = serde_json::from_str(
            include_str!("../../types/tests/fixtures/acp/turn/idle-v1.jsonl")
                .lines()
                .next()
                .ok_or("no fixture")?,
        )
        .map_err(|error| error.to_string())?;
        let turn = serde_json::from_value(line["params"]["update"]["_meta"]["yi"]["turn"].clone())
            .map_err(|error| error.to_string())?;
        updates
            .iter_mut()
            .for_each(|update| crate::update::with_turn(update, &turn));
        let frame = (updates.pop())
            .map(|update| crate::update::update_notification("pinned", update))
            .ok_or("no idle")?;
        supervisor.handle_worker_line("/repo".to_owned(), frame.clone(), frame.to_string());
        assert_eq!(asked_seen.try_recv().ok(), Some(frame.to_string()));
        assert_eq!(plain_seen.try_recv().ok(), old.map(|old| old.to_string()));
        Ok(())
    }

    /// `pinned`'s idle update with a record naming `ids`, and the bytes a run nobody asked about writes.
    fn idle_naming(session: &str, ids: &[&str]) -> Result<(Value, String), String> {
        use yi_types::event::AgentEvent;
        let end = AgentEvent::AgentEnd {
            messages: Vec::new(),
            reason: None,
        };
        let idle = || crate::update::to_updates(&end, &mut crate::update::IdMap::default());
        let bare = (idle().pop()).map(|update| crate::update::update_notification(session, update));
        let line: Value = serde_json::from_str(
            include_str!("../../types/tests/fixtures/acp/turn/idle-v1.jsonl")
                .lines()
                .next()
                .ok_or("no fixture")?,
        )
        .map_err(|error| error.to_string())?;
        let mut turn: yi_types::acp_update::AcpTurn =
            serde_json::from_value(line["params"]["update"]["_meta"]["yi"]["turn"].clone())
                .map_err(|error| error.to_string())?;
        turn.message_ids = ids.iter().map(|id| (*id).to_owned()).collect();
        let mut updates = idle();
        updates
            .iter_mut()
            .for_each(|update| crate::update::with_turn(update, &turn));
        let frame = (updates.pop())
            .map(|update| crate::update::update_notification(session, update))
            .ok_or("no idle")?;
        Ok((frame, bare.ok_or("no bare idle")?.to_string()))
    }

    fn ask(supervisor: &mut Supervisor, at: u64, turns: Option<bool>, schema: Option<&str>) {
        let request = ClientRequest {
            client: 7,
            original: json!(format!("r{at}")),
            root: "/repo".to_owned(),
            resumed: turns.map(|_| "pinned".to_owned()),
            blocking: None,
            turns,
            schema: schema.map(str::to_owned),
            lends: None,
        };
        supervisor.requests.insert(at, request);
    }

    /// Dies with a record the worker wrote before the client attached reaching a client that
    /// never asked for one: the parked idle update is flushed to it bare.
    #[test]
    fn a_parked_record_reaches_a_client_that_asked_for_none_bare() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        let (plain, mut seen) = mpsc::channel(4);
        supervisor.clients.insert(8, plain);
        let (frame, bare) = idle_naming("fresh", &["msg_p1"])?;
        supervisor.handle_worker_line("/repo".to_owned(), frame.clone(), frame.to_string());
        let entry = SessionEntry::new("/repo".to_owned(), Some(8));
        supervisor.sessions.insert("fresh".to_owned(), entry);
        supervisor.flush_parked("fresh", 8);
        assert_eq!(seen.try_recv().ok(), Some(bare));
        Ok(())
    }

    /// Dies with a client's plain resume, or its close, leaving it reading the records it asked
    /// for on an earlier open of the session.
    #[test]
    fn a_plain_resume_or_a_close_ends_a_clients_record() -> Result<(), String> {
        for ends in ["session/resume", "session/close"] {
            let mut supervisor = supervisor_with_rows();
            let (client, mut seen) = mpsc::channel(4);
            supervisor.clients.insert(7, client);
            if let Some(entry) = supervisor.sessions.get_mut("pinned") {
                entry.turns.insert(7);
            }
            if ends == "session/resume" {
                ask(&mut supervisor, 1, Some(false), None);
                let reply = json!({"jsonrpc": "2.0", "id": "sup_1", "result": {}});
                supervisor.handle_worker_line("/repo".to_owned(), reply.clone(), reply.to_string());
                seen.try_recv().map_err(|error| error.to_string())?;
            } else if let Some(entry) = supervisor.sessions.get_mut("pinned") {
                super::turns::closing(entry, 7, ends);
            }
            let (frame, bare) = idle_naming("pinned", &["msg_p1"])?;
            supervisor.handle_worker_line("/repo".to_owned(), frame.clone(), frame.to_string());
            assert_eq!(seen.try_recv().ok(), Some(bare), "after {ends}");
        }
        Ok(())
    }

    /// Dies with a schema prompt opting its client in past its own run: the record of that run
    /// reaches it, the next run's does not.
    #[test]
    fn a_schema_prompt_opts_its_client_in_for_its_own_run_only() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        let (client, mut seen) = mpsc::channel(4);
        supervisor.clients.insert(7, client);
        ask(&mut supervisor, 1, None, Some("pinned"));
        let reply = json!({"jsonrpc": "2.0", "id": "sup_1", "result": {"messageId": "msg_p9"}});
        supervisor.handle_worker_line("/repo".to_owned(), reply.clone(), reply.to_string());
        seen.try_recv().map_err(|error| error.to_string())?;
        for (ids, own) in [(["msg_p9"], true), (["msg_p10"], false)] {
            let (frame, bare) = idle_naming("pinned", &ids)?;
            supervisor.handle_worker_line("/repo".to_owned(), frame.clone(), frame.to_string());
            let want = if own { frame.to_string() } else { bare };
            assert_eq!(seen.try_recv().ok(), Some(want), "{ids:?}");
        }
        Ok(())
    }

    /// Dies when a paired device can start an app on the host's screen: a phone in another city
    /// asking `_yi/open` is told why, while a client of the host's own socket is not refused.
    #[tokio::test]
    async fn a_peers_open_is_refused_by_name_and_a_local_clients_is_not() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        let ((far, mut far_seen), (near, mut near_seen)) = (mpsc::channel(4), mpsc::channel(4));
        supervisor.clients.extend([(7, far), (8, near)]);
        supervisor
            .origins
            .insert(7, Origin::Peer("phone".to_owned()));
        supervisor.origins.insert(8, Origin::Local);
        let open = json!({"jsonrpc": "2.0", "id": 1, "method": "_yi/open", "params": {"name": "nope", "text": ""}});
        supervisor.handle_client_line(7, open.clone()).await;
        supervisor.handle_client_line(8, open).await;
        let refused = far_seen.try_recv().map_err(|error| error.to_string())?;
        assert!(
            refused.contains("refused for phone, a paired device"),
            "{refused}"
        );
        assert!(near_seen.try_recv().is_err(), "a local client was refused");
        Ok(())
    }

    fn home_pairing(label: &str, device: Option<&str>) -> Result<PathBuf, String> {
        let home = std::env::temp_dir().join(format!("yi-peer-{label}-{}", std::process::id()));
        let _fresh = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join(".yi")).map_err(|error| error.to_string())?;
        if let Some(device) = device {
            let key = "24".repeat(32);
            let file = format!(
                r#"{{"version":1,"clients":{{"{device}":{{"key":"{key}","pairedMs":1}}}}}}"#
            );
            std::fs::write(home.join(".yi/paired.json"), file)
                .map_err(|error| error.to_string())?;
        }
        Ok(home)
    }

    /// Dies when a device the daemon dropped keeps running its requests as a local client: the
    /// relay leaves the device-to-host direction open, so a line after the drop reaches `step`.
    #[tokio::test]
    async fn a_dropped_peers_later_line_is_still_refused() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        supervisor.options.home = home_pairing("late", Some("phone"))?;
        let (input, mut answers) = mpsc::unbounded_channel();
        supervisor.input = input;
        let (sink, _seen) = mpsc::channel(4);
        supervisor
            .step(Input::Client(7, sink, Origin::Peer("phone".to_owned())))
            .await;
        supervisor.step(Input::ClientClosed(7)).await;
        let open = json!({"jsonrpc": "2.0", "id": 1, "method": "_yi/open", "params": {"name": "x", "text": ""}});
        supervisor.step(Input::ClientLine(7, open)).await;
        let wait = std::time::Duration::from_secs(2);
        while let Ok(Some(event)) = tokio::time::timeout(wait, answers.recv()).await {
            assert!(
                !matches!(event, Input::Answer(7, _)),
                "a dropped peer's line ran as a local client"
            );
        }
        Ok(())
    }

    /// Dies when a peer's reader keeps forwarding lines after the daemon dropped its sink: it must
    /// stop at the next line, not leave a handler for the supervisor to remember to refuse.
    #[tokio::test]
    async fn a_peers_reader_outlives_its_dropped_sink() -> Result<(), String> {
        let (server, mut far) = tokio::io::duplex(1024);
        let (input_tx, mut input_rx) = mpsc::unbounded_channel::<Input>();
        let (read, write) = tokio::io::split(server);
        spawn_client(read, write, 7, Origin::Peer("phone".to_owned()), input_tx);
        let Some(Input::Client(_, sink, _)) = input_rx.recv().await else {
            return Err("the client must register its sink".to_owned());
        };
        drop(sink);
        tokio::io::AsyncWriteExt::write_all(&mut far, b"{\"method\":\"_yi/open\"}\n")
            .await
            .map_err(|error| error.to_string())?;
        while let Some(event) = input_rx.recv().await {
            assert!(
                !matches!(event, Input::ClientLine(..)),
                "a line from a dropped client reached the supervisor"
            );
        }
        Ok(())
    }

    /// Dies when a device unpaired while its handshake was still running keeps its connection:
    /// the CLI drops the key first, so a peer whose name is gone is never registered.
    #[tokio::test]
    async fn a_peer_unpaired_mid_handshake_is_not_registered() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        supervisor.options.home = home_pairing("mid", None)?;
        let (sink, mut seen) = mpsc::channel(4);
        let origin = Origin::Peer("phone".to_owned());
        supervisor.step(Input::Client(7, sink, origin)).await;
        assert!(!supervisor.clients.contains_key(&7));
        assert_eq!(seen.recv().await, None, "the sink was kept");
        Ok(())
    }

    /// Dies when a paired device is refused a pairing code: a paired phone or Mac pairs the next
    /// device, so its `_yi/pair_code` goes as far as a local client's does.
    #[tokio::test]
    async fn a_peer_mints_a_pairing_code_as_a_local_client_does() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        let ((far, mut far_seen), (near, mut near_seen)) = (mpsc::channel(4), mpsc::channel(4));
        supervisor.clients.extend([(7, far), (8, near)]);
        supervisor
            .origins
            .insert(7, Origin::Peer("phone".to_owned()));
        let ask = json!({"jsonrpc": "2.0", "id": 1, "method": "_yi/pair_code"});
        supervisor.handle_client_line(7, ask.clone()).await;
        supervisor.handle_client_line(8, ask).await;
        let peer = far_seen.try_recv().map_err(|error| error.to_string())?;
        let local = near_seen.try_recv().map_err(|error| error.to_string())?;
        assert!(local.contains("dials no relay"), "{local}");
        assert_eq!(peer, local, "the peer was answered differently");
        Ok(())
    }

    /// Dies when `_yi/unpair` with no name answers `closed: 0`, which reads as a device that had
    /// no connection instead of a request that named nobody.
    #[tokio::test]
    async fn unpair_without_a_name_is_an_error() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        let (host, mut told) = mpsc::channel(4);
        supervisor.clients.insert(1, host);
        let line = json!({"jsonrpc": "2.0", "id": 1, "method": "_yi/unpair", "params": {}});
        supervisor.handle_client_line(1, line).await;
        let said = told.try_recv().map_err(|error| error.to_string())?;
        assert!(said.contains("needs the name of a paired device"), "{said}");
        Ok(())
    }

    /// Dies when `unpair` leaves the device's open connection alive: it closes every connection
    /// of that name and no other client's.
    #[tokio::test]
    async fn unpair_closes_every_connection_of_that_name_only() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        let (input, mut closed) = mpsc::unbounded_channel();
        supervisor.input = input;
        let (host, mut told) = mpsc::channel(4);
        supervisor.clients.insert(1, host);
        supervisor.origins.insert(1, Origin::Local);
        for (client, name) in [(7, "phone"), (8, "phone"), (9, "tablet")] {
            let origin = Origin::Peer(name.to_owned());
            supervisor.origins.insert(client, origin);
        }
        let line =
            json!({"jsonrpc": "2.0", "id": 1, "method": "_yi/unpair", "params": {"name": "phone"}});
        supervisor.handle_client_line(1, line).await;
        let mut gone = Vec::new();
        while let Ok(Input::ClientClosed(client)) = closed.try_recv() {
            gone.push(client);
        }
        gone.sort_unstable();
        assert_eq!(gone, [7, 8]);
        let said = told.try_recv().map_err(|error| error.to_string())?;
        assert!(said.contains(r#""closed":2"#), "{said}");
        Ok(())
    }

    /// Dies with a dropped schema prompt keeping its client's entry until the client leaves: the
    /// drop notice ends it, so the record of a later run naming that id reaches nobody bare.
    #[test]
    fn a_dropped_schema_prompt_ends_its_clients_entry() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        let (client, mut seen) = mpsc::channel(4);
        supervisor.clients.insert(7, client);
        ask(&mut supervisor, 1, None, Some("pinned"));
        let reply = json!({"jsonrpc": "2.0", "id": "sup_1", "result": {"messageId": "msg_p9"}});
        supervisor.handle_worker_line("/repo".to_owned(), reply.clone(), reply.to_string());
        seen.try_recv().map_err(|error| error.to_string())?;
        let dropped = crate::update::update_notification(
            "pinned",
            crate::update::prompt_dropped_update("msg_p9".to_owned(), "closed".to_owned()),
        );
        supervisor.handle_worker_line("/repo".to_owned(), dropped.clone(), dropped.to_string());
        let schemas = supervisor
            .sessions
            .get("pinned")
            .map(|entry| entry.schemas.len());
        assert_eq!(schemas, Some(0));
        Ok(())
    }

    /// Dies with a dead worker's pinned row still attached or still running, which lists a
    /// session nothing serves as Working forever; the root's unpinned row goes with the worker.
    #[test]
    fn a_dead_workers_pinned_row_stays_listed_idle_and_unattached() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        supervisor.handle_worker_closed("/repo".to_owned());
        assert!(!supervisor.sessions.contains_key("loose"));
        let row = supervisor
            .sessions
            .get("pinned")
            .ok_or("the pinned row goes")?;
        assert!(row.attached.is_empty(), "{:?}", row.attached);
        assert_eq!(row.last_state.as_deref(), Some("idle"));
        Ok(())
    }

    /// Dies with a pin whose `pinned` is missing or not a bool read as an unpin.
    #[test]
    fn a_pin_without_a_bool_is_refused_and_keeps_the_pin() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        let (sink, mut replies) = mpsc::channel(4);
        supervisor.clients.insert(7, sink);
        for pinned in [json!(null), json!("false")] {
            let frame = json!({"params": {"sessionId": "pinned", "pinned": pinned}});
            supervisor.pin(7, Some(json!(1)), &frame);
            let reply = replies.try_recv().map_err(|error| error.to_string())?;
            assert!(reply.contains("-32602"), "{reply}");
        }
        let row = supervisor
            .sessions
            .get("pinned")
            .ok_or("the pinned row goes")?;
        assert_eq!(row.pinned_ms, Some(1));
        Ok(())
    }

    /// Dies with a misspelled root (`--cwd .`, a trailing slash) answered as a successful swap
    /// while the worker that serves the console keeps the old build.
    #[tokio::test]
    async fn replacing_a_root_no_worker_serves_refuses_and_spawns_nothing() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        let (sink, mut replies) = mpsc::channel(4);
        supervisor.clients.insert(7, sink);
        let binary = std::env::current_exe().map_err(|error| error.to_string())?;
        let frame = json!({"params": {"cwd": "/repo/", "binary": binary.display().to_string()}});
        supervisor.replace(7, Some(json!(1)), &frame, false).await;
        let reply = replies.try_recv().map_err(|error| error.to_string())?;
        assert!(reply.contains("no worker serves /repo/"), "{reply}");
        assert!(supervisor.workers.is_empty(), "a worker was spawned");
        assert!(
            supervisor.swap.binaries.is_empty(),
            "the binary was adopted"
        );
        Ok(())
    }

    /// Dies with a `session/new` for a folder that is not on this host starting a worker and a
    /// session in nothing, instead of answering the client with the folder's name.
    #[tokio::test]
    async fn a_new_session_in_a_folder_this_host_lacks_is_refused_by_name() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        let (sink, mut replies) = mpsc::channel(4);
        supervisor.clients.insert(7, sink);
        let params = json!({"cwd": "/srv/nope-2840", "mcpServers": []});
        let frame = json!({"jsonrpc": "2.0", "id": 5, "method": "session/new", "params": params});
        supervisor.handle_client_line(7, frame).await;
        let reply = replies.try_recv().map_err(|error| error.to_string())?;
        let reply: Value = serde_json::from_str(&reply).map_err(|error| error.to_string())?;
        assert_eq!(reply["id"], 5);
        assert_eq!(
            reply["error"]["message"],
            "/srv/nope-2840 is not a folder on this host"
        );
        assert!(supervisor.workers.is_empty(), "a worker was spawned");
        Ok(())
    }

    /// Dies with a session the daemon started for a mailed request parking its ask for a client
    /// that never comes, or with a ledger row skipped as held because a sibling in its repo is.
    #[tokio::test]
    async fn an_ask_from_a_mail_started_session_is_refused_and_the_asker_told() -> Result<(), String>
    {
        let dir = std::env::temp_dir().join(format!("yi-mail-ask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let channels = dir.join("channels");
        std::fs::create_dir_all(&channels).map_err(|error| error.to_string())?;
        std::fs::create_dir_all(dir.join("repo")).map_err(|error| error.to_string())?;
        let header = r#"{"kind":"header","version":4,"id":"sleeper","createdAt":1,"cwd":"/repo"}"#;
        std::fs::write(dir.join("repo/1_sleeper.jsonl"), format!("{header}\n"))
            .map_err(|error| error.to_string())?;
        let mut supervisor = supervisor_with_rows();
        let (input, mut inputs) = mpsc::unbounded_channel();
        (supervisor.input, supervisor.options.session_dir) = (input, dir.clone());
        let request: Envelope = serde_json::from_value(json!({
            "id": "asker-1", "from": "history://asker", "to": "history://sleeper",
            "kind": "request", "conversation": "asker-1", "seq": 1, "sentAt": 1, "body": "tidy",
        }))
        .map_err(|error| error.to_string())?;
        let mut stub = tokio::process::Command::new("cat");
        stub.stdin(Stdio::piped())
            .stdout(Stdio::null())
            .kill_on_drop(true);
        let mut child = stub.spawn().map_err(|error| error.to_string())?;
        let stdin = child.stdin.take().ok_or("the stub worker has no stdin")?;
        supervisor.workers.insert(
            "/repo".to_owned(),
            Worker {
                child,
                stdin,
                generation: 0,
            },
        );
        let mut sibling = SessionEntry::new("/repo".to_owned(), None);
        sibling.loaded = true;
        supervisor.sessions.insert("sibling".to_owned(), sibling);
        let ledger_row = SessionEntry::new("/repo".to_owned(), None);
        supervisor.sessions.insert("sleeper".to_owned(), ledger_row);
        let session = "sleeper".to_owned();
        supervisor
            .wake(vec![Waiting {
                session,
                request,
                root: Some(PathBuf::from("/repo")),
            }])
            .await;
        let resumed = supervisor
            .requests
            .values()
            .any(|r| r.resumed.as_deref() == Some("sleeper"));
        assert!(resumed, "the stopped session was not resumed");
        let ask = json!({"jsonrpc": "2.0", "id": "perm_1", "method": "session/request_permission",
            "params": {"sessionId": "sleeper", "title": "Run rm -rf build"}});
        supervisor.handle_worker_line("/repo".to_owned(), ask.clone(), ask.to_string());
        let waited = tokio::time::timeout(std::time::Duration::from_secs(5), inputs.recv());
        let Ok(Some(Input::WorkerReply(_, reply))) = waited.await else {
            return Err("the worker was left waiting on its ask".to_owned());
        };
        assert_eq!(reply["id"], "perm_1");
        assert_eq!(reply["result"]["outcome"]["outcome"], "cancelled");
        assert!(supervisor.parked.is_empty(), "nothing waits for a client");
        let letter = failure_letter(&channels, "asker-1").await?;
        assert_eq!(letter["kind"], "failure");
        assert!(
            letter["body"]
                .as_str()
                .is_some_and(|body| body.contains("Run rm -rf build")),
            "{letter}"
        );
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// Dies with a worker exit leaving the requester waiting forever for a session that died.
    #[tokio::test]
    async fn a_dead_worker_tells_the_asker() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("yi-mail-exit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let channels = dir.join("channels");
        std::fs::create_dir_all(&channels).map_err(|error| error.to_string())?;
        let mut supervisor = supervisor_with_rows();
        supervisor.options.session_dir = dir.clone();
        let request: Envelope = serde_json::from_value(json!({
            "id": "asker-exit", "from": "history://asker", "to": "history://sleeper",
            "kind": "request", "conversation": "asker-exit", "seq": 1, "sentAt": 1,
            "body": "tidy",
        }))
        .map_err(|error| error.to_string())?;
        let mut entry = SessionEntry::new("/repo".to_owned(), None);
        entry.owed.push(request);
        supervisor.sessions.insert("sleeper".to_owned(), entry);
        supervisor.handle_worker_closed("/repo".to_owned());
        let letter = failure_letter(&channels, "asker-exit").await?;
        assert_eq!(letter["kind"], "failure");
        assert!(
            letter["body"]
                .as_str()
                .is_some_and(|body| body.contains("exited before answering")),
            "{letter}"
        );
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// Dies with one stranded request spawning a worker or mailing its asker again on every poll.
    #[tokio::test]
    async fn a_missing_history_tells_the_asker_only_once() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("yi-mail-retry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let channels = dir.join("channels");
        std::fs::create_dir_all(&channels).map_err(|error| error.to_string())?;
        let mut supervisor = supervisor_with_rows();
        supervisor.options.session_dir = dir.clone();
        let request: Envelope = serde_json::from_value(json!({
            "id": "asker-retry", "from": "history://asker", "to": "history://sleeper",
            "kind": "request", "conversation": "asker-retry", "seq": 1, "sentAt": 1,
            "body": "tidy",
        }))
        .map_err(|error| error.to_string())?;
        let waiting = || Waiting {
            session: "sleeper".to_owned(),
            request: request.clone(),
            root: None,
        };
        supervisor.wake(vec![waiting()]).await;
        let letter = failure_letter(&channels, "asker-retry").await?;
        assert!(
            letter["body"]
                .as_str()
                .is_some_and(|body| body.contains("has no history to start")),
            "{letter}"
        );
        supervisor.wake(vec![waiting()]).await;
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let mailbox = yi_runtime::schedule::channel::Channel::at(channels.join("mail-asker.jsonl"));
        let failures = mailbox
            .entries()
            .into_iter()
            .filter(|entry| entry.data["inReplyTo"] == "asker-retry")
            .count();
        assert_eq!(
            failures, 1,
            "one request produced {failures} failure letters"
        );
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// Dies when a dropped client's far end is never told: a relay tunnel is a duplex pipe that
    /// closes only on shutdown, so the paired device would hold a dead connection open.
    #[tokio::test]
    async fn dropping_a_clients_sink_shuts_its_stream_for_the_far_end() -> Result<(), String> {
        let (server, mut far) = tokio::io::duplex(1024);
        let (input_tx, mut input_rx) = mpsc::unbounded_channel::<Input>();
        let (read, write) = tokio::io::split(server);
        spawn_client(read, write, 7, Origin::Peer("phone".to_owned()), input_tx);
        let Some(Input::Client(_, sink, origin)) = input_rx.recv().await else {
            return Err("the client must register its sink".to_owned());
        };
        assert_eq!(origin, Origin::Peer("phone".to_owned()));
        drop(sink);
        let mut rest = Vec::new();
        let wait = std::time::Duration::from_secs(5);
        let eof = tokio::time::timeout(wait, far.read_to_end(&mut rest)).await;
        assert!(eof.is_ok(), "the far end was never closed");
        Ok(())
    }

    #[tokio::test]
    async fn a_client_that_stops_reading_is_dropped_at_the_queue_cap() -> Result<(), String> {
        let path =
            std::path::PathBuf::from(format!("/tmp/yi-daemon-cap-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = tokio::net::UnixListener::bind(&path).expect("bind");
        let mut peer = tokio::net::UnixStream::connect(&path)
            .await
            .expect("connect");
        let (server, _) = listener.accept().await.expect("accept");
        let (input_tx, mut input_rx) = mpsc::unbounded_channel::<Input>();
        let (read, write) = server.into_split();
        spawn_client(read, write, 7, Origin::Local, input_tx);
        let Some(Input::Client(_, sink, _)) = input_rx.recv().await else {
            return Err("the client must register its sink".to_owned());
        };
        let line = "x".repeat(1024);
        let mut queued = 0_usize;
        while sink.try_send(line.clone()).is_ok() {
            queued = queued.saturating_add(1);
            assert!(
                queued <= CLIENT_QUEUE.saturating_mul(4),
                "the queue must fill"
            );
            tokio::task::yield_now().await;
        }
        drop(sink);
        let mut buffer = vec![0_u8; 1 << 20];
        let eof = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                match peer.read(&mut buffer).await {
                    Ok(0) | Err(_) => break true,
                    Ok(_) => {}
                }
            }
        })
        .await
        .unwrap_or(false);
        assert!(eof, "dropping the sink must close the client's socket");
        let _ = std::fs::remove_file(&path);
        Ok(())
    }

    /// A palette stop that came back, or a killed `--yolo` daemon restarted plain, would drop
    /// the user's stop or the pinned mode for every later session on the machine.
    #[tokio::test]
    async fn a_stopped_daemon_stays_down_and_a_killed_one_restarts_as_recorded()
    -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("yi-daemon-rail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let socket = dir.join("daemon.sock");
        let mut supervisor = supervisor_with_rows();
        supervisor.options.socket = socket.clone();
        supervisor.options.worker_args = vec!["--confirm".to_owned()];
        record_invocation(&socket, &supervisor.options.worker_args).map_err(|e| e.to_string())?;
        supervisor
            .handle_client_line(7, json!({"jsonrpc": "2.0", "method": "_yi/shutdown"}))
            .await;
        let body = std::fs::read(stopped_marker(&socket)).map_err(|e| e.to_string())?;
        assert!(body.is_empty(), "the stop marker carries no body: {body:?}");
        assert_eq!(
            restart_flags(&socket, &[]),
            None,
            "a stopped daemon restarted"
        );
        std::fs::remove_file(stopped_marker(&socket)).map_err(|e| e.to_string())?;
        let confirm = vec!["--confirm".to_owned()];
        assert_eq!(restart_flags(&socket, &[]), Some(confirm.clone()));
        assert_eq!(restart_flags(&socket, &confirm), Some(confirm));
        let yolo = vec!["--yolo".to_owned()];
        assert_eq!(restart_flags(&socket, &yolo), Some(yolo));
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    fn child_ask(id: &str, session: &str) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": "session/request_permission",
            "params": {"sessionId": session, "title": "ipython requires permission",
                "description": "tool invocation is not read-only: ipython",
                "options": [{"optionId": "allow_once", "name": "Allow once", "kind": "allow_once"},
                    {"optionId": "reject_once", "name": "Reject", "kind": "reject_once"}],
                "_meta": {"yi": {"asker": {"childId": "sub-1"}}}}})
    }

    /// Dies with a delivered ask vanishing from the daemon, leaving a reconnecting client with
    /// no card and the worker waiting on a person looking at a window without one.
    #[tokio::test]
    async fn a_delivered_ask_is_listed_and_sent_again_to_the_client_that_attaches_next()
    -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        let (first, mut first_rx) = mpsc::channel(8);
        let (second, mut second_rx) = mpsc::channel(8);
        supervisor.clients.insert(1, first);
        supervisor.clients.insert(2, second);
        supervisor.clients.insert(3, mpsc::channel(8).0);
        let attach = |supervisor: &mut Supervisor, client| {
            if let Some(row) = supervisor.sessions.get_mut("pinned") {
                row.attached.insert(client);
            }
        };
        attach(&mut supervisor, 1);
        for (id, session) in [("perm_a_1", "pinned"), ("perm_b_1", "loose")] {
            let ask = child_ask(id, session);
            supervisor.handle_worker_line("/repo".to_owned(), ask.clone(), ask.to_string());
        }
        assert!(first_rx.try_recv().is_ok(), "the first client got the ask");
        supervisor.clients.remove(&1);
        if let Some(row) = supervisor.sessions.get_mut("pinned") {
            row.attached.clear();
        }
        attach(&mut supervisor, 2);
        supervisor.flush_parked("pinned", 2);
        supervisor.flush_parked("pinned", 2);
        let again = second_rx.try_recv().map_err(|error| error.to_string())?;
        assert!(
            again.contains("perm_a_1") && !again.contains("perm_b_1"),
            "{again}"
        );
        assert!(second_rx.try_recv().is_err(), "sent twice to one client");
        supervisor.pending(
            2,
            Some(json!(9)),
            &json!({"params": {"sessionId": "pinned"}}),
        );
        let listed: Value = serde_json::from_str(&second_rx.try_recv().map_err(|e| e.to_string())?)
            .map_err(|error| error.to_string())?;
        let requests = &listed["result"]["requests"];
        assert_eq!(requests.as_array().map(Vec::len), Some(1), "{listed}");
        assert_eq!(requests[0]["requestId"], "perm_a_1");
        assert_eq!(requests[0]["_meta"]["yi"]["asker"]["childId"], "sub-1");
        let closed = json!({"jsonrpc": "2.0", "method": "_yi/permission_closed",
            "params": {"sessionId": "pinned", "requestId": "perm_a_1"}});
        supervisor.handle_worker_line("/repo".to_owned(), closed.clone(), closed.to_string());
        let told = second_rx.try_recv().map_err(|error| error.to_string())?;
        assert!(told.contains("_yi/permission_closed"), "{told}");
        supervisor.pending(2, Some(json!(10)), &json!({}));
        let rest: Value = serde_json::from_str(&second_rx.try_recv().map_err(|e| e.to_string())?)
            .map_err(|error| error.to_string())?;
        let left: Vec<&str> = rest["result"]["requests"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r["requestId"].as_str())
            .collect();
        assert!(left.is_empty(), "an unattached session leaks: {rest}");
        Ok(())
    }
}
