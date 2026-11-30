use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value};
use yi_kernel::client::{
    AbortFlag, ExecuteError, ExecuteOptions, HostFuture, HostHandlers, KernelManager, KernelOptions,
};
use yi_tools::{CancelFlag, KernelCellOutcome, ToolOutput};

use crate::args::Args;
pub use crate::kernel_bootstrap::{
    BootFn, RLM_BOOTSTRAP_CODE, compaction_notice, restore_notice_text, rlm_bootstrap_code,
};
use crate::kernel_variables::{
    VARIABLE_MARKER, VariableReply, dump_variable_code, parse_variable_reply, py_literal,
    read_variable_code, render_value,
};
pub use crate::kernel_variables::{VariableName, VariableReadError};
use crate::wiring::make_board;

pub type HostHandlerFn = dyn Fn(Map<String, Value>) -> HostFuture + Send + Sync;

#[derive(Default)]
pub struct HostRegistry {
    handlers: HashMap<String, Arc<HostHandlerFn>>,
    handles: Arc<Mutex<Vec<yi_tools::JobId>>>,
}

impl HostRegistry {
    pub fn register(
        &mut self,
        request_type: &str,
        handler: impl Fn(Map<String, Value>) -> HostFuture + Send + Sync + 'static,
    ) {
        self.handlers
            .insert(request_type.to_owned(), Arc::new(handler));
    }

    /// The kernel's `bash()`: five `exec.*` requests over [`yi_tools::jobs`], each job handle-owned
    /// until `exec.release`, its profile built as it spawns so a grant kept since reaches it.
    pub fn register_exec(
        &mut self,
        (cwd, spawn): (PathBuf, Option<yi_tools::SpawnFn>),
        sandbox: impl Fn() -> Option<yi_tools::Sandbox> + Send + Sync + 'static,
    ) {
        let spawned = Arc::clone(&self.handles);
        self.register("exec.spawn", move |payload| {
            let cwd = cwd.clone();
            let sandbox = sandbox();
            let spawn = spawn.clone();
            let spawned = Arc::clone(&spawned);
            Box::pin(async move {
                let command = payload
                    .str_of("command")
                    .filter(|command| !command.trim().is_empty())
                    .ok_or_else(|| {
                        "exec.spawn requires a non-empty \"command\" argument".to_owned()
                    })?;
                let cancelled: CancelFlag = Arc::new(|| false);
                // A fork's first command carries its units and syncs its toolchain, which blocks.
                let command = command.to_owned();
                let tree = payload.str_of("tree").map(str::to_owned);
                let id = tokio::task::spawn_blocking(move || {
                    let Some(name) = tree else {
                        let (sandbox, spawn) = (sandbox.as_ref(), spawn.as_ref());
                        return yi_tools::jobs::spawn_job(
                            &command, &cwd, &cancelled, sandbox, spawn,
                        );
                    };
                    let at =
                        crate::subagent::tree::free_tree_path(&cwd, &name).ok_or_else(|| {
                            format!("no free tree named \"{name}\": a child runs its own bash")
                        })?;
                    // No proxy or lane of its own: a fork's `bash` reaches loopback and no further.
                    let sandbox = sandbox.map(|mut sandbox| {
                        sandbox.writable.push(at.clone());
                        sandbox
                    });
                    yi_tools::jobs::spawn_job(&command, &at, &cancelled, sandbox.as_ref(), None)
                })
                .await
                .map_err(|error| error.to_string())??;
                lock(&spawned).push(id);
                let mut reply = Map::new();
                reply.insert("job_id".to_owned(), Value::from(id.0));
                Ok(reply)
            })
        });
        self.register("exec.tail", |payload| {
            Box::pin(async move {
                let id = job_id_of(&payload, "exec.tail")?;
                let cursor = payload.u64_of("cursor").unwrap_or(0);
                let chunk = yi_tools::jobs::registry()
                    .output_since(id, cursor)
                    .map_err(|error| error.to_string())?;
                let mut reply = Map::new();
                reply.insert("text".to_owned(), Value::String(chunk.text));
                reply.insert("next".to_owned(), Value::from(chunk.next));
                reply.insert("dropped".to_owned(), Value::from(chunk.dropped));
                Ok(reply)
            })
        });
        self.register("exec.poll", |payload| {
            Box::pin(async move {
                let id = job_id_of(&payload, "exec.poll")?;
                let report = yi_tools::jobs::registry()
                    .report(id)
                    .ok_or_else(|| format!("no such job: {id}"))?;
                Ok(job_report_reply(&report))
            })
        });
        self.register("exec.kill", |payload| {
            Box::pin(async move {
                let id = job_id_of(&payload, "exec.kill")?;
                let outcome = yi_tools::jobs::registry()
                    .kill(id)
                    .map_err(|error| error.to_string())?;
                let mut reply = Map::new();
                let named = match outcome {
                    yi_tools::jobs::KillOutcome::Signalled => "signalled",
                    yi_tools::jobs::KillOutcome::AlreadySettled(_) => "already_settled",
                };
                reply.insert("outcome".to_owned(), Value::String(named.to_owned()));
                Ok(reply)
            })
        });
        let released = Arc::clone(&self.handles);
        self.register("exec.release", move |payload| {
            let released = Arc::clone(&released);
            Box::pin(async move {
                let id = job_id_of(&payload, "exec.release")?;
                let report = yi_tools::jobs::registry()
                    .release(id)
                    .map_err(|error| error.to_string())?;
                lock(&released).retain(|held| *held != id);
                Ok(job_report_reply(&report))
            })
        });
    }
}

fn job_id_of(payload: &Map<String, Value>, request: &str) -> Result<yi_tools::JobId, String> {
    payload
        .u64_of("job_id")
        .map(yi_tools::JobId)
        .ok_or_else(|| format!("{request} requires an integer \"job_id\" argument"))
}

fn job_report_reply(report: &yi_tools::JobReport) -> Map<String, Value> {
    use yi_tools::jobs::{JobState, Outcome};
    let (running, exit_code, killed) = match report.state {
        JobState::Running => (true, None, false),
        JobState::Settled(Outcome::Exited { code }) => (false, code, false),
        JobState::Settled(Outcome::Killed) => (false, None, true),
    };
    let mut reply = Map::new();
    reply.insert("job_id".to_owned(), Value::from(report.id.0));
    reply.insert("command".to_owned(), Value::String(report.command.clone()));
    reply.insert("running".to_owned(), Value::Bool(running));
    reply.insert(
        "exit_code".to_owned(),
        exit_code.map_or(Value::Null, Value::from),
    );
    reply.insert("killed".to_owned(), Value::Bool(killed));
    reply.insert("output".to_owned(), Value::String(report.output.clone()));
    reply
}

fn lock(handles: &Mutex<Vec<yi_tools::JobId>>) -> std::sync::MutexGuard<'_, Vec<yi_tools::JobId>> {
    handles
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl HostHandlers for HostRegistry {
    fn dispatch(&self, request_type: &str, payload: Map<String, Value>) -> Option<HostFuture> {
        let handler = self.handlers.get(request_type)?;
        Some(handler(payload))
    }

    /// Incident: only `exec.release` retired a handle job, so a disposed or crashed kernel
    /// left its children and their registry entries for the host's lifetime.
    fn retire(&self) {
        let registry = yi_tools::jobs::registry();
        for id in lock(&self.handles).drain(..) {
            let _a_settled_job_is_already_retired = registry.kill(id);
            let _releasing_an_unknown_job_is_the_same_absence = registry.release(id);
        }
    }
}

