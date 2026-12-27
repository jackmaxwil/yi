use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value};
use yi_kernel::client::{HostFuture, HostHandlers};
use yi_tools::CancelFlag;

use crate::args::Args;

pub type HostHandlerFn = dyn Fn(Map<String, Value>) -> HostFuture + Send + Sync;

/// A free tree by name, as its owner test allows, with the wall entries its profile adds.
pub type TreeLookup =
    dyn Fn(&str) -> Option<(PathBuf, crate::subagent::tree::Walled)> + Send + Sync;

#[derive(Default)]
pub struct HostRegistry {
    handlers: HashMap<String, Arc<HostHandlerFn>>,
    handles: Arc<Mutex<Vec<yi_tools::JobId>>>,
    wall: crate::wall::Wall,
    trees: Arc<std::sync::OnceLock<Arc<TreeLookup>>>,
    /// The wall's container, read as `exec.spawn` runs, since the wall is set after it registers.
    container: Arc<std::sync::OnceLock<String>>,
}

impl HostRegistry {
    /// A job a cell of this kernel started is still running; stopping the kernel would kill it.
    pub(crate) fn busy(&self) -> bool {
        let registry = yi_tools::jobs::registry();
        lock(&self.handles).iter().any(|id| {
            (registry.report(*id)).is_some_and(|job| job.state == yi_tools::jobs::JobState::Running)
        })
    }

    /// Every request type this registry answers, which the wall table is held complete against.
    pub fn verbs(&self) -> Vec<String> {
        self.handlers.keys().cloned().collect()
    }

    /// Invariant: a launch-walled registry no host gave a tree lookup finds no free tree, so
    /// `exec.spawn tree=` never falls back to the lookup by checkout and name alone.
    #[must_use]
    pub fn with_wall(mut self, wall: crate::wall::Wall) -> Self {
        if wall.binding() {
            let _a_host_lookup_set_first_stands = self.trees.set(Arc::new(|_: &str| None));
        }
        if let Some(name) = &wall.container {
            let _one_wall_per_registry = self.container.set(name.clone());
        }
        self.wall = wall;
        self
    }

