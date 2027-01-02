mod placed;
mod poll;

pub use placed::{
    PlacedBox, SWEEP_BOUND, SweepOutcome, in_container, register_placed_box, run_sweep,
    run_sweep_within, unregister_placed_box,
};
pub(crate) use poll::poll_job;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::process::{
    CommandCapture, OUTPUT_CAP, command, run_child_captured_live, spawn_captured,
};
use crate::tool::CancelFlag;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JobId(pub u64);

impl std::fmt::Display for JobId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

/// Minted once per session: sessions sharing one process and one cwd never take each other's jobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct JobOwner(u64);

impl JobOwner {
    pub fn mint() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum JobError {
    #[error("no such job: {0}")]
    UnknownJob(JobId),
}

/// How a job stopped. A signalled job is not a job that chose to fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Exited { code: Option<i32> },
    Killed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Running,
    Settled(Outcome),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillOutcome {
    Signalled,
    AlreadySettled(Outcome),
}

/// Every byte past `cursor`, plus how many were trimmed away before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputChunk {
    pub text: String,
    pub next: u64,
    pub dropped: u64,
}

#[derive(Debug, Clone)]
pub struct JobReport {
    pub id: JobId,
    pub command: String,
    pub finished: bool,
    pub reported: bool,
    pub exit_code: Option<i32>,
    pub state: JobState,
    pub output: String,
    /// How long the command has run, or ran in all once it settled.
    pub ran: Duration,
    /// The limit its watchdog kills it at, and how long it ran before it became a job; a job no
    /// bash call started has neither.
    pub bound: Option<(Duration, Duration)>,
    pub capture: Option<CommandCapture>,
    recovery_dir: Option<PathBuf>,
}

/// Who settles the job: its owner's completion loop, which announces it (an ownerless one only a
/// poll reads), or one handle that asked for it by [`spawn_job`] and [`Jobs::release`]s it.
enum Reaper {
    Poller {
        reported: bool,
        owner: Option<JobOwner>,
    },
    Handle,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Announcement {
    Pending,
    Queued,
    Announced,
}

struct Job {
    command: String,
    /// Where the command runs: a lane settles only once no job under its path is running.
    cwd: PathBuf,
    recovery_dir: Option<PathBuf>,
    started: u64,
    reaper: Reaper,
    polled: bool,
    announcement: Announcement,
    capture: Option<CommandCapture>,
    live: Arc<LiveOutput>,
    kill: Arc<AtomicBool>,
    /// Invariant: set only on a running job whose owner is gone; [`Jobs::finish`] drops it.
    retired: bool,
    begun: Instant,
    ran: Option<Duration>,
    bound: Option<(Duration, Duration)>,
}

#[derive(Debug, Default)]
struct LiveBuffer {
    bytes: Vec<u8>,
    // Invariant: the absolute stream offset of `bytes[0]`. Trimming drops the oldest bytes,
    // so a cursor below this names bytes that are gone and the gap is how many.
    start: u64,
}

/// A running job's output so far, bounded by [`crate::process::OUTPUT_CAP`].
#[derive(Debug, Default)]
pub struct LiveOutput {
    inner: Mutex<LiveBuffer>,
}

impl LiveOutput {
    fn lock(&self) -> std::sync::MutexGuard<'_, LiveBuffer> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn push(&self, chunk: &[u8]) {
        let mut buffer = self.lock();
        buffer.bytes.extend_from_slice(chunk);
        let excess = buffer.bytes.len().saturating_sub(OUTPUT_CAP);
        if excess > 0 {
            buffer.bytes.drain(..excess);
            let excess = u64::try_from(excess).unwrap_or(u64::MAX);
            buffer.start = buffer.start.saturating_add(excess);
        }
    }

    /// What was printed past `cursor`, a byte count, as far as it is still held.
    pub fn since(&self, cursor: u64) -> OutputChunk {
        let buffer = self.lock();
        let held = u64::try_from(buffer.bytes.len()).unwrap_or(u64::MAX);
        let from = usize::try_from(cursor.saturating_sub(buffer.start))
            .unwrap_or(usize::MAX)
            .min(buffer.bytes.len());
        OutputChunk {
            text: crate::reduce::strip_ansi(&String::from_utf8_lossy(
                buffer.bytes.get(from..).unwrap_or(&[]),
            )),
            next: buffer.start.saturating_add(held),
            dropped: buffer.start.saturating_sub(cursor),
        }
    }
}

// Job eviction is LRU with the eight most recent protected — an idle timer
// would kill a quiet `cargo build` that is still the point of the turn.
const PROTECTED: usize = 8;
const MAX_JOBS: usize = 32;

#[derive(Default)]
pub struct Jobs {
    inner: Mutex<HashMap<u64, Job>>,
    next: AtomicU64,
    settled: Condvar,
    /// Settles so far, moved under `inner` so a waiter on `settled` cannot miss one.
    settles: AtomicU64,
    /// Set by [`Jobs::kill_running`]: a job started after that sweep would outlive the process.
    over: AtomicBool,
}

/// One per process: a backgrounded command outlives the call that started it.
pub fn registry() -> &'static Jobs {
    static REGISTRY: OnceLock<Jobs> = OnceLock::new();
    REGISTRY.get_or_init(Jobs::default)
}

impl Jobs {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Job>> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn insert(
        &self,
        command: &str,
        (cwd, recovery_dir): (&Path, Option<&Path>),
        reaper: Reaper,
        live: Arc<LiveOutput>,
        kill: Arc<AtomicBool>,
    ) -> JobId {
        let id = self.next.fetch_add(1, Ordering::Relaxed).saturating_add(1);
        let mut jobs = self.lock();
        if self.over.load(Ordering::SeqCst) {
            kill.store(true, Ordering::SeqCst);
        }
        jobs.insert(
            id,
            Job {
                command: command.to_owned(),
                cwd: cwd.to_path_buf(),
                recovery_dir: recovery_dir.map(Path::to_path_buf),
                started: id,
                reaper,
                polled: false,
                announcement: Announcement::Pending,
                capture: None,
                live,
                kill,
                retired: false,
                begun: Instant::now(),
                ran: None,
                bound: None,
            },
        );
        let owner = match jobs.get(&id).map(|job| &job.reaper) {
            Some(Reaper::Poller { owner, .. }) => *owner,
            Some(Reaper::Handle) | None => None,
        };
        evict(&mut jobs, owner);
        JobId(id)
    }

    fn finish(&self, id: JobId, capture: CommandCapture) {
        let mut jobs = self.lock();
        let retired = jobs.get_mut(&id.0).map(|job| {
            job.capture = Some(capture);
            job.ran = Some(job.begun.elapsed());
            job.retired
        });
        if retired == Some(true) {
            jobs.remove(&id.0);
        }
        self.settles.fetch_add(1, Ordering::SeqCst);
        drop(jobs);
        self.settled.notify_all();
    }

    /// Invariant: a job's deadline is `begun` plus `limit`, the clock its watchdog reads; the
    /// job itself held neither, so nothing about it could say how far through its limit it was.
    fn bind(&self, id: JobId, begun: Instant, limit: Duration) {
        if let Some(job) = self.lock().get_mut(&id.0) {
            (job.begun, job.bound) = (begun, Some((limit, begun.elapsed())));
        }
    }