pub type RestoreNoticeFn = dyn Fn(&yi_types::kernel::KernelRestoreResult) + Send + Sync;

pub struct KernelServiceOptions {
    pub cwd: PathBuf,
    pub home: PathBuf,
    pub session_dir: Option<PathBuf>,
    /// the family's shared directory for objects and the blackboard (D164).
    pub family_dir: Option<PathBuf>,
    pub host: Arc<dyn HostHandlers>,
    pub on_restore: Option<Arc<RestoreNoticeFn>>,
    pub on_boot: Option<Arc<BootFn>>,
    pub sandbox: Option<yi_tools::Sandbox>,
    pub snapshot_key: Option<Arc<dyn Fn() -> Option<String> + Send + Sync>>,
    /// A cell's wall clock, past which it is interrupted as a cancel would; `None` is
    /// bash's ceiling, [`yi_tools::MAX_TIMEOUT_SECS`].
    pub cell_ceiling: Option<std::time::Duration>,
    /// `session_dir` is the corpus; the kernel owns only its `kernels/<id>` in it (#580).
    pub per_session_state: bool,
}

/// A session's snapshot index in `base`, prefixed with its id.
pub fn snapshot_path(base: &std::path::Path, key: Option<&str>) -> PathBuf {
    let snapshot = yi_kernel::snapshot::snapshot_path_in(base);
    let name = snapshot
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    match (key, name) {
        (Some(id), Some(name)) if !id.is_empty() => base.join(format!("{id}.{name}")),
        _ => snapshot,
    }
}

/// The profile a contained kernel runs under, and its `bash()` jobs with it (D241).
pub(crate) fn kernel_profile(
    sandbox: &yi_tools::Sandbox,
    family_dir: Option<&std::path::Path>,
) -> yi_tools::Sandbox {
    // ~/.yi stays read-only: the MCP session store is the host's alone (D296).
    let mut profile = sandbox.clone();
    // Invariant: a child's root stops at its `sub-*` dir; its family board (D240) is a sibling,
    // granted here and withdrawn from a contained member by the deny `session_sandbox` adds.
    profile
        .writable
        .extend(family_dir.map(std::path::Path::to_path_buf));
    // Invariant: only the host writes the board's spills, so no cell swaps the dir for a link
    // between the host's check and its open, and no child rewrites a parent's kept output.
    (profile.deny_write).extend(family_dir.map(crate::wiring::board_spills));
    profile.writable.sort();
    profile.writable.dedup();
    profile
}

/// The cell that re-leads the kernel's PATH with `wanted`, drops `stale`, and keeps every other
/// entry a cell put there; `PATH` itself is preserved when both are empty.
fn path_cell(wanted: &[PathBuf], stale: &[PathBuf]) -> String {
    let listing = |dirs: &[PathBuf]| -> String {
        let rows: Vec<String> = dirs
            .iter()
            .map(|dir| py_literal(&dir.to_string_lossy()))
            .collect();
        format!("[{}]", rows.join(", "))
    };
    format!(
        "import os as _os\n_want = {}\n_stale = {}\n\
         _parts = [p for p in _os.environ.get('PATH', '').split(_os.pathsep) \
         if p not in _stale and p not in _want]\n\
         _os.environ['PATH'] = _os.pathsep.join(_want + _parts)\n\
         del _os, _want, _stale, _parts",
        listing(wanted),
        listing(stale)
    )
}

/// Boots on first cell, memoizes the manager, retries a failed start, owns busy recovery.
pub struct KernelService {
    pub(crate) options: KernelServiceOptions,
    /// Named once, so the prefix that re-allows it stays equal across boots (#599).
    connection_dir: PathBuf,
    /// Who a contained kernel's network answers to, and its one lease for the service's life, so
    /// `kernel_wrap` still compares equal.
    holder: Option<(Arc<crate::permission::PermissionBroker>, crate::wall::Wall)>,
    lease: std::sync::OnceLock<crate::egress::Lease>,
    manager: tokio::sync::Mutex<Option<Arc<KernelManager>>>,
    last_error: Mutex<Option<String>>,
    on_death: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    died: std::sync::atomic::AtomicBool,
    disposed: std::sync::atomic::AtomicBool,
    names: Mutex<Option<Vec<String>>>,
    restarted: Mutex<Option<String>>,
    surface: Mutex<Option<String>>,
    surface_shown: std::sync::atomic::AtomicBool,
    snapshot_lock: Mutex<Option<(PathBuf, Option<std::fs::File>)>>,
    waited: Mutex<Option<String>>,
    /// The plugin directories the live kernel's PATH currently leads with.
    kernel_path: Mutex<Vec<PathBuf>>,
    own_paths: Option<crate::wiring::OwnPathsFn>,
    pub(crate) user_cells: std::sync::atomic::AtomicUsize,
    pub(crate) cell_calls: std::sync::OnceLock<Arc<dyn yi_tools::CellCalls>>,
    pub(crate) running_cell: Mutex<Option<String>>,
    pub(crate) events:
        std::sync::OnceLock<tokio::sync::broadcast::Sender<yi_types::event::AgentEvent>>,
}

impl KernelService {
    #[must_use]
    pub(crate) fn with_holder(mut self, wiring: &crate::wiring::RuntimeWiring) -> Self {
        self.holder = (wiring.broker.clone()).map(|broker| (broker, wiring.wall.clone()));
        self
    }

