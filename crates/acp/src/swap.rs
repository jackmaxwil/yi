//! Worker replacement: a root's `yi acp` worker is swapped for a freshly built binary while the
//! supervisor, its clients and every session's ledger stay where they are.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use yi_types::acp_method::{AcpWorkerReplaceParams, AcpWorkerReplaceResult, AcpWorkerWake};
use yi_types::search::BUSY;

use crate::AcpState;
use crate::daemon::{ClientId, Input, Supervisor, Worker, error_frame, result_frame};

mod trial;

const INVALID_PARAMS: i64 = -32602;
pub(crate) const PREPARE_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const RESTORE_TIMEOUT: Duration = Duration::from_secs(60);
pub(crate) const SWAP_ID: &str = "swap_";
const RESTORE_ID: &str = "restore_";

/// Per-root replacement state: the binary a root was last replaced with is what later spawns of
/// that root use, so a dead worker cannot bring the superseded build back.
#[derive(Default)]
pub(crate) struct Swaps {
    pub(crate) binaries: HashMap<String, PathBuf>,
    /// The roots whose override is a trial build; dropping one removes its pinned file.
    pub(crate) trials: HashMap<String, trial::Trial>,
    pub(crate) next_generation: u64,
    next_id: u64,
    active: HashMap<String, Swap>,
    /// When the worker of each root was started.
    pub(crate) begun: HashMap<String, Instant>,
    /// The roots whose last worker died as it loaded.
    unloaded: std::collections::HashSet<String>,
    pub(crate) image: crate::daemon::handover::Image,
    /// The file a handover onto failed; a connect does not try that same file again.
    pub(crate) upgrade_failed: Option<yi_runtime::image::Stamp>,
    pub(crate) pending: Option<crate::daemon::handover::Pending>,
    /// The file the last probe passed, so a held upgrade's retries do not start it again.
    pub(crate) probed: Option<yi_runtime::image::Stamp>,
    /// Set from the accept's pause until it resumes: client requests are refused, not served.
    pub(crate) retiring: bool,
    /// The build each client's `initialize` named, for `/update status`.
    pub(crate) versions: HashMap<ClientId, String>,
    /// Set while a `/update` child runs; a second one is refused rather than run beside it.
    pub(crate) updating: Arc<std::sync::atomic::AtomicBool>,
}

impl Swaps {
    pub(crate) fn active_root(&self) -> Option<&str> {
        let busy = self
            .active
            .iter()
            .find(|(_, swap)| swap.stage != Stage::Held);
        busy.map(|(root, _)| root.as_str())
    }

    pub(crate) fn fresh_id(&mut self) -> u64 {
        self.next_id = self.next_id.wrapping_add(1);
        self.next_id
    }
}

struct Swap {
    id: u64,
    generation: u64,
    binary: PathBuf,
    client: ClientId,
    /// Taken once a held replace is answered with what it waits on; later news is a notice.
    request: Option<Value>,
    slash: bool,
    stage: Stage,
    sessions: Vec<String>,
    retiring: Option<tokio::process::Child>,
    asked: AcpWorkerReplaceParams,
    /// What the answer and `/update status` call the build: its path, or the trial's commit.
    label: String,
    trial: Option<trial::Trial>,
    superseded: Option<u64>,
    /// The sentence a replace that fell back to the installed build ends with.
    fell_back: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    Held,
    Preparing,
    Exiting,
    Restoring,
}

/// The session a worker line is relayed to unparsed: an update that changes no state the
/// supervisor keeps (a state change or a rename does), and is no request awaiting an answer.
fn raw_relay_session(route: &yi_types::acp::AcpRoute<'_>) -> Option<(String, Option<String>)> {
    let params = route.params.as_ref()?;
    let kind = params.update.as_ref()?.session_update?;
    if route.method != Some("session/update")
        || route.id
        || matches!(kind, "state_update" | "_yi/name")
    {
        return None;
    }
    let to = (params.meta.as_ref()).and_then(|meta| meta.yi.as_ref()?.replay_to);
    Some((params.session_id?.to_owned(), to.map(str::to_owned)))
}

/// The old worker's inventory answer or the new worker's restore answer, by id prefix.
pub(crate) fn is_reply(frame: &Value) -> bool {
    frame.get("method").is_none()
        && frame
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| id.starts_with(SWAP_ID) || id.starts_with(RESTORE_ID))
}