    /// Blocks until the settle count passes `seen`, and returns the new count.
    pub fn wait_settle(&self, seen: u64) -> u64 {
        let moved = |_: &mut HashMap<u64, Job>| self.settles.load(Ordering::SeqCst) == seen;
        drop(self.settled.wait_while(self.lock(), moved));
        self.settles.load(Ordering::SeqCst)
    }

    /// Blocks until job `id` (the latest when `None`) settles or `timeout` passes.
    pub fn wait_settled(&self, id: Option<JobId>, timeout: Duration) {
        let running = |jobs: &mut HashMap<u64, Job>| {
            let job = match id {
                Some(id) => jobs.get(&id.0),
                None => jobs.values().max_by_key(|job| job.started),
            };
            job.is_some_and(|job| job.capture.is_none())
        };
        let _woken = self
            .settled
            .wait_timeout_while(self.lock(), timeout, running);
    }

    /// A poll holds the report while it waits, so the result is not sent twice; one that gives
    /// up hands it back and re-announces a settle it held, or the completion loop never looks.
    pub(crate) fn set_reported(&self, id: JobId, held: bool) {
        let mut jobs = self.lock();
        let Some(job) = jobs.get_mut(&id.0) else {
            return;
        };
        if let Reaper::Poller { reported, .. } = &mut job.reaper {
            *reported = held;
        }
        if !held && job.capture.is_some() {
            self.settles.fetch_add(1, Ordering::SeqCst);
            drop(jobs);
            self.settled.notify_all();
        }
    }

    pub fn mark_announced(&self, id: JobId, queued: bool) {
        if let Some(job) = self.lock().get_mut(&id.0) {
            job.announcement = if queued {
                Announcement::Announced
            } else {
                Announcement::Pending
            };
        }
    }

    pub fn report(&self, id: JobId) -> Option<JobReport> {
        let jobs = self.lock();
        (jobs.get(&id.0).filter(|job| !job.retired)).map(|job| render(id.0, job))
    }

    /// Whether a poll returned this job's finished output, so its queued announcement is a repeat.
    pub fn delivered(&self, id: JobId) -> bool {
        self.lock().get(&id.0).is_some_and(|job| job.polled)
    }

    pub(crate) fn mark_delivered(&self, id: JobId) {
        if let Some(job) = self.lock().get_mut(&id.0) {
            job.polled = true;
        }
    }

    pub fn latest(&self, owner: Option<JobOwner>) -> Option<JobReport> {
        let jobs = self.lock();
        jobs.iter()
            .filter(|(_, job)| owned_by(job, owner))
            .max_by_key(|(_, job)| job.started)
            .map(|(id, job)| render(*id, job))
    }

    pub fn report_for(&self, id: JobId, owner: Option<JobOwner>) -> Option<JobReport> {
        self.lock()
            .get(&id.0)
            .filter(|job| !job.retired && owned_by(job, owner))
            .map(|job| render(id.0, job))
    }

    /// Output produced since `cursor`, readable while the job still runs and
    /// re-readable from any cursor: reading advances nothing on its own.
    pub fn output_since(&self, id: JobId, cursor: u64) -> Result<OutputChunk, JobError> {
        let jobs = self.lock();
        let job = jobs.get(&id.0).ok_or(JobError::UnknownJob(id))?;
        Ok(job.live.since(cursor))
    }

    pub fn output_since_for(
        &self,
        id: JobId,
        owner: Option<JobOwner>,
        cursor: u64,
    ) -> Result<OutputChunk, JobError> {
        let jobs = self.lock();
        let job = jobs
            .get(&id.0)
            .filter(|job| !job.retired && owned_by(job, owner));
        Ok(job.ok_or(JobError::UnknownJob(id))?.live.since(cursor))
    }

    /// Terminates the child and its group; a job that already settled is left
    /// alone and says how it settled.
    pub fn kill(&self, id: JobId) -> Result<KillOutcome, JobError> {
        let jobs = self.lock();
        let job = jobs.get(&id.0).ok_or(JobError::UnknownJob(id))?;
        match state(job) {
            JobState::Settled(outcome) => Ok(KillOutcome::AlreadySettled(outcome)),
            JobState::Running => {
                job.kill.store(true, Ordering::SeqCst);
                Ok(KillOutcome::Signalled)
            }
        }
    }

    /// Stops every running job, and any that starts from now on, before the process that owns their
    /// watchdogs exits.
    pub fn kill_running(&self) {
        let jobs = self.lock();
        self.over.store(true, Ordering::SeqCst);
        let ids: Vec<JobId> = (jobs.iter())
            .filter(|(_, job)| state(job) == JobState::Running)
            .map(|(id, _)| JobId(*id))
            .collect();
        drop(jobs);
        for id in ids {
            let _settled_meanwhile_is_fine = self.kill(id);
        }
        let running =
            |jobs: &mut HashMap<u64, Job>| jobs.values().any(|job| state(job) == JobState::Running);
        drop(
            self.settled
                .wait_timeout_while(self.lock(), EXIT_GRACE, running),
        );
    }

    pub fn retire(&self, owner: JobOwner) -> Vec<JobReport> {
        let mut finished = Vec::new();
        self.lock().retain(|id, job| {
            if !owned_by(job, Some(owner)) {
                return true;
            }
            match state(job) {
                JobState::Running => {
                    job.kill.store(true, Ordering::SeqCst);
                    job.retired = true;
                    true
                }
                JobState::Settled(_) => {
                    finished.push(render(*id, job));
                    false
                }
            }
        });
        finished
    }

    /// Drops a [`spawn_job`] job from the registry once its handle is done with
    /// it. A still-running job keeps running: [`Jobs::kill`] it first.
    pub fn release(&self, id: JobId) -> Result<JobReport, JobError> {
        let job = self.lock().remove(&id.0).ok_or(JobError::UnknownJob(id))?;
        Ok(render(id.0, &job))
    }

    /// The commands still running under `root`, by their text: the quiescence a lane settle
    /// reads before it snapshots the tree those commands may still be writing.
    pub fn running_under(&self, root: &Path) -> Vec<String> {
        let jobs = self.lock();
        let mut running: Vec<(u64, String)> = jobs
            .iter()
            .filter(|(_, job)| job.cwd.starts_with(root) && state(job) == JobState::Running)
            .map(|(id, job)| (*id, job.command.clone()))
            .collect();
        running.sort_by_key(|(id, _)| *id);
        running.into_iter().map(|(_, command)| command).collect()
    }

    /// Stops every job still running under `root`: a discarded tree's server, a sleeping test. A
    /// process that left its job is out of reach, and the caller's row says so.
    pub fn kill_under(&self, root: &Path) -> Vec<String> {
        let running: Vec<(u64, String)> = {
            let jobs = self.lock();
            (jobs.iter())
                .filter(|(_, job)| job.cwd.starts_with(root) && state(job) == JobState::Running)
                .map(|(id, job)| (*id, job.command.clone()))
                .collect()
        };
        for (id, _) in &running {
            let _settled_meanwhile = self.kill(JobId(*id));
        }
        running.into_iter().map(|(_, command)| command).collect()
    }