    pub fn new(options: KernelServiceOptions) -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = yi_kernel::connection::connection_root(&options.home);
        Self {
            connection_dir: root.join(format!("{}-{n}", std::process::id())),
            holder: None,
            lease: std::sync::OnceLock::new(),
            options,
            manager: tokio::sync::Mutex::new(None),
            last_error: Mutex::new(None),
            on_death: Mutex::new(None),
            died: std::sync::atomic::AtomicBool::new(false),
            disposed: std::sync::atomic::AtomicBool::new(false),
            names: Mutex::new(None),
            restarted: Mutex::new(None),
            surface: Mutex::new(None),
            surface_shown: std::sync::atomic::AtomicBool::new(false),
            snapshot_lock: Mutex::new(None),
            waited: Mutex::new(None),
            kernel_path: Mutex::new(Vec::new()),
            own_paths: None,
            user_cells: std::sync::atomic::AtomicUsize::new(0),
            cell_calls: std::sync::OnceLock::new(),
            running_cell: Mutex::new(None),
            events: std::sync::OnceLock::new(),
        }
    }

    /// A walled session's own paths, read again under its profile, which it never boots without.
    pub(crate) fn with_own_paths(self, own_paths: Option<crate::wiring::OwnPathsFn>) -> Self {
        Self { own_paths, ..self }
    }

    pub fn on_death(&self, hook: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(mut slot) = self.on_death.lock() {
            *slot = Some(hook);
        }
    }

    /// A kernel in use or holding names its snapshot lacks; see [`KernelManager::unsaved`].
    pub fn unsaved(&self) -> bool {
        self.manager.try_lock().map_or(true, |slot| {
            slot.as_ref().is_some_and(|kernel| kernel.unsaved())
        })
    }

    /// A kernel whose namespace its snapshot cannot hold whole; a replacement would lose it.
    pub fn lossy(&self) -> bool {
        self.manager.try_lock().map_or(true, |slot| {
            slot.as_ref().is_some_and(|kernel| kernel.lossy())
        })
    }

    pub fn take_death(&self) -> bool {
        self.died.swap(false, std::sync::atomic::Ordering::SeqCst)
    }

    async fn died_under(&self, manager: &Arc<KernelManager>, cancelled: &CancelFlag) {
        let ours = self
            .manager
            .lock()
            .await
            .as_ref()
            .is_some_and(|held| Arc::ptr_eq(held, manager));
        let hook = self.on_death.lock().ok().and_then(|slot| slot.clone());
        if let (true, false, false, Some(hook)) = (ours, cancelled(), manager.is_running(), hook) {
            self.died.store(true, std::sync::atomic::Ordering::SeqCst);
            hook();
        }
    }

    /// The environment line's fact: `ready`, `booting`, `idle` or the boot error, then any restart.
    pub fn state(&self) -> String {
        let mut state = match self.manager.try_lock() {
            Err(_) => "booting".to_owned(),
            Ok(slot) if slot.as_ref().is_some_and(|manager| manager.is_running()) => {
                "ready".to_owned()
            }
            Ok(_) => match self.last_error.lock().ok().and_then(|error| error.clone()) {
                Some(error) => format!("unavailable: {}", error.lines().next().unwrap_or_default()),
                None => "idle (boots on the first ipython call)".to_owned(),
            },
        };
        if let Some(restarted) = self.restarted.lock().ok().and_then(|slot| slot.clone()) {
            state.push_str(&format!(" · {restarted}"));
        }
        if !self.surface_shown.load(std::sync::atomic::Ordering::SeqCst) {
            state.push_str(&format!(" · {}", crate::kernel_bootstrap::surface_line()));
        }
        state
    }

    fn kernel_wrap(
        &self,
        sandbox: Option<&yi_tools::Sandbox>,
        state: Option<&std::path::Path>,
    ) -> Option<(String, Vec<String>)> {
        let mut sandbox = sandbox.filter(|_| yi_tools::Sandbox::available())?.clone();
        sandbox
            .writable
            .extend(state.map(std::path::Path::to_path_buf));
        sandbox
            .spared
            .extend(self.own_paths.iter().flat_map(|own| own(state)));
        let family = self.options.family_dir.as_deref().map(make_board);
        let lane = (self.holder.as_ref()).and_then(|_| self.git_lane());
        let assign = crate::lane::remote::GitLane::assign_for(lane.as_deref(), &self.options.cwd);
        Some(
            kernel_profile(&sandbox, family.as_deref())
                .kernel_prefix(&self.connection_dir, &assign),
        )
    }

    fn git_lane(&self) -> Option<Arc<crate::lane::remote::GitLane>> {
        crate::lane::remote::GitLane::for_tree(&self.options.cwd)
    }

    /// `holder`'s proxy credentials on a contained kernel's boot: past a failure it refuses to
    /// boot, rather than lose its network with nothing saying why.
    fn egress_env(&self, contained: bool) -> Result<Vec<(String, String)>, String> {
        let Some((broker, wall)) = self.holder.as_ref().filter(|_| contained) else {
            return Ok(Vec::new());
        };
        if self.lease.get().is_none() {
            let lease = (broker.egress_lease(wall.clone())).map_err(|error| error.to_string())?;
            let _a_racing_boot_keeps_its_own = self.lease.set(lease);
        }
        Ok(self
            .lease
            .get()
            .map(crate::egress::Lease::env)
            .unwrap_or_default())
    }

    fn kernel_env(
        &self,
        state: Option<&std::path::Path>,
        contained: bool,
    ) -> Vec<(String, String)> {
        let mut env = Vec::new();
        let (own, sandbox) = (&self.connection_dir, self.options.sandbox.as_ref());
        let sandbox = sandbox.filter(|_| contained);
        env.extend(crate::kernel_bootstrap::contained_env(own, sandbox, state));
        if let Ok(mut slot) = self.kernel_path.lock() {
            *slot = self.plugin_dirs();
        }
        if let Ok(bin) = std::env::current_exe() {
            env.push(("YI_BIN".to_owned(), bin.to_string_lossy().into_owned()));
        }
        if let Some(session_dir) = state {
            env.push((
                "RLM_SESSION_DIR".to_owned(),
                session_dir.to_string_lossy().into_owned(),
            ));
            // `%pip` installs here, the one place a contained kernel writes that outlives a cell.
            let site = session_dir.join("site").to_string_lossy().into_owned();
            env.push(("PIP_TARGET".to_owned(), site.clone()));
            env.push(("PYTHONPATH".to_owned(), site));
        }
        if let Some(family_dir) = &self.options.family_dir {
            env.push((
                "RLM_FAMILY_DIR".to_owned(),
                family_dir.to_string_lossy().into_owned(),
            ));
        }
        env.push((
            "RLM_CONTEXT_VALUE_CAP".to_owned(),
            crate::levers::get().mail_context_value.to_string(),
        ));
        if let Some(path) = yi_tools::plugin::search_path(&self.options.home) {
            env.push(("PATH".to_owned(), path.to_string_lossy().into_owned()));
        }
        for (key, value) in yi_tools::plugin::browser_env(&self.options.home) {
            env.push((key.to_owned(), value.to_string_lossy().into_owned()));
        }
        env
    }

    /// The plugin directories a booted kernel's PATH leads with, as [`yi_tools::plugin::search_path`]
    /// builds it for a spawn.
    fn plugin_dirs(&self) -> Vec<PathBuf> {
        yi_tools::plugin::installed_dirs(&self.options.home)
    }

    /// Incident: the kernel's PATH was fixed at boot, so a plugin added by `yi plugin add`
    /// mid-session stayed invisible to `!`, `%%bash` and `subprocess` until a restart.
    async fn refresh_path(&self, manager: &KernelManager) {
        let wanted = self.plugin_dirs();
        let applied = self
            .kernel_path
            .lock()
            .map(|dirs| dirs.clone())
            .unwrap_or_default();
        if applied == wanted {
            return;
        }
        let code = path_cell(&wanted, &applied);
        let options = ExecuteOptions {
            internal: true,
            ..ExecuteOptions::default()
        };
        let done = manager
            .execute(&code, options)
            .await
            .is_ok_and(|result| result.status == yi_types::kernel::ExecuteStatus::Ok);
        if let (true, Ok(mut slot)) = (done, self.kernel_path.lock()) {
            *slot = wanted;
        }
    }

    /// Boot the kernel now so the first cell pays execution only. A failed prewarm, or one a
    /// full node turned away, stays quiet: the next cell repeats [`Self::ensure`] and reports it.
    pub async fn prewarm(&self) {
        let _first_cell_will_report = self.ensure(&(Arc::new(|| true) as CancelFlag)).await;
    }

    async fn ensure(&self, cancelled: &CancelFlag) -> Result<Arc<KernelManager>, String> {
        let outcome = self.ensure_inner(cancelled).await;
        if let Ok(mut slot) = self.last_error.lock() {
            *slot = outcome.as_ref().err().cloned();
        }
        outcome
    }

    async fn ensure_inner(&self, cancelled: &CancelFlag) -> Result<Arc<KernelManager>, String> {
        let _span = yi_types::trace::span("kernel.ensure");
        // Only an on-disk session is revivable (§9). Incident: `/new`, `switch_session` and
        // `fork` swap the store under a live kernel, which kept writing under the old id.
        let key = self.options.snapshot_key.as_ref().and_then(|key| key());
        let state = self.options.session_dir.as_deref().and_then(|dir| {
            crate::kernel_state::state_dir(dir, self.options.per_session_state, key.as_deref())
        });
        let wrap = self.kernel_wrap(self.options.sandbox.as_ref(), state.as_deref());
        if let Some(dir) = state.as_deref() {
            // A sys.path entry missing at boot is cached as absent, and the install never imports.
            let _a_failed_install_says_so = std::fs::create_dir_all(dir.join("site"));
        }
        if wrap.is_none() && self.own_paths.is_some() {
            return Err(crate::gate::WALLED_KERNEL_UNCONFINED.to_owned());
        }
        let snapshot = state
            .as_deref()
            .map(|dir| yi_kernel::client::KernelSnapshotConfig {
                path: snapshot_path(dir, key.as_deref()),
                max_bytes: None,
                max_variable_bytes: None,
                debounce_ms: None,
            });
        let mut slot = self.manager.lock().await;
        let booting = !slot
            .as_ref()
            .is_some_and(|manager| manager.is_running() && manager.wrap() == wrap.as_ref());
        let mut displaced = None;
        let snapshot = snapshot.filter(|config| {
            let (owned, lock) = self.own_snapshot(&config.path, booting);
            displaced = lock;
            owned
        });
        if let Some(manager) = slot.as_ref()
            && manager.is_running()
            && manager.wrap() == wrap.as_ref()
            && manager.snapshot_path() == snapshot.as_ref().map(|config| config.path.as_path())
        {
            return Ok(Arc::clone(manager));
        }
        if let Some(old) = slot.take() {
            old.dispose().await;
        }
        // Invariant: a rekeyed kernel's final flush runs under its old session's lock.
        drop(displaced);
        let snapshot_existed = snapshot
            .as_ref()
            .is_some_and(|config| config.path.is_file());
        let booting = crate::kernel_bootstrap::Booting::new(self.options.on_boot.clone());
        let holder = format!(
            "pid {} in {}",
            std::process::id(),
            self.options.cwd.display()
        );
        let (home, family) = (&self.options.home, self.options.family_dir.as_deref());
        let progress = booting.progress();
        let admitted = crate::node::admit(home, &holder, family, &*progress, cancelled).await?;
        // Incident: Landlock grants only paths that exist as the profile is built, so a first boot
        // wrapped before its venv and connection dir existed could not exec its own python.
        let (python, wrap) = match wrap {
            Some(_) => {
                let python = crate::kernel_bootstrap::venv_python(home, progress).await?;
                yi_tools::private_dir(&self.connection_dir).map_err(|error| error.to_string())?;
                (
                    Some(python),
                    self.kernel_wrap(self.options.sandbox.as_ref(), state.as_deref()),
                )
            }
            None => (None, None),
        };
        let manager = Arc::new(KernelManager::new(KernelOptions {
            python,
            cwd: Some(self.options.cwd.clone()),
            env: (self
                .kernel_env(state.as_deref(), wrap.is_some())
                .into_iter())
            .chain(self.egress_env(wrap.is_some())?)
            .collect(),
            username: "yi".to_owned(),
            home: self.options.home.clone(),
            runtime_source_dir: yi_kernel::bootstrap::default_runtime_source_dir(),
            host: Some(Arc::clone(&self.options.host)),
            on_progress: Some(booting.progress()),
            snapshot,
            wrap,
            connection_dir: Some(self.connection_dir.clone()),
        })?);
        manager.hold_until_exit(admitted.slot);
        *self.waited.lock().map_err(|error| error.to_string())? = admitted.waited;
        manager.start().await?;
        // Revive before the bootstrap cell, so the bootstrap overwrites live
        // handles (rlm, skills) on top of anything restored.
        let pending_restore = if snapshot_existed {
            Some(manager.restore_state().await.unwrap_or_default())
        } else {
            None
        };
        let imports: Vec<&str> = yi_kernel::bootstrap::PYTHON_SKILLS
            .iter()
            .map(|(import_name, _)| *import_name)
            .collect();
        let booting = yi_types::trace::span("kernel.bootstrap_cell");
        let bootstrap = manager
            .execute(&rlm_bootstrap_code(&imports), ExecuteOptions::default())
            .await
            .map_err(|error| error.to_string())?;
        drop(booting);
        if bootstrap.status != yi_types::kernel::ExecuteStatus::Ok {
            let mut details = bootstrap.stderr;
            if let Some(error) = bootstrap.error {
                if !details.is_empty() {
                    details.push('\n');
                }
                details.push_str(&error.traceback.join("\n"));
            }
            manager.dispose().await;
            return Err(format!(
                "Failed to initialize rlm runtime in the IPython kernel:\n{details}"
            ));
        }
        // Only tell the model what was revived once the kernel is actually
        // usable — a restore notice must never outlive a failed bootstrap.
        if let (Some(restore), Some(on_restore)) = (pending_restore, &self.options.on_restore) {
            on_restore(&restore);
        }
        if self.surface.lock().is_ok_and(|table| table.is_none())
            && let Ok(table) = manager
                .execute(
                    crate::kernel_bootstrap::SURFACE_CODE,
                    ExecuteOptions::default(),
                )
                .await
            && let Ok(mut slot) = self.surface.lock()
        {
            *slot = Some(table.stdout.trim_end().to_owned()).filter(|table| !table.is_empty());
        }
        *slot = Some(Arc::clone(&manager));
        Ok(manager)
    }

    pub async fn kill(&self) {
        if let Ok(mut restarted) = self.restarted.lock() {
            *restarted = None;
        }
        let manager = self.manager.lock().await.take();
        if let Some(manager) = manager {
            manager.dispose().await;
        }
        self.options.host.retire();
    }

    /// A peek, never a boot: post-compaction sync must not spawn a kernel
    /// just to report on one.
    async fn manager_if_running(&self) -> Option<Arc<KernelManager>> {
        let slot = self.manager.lock().await;
        slot.as_ref()
            .filter(|manager| manager.is_running())
            .map(Arc::clone)
    }

    /// List what survives compaction as the model-facing notice — None when no kernel is live.
    pub async fn sync_after_compaction(&self) -> Option<String> {
        let manager = self.manager_if_running().await?;
        let names = manager.list_namespace_names().await;
        if names.is_none() && !manager.is_running() {
            return None;
        }
        Some(crate::kernel_bootstrap::compaction_notice(names.as_deref()))
    }

    pub fn is_disposed(&self) -> bool {
        self.disposed.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub async fn dispose(&self) {
        self.disposed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.kill().await;
        if let Ok(mut held) = self.snapshot_lock.lock() {
            *held = None;
        }
    }

    /// Invariant: one process revives and writes a session's snapshot. The lock is an OS file
    /// lock, so a crashed owner releases it; a refusal is retried at each boot, said once.
    fn own_snapshot(
        &self,
        snapshot: &std::path::Path,
        booting: bool,
    ) -> (bool, Option<std::fs::File>) {
        let path = snapshot.with_extension("lock");
        let Ok(mut held) = self.snapshot_lock.lock() else {
            return (false, None);
        };
        let cached = held
            .as_ref()
            .filter(|(locked, _)| *locked == path)
            .map(|(_, file)| file.is_some());
        match cached {
            Some(true) => return (true, None),
            Some(false) if !booting => return (false, None),
            _ => {}
        }
        // A lock file that cannot be created never stops the save; only a held lock does.
        let file = match yi_session::try_lock_file(&path) {
            Ok(Ok(file)) => Some(file),
            Ok(Err(_held_elsewhere)) => None,
            Err(_) => return (true, None),
        };
        let owned = file.is_some();
        if !owned && cached.is_none() {
            eprintln!(
                "kernel: another yi process holds this session's kernel state ({}); this kernel starts empty and saves nothing",
                path.display()
            );
        }
        let displaced = held.replace((path, file));
        (owned, displaced.and_then(|(_, file)| file))
    }

    pub async fn execute_user_cell(&self, code: &str, cancelled: &CancelFlag) -> ToolOutput {
        let _held = crate::kernel_client::ClientHold::new(&self.user_cells);
        match self.execute_async(code, cancelled, None, None).await {
            Ok(outcome) => yi_tools::cell_output(code, outcome, None),
            Err(message) => yi_tools::error_output(message),
        }
    }

    /// A cell a client sent, not the model, is executing: it awaits its own children.
    pub fn user_cell_running(&self) -> bool {
        self.user_cells.load(std::sync::atomic::Ordering::SeqCst) > 0
    }

    pub fn contained(&self) -> bool {
        self.options.sandbox.is_some() && yi_tools::Sandbox::available()
    }

    async fn restart_note(&self, manager: &KernelManager) -> String {
        let before = self.names.lock().ok().and_then(|names| names.clone());
        let now = manager.list_namespace_names().await.unwrap_or_default();
        let lost: Option<Vec<String>> = before.map(|names| {
            names
                .into_iter()
                .filter(|name| !now.contains(name))
                .collect()
        });
        if let Ok(mut slot) = self.restarted.lock() {
            *slot = Some(match &lost {
                Some(names) => format!("restarted; {} names lost", names.len()),
                None => "restarted; in-memory state lost".to_owned(),
            });
        }
        crate::kernel_bootstrap::restart_note(lost.as_deref())
    }

    pub(crate) async fn execute_async(
        &self,
        code: &str,
        cancelled: &CancelFlag,
        recovery_dir: Option<&std::path::Path>,
        calls: Option<Arc<dyn yi_tools::CellCalls>>,
    ) -> Result<KernelCellOutcome, String> {
        let mut kernel_restarted = false;
        let mut notes = Vec::new();
        let ceiling = self
            .options
            .cell_ceiling
            .unwrap_or(std::time::Duration::from_secs(yi_tools::MAX_TIMEOUT_SECS));
        loop {
            let manager = self.ensure(cancelled).await?;
            if kernel_restarted && notes.is_empty() {
                notes.push(self.restart_note(&manager).await);
            }
            notes.extend(self.waited.lock().ok().and_then(|mut waited| waited.take()));
            self.refresh_path(&manager).await;
            let abort = AbortFlag::default();
            let live = self.live_cell();
            let watcher = {
                let abort = abort.clone();
                let cancelled = Arc::clone(cancelled);
                // Started after the boot, so a cold venv build is not charged to the cell;
                // a ceiling past `Instant`'s range is no clock at all.
                let ceiling_at = std::time::Instant::now().checked_add(ceiling);
                tokio::spawn(async move {
                    while !cancelled() && ceiling_at.is_none_or(|at| std::time::Instant::now() < at)
                    {
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    }
                    abort.fire();
                })
            };
            let spill = yi_tools::CellSpill::new(recovery_dir);
            let outcome = manager
                .execute(
                    code,
                    ExecuteOptions {
                        abort: Some(abort),
                        on_stream: Some(live.tee(spill.sink())),
                        on_request: (calls.clone())
                            .map(|calls| Box::new(move |id: &str| calls.open(id)) as Box<_>),
                        ..ExecuteOptions::default()
                    },
                )
                .await;
            watcher.abort();
            drop(live);
            match outcome {
                Ok(result) => {
                    notes.extend(spill.note(yi_kernel::DEFAULT_MAX_OUTPUT_CHARS));
                    if !kernel_restarted && let Ok(mut restarted) = self.restarted.lock() {
                        *restarted = None;
                    }
                    if result.status != yi_types::kernel::ExecuteStatus::Aborted
                        && let Some(names) = manager.list_namespace_names_once().await
                        && let Ok(mut slot) = self.names.lock()
                    {
                        *slot = Some(names);
                    }
                    let first = !self
                        .surface_shown
                        .swap(true, std::sync::atomic::Ordering::SeqCst);
                    if let Some(table) = self.surface.lock().ok().and_then(|table| table.clone())
                        && first
                    {
                        notes.push(crate::kernel_bootstrap::surface_note(&table));
                    }
                    let (sandbox, cwd) = (self.options.sandbox.as_ref(), &self.options.cwd);
                    notes.extend(yi_tools::kernel_cell_note(sandbox, cwd, code, &result));
                    notes.extend(
                        self.lease
                            .get()
                            .map(crate::egress::Lease::take_rows)
                            .unwrap_or_default(),
                    );
                    if let (Some((broker, _)), Some(lane)) = (&self.holder, self.git_lane()) {
                        notes.extend(lane.sweep_off_executor(Arc::clone(broker)).await);
                    }
                    return Ok(KernelCellOutcome {
                        result,
                        kernel_restarted,
                        notes,
                    });
                }
                Err(ExecuteError::BusyAfterInterrupt) => {
                    if cancelled() {
                        return Err(ExecuteError::BusyAfterInterrupt.to_string());
                    }
                    self.kill().await;
                    kernel_restarted = true;
                }
                Err(error) => {
                    self.died_under(&manager, cancelled).await;
                    return Err(error.to_string());
                }
            }
        }
    }
}

