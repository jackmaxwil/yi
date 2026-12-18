//! Server handover: a server whose own file was replaced passes its listening socket to a
//! successor started from that file. Sessions come back from disk, never from memory.

use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::mpsc;
use yi_types::acp::{AcpHello, Behind, DaemonHandover, DaemonHandoverRoot, REVISIONS};
use yi_types::acp_method::{AcpServerReplaceResult, AcpUpgradeWaiting};

use super::{ClientId, Input, SessionEntry, Supervisor, error_frame, result_frame};
use crate::swap::{BUSY, PREPARE_TIMEOUT, RESTORE_TIMEOUT};

/// Boot, the restore and the ready line; past this the successor is killed and the old server
/// resumes.
const READY: Duration = Duration::from_secs(RESTORE_TIMEOUT.as_secs() + 30);
/// Invariant: a held upgrade is tried again on a clock, not on state changes, since a turn reports
/// idle before its worker stops counting it as running, and some blockers end with no report.
pub(crate) const RETRY: Duration = Duration::from_secs(2);
const RESTARTING: &str = "the server is restarting onto a new build; nothing was sent; retry";

use yi_runtime::image::Stamp;

/// The server's own file, read once at boot, and the hard link its workers start from.
#[derive(Default)]
pub(crate) struct Image {
    pinned: Option<PathBuf>,
}

impl Image {
    /// Invariant: workers start from a hard link to the file this server started from, so a
    /// replaced install never runs under it, a rollback included; the link goes when it exits.
    pub(crate) fn pin(&mut self, socket: &Path, sweep: bool) {
        let name = socket
            .file_name()
            .map(|name| format!("{}.image-", name.to_string_lossy()));
        let (Some(name), Some(dir)) = (name, socket.parent()) else {
            return;
        };
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        for left in
            entries.filter(|entry| sweep && entry.file_name().to_string_lossy().starts_with(&name))
        {
            let _gone = std::fs::remove_file(left.path());
        }
        let pin = dir.join(format!("{name}{}", std::process::id()));
        let _stale = std::fs::remove_file(&pin);
        let boot = yi_runtime::image::boot();
        if std::fs::hard_link(&boot.path, &pin).is_ok()
            && yi_runtime::image::stamp(&pin) == boot.started
        {
            self.pinned = Some(pin);
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &yi_runtime::image::boot().path
    }

    /// What a worker starts from: the pin, or the path when no link could be made.
    pub(crate) fn spawned(&self) -> &Path {
        self.pinned.as_deref().unwrap_or(self.path())
    }

    pub(crate) fn unpin(&self) {
        if let Some(pin) = &self.pinned {
            let _gone = std::fs::remove_file(pin);
        }
    }

    pub(crate) fn stale(&self) -> Option<Stamp> {
        yi_runtime::image::boot().stale()
    }
}

/// What asked: a request answered either way (true accepts kernel loss), a connecting client
/// answered only if this server stays, a pending one, or a slash line, answered as text.
pub(crate) enum Trigger {
    Asked(ClientId, Value, bool),
    Connect(ClientId, Value, Value),
    Idle,
    Slash(ClientId, Value, bool),
}

/// An upgrade a blocker refused, for the file `stamp` names; new turns are never held back for
/// it, and an acceptance of kernel loss holds only for that file.
pub(crate) struct Pending {
    pub(crate) waiting: AcpUpgradeWaiting,
    accept_kernel_loss: bool,
    stamp: Option<Stamp>,
    armed: bool,
}

enum Then {
    Retry,
    Remember,
    Wait(Vec<String>),
}

/// Queues the next attempt of a held upgrade, one at a time.
fn arm(sup: &mut Supervisor) {
    let Some(pending) = sup.swap.pending.as_mut().filter(|pending| !pending.armed) else {
        return;
    };
    pending.armed = true;
    let input = sup.input.clone();
    tokio::spawn(async move {
        tokio::time::sleep(RETRY).await;
        let _ = input.send(Input::Upgrade(Trigger::Idle));
    });
}

/// The listening socket, the task accepting on it, and the ledger's writer: what a handover
/// pauses, passes on, or resumes.
pub(crate) struct Served {
    pub(crate) listener: OwnedFd,
    accept: Option<tokio::task::JoinHandle<()>>,
    pub(crate) next_client: Arc<AtomicU64>,
    pub(crate) writer: Option<std::thread::JoinHandle<()>>,
}

impl Served {
    pub(crate) fn new(listener: OwnedFd, writer: std::thread::JoinHandle<()>) -> Self {
        Self {
            listener,
            accept: None,
            next_client: Arc::new(AtomicU64::new(0)),
            writer: Some(writer),
        }
    }