fn executable(path: &str) -> Result<PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;
    let invalid = |why: String| format!("invalid --binary {path}: {why}");
    let canonical = std::fs::canonicalize(path).map_err(|error| invalid(error.to_string()))?;
    let meta = std::fs::metadata(&canonical).map_err(|error| invalid(error.to_string()))?;
    if !meta.is_file() {
        return Err(invalid("not a regular file".to_owned()));
    }
    if meta.permissions().mode() & 0o111 == 0 {
        return Err(invalid("not executable".to_owned()));
    }
    Ok(canonical)
}

/// Worker stderr lands here, owner-only beside the socket; /dev/null kept a worker's dying words.
pub(crate) fn open_log(socket: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(socket.with_extension("worker.log"))
}

pub(crate) fn worker_log(socket: &std::path::Path) -> Stdio {
    open_log(socket).map_or_else(|_| Stdio::null(), Stdio::from)
}
impl Supervisor {
    /// Invariant: the binary a root was last replaced with outranks the server's own image path,
    /// which would bring the superseded worker back.
    pub(crate) fn spawn_worker(&mut self, root: &str) -> Result<(), String> {
        let _span = yi_types::trace::span("daemon.spawn_worker").arg("root", root);
        let exe = match self.swap.binaries.get(root) {
            Some(binary) => binary.clone(),
            None => self.swap.image.spawned().to_path_buf(),
        };
        let mut command = tokio::process::Command::new(exe);
        command
            .arg("acp")
            .arg("--cwd")
            .arg(root)
            .args(&self.options.worker_args)
            .env(yi_types::SERVED_WORKER_VAR, std::process::id().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(worker_log(&self.options.socket));
        let mut child = command.spawn().map_err(|error| error.to_string())?;
        let stdin = child.stdin.take().ok_or("worker has no stdin")?;
        let stdout = child.stdout.take().ok_or("worker has no stdout")?;
        let input = self.input.clone();
        let worker_root = root.to_owned();
        self.swap.next_generation = self.swap.next_generation.wrapping_add(1);
        let generation = self.swap.next_generation;
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let parsing =
                    yi_types::trace::span("daemon.parse_worker_line").arg("bytes", line.len());
                let raw = raw_relay_session(&serde_json::from_str(&line).unwrap_or_default());
                let frame = match raw {
                    Some(_) => None,
                    None => serde_json::from_str::<Value>(&line).ok(),
                };
                drop(parsing);
                let root = worker_root.clone();
                // Invariant: a replay frame the cheap read could not take keeps its tag and its route.
                let tagged = |f: &Value| {
                    let to = f.pointer("/params/_meta/yi/replayTo")?.as_str()?.to_owned();
                    Some((
                        f.pointer("/params/sessionId")?.as_str()?.to_owned(),
                        Some(to),
                    ))
                };
                let raw = raw.or_else(|| frame.as_ref().and_then(tagged));
                let sent = match (raw, frame) {
                    (Some((session, to)), _) => input.send(Input::WorkerNotification(
                        root, generation, session, to, line,
                    )),
                    (None, Some(value)) => {
                        input.send(Input::WorkerLine(root, generation, value, line))
                    }
                    (None, None) => continue,
                };
                if sent.is_err() {
                    break;
                }
            }
            let _ = input.send(Input::WorkerClosed(worker_root.clone(), generation));
        });
        let worker = Worker {
            child,
            stdin,
            generation,
        };
        self.workers.insert(root.to_owned(), worker);
        self.swap.begun.insert(root.to_owned(), Instant::now());
        Ok(())
    }
    pub(crate) async fn write_worker(&mut self, root: &str, line: String) -> bool {
        let Some(worker) = self.workers.get_mut(root) else {
            return false;
        };
        let mut payload = line.into_bytes();
        payload.push(b'\n');
        worker.stdin.write_all(&payload).await.is_ok()
    }

    /// Whether `generation` is still the worker this root serves: a superseded worker's close
    /// must not tear down the build that replaced it.
    pub(crate) fn serves(&self, root: &str, generation: u64) -> bool {
        self.workers
            .get(root)
            .is_some_and(|worker| worker.generation == generation)
    }

    pub(crate) fn swap_refusal(&self, root: &str) -> Option<String> {
        let swap = self
            .swap
            .active
            .get(root)
            .filter(|swap| swap.stage != Stage::Held)?;
        Some(format!(
            "worker replacement {} is in progress for {root} (generation {} -> {}); nothing was sent; retry after _yi/worker_replaced",
            swap.id,
            swap.generation,
            swap.generation.wrapping_add(1)
        ))
    }

    /// The swap waiting on this worker's close, so its close completes the swap instead of
    /// being read as an unexpected death.
    pub(crate) fn swap_closing(&self, root: &str, generation: u64) -> bool {
        self.swap
            .active
            .get(root)
            .is_some_and(|swap| swap.stage == Stage::Exiting && swap.generation == generation)
    }

    /// `_yi/worker_replace {cwd, binary}` replaces one root's worker, by default with the
    /// server's own build; `{}` the whole server.
    pub(crate) async fn replace(
        &mut self,
        client: ClientId,
        id: Option<Value>,
        frame: &Value,
        slash: bool,
    ) {
        let Some(id) = id else { return };
        let refuse = |code: i64, why: String| Err((code, why));
        let asked: AcpWorkerReplaceParams = crate::method::parse(crate::method::params_of(frame));
        let own = self.swap.image.spawned().display().to_string();
        let (root, binary) = match (asked.cwd.clone(), asked.binary.clone()) {
            (Some(root), binary) => (root, binary.unwrap_or(own)),
            (None, None) if self.swap.image.stale().is_none() => {
                let path = self.swap.image.path().display();
                let refused = format!("already serving {path}; nothing was replaced");
                return self.told(client, id, slash, refuse(BUSY, refused));
            }
            (None, None) => {
                let accept = asked.accept_kernel_loss;
                let whole = crate::daemon::handover::Trigger::Asked(client, id, accept);
                let _queued = self.input.send(Input::Upgrade(whole));
                return;
            }
            (None, Some(_)) => {
                let refused = "_yi/worker_replace takes a cwd with a binary".to_owned();
                return self.told(client, id, slash, refuse(INVALID_PARAMS, refused));
            }
        };
        let superseded = match self.swap.active.get(&root) {
            Some(swap) if swap.stage == Stage::Held => Some(swap.id),
            Some(swap) => {
                let busy = format!(
                    "worker replacement {} is already in progress for {root}",
                    swap.id
                );
                return self.told(client, id, slash, refuse(BUSY, busy));
            }
            None => None,
        };
        let binary = match executable(&binary) {
            Ok(binary) => binary,
            Err(refused) => return self.told(client, id, slash, refuse(INVALID_PARAMS, refused)),
        };
        let Some(generation) = self.workers.get(&root).map(|worker| worker.generation) else {
            if slash {
                return self.restart_dead(client, id, slash, &root);
            }
            let mut served: Vec<&str> = self.workers.keys().map(String::as_str).collect();
            served.sort_unstable();
            let refused = format!(
                "no worker serves {root}; nothing was replaced; served roots: [{}]",
                served.join(", ")
            );
            return self.told(client, id, slash, refuse(INVALID_PARAMS, refused));
        };
        let replacement = self.swap.fresh_id();
        let trial = match self.trial_of(&asked, &binary, replacement).await {
            Ok(trial) => trial,
            Err(why) => {
                let refused = format!("{why}; nothing was replaced");
                return self.told(client, id, slash, refuse(INVALID_PARAMS, refused));
            }
        };
        let label = trial
            .as_ref()
            .map_or(binary.display().to_string(), trial::Trial::label);
        let binary = trial.as_ref().map_or(binary, |trial| trial.pin.clone());
        self.swap.active.insert(
            root.clone(),
            Swap {
                id: replacement,
                generation,
                binary,
                client,
                request: Some(id),
                slash,
                stage: Stage::Preparing,
                sessions: Vec::new(),
                retiring: None,
                asked,
                label,
                trial,
                superseded,
                fell_back: None,
            },
        );
        self.prepare(&root).await;
    }

    /// Asks the old worker for its inventory; a held replace asks again on each retry.
    async fn prepare(&mut self, root: &str) {
        let Some(swap) = self.swap.active.get_mut(root) else {
            return;
        };
        swap.stage = Stage::Preparing;
        let (replacement, generation) = (swap.id, swap.generation);
        let prepare = json!({
            "jsonrpc": "2.0",
            "id": format!("{SWAP_ID}{replacement}"),
            "method": "_yi/prepare_replace",
            "params": {"replacementId": replacement, "generation": generation,
                "acceptKernelLoss": swap.asked.accept_kernel_loss},
        });
        if !self.write_worker(root, prepare.to_string()).await {
            self.refuse_swap(root, "the worker exited before it answered");
            return;
        }
        self.schedule_timeout(root, replacement, Stage::Preparing, PREPARE_TIMEOUT);
    }

    fn schedule_timeout(&self, root: &str, id: u64, stage: Stage, after: Duration) {
        let input = self.input.clone();
        let root = root.to_owned();
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            let _ = input.send(Input::SwapTimeout(root, id, stage));
        });
    }

    /// The old worker's inventory: blockers leave it serving, a prepared answer ends it.
    pub(crate) async fn swap_reply(&mut self, root: &str, frame: &Value) {
        let Some(swap) = self.swap.active.get(root) else {
            return;
        };
        let (id, stage, held) = (swap.id, swap.stage, swap.asked.when_idle);
        let reply = frame.get("id").and_then(Value::as_str).unwrap_or("");
        match stage {
            Stage::Preparing if reply == format!("{SWAP_ID}{id}") => {
                if frame.pointer("/result/prepared").and_then(Value::as_bool) != Some(true) {
                    let mut blockers: Vec<String> = frame
                        .pointer("/result/blockers")
                        .and_then(Value::as_array)
                        .map(|rows| {
                            rows.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect()
                        })
                        .unwrap_or_default();
                    if held && !blockers.is_empty() {
                        return self.hold(root, blockers);
                    }
                    if blockers.is_empty() {
                        blockers.push(
                            frame
                                .pointer("/error/message")
                                .and_then(Value::as_str)
                                .unwrap_or("the old worker refused")
                                .to_owned(),
                        );
                    }
                    self.refuse_swap(root, &blockers.join("; "));
                    return;
                }
                // Invariant: only an accepted prepared answer retires the worker; closing its stdin
                // ends it, and one still alive at the timeout is killed.
                let retiring = self.workers.remove(root).map(|worker| worker.child);
                if let Some(swap) = self.swap.active.get_mut(root) {
                    swap.stage = Stage::Exiting;
                    swap.retiring = retiring;
                    swap.sessions = frame
                        .pointer("/result/sessions")
                        .and_then(Value::as_array)
                        .map(|rows| {
                            rows.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect()
                        })
                        .unwrap_or_default();
                }
                self.schedule_timeout(root, id, Stage::Exiting, PREPARE_TIMEOUT);
            }
            Stage::Restoring if reply == format!("{RESTORE_ID}{id}") => {
                let failed: Vec<String> = frame
                    .pointer("/result/failed")
                    .and_then(Value::as_array)
                    .map(|rows| {
                        rows.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_else(|| {
                        vec![
                            frame
                                .pointer("/error/message")
                                .and_then(Value::as_str)
                                .unwrap_or("the new worker did not answer the restore")
                                .to_owned(),
                        ]
                    });
                let why = (!failed.is_empty()).then(|| failed.join("; "));
                self.finish_swap(root, why);
            }
            Stage::Held | Stage::Preparing | Stage::Exiting | Stage::Restoring => {}
        }
    }

    /// The prepared worker closed: the requested binary takes its place, then the sessions it
    /// owned are loaded again and the attached clients are told to resume.
    pub(crate) async fn swap_exited(&mut self, root: &str) {
        let Some(swap) = self.swap.active.get_mut(root) else {
            return;
        };
        swap.stage = Stage::Restoring;
        let (binary, label) = (swap.binary.clone(), swap.label.clone());
        // Invariant: a slash line's answer lands before the panes resume, whose replay wipes it.
        let said = swap
            .slash
            .then(|| format!("project {root} restarted on {label}"));
        if let Some(mut child) = swap.retiring.take() {
            let _reaped = child.start_kill();
        }
        let trial = swap.trial.take();
        // Invariant: the server's own build is no override, since a successor never has this pin.
        if std::fs::canonicalize(self.swap.image.spawned()).is_ok_and(|own| own == binary) {
            self.swap.binaries.remove(root);
        } else {
            self.swap.binaries.insert(root.to_owned(), binary);
        }
        match trial {
            Some(trial) => drop(self.swap.trials.insert(root.to_owned(), trial)),
            None => drop(self.swap.trials.remove(root)),
        }
        self.answer_open(root);
        let why = match self.spawn_worker(root) {
            Ok(()) if self.restore_root(root, said).await => return,
            Ok(()) => "the new worker exited before restoring".to_owned(),
            Err(error) => error,
        };
        self.fall_back(root, &why).await;
    }

    /// Asks the root's new worker to load the swap's sessions again, waking the one it names;
    /// even none is asked, so a build that dies at once is caught before success is answered.
    async fn restore_root(&mut self, root: &str, said: Option<String>) -> bool {
        let Some(swap) = self.swap.active.get(root) else {
            return true;
        };
        let id = swap.id;
        let restore = json!({
            "jsonrpc": "2.0",
            "id": format!("{RESTORE_ID}{id}"),
            "method": "_yi/restore",
            "params": {"sessions": swap.sessions, "said": said, "wake": swap.asked.wake},
        });
        if !self.write_worker(root, restore.to_string()).await {
            return false;
        }
        self.schedule_timeout(root, id, Stage::Restoring, RESTORE_TIMEOUT);
        true
    }

    /// Each timer is its own stage's deadline: one that fires after its stage passed is void.
    pub(crate) async fn swap_timeout(&mut self, root: &str, id: u64, stage: Stage) {
        let current =
            (self.swap.active.get(root)).is_some_and(|swap| swap.id == id && swap.stage == stage);
        if !current {
            return;
        }
        match stage {
            Stage::Held => self.prepare(root).await,
            Stage::Preparing => {
                let why = format!(
                    "the old worker did not answer within {} s",
                    PREPARE_TIMEOUT.as_secs()
                );
                self.refuse_swap(root, &why);
            }
            Stage::Exiting => {
                let retiring = self
                    .swap
                    .active
                    .get_mut(root)
                    .and_then(|swap| swap.retiring.as_mut());
                if let Some(child) = retiring {
                    let _killed = child.start_kill();
                }
            }
            Stage::Restoring => {
                let why = format!(
                    "the session restore did not answer within {} s",
                    RESTORE_TIMEOUT.as_secs()
                );
                self.fall_back(root, &why).await;
            }
        }
    }

    /// A replacement whose worker died under it: the caller is told nothing replaced it.
    pub(crate) fn abandon_swap(&mut self, root: &str, why: &str) {
        let Some(swap) = self.swap.active.remove(root) else {
            return;
        };
        let failed = format!("worker replacement failed for {root}: {why}");
        self.answer(root, swap, Err((BUSY, failed)));
    }

    /// A replacement that did not happen: the old worker keeps serving and its caller is told.
    pub(crate) fn refuse_swap(&mut self, root: &str, why: &str) {
        let Some(swap) = self.swap.active.remove(root) else {
            return;
        };
        let refused = format!("worker replacement refused for {root}: {why}; nothing was replaced");
        self.answer(root, swap, Err((BUSY, refused)));
    }

    /// A replacement that happened, with or without a restore failure: success is answered
    /// only when every acknowledged session loaded again on the build that was asked for.
    fn finish_swap(&mut self, root: &str, failed: Option<String>) {
        let Some(swap) = self.swap.active.remove(root) else {
            return;
        };
        let to = self
            .workers
            .get(root)
            .map_or(swap.generation, |worker| worker.generation);
        let binary = self.swap.binaries.get(root).cloned();
        let binary = binary.unwrap_or_else(|| self.swap.image.spawned().to_path_buf());
        let sessions = self.notify_replaced(root, to, &binary);
        if let Some(why) = failed.or_else(|| swap.fell_back.clone()) {
            let refused =
                format!("worker replacement failed for {root}: {why}; generation {to} is serving");
            return self.answer(root, swap, Err((BUSY, refused)));
        }
        let (label, loaded) = (&swap.label, sessions.len());
        let mut text = format!(
            "project {root} restarted on {label}, generation {} -> {to}; {loaded} session(s) loaded again",
            swap.generation
        );
        if let Some(held) = swap.superseded {
            text.push_str(&format!("; it replaced held replacement {held}"));
        }
        let result = crate::method::worker_replace(AcpWorkerReplaceResult {
            replacement_id: swap.id,
            from: swap.generation,
            to,
            binary: binary.display().to_string(),
            sessions,
            extra: serde_json::Map::new(),
        });
        self.answer(root, swap, Ok((result, text)));
    }

    /// The swap's request is answered; one already answered as held hears it as a notice.
    fn answer(&self, root: &str, swap: Swap, answer: Result<(Value, String), (i64, String)>) {
        match swap.request {
            Some(id) => self.told(swap.client, id, swap.slash, answer),
            None => {
                let (Ok((_, text)) | Err((_, text))) = answer;
                self.notice_root(root, &text);
            }
        }
    }

    /// A slash line is answered as `{text}`, which every client shows; a request, as its frame.
    fn told(
        &self,
        client: ClientId,
        id: Value,
        slash: bool,
        answer: Result<(Value, String), (i64, String)>,
    ) {
        self.send_client(
            client,
            match answer {
                Ok((_, text)) | Err((_, text)) if slash => {
                    result_frame(id, crate::method::text(text))
                }
                Ok((result, _)) => result_frame(id, result),
                Err((code, why)) => error_frame(id, code, &why),
            },
        );
    }

    /// The generation and the process of the worker `root` had, which is ended if it is there yet.
    pub(crate) fn end_worker(&mut self, root: &str) -> Option<(u64, Option<u32>)> {
        let mut worker = self.workers.remove(root)?;
        let pid = worker.child.id();
        let _reap = worker.child.start_kill();
        Some((worker.generation, pid))
    }

    /// A worker died with nobody asking for it: what its tests had running is ended, and its apps
    /// resume as after a swap, or each would show for good what it was doing.
    pub(crate) fn tell_crashed(&mut self, root: &str, gone: Option<(u64, Option<u32>)>) {
        let Some((generation, pid)) = gone else {
            return;
        };
        if let Some(pid) = pid {
            let home = self.options.home.clone();
            let _ends = std::thread::spawn(move || yi_runtime::testing::orphaned(&home, pid));
        }
        // One that dies as it loads, and again, would be started by its own apps without end.
        const LOADED: Duration = Duration::from_secs(3);
        let begun = self.swap.begun.remove(root);
        let loaded = begun.is_none_or(|begun| begun.elapsed() >= LOADED);
        let before = self.swap.unloaded.remove(root);
        if !loaded {
            self.swap.unloaded.insert(root.to_owned());
        }
        if loaded || !before {
            let binary = self.swap.image.spawned().to_path_buf();
            let _sessions = self.notify_replaced(root, generation, &binary);
        }
    }

    /// Tells every attached client its session must resume from the ledger, and answers the
    /// session ids the new generation holds.
    pub(crate) fn notify_replaced(
        &mut self,
        root: &str,
        generation: u64,
        binary: &std::path::Path,
    ) -> Vec<String> {
        let mut sessions: Vec<String> = Vec::new();
        let mut watchers: Vec<(ClientId, String)> = Vec::new();
        for (session_id, entry) in &self.sessions {
            if entry.root != root {
                continue;
            }
            sessions.push(session_id.clone());
            for client in &entry.attached {
                watchers.push((*client, session_id.clone()));
            }
        }
        let update =
            crate::update::worker_replaced_update(binary.display().to_string(), generation);
        for (client, session_id) in watchers {
            let frame = crate::update::update_notification(&session_id, update.clone());
            self.send_client(client, frame.to_string());
        }
        sessions
    }
}

impl AcpState {
    /// Every reason this worker may not be replaced, named; empty means it may.
    pub(crate) fn replace_blockers(&self, accept_kernel_loss: bool, carry: bool) -> Vec<String> {
        let mut blockers: Vec<String> = self
            .building
            .keys()
            .map(|id| format!("session {id} is still starting"))
            .collect();
        for (id, handle) in &self.sessions {
            let session = &handle.session;
            let running = session.status() == yi_runtime::Status::Running;
            if running || session.settling() || handle.checks.is_open() {
                blockers.push(format!("session {id} is running a turn"));
            }
            if !crate::update::queued(&handle.prompts).is_empty() {
                blockers.push(format!("session {id} has a queued prompt"));
            }
            if yi_runtime::debug::live(session.job_owner()) {
                blockers.push(format!("session {id} is debugging a program"));
            }
            if !carry && session.pending_count() > 0 {
                blockers.push(format!("session {id} has pending session input"));
            }
            if yi_runtime::testing::live(session.job_owner()) {
                blockers.push(format!("session {id} is running tests"));
            }
            if let Some(kernel) = session.kernel_service() {
                for why in kernel.reload_blockers(accept_kernel_loss) {
                    blockers.push(format!("session {id} {why}"));
                }
            }
            if let Some(child) = handle
                .host
                .children_view()
                .into_iter()
                .find(|child| child.update.status == yi_types::subagent::ChildStatus::Running)
            {
                blockers.push(format!(
                    "session {id} has a running child {}",
                    child.update.id.as_str()
                ));
            }
        }
        for job in yi_runtime::running_jobs() {
            blockers.push(format!("a job is running: {job}"));
        }
        if Arc::strong_count(&self.changing) > 1 {
            blockers.push("a replace or an undo over several files is running".to_owned());
        }
        for top in yi_runtime::commit::running() {
            blockers.push(format!("a commit or push is running in {}", top.display()));
        }
        let asking = self
            .pending
            .lock()
            .map(|asks| asks.as_ref().is_some_and(|asks| !asks.is_empty()))
            .unwrap_or(true);
        if asking {
            blockers.push("a permission ask is in flight".to_owned());
        }
        if Arc::strong_count(&self.merging) > 1 {
            blockers.push("a merge is running".to_owned());
        }
        blockers
    }

    /// Invariant: an open checked loop owns its session's pause, and its end lifts it.
    fn pause_wakes(&self, on: bool) {
        for handle in self.sessions.values().filter(|h| !h.checks.is_open()) {
            handle.session.pause_wakes(on);
        }
    }

    /// `_yi/prepare_replace`: the inventory, then a checked flush of every kernel so the next worker
    /// boots the same variables; `inventory` stops before the flush, and resumes paused wakes.
    pub(crate) async fn prepare_replace(
        &mut self,
        inventory: bool,
        accept_loss: bool,
        carry: bool,
    ) -> Value {
        self.writes_settled().await;
        if inventory {
            self.pause_wakes(false);
        }
        let blockers = self.replace_blockers(accept_loss, carry);
        if !blockers.is_empty() || inventory {
            let prepared = blockers.is_empty();
            return json!({"prepared": prepared, "blockers": blockers, "sessions": []});
        }
        // Invariant: a queue copied for the next worker is neither read nor added to by a wake here.
        if carry {
            self.pause_wakes(true);
        }
        let sessions: Vec<String> = self.sessions.keys().cloned().collect();
        for handle in self.sessions.values() {
            if let Some(kernel) = handle.session.kernel_service() {
                kernel.dispose().await;
            }
        }
        // A wake can start a turn before the pause or, uncarried, during a dispose, so ask again.
        let mut blockers = self.replace_blockers(accept_loss, carry);
        let mut input = serde_json::Map::new();
        for (id, handle) in self.sessions.iter().filter(|_| carry) {
            if handle.session.pending_count() != 0 {
                match handle.session.pending_input() {
                    Ok(queue) => drop(input.insert(id.clone(), queue)),
                    Err(why) => blockers.push(why),
                }
            }
        }
        if !blockers.is_empty() {
            self.pause_wakes(false);
            return json!({"prepared": false, "blockers": blockers, "sessions": []});
        }
        json!({"prepared": true, "blockers": [], "sessions": sessions,"input":input})
    }

    /// Every blocker but another session's: a job or a permission ask belongs to the worker.
    fn reload_blockers(&self, id: &str, accept: bool) -> Vec<String> {
        let mine = format!("session {id} ");
        let blockers = self.replace_blockers(accept, false).into_iter();
        blockers
            .filter(|why| why.starts_with(&mine) || !why.starts_with("session "))
            .collect()
    }

    /// `/reload`, inline on the request loop so no request for this worker lands mid-way: the
    /// blockers, the kernel saved, the session loaded again and its clients told to resume.
    pub(crate) async fn reload_session(&mut self, params: &Value) -> Result<Value, (i64, String)> {
        let said = |text: String| Ok(crate::method::text(text));
        let id = Self::session_id(params)?;
        let line = params
            .get("line")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let words: Vec<&str> = line.split_whitespace().skip(1).collect();
        let accept = words == ["--accept-kernel-loss"];
        if !words.is_empty() && !accept {
            return said(yi_runtime::image::USAGE.to_owned());
        }
        self.ensure_loaded(&id);
        self.writes_settled().await;
        let session = Arc::clone(&self.session(params)?.0.session);
        let blockers = self.reload_blockers(&id, accept);
        let why = session.reload_refused().map(str::to_owned);
        if let Some(why) = why.or_else(|| (!blockers.is_empty()).then(|| blockers.join("; "))) {
            return said(format!("/reload refused: {why}; nothing was reloaded"));
        }
        if let Some(kernel) = session.kernel_service() {
            kernel.dispose().await;
        }
        // A heartbeat can start a turn while the dispose is awaited, so ask again.
        let blockers = self.reload_blockers(&id, accept);
        if !blockers.is_empty() {
            let why = blockers.join("; ");
            return said(format!(
                "/reload refused: {why}; its kernel was already saved and stopped, and starts again from that save on next use"
            ));
        }
        self.user_cells.close(&id);
        self.drop_session(&id);
        self.open_later(&id)
            .map_err(|why| (crate::INTERNAL_ERROR, why))?;
        let exe = std::env::current_exe()
            .unwrap_or_default()
            .display()
            .to_string();
        let replaced = crate::update::worker_replaced_update(exe, 0);
        (self.sink)(&crate::update::update_notification(&id, replaced));
        let loaded = format!("session {id} loaded again from disk");
        self.reloaded.insert(id, loaded);
        Ok(json!({}))
    }

    /// `_yi/restore`: load the sessions the previous worker owned, without replay. Their
    /// schedulers and mailbox subscriptions bind from the ledger as a fresh daemon's would.
    pub(crate) fn restore(&mut self, params: &Value) -> Value {
        let ids: Vec<String> = params
            .get("sessions")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let said = params.get("said").and_then(Value::as_str);
        let mut restored = Vec::new();
        let mut failed = Vec::new();
        for id in ids {
            if self.sessions.contains_key(&id) || self.building.contains_key(&id) {
                restored.push(id);
                continue;
            }
            match self.open_later(&id) {
                Ok(_) => restored.push(id),
                Err(why) => failed.push(format!("session {id}: {why}")),
            }
        }
        if let Some(input) = params.get("input").and_then(Value::as_object) {
            restored.retain(|id| {
                let Some(queue) = input.get(id) else {
                    return true;
                };
                self.settle(id);
                let result = self
                    .sessions
                    .get(id)
                    .ok_or_else(|| "session did not start".to_owned())
                    .and_then(|handle| handle.session.restore_input(queue));
                if let Err(why) = result {
                    failed.push(format!("session {id}: {why}"));
                    return false;
                }
                true
            });
        }
        if let Some(said) = said {
            let told = restored.iter().map(|id| (id.clone(), said.to_owned()));
            self.reloaded.extend(told);
        }
        let wake = params.get("wake").cloned().map(serde_json::from_value);
        if let Some(Ok(AcpWorkerWake {
            session_id, text, ..
        })) = wake
            && restored.contains(&session_id)
        {
            self.settle(&session_id);
            if let Some(handle) = self.sessions.get(&session_id) {
                let source = yi_types::message::HostSource::Restore;
                let message = yi_types::message::AgentMessage::host_text(source, &text, 0);
                let _delivery = handle.session.deliver(message, true);
            }
        }
        json!({"sessions": restored, "failed": failed})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::tests::{ask, supervisor_with_rows};

    /// Dies with an app left waiting for good on what it asked of a worker a swap retired.
    #[tokio::test]
    async fn what_a_retired_worker_left_unanswered_is_answered_in_words() -> Result<(), String> {
        let mut supervisor = supervisor_with_rows();
        let (client, mut seen) = tokio::sync::mpsc::channel(8);
        supervisor.clients.insert(7, client);
        ask(&mut supervisor, 1, None, None);
        let swap = Swap {
            id: 1,
            generation: 1,
            binary: PathBuf::from("/nowhere/yi"),
            client: 7,
            request: Some(json!("w1")),
            slash: false,
            stage: Stage::Exiting,
            sessions: Vec::new(),
            retiring: None,
            asked: AcpWorkerReplaceParams::default(),
            label: String::new(),
            trial: None,
            superseded: None,
            fell_back: None,
        };
        supervisor.swap.active.insert("/repo".to_owned(), swap);
        supervisor.swap_exited("/repo").await;
        let mut answers = Vec::new();
        while let Ok(line) = seen.try_recv() {
            let frame: Value = serde_json::from_str(&line).map_err(|error| error.to_string())?;
            answers.push((frame["id"].clone(), frame["error"]["message"].clone()));
        }
        let words = "Yi stopped before it answered, so this may or may not have been done.";
        assert!(
            answers.contains(&(json!("r1"), json!(words))),
            "{answers:?}"
        );
        Ok(())
    }

    /// A state change or a rename relayed unparsed would never reach the supervisor's ledger, and
    /// a request would never be remembered for its answer.
    #[test]
    fn only_an_update_that_moves_no_state_relays_unparsed() {
        let route = |id: &str, kind: &str| {
            let line = format!(
                r#"{{"jsonrpc":"2.0","method":"session/update"{id},"params":{{"sessionId":"s1","update":{{"sessionUpdate":"{kind}","content":{{"text":"hi"}}}}}}}}"#
            );
            super::raw_relay_session(&serde_json::from_str(&line).unwrap_or_default())
        };
        let relayed = Some(("s1".to_owned(), None));
        assert_eq!(route("", "agent_message_chunk"), relayed);
        assert_eq!(route("", "state_update"), None);
        assert_eq!(route("", "_yi/name"), None);
        assert_eq!(route(r#","id":null"#, "agent_message_chunk"), None);
    }
}