impl KernelService {
    /// Invariant: reads a kernel already running — a fetch must not boot one.
    pub async fn read_variable(
        &self,
        name: &VariableName,
        page: Option<crate::fetch::Page>,
    ) -> Result<Option<(String, Option<usize>)>, VariableReadError> {
        let reply = self.variable_cell(name, read_variable_code(name, page));
        Ok(reply.await?.map(|(text, chars)| match page {
            None => (render_value(text, chars), None),
            Some(page) => {
                let end = page.offset.saturating_add(text.chars().count());
                (text, (end < chars).then_some(end))
            }
        }))
    }

    /// The variable dilled to `path` (D164): `Some(bytes)` when it exists.
    pub async fn dump_variable(
        &self,
        name: &VariableName,
        path: &std::path::Path,
    ) -> Result<Option<u64>, VariableReadError> {
        self.variable_cell(name, dump_variable_code(name, path))
            .await
            .map(|reply| reply.map(|(_, chars)| u64::try_from(chars).unwrap_or(u64::MAX)))
    }

    /// Invariant: the parent loads a member's pickle only from a member whose own kernel may
    /// write the board it was dumped onto, so this is the one answer both ends ask.
    pub fn writes_board(&self) -> bool {
        match (&self.options.sandbox, &self.options.family_dir) {
            (Some(sandbox), Some(board)) => !sandbox.deny_write.contains(board),
            _ => true,
        }
    }