    /// The unannounced finished jobs `owner` started, marked so none repeats.
    pub fn take_finished(&self, owner: JobOwner) -> Vec<JobReport> {
        let mut jobs = self.lock();
        let mut out = Vec::new();
        for (id, job) in jobs.iter_mut() {
            let Reaper::Poller {
                reported: false,
                owner: Some(started_by),
            } = &mut job.reaper
            else {
                continue;
            };
            if job.capture.is_some()
                && job.announcement == Announcement::Pending
                && !job.polled
                && *started_by == owner
            {
                job.announcement = Announcement::Queued;
                out.push(render(*id, job));
            }
        }
        out.sort_by_key(|report| report.id);
        out
    }
}

impl JobReport {
    /// `job 7 finished (exit 0): cmd`, the one wording the poll and the `<async_result>` share.
    pub fn headline(&self) -> String {
        let ending = match self.state {
            JobState::Settled(Outcome::Killed) => {
                "killed (timeout_secs or an interrupt)".to_owned()
            }
            JobState::Settled(Outcome::Exited { code }) => {
                format!("finished (exit {})", code.unwrap_or(-1))
            }
            JobState::Running => "still running".to_owned(),
        };
        format!("job {} {ending}: {}", self.id, self.command)
    }

    pub fn times(&self) -> Option<yi_types::job::Times> {
        let ms = |span: Duration| u64::try_from(span.as_millis()).unwrap_or(u64::MAX);
        self.bound.map(|(limit, after)| yi_types::job::Times {
            ran: ms(self.ran),
            limit: ms(limit),
            after: ms(after),
        })
    }

    /// The job's times as the wake's tag carries them, ` ran="99s" limit="600s" after="60s"`,
    /// and none for a job with no limit.
    pub fn attrs(&self) -> String {
        self.times().map_or_else(String::new, |times| times.tag())
    }

    /// What the model reads of a finished job, poll and announcement alike; `output` stays whole.
    pub fn view(&self) -> String {
        let Some(capture) = &self.capture else {
            return String::new();
        };
        let strip = crate::reduce::strip_ansi;
        let viewed = crate::reduce::view(
            crate::reduce::Involuntary::Job(&self.command),
            &strip(&capture.stdout),
            &strip(&capture.stderr),
            self.exit_code.unwrap_or(-1),
            capture.kept().as_deref(),
            self.recovery_dir.as_deref().filter(|_| !capture.truncated),
        );
        let failed =
            (capture.kill_error.iter()).map(|error| format!("[group kill failed: {error}]"));
        let rows: Vec<String> = capture.shown(&viewed).into_iter().chain(failed).collect();
        rows.join("\n")
    }
}

fn state(job: &Job) -> JobState {
    match &job.capture {
        None => JobState::Running,
        Some(capture) if capture.cancelled => JobState::Settled(Outcome::Killed),
        Some(capture) => JobState::Settled(Outcome::Exited {
            code: capture.exit_code,
        }),
    }
}

fn render(id: u64, job: &Job) -> JobReport {
    let state = state(job);
    let output = match &job.capture {
        Some(capture) => {
            let failed = capture
                .kill_error
                .as_ref()
                .map(|error| format!("\n[group kill failed: {error}]"));
            let cut = capture.cut_note().map(|note| format!("\n{note}"));
            let text = format!("{}{}", capture.stdout, capture.stderr);
            let rows: String = (capture.rows.iter())
                .map(|row| format!("\n{row}"))
                .collect();
            crate::reduce::strip_ansi(&text)
                + &cut.unwrap_or_default()
                + &failed.unwrap_or_default()
                + &rows
        }
        None => String::new(),
    };
    JobReport {
        id: JobId(id),
        command: job.command.clone(),
        finished: matches!(state, JobState::Settled(_)),
        reported: match &job.reaper {
            Reaper::Poller { reported, .. } => *reported,
            Reaper::Handle => true,
        },
        exit_code: match state {
            JobState::Settled(Outcome::Exited { code }) => code,
            JobState::Settled(Outcome::Killed) | JobState::Running => None,
        },
        state,
        output,
        ran: job.ran.unwrap_or_else(|| job.begun.elapsed()),
        bound: job.bound,
        capture: job.capture.clone(),
        recovery_dir: job.recovery_dir.clone(),
    }
}

fn owned_by(job: &Job, owner: Option<JobOwner>) -> bool {
    matches!(&job.reaper, Reaper::Poller { owner: started_by, .. } if *started_by == owner)
}

fn evict(jobs: &mut HashMap<u64, Job>, owner: Option<JobOwner>) {
    let mut ids: Vec<u64> = jobs
        .iter()
        .filter(|(_, job)| owned_by(job, owner))
        .map(|(id, _)| *id)
        .collect();
    if ids.len() <= MAX_JOBS {
        return;
    }
    ids.sort_unstable();
    let protected_from = ids.len().saturating_sub(PROTECTED);
    for id in ids.iter().take(protected_from) {
        let announced = jobs.get(id).is_some_and(|job| {
            job.capture.is_some()
                && (job.polled
                    || (!matches!(job.reaper, Reaper::Poller { reported: true, .. })
                        && job.announcement == Announcement::Announced))
        });
        if announced {
            jobs.remove(id);
        }
        let remaining = jobs.values().filter(|job| owned_by(job, owner)).count();
        if remaining <= MAX_JOBS {
            return;
        }
    }
}

pub enum Run {
    Finished(Box<CommandCapture>),
    Backgrounded(JobId),
    TimedOut(Box<CommandCapture>),
}