    pub(crate) fn set_trees(&mut self, lookup: Arc<TreeLookup>) {
        let _the_first_lookup_stands = self.trees.set(lookup);
    }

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
        sandbox: impl Fn() -> Result<Option<yi_tools::Sandbox>, String> + Send + Sync + 'static,
        tasks: Option<yi_tools::task::TaskSink>,
    ) {
        let (spawned, trees) = (Arc::clone(&self.handles), Arc::clone(&self.trees));
        let container = Arc::clone(&self.container);
        let spawn_tasks = tasks.clone();
        self.register("exec.spawn", move |payload| {
            let (cwd, trees) = (cwd.clone(), trees.get().cloned());
            let container = container.get().cloned();
            let sandbox = sandbox();
            let spawn = spawn.clone();
            let spawned = Arc::clone(&spawned);
            let tasks = spawn_tasks.clone();
            Box::pin(async move {
                let sandbox = sandbox?;
                let command = payload
                    .str_of("command")
                    .filter(|command| !command.trim().is_empty())
                    .ok_or_else(|| {
                        "exec.spawn requires a non-empty \"command\" argument".to_owned()
                    })?;
                let cancelled: CancelFlag = Arc::new(|| false);
                // A fork's first command carries its units and syncs its toolchain, which blocks.
                let command = command.to_owned();
                let subject = command.clone();
                let tree = payload.str_of("tree").map(str::to_owned);
                let id = tokio::task::spawn_blocking(move || {
                    // Invariant: a contained session's cell starts no command on the host (D286).
                    if let Some(container) = &container {
                        if tree.is_some() {
                            return Err("exec.spawn tree= runs in a child's fork, outside this session's container: run bash in the child".to_owned());
                        }
                        let (run, sweep) = yi_tools::jobs::in_container(container, &cwd, &command);
                        return yi_tools::jobs::spawn_placed_job(&command, &cwd, &cancelled, (&run, &sweep));
                    }
                    let Some(name) = tree else {
                        let (sandbox, spawn) = (sandbox.as_ref(), spawn.as_ref());
                        return yi_tools::jobs::spawn_job(
                            &command, &cwd, &cancelled, sandbox, spawn,
                        );
                    };
                    let found = match &trees {
                        Some(lookup) => lookup(&name),
                        None => crate::subagent::tree::any_free_tree(&cwd, &name),
                    };
                    let (at, (read, write)) = found.ok_or_else(|| {
                        format!("no free tree named \"{name}\": a child runs its own bash")
                    })?;
                    // No proxy or lane of its own: a fork's `bash` reaches loopback and no further.
                    let sandbox = sandbox.map(|mut sandbox| {
                        sandbox.writable.push(at.clone());
                        sandbox.deny_read.extend(read);
                        sandbox.walled.extend(write.iter().cloned());
                        sandbox.deny_write.extend(write);
                        let globs = (sandbox.scope.as_ref()).map(|scope| scope.globs.clone());
                        sandbox.scoped(&at, &globs.unwrap_or_default())
                    });
                    yi_tools::jobs::spawn_job(&command, &at, &cancelled, sandbox.as_ref(), None)
                })
                .await
                .map_err(|error| error.to_string())??;
                if let Some(sink) = &tasks {
                    let _row = sink.register_shell(&subject, id);
                }
                lock(&spawned).push(id);
                let mut reply = Map::new();
                reply.insert("job_id".to_owned(), Value::from(id.0));
                Ok(reply)
            })
        });
        let held = Arc::clone(&self.handles);
        self.register("exec.tail", move |payload| {
            let id = job_id_of(&payload, "exec.tail", &held);
            Box::pin(async move {
                let id = id?;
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
        let held = Arc::clone(&self.handles);
        let poll_tasks = tasks.clone();
        self.register("exec.poll", move |payload| {
            let id = job_id_of(&payload, "exec.poll", &held);
            let tasks = poll_tasks.clone();
            Box::pin(async move {
                let id = id?;
                let report = yi_tools::jobs::registry()
                    .report(id)
                    .ok_or_else(|| format!("no such job: {id}"))?;
                if let Some(sink) = &tasks {
                    sink.settle_job(&report);
                }
                Ok(job_report_reply(&report))
            })
        });
        let held = Arc::clone(&self.handles);
        self.register("exec.kill", move |payload| {
            let id = job_id_of(&payload, "exec.kill", &held);
            Box::pin(async move {
                let id = id?;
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
        let release_tasks = tasks;
        self.register("exec.release", move |payload| {
            let id = job_id_of(&payload, "exec.release", &released);
            let released = Arc::clone(&released);
            let tasks = release_tasks.clone();
            Box::pin(async move {
                let id = id?;
                let report = yi_tools::jobs::registry()
                    .release(id)
                    .map_err(|error| error.to_string())?;
                if let Some(sink) = &tasks {
                    sink.settle_job(&report);
                }
                lock(&released).retain(|held| *held != id);
                Ok(job_report_reply(&report))
            })
        });
    }
}

/// Invariant: a kernel reaches only the jobs its own `exec.spawn` started; another session's id
/// answers as an unknown one does, so ids handed out in order cannot be probed (#2558).
fn job_id_of(
    payload: &Map<String, Value>,
    request: &str,
    held: &Mutex<Vec<yi_tools::JobId>>,
) -> Result<yi_tools::JobId, String> {
    let id = (payload.u64_of("job_id").map(yi_tools::JobId))
        .ok_or_else(|| format!("{request} requires an integer \"job_id\" argument"))?;
    let owned = lock(held).contains(&id);
    owned
        .then_some(id)
        .ok_or_else(|| yi_tools::jobs::JobError::UnknownJob(id).to_string())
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
        let (wall, lift) = (&self.wall, crate::wall::table::LAUNCHED);
        let contained = !wall.binding() || yi_tools::Sandbox::available();
        let network = yi_tools::Sandbox::confines_network();
        let denied = (wall.table.gate(request_type, request_type, wall, lift))
            .or_else(|| {
                wall.table
                    .unconfined(request_type, (wall, contained, network), lift)
            })
            .or_else(|| crate::wall::table::navigation(request_type, &payload, wall));
        if let Some(denied) = denied {
            return Some(Box::pin(async move { Err(denied) }));
        }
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