    async fn variable_cell(
        &self,
        name: &VariableName,
        code: String,
    ) -> Result<Option<(String, usize)>, VariableReadError> {
        let abort = AbortFlag::default();
        let timer = {
            let abort = abort.clone();
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(
                    yi_kernel::KERNEL_STATE_LISTING_TIMEOUT_MS,
                ))
                .await;
                abort.fire();
            })
        };
        let outcome = async {
            let manager = tokio::select! {
                manager = self.manager_if_running() => manager.ok_or(VariableReadError::NotRunning)?,
                () = abort.fired() => return Err(VariableReadError::Busy),
            };
            let options = ExecuteOptions {
                abort: Some(abort.clone()),
                internal: true,
                ..ExecuteOptions::default()
            };
            manager
                .execute(&code, options)
                .await
                .map_err(|error| VariableReadError::Cell {
                    detail: error.to_string(),
                })
        }
        .await;
        timer.abort();
        let result = outcome?;
        // Invariant: only a cell the abort stopped before it was sent reports 0 ms.
        if result.status == yi_types::kernel::ExecuteStatus::Aborted {
            return Err(match result.duration_ms {
                0 => VariableReadError::Busy,
                _ => VariableReadError::Cell {
                    detail: format!(
                        "the read timed out after {} s",
                        yi_kernel::KERNEL_STATE_LISTING_TIMEOUT_MS / 1000
                    ),
                },
            });
        }
        if result.status != yi_types::kernel::ExecuteStatus::Ok {
            return Err(VariableReadError::Cell {
                detail: result
                    .error
                    .map(|error| error.evalue)
                    .unwrap_or(result.stderr),
            });
        }
        match parse_variable_reply(&result.stdout) {
            None => Err(VariableReadError::Cell {
                detail: format!("the read cell printed no {VARIABLE_MARKER} line"),
            }),
            Some(VariableReply::Missing) => Ok(None),
            Some(VariableReply::Unreadable { python }) => Err(VariableReadError::Unreadable {
                name: name.clone(),
                python,
            }),
            Some(VariableReply::Value { text, chars }) => Ok(Some((text, chars))),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_snapshot_is_keyed_by_its_session() {
        let base = std::path::Path::new("/tmp/sessions");
        let keyed = super::snapshot_path(base, Some("01a0"));
        let bare = super::snapshot_path(base, None);
        assert_eq!(
            keyed.parent(),
            Some(base),
            "flat beside the sessions, never a subdirectory"
        );
        assert!(
            keyed
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("01a0."))
        );
        assert_eq!(bare, yi_kernel::snapshot::snapshot_path_in(base));
        assert_eq!(super::snapshot_path(base, Some("")), bare);
    }

    use super::*;
    use std::error::Error;

    type TestResult = Result<(), Box<dyn Error>>;

    /// Dies with a client's host request read as the model's: a child it spawns would name the
    /// model's running cell as its spawner, and a child's end would wake an idle root mid-wait.
    #[tokio::test]
    async fn a_client_request_runs_as_that_clients_cell() -> TestResult {
        let scratch = crate::scratch::Scratch::new("kernel-client-request")?;
        let home = scratch.home()?;
        let slot = Arc::new(std::sync::OnceLock::<std::sync::Weak<KernelService>>::new());
        let mut registry = HostRegistry::default();
        let probe = Arc::clone(&slot);
        registry.register("probe", move |_| {
            let probe = Arc::clone(&probe);
            Box::pin(async move {
                let held = probe.get().and_then(std::sync::Weak::upgrade);
                let busy = held.is_some_and(|service| service.user_cell_running());
                let client =
                    crate::lease::off_executor("probe", || Ok(crate::kernel_client::from_client()))
                        .await?;
                let reply = serde_json::json!({"busy": busy, "client": client});
                Ok(reply.as_object().cloned().unwrap_or_default())
            })
        });
        let service = Arc::new(KernelService::new(KernelServiceOptions {
            cwd: home.clone(),
            home,
            session_dir: None,
            family_dir: None,
            host: Arc::new(registry),
            on_restore: None,
            on_boot: None,
            sandbox: None,
            snapshot_key: None,
            per_session_state: false,
            cell_ceiling: None,
        }));
        let _set_once = slot.set(Arc::downgrade(&service));
        let request = service
            .client_request("probe", Map::new())
            .ok_or("no probe")?;
        let reply = request.await?;
        assert_eq!(
            Value::Object(reply),
            serde_json::json!({"busy": true, "client": true})
        );
        assert!(
            !service.user_cell_running(),
            "the hold outlived the request"
        );
        let outside =
            crate::lease::off_executor("probe", || Ok(crate::kernel_client::from_client())).await?;
        assert!(!outside, "a request no client sent reads as a client's");
        Ok(())
    }

    /// A kernel `bash()` finds an installed plugin by name, as the bash tool does; a home with
    /// none leaves the kernel's PATH to the process.
    #[test]
    fn the_kernel_puts_an_installed_plugin_first_on_its_path() -> TestResult {
        let scratch = crate::scratch::Scratch::new("kernel-plugin-path")?;
        let home = scratch.home()?;
        let options = |home: &std::path::Path| KernelServiceOptions {
            cwd: home.to_path_buf(),
            home: home.to_path_buf(),
            session_dir: None,
            family_dir: None,
            host: Arc::new(HostRegistry::default()),
            on_restore: None,
            on_boot: None,
            sandbox: None,
            snapshot_key: None,
            per_session_state: false,
            cell_ceiling: None,
        };
        let path_of = |home: &std::path::Path| {
            let env = KernelService::new(options(home)).kernel_env(None, false);
            env.into_iter()
                .find_map(|(key, value)| (key == "PATH").then_some(value))
        };
        assert_eq!(path_of(&home), None);
        let ripwire = yi_tools::plugin::Plugin::named("ripwire").ok_or("no ripwire row")?;
        std::fs::create_dir_all(ripwire.dir(&home))?;
        std::fs::write(ripwire.dir(&home).join("ripwire"), "#!/bin/sh\n")?;
        let service = KernelService::new(options(&home));
        service.kernel_env(None, false);
        assert_eq!(
            service
                .kernel_path
                .lock()
                .map_err(|error| error.to_string())?
                .as_slice(),
            &[ripwire.dir(&home)],
            "the boot PATH is already applied"
        );
        let path = path_of(&home).ok_or("no PATH for the kernel")?;
        let first = std::env::split_paths(&path).next();
        assert_eq!(first, Some(ripwire.dir(&home)));
        // A cell's `agent-browser` missing this starts a Chrome with no box.
        let browser = yi_tools::plugin::Plugin::named(yi_tools::plugin::BROWSER).ok_or("no row")?;
        std::fs::create_dir_all(browser.dir(&home))?;
        for file in [browser.name, "config.json", "chrome-box"] {
            std::fs::write(browser.dir(&home).join(file), "#!/bin/sh\n")?;
        }
        let env = KernelService::new(options(&home)).kernel_env(None, false);
        let config = (env.into_iter())
            .find_map(|(key, value)| (key == "AGENT_BROWSER_CONFIG").then_some(value));
        assert_eq!(
            config.as_deref().map(std::path::Path::new),
            Some(browser.dir(&home).join("config.json").as_path())
        );
        Ok(())
    }

    /// A cell that adds its own PATH entry keeps it across a refresh, and a plugin removed
    /// mid-session leaves the kernel's PATH; run as the kernel runs it, through python3.
    #[test]
    fn a_refresh_keeps_a_cells_path_and_drops_a_removed_plugin() -> TestResult {
        let python = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|dir| dir.join("python3"))
            .find(|candidate| candidate.is_file())
            .ok_or("no python3 to run the refresh cell")?;
        let dir = |name: &str| PathBuf::from(format!("/plugins/{name}"));
        let run = |wanted: &[PathBuf], stale: &[PathBuf], cell: &str| -> Result<String, String> {
            let code = format!(
                "{}\nimport os as _probe\nprint(_probe.environ['PATH'])",
                path_cell(wanted, stale)
            );
            #[expect(
                clippy::disallowed_methods,
                reason = "the cell's own interpreter runs the script the kernel would"
            )]
            let output = std::process::Command::new(&python)
                .arg("-c")
                .arg(code)
                .env("PATH", cell)
                .output()
                .map_err(|error| error.to_string())?;
            if !output.status.success() {
                return Err(String::from_utf8_lossy(&output.stderr).into_owned());
            }
            Ok(String::from_utf8_lossy(&output.stdout)
                .trim_end()
                .to_owned())
        };
        let path = |entries: &[&str]| -> Result<String, String> {
            std::env::join_paths(entries.iter())
                .map_err(|error| error.to_string())?
                .into_string()
                .map_err(|_| "a PATH entry is not UTF-8".to_owned())
        };
        // The cell set /cell/bin itself after boot, so only the plugin entries are the host's.
        let cell = path(&["/cell/bin", "/plugins/a", "/usr/bin", "/bin"])?;
        let refresh = run(&[dir("b")], &[dir("a")], &cell)?;
        assert_eq!(
            refresh,
            path(&["/plugins/b", "/cell/bin", "/usr/bin", "/bin"])?
        );
        // `yi plugin remove`: nothing installed, so every plugin directory goes and the rest stays.
        let removed = run(&[], &[dir("b")], &refresh)?;
        assert_eq!(removed, path(&["/cell/bin", "/usr/bin", "/bin"])?);
        Ok(())
    }

    /// Dies with a kernel whose git starts with no transport block: a contained kernel keeps the
    /// network, so this env is the whole wall its git has, and the line that passes it has no test.
    #[test]
    fn a_kernels_prefix_carries_the_contained_git_transport_block() -> TestResult {
        if !yi_tools::Sandbox::available() {
            return Ok(());
        }
        let scratch = crate::scratch::Scratch::new("kernel-git-assign")?;
        let project = scratch.join("project");
        std::fs::create_dir_all(&project)?;
        for args in [
            ["init", "-q", "-b", "main"].as_slice(),
            ["remote", "add", "origin", "https://example.invalid/x.git"].as_slice(),
        ] {
            let out = yi_tools::keyless_command("git")
                .args(args)
                .current_dir(&project)
                .output()?;
            if !out.status.success() {
                return Err(
                    format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into(),
                );
            }
        }
        let service = KernelService::new(KernelServiceOptions {
            cwd: project.clone(),
            home: scratch.to_path_buf(),
            session_dir: None,
            family_dir: None,
            host: Arc::new(HostRegistry::default()),
            on_restore: None,
            on_boot: None,
            sandbox: None,
            snapshot_key: None,
            per_session_state: false,
            cell_ceiling: None,
        });
        let sandbox = yi_tools::Sandbox {
            writable: vec![project],
            deny_read: Vec::new(),
            deny_write: Vec::new(),
            sealed: Vec::new(),
            host_owned: Vec::new(),
            spared: Vec::new(),
        };
        let (_, prefix) = service
            .kernel_wrap(Some(&sandbox), None)
            .ok_or("no kernel prefix")?;
        let past_scrub = |needle: &str| {
            prefix
                .iter()
                .skip_while(|arg| *arg != "--")
                .any(|arg| arg == needle)
        };
        assert!(
            past_scrub("GIT_CONFIG_KEY_1=protocol.allow") && past_scrub("GIT_CONFIG_VALUE_1=never"),
            "the kernel's git keeps the no-transport env: {prefix:?}"
        );
        Ok(())
    }

    #[test]
    fn only_a_bare_ascii_identifier_is_a_variable_name() -> TestResult {
        for good in ["x", "_x", "a1", "Data_2", "_", "__doc__"] {
            let parsed = VariableName::parse(good)?;
            assert_eq!(parsed.as_str(), good);
        }
        let long = "a".repeat(crate::kernel_variables::VARIABLE_NAME_MAX_BYTES.saturating_add(1));
        for bad in [
            "",
            "a.b",
            "os.system",
            "a b",
            "1a",
            "x;import os",
            "x)",
            "x[0]",
            "__import__('os')",
            "é",
            long.as_str(),
        ] {
            assert!(
                VariableName::parse(bad).is_err(),
                "{bad:?} must be refused before it reaches a cell"
            );
        }
        Ok(())
    }

    #[test]
    fn the_read_cell_carries_the_name_as_data_not_as_code() -> TestResult {
        let code = read_variable_code(&VariableName::parse("answer")?, None);
        assert!(code.contains("name = \"answer\""), "{code}");
        assert!(code.contains("if name not in ns:"), "{code}");
        assert!(
            !code.contains("repr(answer)"),
            "the name must never be evaluated: {code}"
        );
        Ok(())
    }

    #[test]
    fn a_reply_is_parsed_into_absence_value_or_failure() -> TestResult {
        let reply = |json: &str| parse_variable_reply(&format!("noise\n{VARIABLE_MARKER}{json}\n"));
        assert_eq!(reply(r#"{"found": false}"#), Some(VariableReply::Missing));
        assert_eq!(
            reply(r#"{"found": true, "chars": 2, "text": "42"}"#),
            Some(VariableReply::Value {
                text: "42".to_owned(),
                chars: 2,
            })
        );
        assert_eq!(
            reply(r#"{"found": true, "error": "ValueError()"}"#),
            Some(VariableReply::Unreadable {
                python: "ValueError()".to_owned(),
            })
        );
        assert!(reply("not-json").is_none());
        assert!(parse_variable_reply("no marker at all").is_none());
        Ok(())
    }

    #[test]
    fn a_clipped_value_reports_what_was_hidden() {
        assert_eq!(render_value("42".to_owned(), 2), "42");
        assert_eq!(
            render_value("ab".to_owned(), 900),
            "ab\n[... truncated: 2 of 900 chars ...]"
        );
    }

    async fn exec(
        registry: &HostRegistry,
        request: &str,
        payload: Value,
    ) -> Result<Map<String, Value>, String> {
        let payload = payload.as_object().cloned().unwrap_or_default();
        match registry.dispatch(request, payload) {
            Some(future) => future.await,
            None => Err(format!("{request} is not registered")),
        }
    }

    fn exec_registry() -> HostRegistry {
        let mut registry = HostRegistry::default();
        registry.register_exec((std::env::temp_dir(), None), || None);
        registry
    }

    async fn settled(registry: &HostRegistry, job: &Value) -> Result<Map<String, Value>, String> {
        for _attempt in 0u16..500 {
            let report = exec(registry, "exec.poll", serde_json::json!({"job_id": job})).await?;
            if report.get("running") == Some(&Value::Bool(false)) {
                return Ok(report);
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        Err("job under test never settled".to_owned())
    }

    #[tokio::test]
    async fn an_exec_job_spawns_tails_and_releases() -> TestResult {
        let registry = exec_registry();
        let spawned = exec(
            &registry,
            "exec.spawn",
            serde_json::json!({"command": "printf hello"}),
        )
        .await?;
        let job = spawned.get("job_id").ok_or("no job_id")?.clone();
        let report = settled(&registry, &job).await?;
        assert_eq!(report.get("exit_code"), Some(&Value::from(0)));
        assert_eq!(report.get("killed"), Some(&Value::Bool(false)));
        let chunk = exec(
            &registry,
            "exec.tail",
            serde_json::json!({"job_id": job, "cursor": 0}),
        )
        .await?;
        assert_eq!(chunk.get("text"), Some(&Value::String("hello".to_owned())));
        assert_eq!(chunk.get("dropped"), Some(&Value::from(0)));
        let released = exec(
            &registry,
            "exec.release",
            serde_json::json!({"job_id": job}),
        )
        .await?;
        assert!(
            released
                .get("output")
                .and_then(Value::as_str)
                .is_some_and(|output| output.contains("hello"))
        );
        let gone = exec(&registry, "exec.poll", serde_json::json!({"job_id": job})).await;
        assert!(gone.is_err(), "a released job must be gone");
        Ok(())
    }

    #[tokio::test]
    async fn an_exec_kill_settles_the_job_as_killed() -> TestResult {
        let registry = exec_registry();
        let spawned = exec(
            &registry,
            "exec.spawn",
            serde_json::json!({"command": "sleep 300"}),
        )
        .await?;
        let job = spawned.get("job_id").ok_or("no job_id")?.clone();
        let killed = exec(&registry, "exec.kill", serde_json::json!({"job_id": job})).await?;
        assert_eq!(
            killed.get("outcome"),
            Some(&Value::String("signalled".to_owned()))
        );
        let report = settled(&registry, &job).await?;
        assert_eq!(report.get("killed"), Some(&Value::Bool(true)));
        assert_eq!(report.get("exit_code"), Some(&Value::Null));
        let again = exec(&registry, "exec.kill", serde_json::json!({"job_id": job})).await?;
        assert_eq!(
            again.get("outcome"),
            Some(&Value::String("already_settled".to_owned()))
        );
        exec(
            &registry,
            "exec.release",
            serde_json::json!({"job_id": job}),
        )
        .await?;
        Ok(())
    }

    #[tokio::test]
    async fn exec_requests_refuse_bad_arguments_by_name() -> TestResult {
        let registry = exec_registry();
        let empty = exec(
            &registry,
            "exec.spawn",
            serde_json::json!({"command": "  "}),
        )
        .await;
        assert!(empty.is_err_and(|error| error.contains("command")));
        for request in ["exec.tail", "exec.poll", "exec.kill", "exec.release"] {
            let missing = exec(&registry, request, serde_json::json!({})).await;
            assert!(
                missing.is_err_and(|error| error.contains("job_id")),
                "{request}"
            );
        }
        let unknown = exec(
            &registry,
            "exec.poll",
            serde_json::json!({"job_id": 4_000_000_000u64}),
        )
        .await;
        assert!(unknown.is_err_and(|error| error.contains("no such job")));
        Ok(())
    }

    #[tokio::test]
    async fn disposing_the_kernel_retires_its_handle_jobs() -> TestResult {
        let registry = Arc::new(exec_registry());
        let spawned = exec(
            &registry,
            "exec.spawn",
            serde_json::json!({"command": "sleep 300"}),
        )
        .await?;
        let job = spawned.get("job_id").ok_or("no job_id")?.clone();
        let id = yi_tools::JobId(job.as_u64().ok_or("job_id is not a number")?);
        assert!(yi_tools::jobs::registry().report(id).is_some());
        let service = KernelService::new(KernelServiceOptions {
            cwd: std::env::temp_dir(),
            home: std::env::temp_dir(),
            session_dir: None,
            family_dir: None,
            host: registry,
            on_restore: None,
            on_boot: None,
            sandbox: None,
            snapshot_key: None,
            per_session_state: false,
            cell_ceiling: None,
        });
        service.dispose().await;
        assert!(
            yi_tools::jobs::registry().report(id).is_none(),
            "a disposed kernel left its handle job in the registry"
        );
        Ok(())
    }

    fn service() -> KernelService {
        let registry = HostRegistry::default();
        KernelService::new(KernelServiceOptions {
            cwd: std::env::temp_dir(),
            home: std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default(),
            session_dir: None,
            family_dir: None,
            host: Arc::new(registry),
            on_restore: None,
            on_boot: None,
            sandbox: None,
            snapshot_key: None,
            per_session_state: false,
            cell_ceiling: None,
        })
    }

    #[tokio::test]
    async fn a_read_without_a_kernel_is_not_an_absence() -> TestResult {
        let error = service()
            .read_variable(&VariableName::parse("x")?, None)
            .await;
        assert!(matches!(error, Err(VariableReadError::NotRunning)));
        Ok(())
    }

    #[tokio::test]
    #[ignore = "tier-2 journey: `just journeys`"]
    async fn a_live_kernel_answers_one_name_and_admits_the_rest() -> TestResult {
        let service = service();
        let manager = service.ensure(&(Arc::new(|| false) as CancelFlag)).await?;
        manager
            .execute("answer = 6 * 7", ExecuteOptions::default())
            .await?;
        assert_eq!(
            service
                .read_variable(&VariableName::parse("answer")?, None)
                .await?,
            Some(("42".to_owned(), None))
        );
        assert_eq!(
            service
                .read_variable(&VariableName::parse("never_bound")?, None)
                .await?,
            None
        );
        service.dispose().await;
        Ok(())
    }
}