/// Incident: the tool is named `bash` and the model writes bash, while `sh` is dash on the
/// benchmark image, where process substitution is a syntax error (#476).
pub fn interpreter() -> &'static str {
    static SHELL: OnceLock<&'static str> = OnceLock::new();
    SHELL.get_or_init(|| {
        let found = command("sh")
            .args(["-c", "command -v bash"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if found { "bash" } else { "sh" }
    })
}

pub type Contained<'a> = (&'a crate::sandbox::Sandbox, Option<&'a crate::SpawnFn>);

fn start(
    shell_command: &str,
    cwd: &Path,
    cancelled: &CancelFlag,
    contained: Option<Contained<'_>>,
    reaper: Reaper,
    placed: Option<(&str, &str)>,
    (spill_dir, board): (Option<&Path>, Option<&Path>),
) -> Result<
    (
        JobId,
        std::sync::mpsc::Receiver<Result<CommandCapture, String>>,
    ),
    String,
> {
    if registry().over.load(Ordering::SeqCst) {
        return Err("Yi is ending, so no new command starts".to_owned());
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    let live = Arc::new(LiveOutput::default());
    let kill = Arc::new(AtomicBool::new(false));
    let text = placed.map_or(shell_command, |(run, _)| run).to_owned();
    let sweep = placed.map(|(_, sweep)| sweep.to_owned());
    let outer = Arc::clone(cancelled);
    let stopped = Arc::clone(&kill);
    let flag: CancelFlag = Arc::new(move || stopped.load(Ordering::SeqCst) || outer());
    let spawn = (contained.as_ref().and_then(|(_, spawn)| *spawn))
        .map(|spawn| spawn(shell_command))
        .transpose()
        .map_err(|refused| refused.to_string())?;
    let assign = spawn
        .as_ref()
        .map_or(&[][..], |spawn| spawn.assign.as_slice());
    let wrapped = (contained.as_ref())
        .map(|(sandbox, _)| sandbox.wrap_assigning(assign, interpreter(), &["-c", &text]));
    let mut process = match &wrapped {
        Some((program, args)) => {
            let mut process = crate::keyless_command(program);
            process.args(args);
            process
        }
        None => {
            let mut process = crate::keyless_command(interpreter());
            process.arg("-c").arg(&text);
            process
        }
    };
    process.current_dir(cwd);
    let (env, after) = spawn.map_or((Vec::new(), None), |spawn| (spawn.env, Some(spawn.after)));
    process.envs(env);
    // Incident shape: a shared target dir read a sibling's binary as Fresh.
    if crate::spawn::in_fresh_tree(cwd) {
        process.env_remove("CARGO_TARGET_DIR");
        if std::env::var_os("CARGO_INCREMENTAL").is_none() {
            process.env("CARGO_INCREMENTAL", "0");
        }
    }
    let mut first_rows = Vec::new();
    if !crate::builtins::read_only_command(shell_command) {
        first_rows = crate::spawn::run_first_use(cwd);
    }
    let spills = spill_dir.map(Path::to_path_buf);
    let shown = Arc::clone(&live);
    // Invariant: its thread is there before the command, so a refused one leaves nothing running.
    let (begun, given) = std::sync::mpsc::channel::<(std::process::Child, String, _, _)>();
    let following = std::thread::Builder::new().spawn(move || {
        let Ok((child, program, noted, id)) = given.recv() else {
            return;
        };
        let mut capture = run_child_captured_live(
            child,
            &program,
            None,
            &flag,
            OUTPUT_CAP,
            Some(shown),
            spills.as_deref(),
        );
        first_rows.extend(after.map(|after| after()).unwrap_or_default());
        if let Ok(capture) = &mut capture {
            capture.rows = first_rows;
        }
        // Invariant: before the job settles, so a lane settle never reads a job gone quiet
        // while what it started in a container still writes the tree.
        if let (Ok(capture), Some(sweep)) = (&capture, &sweep)
            && capture.cancelled
        {
            run_sweep(sweep);
        }
        drop(noted);
        let settled = capture.clone().unwrap_or_else(CommandCapture::lost);
        registry().finish(id, settled);
        let _receiver_may_be_gone = sender.send(capture);
    });
    following.map_err(|error| format!("the command was not started: {error}"))?;
    let since = crate::runs::now();
    let (child, program) = spawn_captured(process, std::process::Stdio::null())?;
    let noted = crate::runs::command(child.id(), since, board);
    let id = registry().insert(shell_command, (cwd, spill_dir), reaper, live, kill);
    let _its_thread_waits_for_it = begun.send((child, program, noted, id));
    Ok((id, receiver))
}

/// A job owned by its caller's handle: never announced by another session's poller and never
/// evicted, so only [`Jobs::release`] retires it. Returns at once; the child has a thread.
pub fn spawn_job(
    shell_command: &str,
    cwd: &Path,
    cancelled: &CancelFlag,
    sandbox: Option<&crate::sandbox::Sandbox>,
    spawn: Option<&crate::SpawnFn>,
) -> Result<JobId, String> {
    let contained = sandbox.map(|sandbox| (sandbox, spawn));
    spawn_job_of(None, shell_command, cwd, cancelled, contained, None)
}

/// [`spawn_job`] for the family whose `board` this is, and that runs `placed`, an [`in_container`]
/// pair, in the command's stead.
pub fn spawn_job_of(
    board: Option<&Path>,
    shell_command: &str,
    cwd: &Path,
    cancelled: &CancelFlag,
    contained: Option<Contained<'_>>,
    placed: Option<(&str, &str)>,
) -> Result<JobId, String> {
    let (reaper, kept) = (Reaper::Handle, (None, board));
    start(
        shell_command,
        cwd,
        cancelled,
        contained,
        reaper,
        placed,
        kept,
    )
    .map(|(id, _)| id)
}

/// Past `background_after` (a call's `wait`, else `bash.autoBackgroundMs`; `None` holds the turn)
/// a command keeps running as a job, killed at an interrupt or `timeout`; `placed` runs in its stead.
pub fn run_or_background(
    shell_command: &str,
    context: &crate::tool::ToolContext,
    background_after: Option<Duration>,
    timeout: Duration,
    sandbox: Option<&crate::sandbox::Sandbox>,
    placed: Option<(&str, &str)>,
) -> Result<Run, String> {
    let begun = std::time::Instant::now();
    let spills = context.recovery_dir.as_deref();
    let (id, receiver) = start(
        shell_command,
        &context.cwd,
        &context.cancelled,
        sandbox.map(|sandbox| (sandbox, context.spawn.as_ref())),
        // Invariant: held until the call hands the turn back, or its output is announced twice.
        Reaper::Poller {
            reported: true,
            owner: context.job_owner,
        },
        placed,
        (spills, spills.and_then(Path::parent)),
    )?;
    let background = background_after.filter(|limit| *limit < timeout);
    match receiver.recv_timeout(background.unwrap_or(timeout)) {
        Ok(Ok(capture)) => {
            registry().mark_delivered(id);
            Ok(Run::Finished(Box::new(capture)))
        }
        Ok(Err(message)) => Err(message),
        Err(RecvTimeoutError::Timeout) if background.is_some() => {
            // Bound first: a job that settled in this instant is announced with its times.
            registry().bind(id, begun, timeout);
            let left = timeout.saturating_sub(begun.elapsed());
            let limit = std::thread::Builder::new().spawn(move || {
                registry().wait_settled(Some(id), left);
                let _settled_or_evicted_meanwhile_is_fine = registry().kill(id);
            });
            if let Err(error) = limit {
                let _settled_or_evicted_meanwhile_is_fine = registry().kill(id);
                return Err(format!(
                    "the command was ended, as nothing could hold it to its time limit: {error}"
                ));
            }
            if let Some(sink) = &context.task_sink {
                let _row = sink.register_shell(shell_command, id);
            }
            registry().set_reported(id, false);
            Ok(Run::Backgrounded(id))
        }
        Err(RecvTimeoutError::Timeout) => {
            let _a_job_that_settled_meanwhile_is_fine = registry().kill(id);
            // Incident: `timeout 3000 python3 …` left the shell's group and held the pipes
            // for 43 minutes; the kill gets five seconds, then the turn moves on.
            match receiver.recv_timeout(KILL_GRACE) {
                Ok(Ok(capture)) => {
                    registry().mark_delivered(id);
                    Ok(Run::TimedOut(Box::new(capture)))
                }
                Ok(Err(message)) => Err(message),
                Err(_) => {
                    registry().bind(id, begun, timeout);
                    registry().set_reported(id, false);
                    Ok(Run::TimedOut(Box::new(CommandCapture {
                        stdout: String::new(),
                        stderr: format!(
                            "[the process outlived the kill and keeps running as job {id}; bash job={id} wait=<s> waits for it]"
                        ),
                        exit_code: None,
                        cancelled: true,
                        truncated: false,
                        cut: None,
                        kill_error: None,
                        spill: None,
                        rows: Vec::new(),
                        stdout_cut: false,
                    })))
                }
            }
        }
        Err(RecvTimeoutError::Disconnected) => {
            Err("command thread ended without a result".to_owned())
        }
    }
}

/// Clamped so a poll can neither spin nor hang the turn.
pub fn clamp_wait(seconds: u64) -> Duration {
    Duration::from_secs(yi_types::job::clamp_secs(seconds))
}

/// Matches the wait clamp's top: a build or a short suite finishes inside the default,
/// and a hung command still returns the turn within five minutes.
pub const DEFAULT_TIMEOUT_SECS: u64 = 300;
const KILL_GRACE: Duration = Duration::from_secs(5);
/// Incident: a kill took over 5 s on a loaded machine; the host left first, a regrouped child ran on.
const EXIT_GRACE: Duration = Duration::from_secs(20);
/// One sixth of a one-hour attempt: room for a cold build or a whole suite, and twice the
/// wait clamp; a job is killed here too, so a server belongs in `nohup … &`.
pub const MAX_TIMEOUT_SECS: u64 = 600;

/// Absent or zero is the default; the ceiling holds whatever the model asks.
pub fn clamp_timeout(seconds: Option<u64>) -> Duration {
    Duration::from_secs(
        seconds
            .filter(|seconds| *seconds > 0)
            .unwrap_or(DEFAULT_TIMEOUT_SECS)
            .min(MAX_TIMEOUT_SECS),
    )
}

/// A command still running at its wait: the turn gets the job and a bounded tail printed so far.
pub(crate) fn backgrounded_output(
    mut sections: Vec<String>,
    id: JobId,
    (after, timeout): (std::time::Duration, std::time::Duration),
    owned: bool,
    program: bool,
) -> crate::ToolOutput {
    const TAIL_LINES: usize = 20;
    const TAIL_BYTES: usize = 2_048;
    let timeout = timeout.as_secs();
    let arrival = if owned {
        "when it exits, starting your next turn: end the turn rather than sleep or poll"
    } else {
        "only if it exits while this turn is still running"
    };
    sections.push(format!(
        "[still running after {after:?}: now job {id}, killed {timeout}s after it started (timeout_secs) or by an interrupt (Esc, the deadline). Its result reaches you on its own {arrival}; bash job={id} wait=<s> waits for it now.]"
    ));
    let chunk = registry().output_since(id, 0);
    let (so_far, printed) = chunk.map_or((String::new(), 0), |chunk| (chunk.text, chunk.next));
    let lines: Vec<&str> = so_far.lines().collect();
    let tail = lines.get(lines.len().saturating_sub(TAIL_LINES)..);
    let tail = tail.unwrap_or_default().join("\n");
    let from = (tail.len().saturating_sub(TAIL_BYTES)..tail.len())
        .find(|at| tail.is_char_boundary(*at))
        .unwrap_or(tail.len());
    if lines.len() > TAIL_LINES || from > 0 {
        sections.push(format!(
            "[the last {} of {} bytes printed so far (the preview keeps {TAIL_LINES} lines, at most {TAIL_BYTES} bytes); bash job={id} wait=<s> returns its output once it exits]",
            tail.len().saturating_sub(from),
            printed
        ));
    }
    sections.extend(
        tail.get(from..)
            .filter(|kept| !kept.is_empty())
            .map(str::to_owned),
    );
    let mut output = crate::tool::text_output(sections.join("\n"));
    output.result.details = serde_json::json!({
        "job": id.0, "backgrounded": true, "timeoutSecs": timeout,
        "afterMs": u64::try_from(after.as_millis()).unwrap_or(u64::MAX),
    });
    output.value = program.then(|| crate::values::job(id));
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::poll::poll_until;
    use crate::scratch::Scratch;
    use std::error::Error;

    type Fallible = Result<(), Box<dyn Error>>;

    fn never() -> CancelFlag {
        Arc::new(|| false)
    }

    fn settled(id: JobId) -> Result<Outcome, Box<dyn Error>> {
        poll_until(|| match registry().report(id)?.state {
            JobState::Settled(outcome) => Some(outcome),
            JobState::Running => None,
        })
    }

    fn exited() -> CommandCapture {
        capture(Some(0), false)
    }

    fn poll(id: JobId, cwd: &Path, owner: JobOwner) -> crate::ToolOutput {
        use crate::Tool;
        let input = serde_json::Map::from_iter([("job".to_owned(), serde_json::json!(id.0))]);
        let mut context = crate::ToolContext::new(cwd.to_path_buf());
        context.job_owner = Some(owner);
        crate::BashTool::default().execute(input, &context)
    }

    #[test]
    fn timeout_secs_defaults_and_clamps() {
        assert_eq!(
            clamp_timeout(None),
            Duration::from_secs(DEFAULT_TIMEOUT_SECS)
        );
        assert_eq!(
            clamp_timeout(Some(0)),
            Duration::from_secs(DEFAULT_TIMEOUT_SECS)
        );
        assert_eq!(clamp_timeout(Some(30)), Duration::from_secs(30));
        assert_eq!(
            clamp_timeout(Some(10_000)),
            Duration::from_secs(MAX_TIMEOUT_SECS)
        );
    }

    #[test]
    fn output_is_readable_before_the_job_exits() -> Fallible {
        let dir = Scratch::new("yi-jobs")?;
        let id = spawn_job("printf hello; sleep 300", &dir, &never(), None, None)?;
        let chunk = poll_until(|| {
            let chunk = registry().output_since(id, 0).ok()?;
            chunk.text.contains("hello").then_some(chunk)
        })?;
        assert_eq!(chunk.dropped, 0);
        assert_eq!(
            registry().report(id).map(|report| report.state),
            Some(JobState::Running)
        );
        registry().kill(id)?;
        registry().release(id)?;
        Ok(())
    }

    /// Dies with a command whose end could not be read counted as running for good: here another
    /// wait takes its exit status while a program it left still holds its output.
    #[test]
    fn a_job_whose_end_cannot_be_read_settles() -> Fallible {
        let dir = Scratch::new("yi-jobs")?;
        let at = dir.join("pid");
        let command = format!(
            "echo $$ > {}.new; mv {0}.new {0}; (sleep 1 &)",
            at.display()
        );
        let id = spawn_job(&command, &dir, &never(), None, None)?;
        let pid: i32 = poll_until(|| std::fs::read_to_string(&at).ok()?.trim().parse().ok())?;
        let pid = rustix::process::Pid::from_raw(pid).ok_or("no pid")?;
        rustix::process::waitpid(Some(pid), rustix::process::WaitOptions::empty())?;
        settled(id)?;
        registry().release(id)?;
        Ok(())
    }

    /// Dies with a system that has no thread left taking the whole process down. Run again in a
    /// process where none can start: a stack of 2^50 bytes fits no address space.
    #[test]
    fn a_command_no_thread_can_follow_fails_and_the_process_lives() -> Fallible {
        const NAME: &str =
            "jobs::tests::a_command_no_thread_can_follow_fails_and_the_process_lives";
        const STACK: &str = "1125899906842624";
        if std::env::var_os("RUST_MIN_STACK").is_some_and(|set| set == STACK) {
            let refused = spawn_job("sleep 300", &std::env::temp_dir(), &never(), None, None);
            println!("said: {}", refused.err().ok_or("it started")?);
            return Ok(());
        }
        let mut again = crate::keyless_command(std::env::current_exe()?);
        again.args(["--exact", NAME, "--nocapture", "--test-threads=1"]);
        let ran = again.env("RUST_MIN_STACK", STACK).output()?;
        let told = String::from_utf8_lossy(&ran.stdout).into_owned();
        let died = String::from_utf8_lossy(&ran.stderr).into_owned();
        assert!(ran.status.success(), "{told}{died}");
        assert!(
            told.contains("said: the command was not started: "),
            "{told}"
        );
        Ok(())
    }

    #[test]
    fn a_second_read_returns_only_what_is_new() -> Fallible {
        let dir = Scratch::new("yi-jobs")?;
        let gate = dir.join("gate");
        let id = spawn_job(
            &format!(
                "printf aaa; until [ -f {} ]; do sleep 1; done; printf bbb",
                gate.display()
            ),
            &dir,
            &never(),
            None,
            None,
        )?;
        let first = poll_until(|| {
            let chunk = registry().output_since(id, 0).ok()?;
            chunk.text.contains("aaa").then_some(chunk)
        })?;
        let idle = registry().output_since(id, first.next)?;
        assert_eq!(idle.text, "");
        assert_eq!(idle.next, first.next);
        assert_eq!(registry().output_since(id, 0)?.text, first.text);

        std::fs::write(&gate, b"")?;
        let second = poll_until(|| {
            let chunk = registry().output_since(id, first.next).ok()?;
            chunk.text.contains("bbb").then_some(chunk)
        })?;
        assert_eq!(second.text, "bbb");
        assert_eq!(second.dropped, 0);
        assert!(second.next > first.next);
        settled(id)?;
        registry().release(id)?;
        Ok(())
    }

    #[test]
    fn kill_stops_a_sleeper_and_reports_killed() -> Fallible {
        let dir = Scratch::new("yi-jobs")?;
        let id = spawn_job("sleep 300", &dir, &never(), None, None)?;
        assert_eq!(registry().kill(id)?, KillOutcome::Signalled);
        assert_eq!(settled(id)?, Outcome::Killed);
        let report = registry().release(id)?;
        assert!(report.finished);
        assert_eq!(report.exit_code, None);
        Ok(())
    }

    /// Incident: `yi acp` retired every session before the exit sweep ran, so a retired
    /// owner's running job was already gone from the map and the sweep returned at once.
    #[test]
    fn a_retired_owners_running_job_is_still_waited_on_at_exit() -> Fallible {
        let jobs = Jobs::default();
        let owner = JobOwner::mint();
        let kill = Arc::new(AtomicBool::new(false));
        let reaper = Reaper::Poller {
            reported: false,
            owner: Some(owner),
        };
        let at = (Path::new("/yi-jobs-test/retired"), None);
        let id = jobs.insert("sleep 300", at, reaper, Arc::default(), Arc::clone(&kill));
        assert!(jobs.retire(owner).is_empty());
        assert!(
            kill.load(Ordering::SeqCst),
            "retire left the job unsignalled"
        );
        let settled = AtomicBool::new(false);
        let mut waited = false;
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(150));
                settled.store(true, Ordering::SeqCst);
                let cancelled = CommandCapture {
                    cancelled: true,
                    ..exited()
                };
                jobs.finish(id, cancelled);
            });
            jobs.kill_running();
            waited = settled.load(Ordering::SeqCst);
        });
        assert!(waited, "the sweep returned before the job settled");
        assert!(
            jobs.report_for(id, Some(owner)).is_none(),
            "a settled retired job lingered"
        );
        Ok(())
    }

    /// Incident: a kernel bridge `exec.spawn` shell outlived `yi`; once the process is gone
    /// nothing can release or kill it, so the exit sweep must reach handle jobs too.
    #[test]
    fn the_exit_sweep_stops_a_handle_job() -> Fallible {
        let jobs = Jobs::default();
        let kill = Arc::new(AtomicBool::new(false));
        let at = (Path::new("/yi-jobs-test/exit-sweep"), None);
        let id = jobs.insert(
            "sleep 300",
            at,
            Reaper::Handle,
            Arc::default(),
            Arc::clone(&kill),
        );
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let _signalled = poll_until(|| kill.load(Ordering::SeqCst).then_some(()));
                let cancelled = CommandCapture {
                    cancelled: true,
                    ..exited()
                };
                jobs.finish(id, cancelled);
            });
            jobs.kill_running();
        });
        assert!(
            kill.load(Ordering::SeqCst),
            "the sweep left a handle job running"
        );
        Ok(())
    }

    #[test]
    fn kill_after_exit_is_a_no_op() -> Fallible {
        let dir = Scratch::new("yi-jobs")?;
        let id = spawn_job("exit 3", &dir, &never(), None, None)?;
        let exited = Outcome::Exited { code: Some(3) };
        assert_eq!(settled(id)?, exited);
        assert_eq!(registry().kill(id)?, KillOutcome::AlreadySettled(exited));
        assert_eq!(registry().kill(id)?, KillOutcome::AlreadySettled(exited));
        registry().release(id)?;
        assert_eq!(registry().kill(id), Err(JobError::UnknownJob(id)));
        Ok(())
    }

    /// Dies with a settle that notifies no one: the completion wait never wakes (the 2 s poll
    /// it replaced reported a finished job up to two seconds late).
    #[test]
    fn a_settle_wakes_the_completion_wait() -> Fallible {
        // Its own owner and the count it saw, since `cargo test` shares the registry across tests.
        let cwd = Path::new("/yi-jobs-test/settle-wakes");
        let owner = JobOwner::mint();
        let reaper = Reaper::Poller {
            reported: false,
            owner: Some(owner),
        };
        let id = registry().insert("true", (cwd, None), reaper, Arc::default(), Arc::default());
        let seen = registry().settles.load(Ordering::SeqCst);
        let (woke, waking) = std::sync::mpsc::channel();
        crate::threads::spawn(move || woke.send(registry().wait_settle(seen)));
        std::thread::sleep(Duration::from_millis(20));
        registry().finish(id, exited());
        assert!(waking.recv_timeout(Duration::from_secs(5))? > seen);
        assert_eq!(registry().take_finished(owner).len(), 1);
        assert!(registry().running_for(owner), "over before it was told of");
        registry().mark_announced(id, true);
        assert!(!registry().running_for(owner), "told, and still held");
        Ok(())
    }

    #[test]
    fn unannounced_results_survive_per_owner_eviction() -> Fallible {
        let owner = JobOwner::mint();
        let other = JobOwner::mint();
        let at = (Path::new("/yi-jobs-test/eviction"), None);
        let reaper = |owner| Reaper::Poller {
            reported: false,
            owner: Some(owner),
        };
        let mut ids = Vec::new();
        for _ in 0..33 {
            let id = registry().insert("true", at, reaper(owner), Arc::default(), Arc::default());
            registry().finish(id, exited());
            ids.push(id);
        }
        let other_id = registry().insert("true", at, reaper(other), Arc::default(), Arc::default());
        registry().finish(other_id, exited());
        let kept: Vec<JobId> = registry()
            .take_finished(owner)
            .into_iter()
            .map(|job| job.id)
            .collect();
        assert_eq!(kept, ids);
        assert_eq!(registry().take_finished(other).len(), 1);
        Ok(())
    }
    #[test]
    fn a_result_held_by_a_poll_cannot_be_evicted() -> Fallible {
        let owner = JobOwner::mint();
        let at = (Path::new("/yi-jobs-test/poll-eviction"), None);
        let reaper = |reported| Reaper::Poller {
            reported,
            owner: Some(owner),
        };
        let held = registry().insert("true", at, reaper(true), Arc::default(), Arc::default());
        registry().finish(held, exited());
        for _ in 0..32 {
            let id = registry().insert("true", at, reaper(false), Arc::default(), Arc::default());
            registry().finish(id, exited());
        }
        registry()
            .report(held)
            .ok_or("a result held by an unfinished poll was evicted")?;
        Ok(())
    }
    #[test]
    fn a_result_held_by_completion_delivery_cannot_be_evicted() -> Fallible {
        let owner = JobOwner::mint();
        let at = (Path::new("/yi-jobs-test/completion-eviction"), None);
        let reaper = || Reaper::Poller {
            reported: false,
            owner: Some(owner),
        };
        let queued = registry().insert("true", at, reaper(), Arc::default(), Arc::default());
        registry().finish(queued, exited());
        assert_eq!(registry().take_finished(owner).len(), 1);
        for _ in 0..32 {
            let id = registry().insert("true", at, reaper(), Arc::default(), Arc::default());
            registry().finish(id, exited());
        }
        registry()
            .report(queued)
            .ok_or("a result queued for completion delivery was evicted")?;
        Ok(())
    }

    /// Dies without the re-announce: a job that settled while a poll held its report was left
    /// for the completion loop, which had already looked, until some other job settled.
    #[test]
    fn a_report_handed_back_after_its_settle_wakes_the_completion_wait() -> Fallible {
        let cwd = Path::new("/yi-jobs-test/handed-back");
        let owner = JobOwner::mint();
        let reaper = Reaper::Poller {
            reported: true,
            owner: Some(owner),
        };
        let id = registry().insert("true", (cwd, None), reaper, Arc::default(), Arc::default());
        registry().finish(id, exited());
        let held = registry().settles.load(Ordering::SeqCst);
        let (woke, waking) = std::sync::mpsc::channel();
        crate::threads::spawn(move || woke.send(registry().wait_settle(held)));
        std::thread::sleep(Duration::from_millis(20));
        registry().set_reported(id, false);
        assert!(waking.recv_timeout(Duration::from_secs(5))? > held);
        assert_eq!(registry().take_finished(owner).len(), 1);
        Ok(())
    }

    /// Dies without the bit: a poll that returned a job the completion loop had already queued
    /// left that `<async_result>` to reach the model again a turn later.
    #[test]
    fn a_poll_after_the_queue_marks_the_announcement_delivered() -> Fallible {
        let cwd = Path::new("/yi-jobs-test/polled-after-queue");
        let at = (cwd, None);
        let owner = JobOwner::mint();
        let reaper = || Reaper::Poller {
            reported: false,
            owner: Some(owner),
        };
        let queued = registry().insert("true", at, reaper(), Arc::default(), Arc::default());
        registry().finish(queued, exited());
        assert_eq!(registry().take_finished(owner).len(), 1);
        assert!(!registry().delivered(queued));
        assert!(!poll(queued, cwd, owner).is_error);
        assert!(registry().delivered(queued));

        let running = registry().insert("true", at, reaper(), Arc::default(), Arc::default());
        assert_eq!(poll(running, cwd, owner).result.details["running"], true);
        registry().finish(running, exited());
        assert_eq!(registry().take_finished(owner).len(), 1);
        assert!(!registry().delivered(running));
        Ok(())
    }

    /// Dies with the kill row or the colour strip dropped from the view: the row is the only
    /// place the model learns a job's group may still run, and the colour reached it raw.
    #[test]
    fn a_failed_group_kill_is_named_in_the_job_report() -> Fallible {
        let id = registry().insert(
            "sleep 300",
            (Path::new("."), None),
            Reaper::Handle,
            Arc::default(),
            Arc::default(),
        );
        registry().finish(
            id,
            CommandCapture {
                stdout: "\x1b[31mpartial\x1b[0m".to_owned(),
                stderr: String::new(),
                exit_code: None,
                cancelled: true,
                truncated: false,
                cut: None,
                spill: None,
                kill_error: Some("/bin/sh: No such file or directory".to_owned()),
                rows: Vec::new(),
                stdout_cut: false,
            },
        );
        let report = registry().release(id)?;
        assert!(
            report
                .output
                .ends_with("[group kill failed: /bin/sh: No such file or directory]"),
            "{}",
            report.output
        );
        let row = "[group kill failed: /bin/sh: No such file or directory]";
        assert_eq!(report.view(), format!("partial\n{row}"));
        Ok(())
    }

    #[test]
    fn the_sweeps_timeout_python_chain_dies_at_the_bash_timeout() -> Fallible {
        // telecom-entity-resolution ran `cd /app && timeout 580 <venv>/bin/python solve.py && ls`;
        // GNU timeout re-groups itself and python, so a group kill leaves both holding the pipes.
        let has_timeout = command("sh")
            .args(["-c", "command -v timeout"])
            .stdout(std::process::Stdio::null())
            .status()?
            .success();
        if !has_timeout && !cfg!(target_os = "linux") {
            eprintln!("skipped: no timeout(1) on PATH (coreutils); on Linux this runs or fails");
            return Ok(());
        }
        let dir = Scratch::new("yi-jobs")?;
        let run = run_or_background(
            "cd /tmp && timeout 900 python3 -c 'import time; print(\"ready\", flush=True); time.sleep(30)' && ls -la",
            &crate::tool::ToolContext::new(dir.to_path_buf()),
            None,
            Duration::from_secs(3),
            None,
            None,
        )?;
        let capture = match run {
            Run::TimedOut(capture) => capture,
            Run::Finished(capture) => return Err(format!("finished: {capture:?}").into()),
            Run::Backgrounded(id) => return Err(format!("backgrounded as {id}").into()),
        };
        assert!(
            !capture.stderr.contains("outlived the kill"),
            "{}",
            capture.stderr
        );
        assert!(capture.stdout.contains("ready"), "{}", capture.stderr);
        Ok(())
    }

    /// Dies with a job that cannot say how long it ran or when it is killed: a wait on it, and its
    /// result arriving later, could measure only the call that waited.
    #[test]
    fn a_job_says_how_long_it_ran_its_limit_and_when_it_became_a_job() -> Fallible {
        use crate::Tool;
        let dir = Scratch::new("yi-jobs")?;
        let mut context = crate::tool::ToolContext::new(dir.to_path_buf());
        context.job_owner = Some(JobOwner::mint());
        let (after, limit) = (Duration::from_millis(150), Duration::from_secs(30));
        let run = run_or_background(
            "sleep 2; echo done",
            &context,
            Some(after),
            limit,
            None,
            None,
        )?;
        let Run::Backgrounded(id) = run else {
            return Err("the command did not become a job".into());
        };
        let poll = |wait: Option<u64>| {
            let mut input = serde_json::Map::from_iter([("job".to_owned(), id.0.into())]);
            input.extend(wait.map(|wait| ("wait".to_owned(), wait.into())));
            crate::BashTool::default()
                .execute(input, &context)
                .result
                .details
        };
        let ms = |details: &serde_json::Value, key: &str| details[key].as_u64();
        let running = poll(None);
        assert_eq!(running["timeoutSecs"], 30, "{running}");
        let became = ms(&running, "afterMs").ok_or("no afterMs")?;
        assert!((150..2_000).contains(&became), "{running}");
        assert!(ms(&running, "ranMs") >= Some(became), "{running}");
        let done = poll(Some(5));
        // Long enough that a clock still running after the job settled would show.
        std::thread::sleep(Duration::from_millis(400));
        let again = poll(None);
        let ran = ms(&done, "ranMs").ok_or("no ranMs")?;
        assert!((2_000..20_000).contains(&ran), "{done}");
        assert_eq!(
            (done["afterMs"].clone(), done["timeoutSecs"].clone()),
            (became.into(), 30.into())
        );
        assert_eq!(
            ms(&again, "ranMs"),
            Some(ran),
            "a settled job's run time stands still"
        );
        let report = registry().report(id).ok_or("no report")?;
        let said = format!(
            " ran=\"{}s\" limit=\"30s\" after=\"{}s\"",
            ran / 1000,
            became / 1000
        );
        assert_eq!(report.attrs(), said);
        Ok(())
    }

    #[test]
    fn the_live_buffer_trims_and_says_it_trimmed() -> Fallible {
        let dir = Scratch::new("yi-jobs")?;
        let id = spawn_job(
            "awk 'BEGIN{for(i=0;i<5000;i++) print \"0123456789\"}'",
            &dir,
            &never(),
            None,
            None,
        )?;
        settled(id)?;
        let chunk = registry().output_since(id, 0)?;
        let cap = u64::try_from(OUTPUT_CAP)?;
        assert!(chunk.next > cap);
        assert_eq!(chunk.dropped, chunk.next.saturating_sub(cap));
        assert_eq!(u64::try_from(chunk.text.len())?, cap);
        registry().release(id)?;
        Ok(())
    }

    /// Dies with a sweep that ends on its last unmatched pid's grep: that exit is no failure.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_completed_container_sweep_reports_completed() {
        let fake = r#"docker() { [ "$1" = exec ] || exit 9; shift 2; "$@"; }"#;
        let (_, sweep) = in_container("c", Path::new("/w"), "true");
        assert!(matches!(
            run_sweep_within(&format!("{fake}; {sweep}"), None),
            SweepOutcome::Completed
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_container_sweep_with_a_gone_process_reports_completed() {
        let fake = r#"docker() { [ "$1" = exec ] || exit 9; shift 2; sh -c "grep() { return 0; }; kill() { return 1; }; test() { command test \"\$1\" = ! && return 0; command test \"\$@\"; }; $3"; }"#;
        let (_, sweep) = in_container("c", Path::new("/w"), "true");
        assert!(matches!(
            run_sweep_within(&format!("{fake}; {sweep}"), None),
            SweepOutcome::Completed
        ));
    }

    /// Dies with a registered microVM box still run through docker: its commands must go to that
    /// box's `serve` with the key in the environment, and a docker name must not.
    #[test]
    fn a_registered_box_runs_through_its_serve_and_a_docker_name_through_docker() {
        register_placed_box(
            "yi-box-routing",
            PlacedBox {
                program: "/opt/boxlite".to_owned(),
                port: 4242,
                key: "k-secret".to_owned(),
            },
        );
        let (run, sweep) = in_container("yi-box-routing", Path::new("/w d"), "echo hi");
        assert!(
            run.starts_with("BOXLITE_API_KEY='k-secret' '/opt/boxlite' --url http://127.0.0.1:4242 exec -e yi_call="),
            "{run}"
        );
        assert!(
            run.contains("-w '/w d' 'yi-box-routing' -- sh -c 'echo hi'"),
            "{run}"
        );
        assert!(
            sweep.contains("--url http://127.0.0.1:4242 exec 'yi-box-routing' -- sh -c"),
            "{sweep}"
        );
        assert!(!run.contains("docker") && !sweep.contains("docker"));
        unregister_placed_box("yi-box-routing");
        let (run, _) = in_container("yi-box-routing", Path::new("/w"), "true");
        assert!(run.starts_with("docker exec"), "{run}");
    }

    /// Dies with a sweep whose kill fails: the exit of the last grep must not hide that kill.
    #[test]
    fn a_container_sweep_whose_kill_fails_reports_failed() {
        let fake = r#"docker() { [ "$1" = exec ] || exit 9; shift 2; sh -c "grep() { return 0; }; kill() { return 1; }; $3"; }"#;
        let (_, sweep) = in_container("c", Path::new("/w"), "true");
        assert!(matches!(
            run_sweep_within(&format!("{fake}; {sweep}"), None),
            SweepOutcome::Failed(reason) if reason == "failed with exit code 1"
        ));
    }

    fn capture(exit_code: Option<i32>, cancelled: bool) -> crate::process::CommandCapture {
        crate::process::CommandCapture {
            stdout: String::new(),
            stderr: String::new(),
            exit_code,
            cancelled,
            truncated: false,
            kill_error: None,
            spill: None,
            cut: None,
            rows: Vec::new(),
            stdout_cut: false,
        }
    }

    /// Dies with the deadline race: the watchdog flags the bound as the sweep exits 0, and a
    /// finished sweep reads as one that hung.
    #[test]
    fn a_sweep_that_exits_zero_at_the_bound_completed() {
        assert!(matches!(
            placed::sweep_outcome(Ok(capture(Some(0), true))),
            SweepOutcome::Completed
        ));
        assert!(matches!(
            placed::sweep_outcome(Ok(capture(None, true))),
            SweepOutcome::TimedOut
        ));
        assert!(matches!(
            placed::sweep_outcome(Ok(capture(Some(3), false))),
            SweepOutcome::Failed(reason) if reason == "failed with exit code 3"
        ));
    }

    /// Dies with the quoting cut: a command carrying its own quotes or a spaced working
    /// directory reaches the container's `sh -c` split, and runs something else.
    #[test]
    fn a_container_command_arrives_whole() -> Fallible {
        let fake = r#"docker() { [ "$1|$2|$4|$5|$6|$7|$8" = "exec|-e|-w|/w d|c|sh|-c" ] || exit 9; shift 6; "$@"; }"#;
        for command in [
            "echo 'a b'",
            r#"printf '%s\n' "it's" 'x"y'"#,
            "echo $((1+2)) | wc -c",
        ] {
            let (placed, _) = in_container("c", Path::new("/w d"), command);
            let run = |text: &str| crate::command("sh").args(["-c", text]).output();
            let (inside, direct) = (run(&format!("{fake}; {placed}"))?, run(command)?);
            assert!(
                inside.status.success(),
                "{placed}: {}",
                String::from_utf8_lossy(&inside.stderr)
            );
            assert_eq!(inside.stdout, direct.stdout, "{placed}");
        }
        Ok(())
    }
}