    /// Invariant: client ids keep counting across a pause, so a resumed accept never reuses one.
    pub(crate) fn accept(&mut self, input: mpsc::UnboundedSender<Input>) -> std::io::Result<()> {
        let listener = std::os::unix::net::UnixListener::from(self.listener.try_clone()?);
        listener.set_nonblocking(true)?;
        let listener = tokio::net::UnixListener::from_std(listener)?;
        let next = self.next_client.clone();
        self.accept = Some(tokio::spawn(async move {
            while let Ok((stream, _addr)) = listener.accept().await {
                let client = next.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
                let (read, write) = stream.into_split();
                super::spawn_client(read, write, client, super::Origin::Local, input.clone());
            }
        }));
        Ok(())
    }

    /// Invariant: the runtime is single-threaded, so an aborted accept task is never polled
    /// again; connections wait in the socket's backlog for whoever accepts next.
    fn pause(&mut self) {
        if let Some(task) = self.accept.take() {
            task.abort();
        }
    }
}

/// The socket a server listens on: bound fresh, or with `adopt` the one its predecessor passed
/// on as stdin, still bound and still queueing connections.
pub(crate) fn listen(options: &super::DaemonOptions) -> Result<std::os::fd::OwnedFd, String> {
    use std::os::fd::AsFd;
    if options.adopt {
        let inherited = std::io::stdin().as_fd().try_clone_to_owned();
        return inherited.map_err(|error| format!("error: no socket on stdin to adopt: {error}"));
    }
    if std::os::unix::net::UnixStream::connect(&options.socket).is_ok() {
        return Err(String::new());
    }
    let _stale = std::fs::remove_file(&options.socket);
    let listener = std::os::unix::net::UnixListener::bind(&options.socket)
        .map_err(|error| format!("error: cannot bind {}: {error}", options.socket.display()))?;
    // The socket is a local trust boundary: owner-only.
    let _perms = std::fs::set_permissions(
        &options.socket,
        std::os::unix::fs::PermissionsExt::from_mode(0o600),
    );
    Ok(listener.into())
}

fn record_path(socket: &Path) -> PathBuf {
    socket.with_extension("handover.json")
}

/// Reads and deletes the record a retiring server left; a record that does not parse is dropped,
/// since its sessions still load from the ledger when a client resumes them.
pub(crate) fn take_record(socket: &Path) -> Option<DaemonHandover> {
    let path = record_path(socket);
    let text = std::fs::read_to_string(&path).ok();
    let _gone = std::fs::remove_file(&path);
    serde_json::from_str(&text?).ok()
}

fn write_record(socket: &Path, record: &DaemonHandover) -> Result<(), String> {
    let path = record_path(socket);
    let text = serde_json::to_string(record).map_err(|error| error.to_string())?;
    yi_runtime::replace_file(&path, text.as_bytes())
        .map_err(|error| format!("{}: {error}", path.display()))
}

/// A client that shares no `_yi/*` revision with this daemon is refused at `initialize`, before it
/// sends a verb the daemon would answer "method not found" or misread.
fn speaks(frame: &Value, version: &str) -> Result<(), String> {
    let meta = frame
        .pointer("/params/_meta/yi")
        .cloned()
        .unwrap_or_default();
    let client: AcpHello = serde_json::from_value(meta).unwrap_or_default();
    let daemon = AcpHello {
        version: Some(version.to_owned()),
        revisions: REVISIONS.to_vec(),
    };
    let side = |behind| match behind {
        Behind::Client => "run `yi update` where the client runs".to_owned(),
        Behind::Daemon => "run `yi update` where the daemon runs".to_owned(),
    };
    client.refusal(&daemon, side).map_or(Ok(()), Err)
}

/// Clears the `/update` flag however its run ends, a panic included.
struct Running(Arc<std::sync::atomic::AtomicBool>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn said(id: Value, text: String) -> String {
    result_frame(id, crate::method::text(text))
}

impl Supervisor {
    /// The server handles reloads before routing session commands to workers.
    pub(crate) async fn app_slash(
        &mut self,
        client: ClientId,
        id: Option<&Value>,
        frame: &Value,
    ) -> bool {
        let line = frame.pointer("/params/line").and_then(Value::as_str);
        let mut words: Vec<&str> = line.unwrap_or_default().split_whitespace().collect();
        let accept = words.contains(&"--accept-kernel-loss");
        words.retain(|word| *word != "--accept-kernel-loss");
        let Some(id) = id.cloned() else { return false };
        match words.as_slice() {
            ["update"] => self.update(client, id, frame, accept),
            ["update", "status"] => self.send_client(client, said(id, self.status(client))),
            ["reload", "project"] => match self.root_of(frame) {
                Some(cwd) => {
                    let ask = json!({"params": {"cwd": cwd, "acceptKernelLoss": accept}});
                    self.replace(client, Some(id), &ask, true).await;
                }
                None => self.send_client(client, said(id, "unknown sessionId".to_owned())),
            },
            ["reload"] => {
                let _queued = self
                    .input
                    .send(Input::Upgrade(Trigger::Slash(client, id, accept)));
            }
            ["pin"] => {
                let text = match self.set_pin(frame, None) {
                    Ok(Some(_)) => "pinned: this session heads every session list",
                    Ok(None) => "unpinned",
                    Err(why) => why,
                };
                self.send_client(client, said(id, text.to_owned()));
            }
            ["update" | "reload", ..] => {
                let usage = yi_runtime::image::USAGE.to_owned();
                self.send_client(client, said(id, usage));
            }
            _ => return false,
        }
        true
    }

    /// Runs `<image> update` off the loop, each line it prints a notice to the asking session; a
    /// file it put at this server's path is then moved onto as `/reload` does.
    fn update(&self, client: ClientId, id: Value, frame: &Value, accept: bool) {
        if self.swap.updating.swap(true, Ordering::SeqCst) {
            let busy = "an /update is already running; its lines go to the session that asked";
            return self.send_client(client, said(id, busy.to_owned()));
        }
        let session = frame.pointer("/params/sessionId").and_then(Value::as_str);
        let session = session.unwrap_or_default().to_owned();
        let (input, updating) = (self.input.clone(), Arc::clone(&self.swap.updating));
        tokio::task::spawn_blocking(move || {
            let running = Running(updating);
            let boot = yi_runtime::image::boot();
            let notice = |line: String| {
                let notice = crate::update::notice(line);
                let frame = crate::update::update_notification(&session, notice);
                let _shown = input.send(Input::Answer(client, frame.to_string()));
            };
            let within = yi_runtime::image::UPDATE_MAX;
            let ran = yi_runtime::image::update(&boot.path, true, within, notice);
            drop(running);
            let last = ran.last.join(" / ");
            let failed = |why: String| format!("update failed ({why}): {last}");
            let answer = match ran.status {
                _ if boot.stale().is_some() => {
                    let _queued = input.send(Input::Upgrade(Trigger::Slash(client, id, accept)));
                    return;
                }
                Ok(status) if status.success() => {
                    format!("nothing new was put at {}", boot.path.display())
                }
                Ok(status) => failed(status.to_string()),
                Err(why) => failed(why),
            };
            let answer = format!("{answer}; this server keeps serving");
            let _queued = input.send(Input::Answer(client, said(id, answer)));
        });
    }

    fn status(&self, client: ClientId) -> String {
        let (version, path) = (
            &self.options.agent_version,
            self.swap.image.path().display(),
        );
        let pid = std::process::id();
        let mut rows = vec![format!("server pid {pid} serves yi {version} from {path}")];
        rows.push(match self.swap.image.stale() {
            Some(_) => format!("{path} was replaced since; /update or /reload moves onto it"),
            None => format!("{path} is still the file the server started from"),
        });
        let mut moved: Vec<String> = (self.swap.binaries.iter())
            .map(|(root, binary)| match self.swap.trials.get(root) {
                Some(trial) => format!("project {root} runs {}", trial.label()),
                None => format!("project {root} runs {}", binary.display()),
            })
            .collect();
        moved.sort_unstable();
        rows.extend(moved);
        if let Some(pending) = &self.swap.pending {
            let waiting = pending.waiting.waiting.join("; ");
            rows.push(format!("upgrade waits on: {waiting}"));
        }
        if let Some(build) = self.swap.versions.get(&client) {
            rows.push(format!("this client: {build}"));
        }
        rows.join("\n")
    }

    /// The answer names an upgrade this server waits to make, and what it waits on.
    pub(crate) fn initialize(&mut self, client: ClientId, id: Value, frame: &Value) {
        let info = frame.pointer("/params/clientInfo");
        let field = |key: &str| info.and_then(|info| info.get(key)).and_then(Value::as_str);
        if let (Some(name), Some(version)) = (field("name"), field("version")) {
            self.swap
                .versions
                .insert(client, format!("{name} {version}"));
        }
        let requested = frame
            .pointer("/params/protocolVersion")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let version = &self.options.agent_version;
        let line = match crate::negotiate(requested)
            .and_then(|agreed| speaks(frame, version).map(|()| agreed))
        {
            Ok(agreed) => {
                let mut result = json!({
                    "protocolVersion": agreed,
                    "info": {"name": "yi", "version": version},
                    "capabilities": {"session": {"delete": {}}},
                    "authMethods": [],
                    "_meta": {"yi": AcpHello {
                        version: Some(version.clone()),
                        revisions: REVISIONS.to_vec(),
                    }},
                });
                if let Some(pending) = &self.swap.pending {
                    result["_meta"]["yi"]["upgrade"] = json!(pending.waiting);
                }
                result_frame(id, result)
            }
            Err(message) => error_frame(id, -32602, &message),
        };
        self.send_client(client, line);
    }
}

/// Requests wait, answers pass: nothing a client starts may reach a worker being retired. Until
/// the accept pauses nothing is, and the prepare after it asks every worker again.
async fn aside(sup: &mut Supervisor, event: Input, stop: &mut bool) {
    match event {
        Input::ClientLine(..) | Input::Mail(_) if !sup.swap.retiring => sup.step(event).await,
        Input::ClientLine(client, frame) if frame.get("method").is_some() => {
            if let Some(id) = frame.get("id").cloned() {
                sup.send_client(client, error_frame(id, BUSY, RESTARTING));
            }
        }
        Input::Upgrade(
            Trigger::Asked(client, id, _)
            | Trigger::Connect(client, id, _)
            | Trigger::Slash(client, id, _),
        ) => {
            sup.send_client(client, error_frame(id, BUSY, RESTARTING));
        }
        Input::Upgrade(Trigger::Idle) => {
            if let Some(pending) = &mut sup.swap.pending {
                pending.armed = false;
            }
            arm(sup);
        }
        // Incident: the mail poll finds a waiting request again every two seconds, so whichever
        // server serves next wakes it; a wake now would start a turn on a retiring worker.
        Input::Mail(_) => {}
        Input::Shutdown => *stop = true,
        event => sup.step(event).await,
    }
}

/// Pumps events until every listed request id is answered or `after` passes; a worker that
/// closes first answers with an error.
async fn replies(
    sup: &mut Supervisor,
    rx: &mut mpsc::UnboundedReceiver<Input>,
    mut waiting: HashMap<String, (String, u64)>,
    after: Duration,
    stop: &mut bool,
) -> HashMap<String, Value> {
    let mut answers = HashMap::new();
    let deadline = tokio::time::Instant::now() + after;
    while !waiting.is_empty() {
        let Ok(Some(event)) = tokio::time::timeout_at(deadline, rx.recv()).await else {
            break;
        };
        match event {
            Input::WorkerLine(root, generation, frame, line) if frame.get("method").is_none() => {
                let id = frame
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                match waiting.get(&id) {
                    Some((at, of)) if *at == root && *of == generation => {
                        waiting.remove(&id);
                        answers.insert(root, frame);
                    }
                    _ => {
                        sup.step(Input::WorkerLine(root, generation, frame, line))
                            .await
                    }
                }
            }
            Input::WorkerClosed(root, generation)
                if waiting
                    .values()
                    .any(|(at, of)| *at == root && *of == generation) =>
            {
                waiting.retain(|_, (at, of)| *at != root || *of != generation);
                let closed = json!({"error": {"message": "the worker exited"}});
                answers.insert(root.clone(), closed);
                sup.step(Input::WorkerClosed(root, generation)).await;
            }
            event => aside(sup, event, stop).await,
        }
    }
    for (root, _) in waiting.into_values() {
        let late = format!("{root} did not answer within {} s", after.as_secs());
        answers.insert(root, json!({"error": {"message": late}}));
    }
    answers
}

/// Sends one request to every root's worker and waits for all of their answers.
async fn ask_all(
    sup: &mut Supervisor,
    rx: &mut mpsc::UnboundedReceiver<Input>,
    method: &str,
    params: &HashMap<String, Value>,
    after: Duration,
    stop: &mut bool,
) -> HashMap<String, Value> {
    let mut waiting = HashMap::new();
    let mut answers = HashMap::new();
    for (root, params) in params {
        let id = format!("{}up{}", crate::swap::SWAP_ID, sup.swap.fresh_id());
        let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let generation = sup.workers.get(root).map(|worker| worker.generation);
        match generation {
            Some(generation) if sup.write_worker(root, line.to_string()).await => {
                waiting.insert(id, (root.clone(), generation));
            }
            _ => {
                let gone = json!({"error": {"message": "the worker exited"}});
                answers.insert(root.clone(), gone);
            }
        }
    }
    answers.extend(replies(sup, rx, waiting, after, stop).await);
    answers
}

fn strings(frame: &Value, pointer: &str) -> Vec<String> {
    (frame.pointer(pointer).and_then(Value::as_array))
        .map(|rows| {
            rows.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Every reason an answer gives not to retire its worker, prefixed by its root.
fn blockers(answers: &HashMap<String, Value>) -> Vec<String> {
    let mut named: Vec<String> = Vec::new();
    for (root, frame) in answers {
        if frame.pointer("/result/prepared").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let mut why = strings(frame, "/result/blockers");
        if why.is_empty() {
            let refused = frame.pointer("/error/message").and_then(Value::as_str);
            why.push(refused.unwrap_or("the worker refused").to_owned());
        }
        named.extend(why.into_iter().map(|why| format!("{root}: {why}")));
    }
    named.sort_unstable();
    named
}

/// Closes each prepared worker's stdin and waits for its close; one still alive at the deadline
/// is killed.
async fn retire(
    sup: &mut Supervisor,
    rx: &mut mpsc::UnboundedReceiver<Input>,
    roots: &[String],
    stop: &mut bool,
) {
    let (mut closing, mut children) = (HashMap::new(), Vec::new());
    for root in roots {
        if let Some(worker) = sup.workers.remove(root) {
            closing.insert(root.clone(), (root.clone(), worker.generation));
            children.push(worker.child);
        }
    }
    replies(sup, rx, closing, PREPARE_TIMEOUT, stop).await;
    for mut child in children {
        let _killed = child.start_kill();
    }
}

/// Spawns each recorded root's worker and loads its sessions again, as a successor does at boot
/// and a server whose successor failed does on rollback; answers the loaded and the failed.
pub(crate) async fn restore(
    sup: &mut Supervisor,
    rx: &mut mpsc::UnboundedReceiver<Input>,
    record: &DaemonHandover,
    said: Option<&str>,
    stop: &mut bool,
) -> (Vec<String>, Vec<String>) {
    let mut failed = Vec::new();
    let mut params = HashMap::new();
    for root in &record.roots {
        if let Some(binary) = &root.binary {
            sup.swap
                .binaries
                .insert(root.cwd.clone(), PathBuf::from(binary));
        }
        match sup.spawn_worker(&root.cwd) {
            Ok(()) => {
                let asked = json!({"sessions": root.sessions, "said": said, "input":root.extra.get("input")});
                drop(params.insert(root.cwd.clone(), asked));
            }
            Err(why) => failed.push(format!("{}: {why}", root.cwd)),
        }
    }
    let answers = ask_all(sup, rx, "_yi/restore", &params, RESTORE_TIMEOUT, stop).await;
    let mut loaded = Vec::new();
    for (root, frame) in answers {
        failed.extend(strings(&frame, "/result/failed"));
        if let Some(why) = frame.pointer("/error/message").and_then(Value::as_str) {
            failed.push(format!("{root}: {why}"));
        }
        for id in strings(&frame, "/result/sessions") {
            let entry = sup.sessions.entry(id.clone());
            entry
                .or_insert_with(|| SessionEntry::new(root.clone(), None))
                .loaded = true;
            loaded.push(id);
        }
    }
    loaded.sort_unstable();
    failed.sort_unstable();
    (loaded, failed)
}

/// A file that cannot start, or cannot read the user's config, is refused before anything is
/// retired.
pub(crate) async fn probe(image: &Path) -> Result<String, String> {
    let path = image.to_path_buf();
    let answered = tokio::task::spawn_blocking(move || yi_runtime::image::version(&path)).await;
    let why = match answered {
        Ok(Ok(version)) => return Ok(version),
        Ok(Err(why)) => why,
        Err(error) => error.to_string(),
    };
    Err(format!("{} cannot start: {why}", image.display()))
}

/// Starts the successor on the listening socket and reads its one ready line.
async fn successor(sup: &Supervisor, served: &Served) -> Result<AcpServerReplaceResult, String> {
    let socket = &sup.options.socket;
    let log = socket.with_extension("worker.log");
    let listener = served
        .listener
        .try_clone()
        .map_err(|error| error.to_string())?;
    let mut command = tokio::process::Command::new(sup.swap.image.path());
    command
        .arg("serve")
        .arg("--socket")
        .arg(socket)
        .arg("--adopt")
        .args(sup.options.relay.is_some().then_some("--relay"))
        .args(&sup.options.worker_args)
        .stdin(Stdio::from(listener))
        .stdout(Stdio::piped())
        .stderr(crate::swap::worker_log(socket))
        .process_group(0);
    let mut child = command
        .spawn()
        .map_err(|error| format!("{}: {error}", sup.swap.image.path().display()))?;
    let stdout = child.stdout.take().ok_or("the successor has no stdout")?;
    let line = tokio::time::timeout(READY, BufReader::new(stdout).lines().next_line()).await;
    let ready = match line {
        Ok(Ok(Some(line))) => serde_json::from_str::<AcpServerReplaceResult>(&line).ok(),
        Ok(Ok(None) | Err(_)) | Err(_) => None,
    };
    if let Some(ready) = ready {
        return Ok(ready);
    }
    let _killed = child.start_kill();
    let status = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
    let ended = match status {
        Ok(Ok(status)) => status.to_string(),
        Ok(Err(_)) | Err(_) => format!("no ready line within {} s", READY.as_secs()),
    };
    Err(format!(
        "the successor did not take over ({ended}); its stderr is in {}",
        log.display()
    ))
}

/// The ledger is written now, and nothing this server does later writes it again, since the
/// successor reads it at boot and owns it from then on.
fn hold_ledger(sup: &mut Supervisor, served: &mut Served) {
    sup.persist();
    let (dead, _gone) = std::sync::mpsc::channel();
    drop(std::mem::replace(&mut sup.ledger, dead));
    if let Some(writer) = served.writer.take() {
        let _flushed = writer.join();
    }
}

fn resume_ledger(sup: &mut Supervisor, served: &mut Served) {
    let (ledger, writer) =
        super::spawn_ledger_writer(super::daemon_ledger_path(&sup.options.socket));
    sup.ledger = ledger;
    served.writer = Some(writer);
    sup.persist();
}

/// The whole handover. `Ok` means a successor is serving and this server must exit; `Err` names
/// why this server is still the one serving, and whether to try this file again on connect.
async fn attempt(
    sup: &mut Supervisor,
    rx: &mut mpsc::UnboundedReceiver<Input>,
    served: &mut Served,
    stop: &mut bool,
    accept: bool,
) -> Result<AcpServerReplaceResult, (String, Then)> {
    if let Some(busy) = sup.swap.active_root() {
        let why = format!("a worker replacement is in progress for {busy}");
        return Err((why.clone(), Then::Wait(vec![why])));
    }
    if sup.swap.image.pinned.is_none() {
        let path = sup.swap.image.path().display();
        let why = format!(
            "no hard link to {path} could be made beside the socket, so a successor that failed would leave its projects to restart on the new build"
        );
        return Err((why, Then::Remember));
    }
    let stamp = sup.swap.image.stale();
    if sup.swap.probed != stamp {
        let _version = (probe(sup.swap.image.path()).await).map_err(|why| (why, Then::Remember))?;
        sup.swap.probed = stamp;
    }
    let ask = json!({"inventory": true, "carryInput":true, "acceptKernelLoss": accept});
    let roots: HashMap<String, Value> = (sup.workers.keys())
        .map(|root| (root.clone(), ask.clone()))
        .collect();
    let named = blockers(
        &ask_all(
            sup,
            rx,
            "_yi/prepare_replace",
            &roots,
            PREPARE_TIMEOUT,
            stop,
        )
        .await,
    );
    if !named.is_empty() || *stop {
        return Err(refused(named, *stop));
    }
    served.pause();
    sup.swap.retiring = true;
    let ask = json!({"carryInput":true,"acceptKernelLoss": accept});
    let roots: HashMap<String, Value> = (roots.into_keys())
        .map(|root| (root, ask.clone()))
        .collect();
    let answers = ask_all(
        sup,
        rx,
        "_yi/prepare_replace",
        &roots,
        PREPARE_TIMEOUT,
        stop,
    )
    .await;
    let named = blockers(&answers);
    if !named.is_empty() || *stop {
        let refusal = refused(named, *stop);
        reaccept(sup, served, stop)?;
        return Err(refusal);
    }
    let trials = std::mem::take(&mut sup.swap.trials);
    sup.swap
        .binaries
        .retain(|root, _| !trials.contains_key(root));
    let record = DaemonHandover {
        roots: (answers.iter())
            .filter(|(_, frame)| frame.pointer("/result/prepared") == Some(&json!(true)))
            .map(|(root, frame)| DaemonHandoverRoot {
                cwd: root.clone(),
                sessions: strings(frame, "/result/sessions"),
                binary: (sup.swap.binaries.get(root)).map(|binary| binary.display().to_string()),
                extra: frame
                    .pointer("/result/input")
                    .map(|v| ("input".to_owned(), v.clone()))
                    .into_iter()
                    .collect(),
            })
            .collect(),
        extra: std::collections::BTreeMap::new(),
    };
    let prepared: Vec<String> = record.roots.iter().map(|root| root.cwd.clone()).collect();
    retire(sup, rx, &prepared, stop).await;
    let outcome = if *stop {
        Err(refused(Vec::new(), true))
    } else {
        hold_ledger(sup, served);
        let written = write_record(&sup.options.socket, &record);
        match written {
            Ok(()) => successor(sup, served).await,
            Err(why) => Err(why),
        }
        .map_err(|why| (why, Then::Remember))
    };
    if outcome.is_err() {
        let _gone = std::fs::remove_file(record_path(&sup.options.socket));
        if served.writer.is_none() {
            resume_ledger(sup, served);
        }
        let (_, failed) = restore(sup, rx, &record, None, stop).await;
        for root in &prepared {
            let generation = sup.workers.get(root).map_or(0, |worker| worker.generation);
            let binary = sup.swap.binaries.get(root).cloned();
            let binary = binary.unwrap_or_else(|| sup.swap.image.path().to_path_buf());
            let _sessions = sup.notify_replaced(root, generation, &binary);
        }
        reaccept(sup, served, stop)?;
        if !failed.is_empty() {
            let why = outcome.err().map(|(why, _)| why).unwrap_or_default();
            let why = format!("{why}; restored with failures: {}", failed.join("; "));
            return Err((why, Then::Remember));
        }
    }
    outcome
}

fn refused(named: Vec<String>, stop: bool) -> (String, Then) {
    if stop {
        ("the server was stopped".to_owned(), Then::Retry)
    } else {
        (named.join("; "), Then::Wait(named))
    }
}

fn reaccept(
    sup: &mut Supervisor,
    served: &mut Served,
    stop: &mut bool,
) -> Result<(), (String, Then)> {
    sup.swap.retiring = false;
    served.accept(sup.input.clone()).map_err(|error| {
        // Invariant: a server that cannot accept stops and unlinks its socket, so the next
        // client starts a new one instead of waiting in a backlog nobody reads.
        *stop = true;
        let why = format!("the socket could not be accepted on again: {error}");
        (why, Then::Remember)
    })
}

/// Handles one upgrade request; true when a successor serves and this server must exit.
pub(crate) async fn upgrade(
    sup: &mut Supervisor,
    rx: &mut mpsc::UnboundedReceiver<Input>,
    served: &mut Served,
    trigger: Trigger,
) -> bool {
    if sup.swap.updating.load(Ordering::SeqCst) {
        held_for_update(sup, trigger);
        return false;
    }
    let mut stop = false;
    let stamp = sup.swap.image.stale();
    let gone = stamp.is_none() || stamp == sup.swap.upgrade_failed;
    if let Some(pending) = &mut sup.swap.pending {
        pending.armed &= !matches!(trigger, Trigger::Idle);
        if pending.stamp != stamp {
            (pending.stamp, pending.accept_kernel_loss) = (stamp, false);
        }
    }
    match &trigger {
        Trigger::Connect(client, id, frame) if gone => {
            sup.initialize(*client, id.clone(), frame);
            return false;
        }
        Trigger::Idle if sup.swap.pending.is_none() => return false,
        Trigger::Asked(..) | Trigger::Connect(..) | Trigger::Idle | Trigger::Slash(..) => {}
    }
    let pending = sup.swap.pending.as_ref();
    let accept = matches!(
        trigger,
        Trigger::Asked(_, _, true) | Trigger::Slash(_, _, true)
    ) || pending.is_some_and(|pending| pending.accept_kernel_loss);
    let outcome = attempt(sup, rx, served, &mut stop, accept).await;
    if stop {
        let _ = sup.input.send(Input::Shutdown);
    }
    let staying = outcome.is_err();
    match (outcome, trigger) {
        (Ok(ready), Trigger::Asked(client, id, _)) => {
            let ready = serde_json::to_value(ready).unwrap_or_default();
            sup.send_client(client, result_frame(id, ready));
        }
        (Ok(ready), Trigger::Slash(client, id, _)) => {
            let (pid, version, loaded) = (ready.pid, ready.version, ready.sessions.len());
            let moved = format!(
                "server pid {pid} now serves yi {version}; {loaded} session(s) loaded again"
            );
            sup.send_client(client, said(id, moved));
        }
        (Ok(_), Trigger::Connect(..) | Trigger::Idle) => {}
        (Err((_, Then::Wait(waiting))), trigger) => {
            let pending = sup.swap.pending.get_or_insert_with(|| Pending {
                waiting: AcpUpgradeWaiting::default(),
                accept_kernel_loss: false,
                stamp,
                armed: false,
            });
            pending.accept_kernel_loss |= accept;
            pending.waiting.waiting = waiting;
            let waiting = pending.waiting.clone();
            arm(sup);
            tell_held(sup, trigger, &waiting);
        }
        (Err((why, then)), trigger) => {
            if let Then::Remember = then {
                sup.swap.upgrade_failed = stamp;
                sup.swap.pending = None;
            }
            let refused = format!("server upgrade refused: {why}; this server keeps serving");
            match trigger {
                Trigger::Asked(client, id, _) => {
                    sup.send_client(client, error_frame(id, BUSY, &refused));
                }
                Trigger::Slash(client, id, _) => sup.send_client(client, said(id, refused)),
                Trigger::Connect(client, id, frame) => {
                    note(&sup.options.socket, &refused);
                    sup.initialize(client, id, &frame);
                }
                Trigger::Idle => note(&sup.options.socket, &refused),
            }
        }
    }
    !staying
}

/// Invariant: a handover while `/update`'s child runs would wait on it to drop the runtime; the
/// child's own move comes once it is done, after the flag is cleared.
fn held_for_update(sup: &mut Supervisor, trigger: Trigger) {
    if let Trigger::Idle = trigger
        && let Some(pending) = &mut sup.swap.pending
    {
        pending.armed = false;
        arm(sup);
    }
    let waiting = AcpUpgradeWaiting {
        waiting: vec!["an /update is running".to_owned()],
        extra: serde_json::Map::new(),
    };
    tell_held(sup, trigger, &waiting);
}

fn tell_held(sup: &mut Supervisor, trigger: Trigger, waiting: &AcpUpgradeWaiting) {
    let why = waiting.waiting.join("; ");
    let held = if why.contains("snapshot cannot hold") {
        format!(
            "Reload queued. Save kernel state or authorize loss with /reload --accept-kernel-loss. {why}"
        )
    } else {
        format!("Reload queued. Waiting for active work: {why}")
    };
    match trigger {
        Trigger::Asked(client, id, _) => {
            let data = serde_json::to_value(waiting).unwrap_or_default();
            let error = json!({"code": BUSY, "message": held, "data": data});
            let line = json!({"jsonrpc": "2.0", "id": id, "error": error});
            sup.send_client(client, line.to_string());
        }
        Trigger::Slash(client, id, _) => sup.send_client(client, said(id, held)),
        Trigger::Connect(client, id, frame) => sup.initialize(client, id, &frame),
        Trigger::Idle => {}
    }
}

/// A successor's boot: the old server's roots are loaded again before anyone is accepted, then
/// the one ready line goes to stdout, the only thing a server ever writes there.
pub(crate) async fn adopt(
    sup: &mut Supervisor,
    rx: &mut mpsc::UnboundedReceiver<Input>,
    announce: bool,
) {
    let Some(record) = take_record(&sup.options.socket) else {
        if announce {
            say_ready(sup, Vec::new(), Vec::new());
        }
        return;
    };
    let mut stop = false;
    let (pid, version) = (std::process::id(), &sup.options.agent_version);
    let moved =
        format!("server pid {pid} now serves yi {version}; this session loaded again from disk");
    let (sessions, failed) = restore(sup, rx, &record, Some(&moved), &mut stop).await;
    sup.persist();
    if stop {
        let _ = sup.input.send(Input::Shutdown);
    }
    if announce {
        say_ready(sup, sessions, failed);
    }
}

fn ready(sup: &Supervisor, sessions: Vec<String>, failed: Vec<String>) -> AcpServerReplaceResult {
    AcpServerReplaceResult {
        pid: std::process::id(),
        version: sup.options.agent_version.clone(),
        binary: sup.swap.image.path().display().to_string(),
        sessions,
        failed,
        extra: serde_json::Map::new(),
    }
}

fn say_ready(sup: &Supervisor, sessions: Vec<String>, failed: Vec<String>) {
    use std::io::Write;
    let line = serde_json::to_string(&ready(sup, sessions, failed)).unwrap_or_default();
    // Incident: the old server exits after reading this, so a later write would hit a closed
    // pipe; this is the last write to stdout and a failed one is ignored.
    let mut stdout = std::io::stdout().lock();
    let _said = writeln!(stdout, "{line}").and_then(|()| stdout.flush());
}

/// A refusal no client asked for goes to the log beside the socket, where `yi serve` already
/// keeps its workers' last words.
fn note(socket: &Path, line: &str) {
    use std::io::Write;
    if let Ok(mut log) = crate::swap::open_log(socket) {
        let _noted = writeln!(log, "yi serve: {line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with a server whose own file could not be linked beside its socket handing over
    /// anyway, so a successor that failed would restart its projects on the new build.
    #[tokio::test]
    async fn a_server_with_no_link_to_its_own_file_refuses_the_upgrade_by_name()
    -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("yi-unpinned-{}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let socket = dir.join("s.sock");
        let _stale = std::fs::remove_file(&socket);
        let listener =
            std::os::unix::net::UnixListener::bind(&socket).map_err(|error| error.to_string())?;
        let mut served = Served::new(listener.into(), std::thread::spawn(|| ()));
        let mut sup = crate::daemon::tests::supervisor_with_rows();
        sup.options.socket = socket;
        let (sink, mut replies) = mpsc::channel(4);
        sup.clients.insert(7, sink);
        let (_input, mut rx) = mpsc::unbounded_channel();
        let asked = Trigger::Asked(7, json!(1), false);
        assert!(!upgrade(&mut sup, &mut rx, &mut served, asked).await);
        let reply = replies.try_recv().map_err(|error| error.to_string())?;
        assert!(
            reply.contains("server upgrade refused: no hard link to"),
            "{reply}"
        );
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// Dies with `/pin` reaching the worker, which knows no pin, so a composer's `/pin` on Desktop
    /// or the phone answers "unknown command" and no list ever shows the pin.
    #[tokio::test]
    async fn slash_pin_flips_the_pin_the_daemon_lists() -> Result<(), String> {
        let mut sup = crate::daemon::tests::supervisor_with_rows();
        let (sink, mut replies) = mpsc::channel(4);
        sup.clients.insert(7, sink);
        let mut said = Vec::new();
        for id in [1, 2] {
            let params = json!({"sessionId": "loose", "line": "pin"});
            let frame =
                json!({"jsonrpc": "2.0", "id": id, "method": "_yi/slash", "params": params});
            sup.handle_client_line(7, frame).await;
            let reply = replies.try_recv().map_err(|error| error.to_string())?;
            let listed = crate::method::daemon_listed(&sup.sessions);
            let row = listed.sessions.iter().find(|row| row.session_id == "loose");
            said.push((
                reply.contains("pinned: this session heads"),
                row.and_then(|row| row.meta.yi.pinned_ms).is_some(),
            ));
        }
        assert_eq!(
            said,
            [(true, true), (false, false)],
            "pinned, then unpinned"
        );
        Ok(())
    }
}
