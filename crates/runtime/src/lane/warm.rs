//! Checks on warm directories: a per-repository pool of the node card's `slots` trees whose cargo output
//! outlives a check, scrubbed to cargo's bookkeeping so no borrower reads another's files.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use super::hostgit::{git, identity, sha_of};
use super::{ClaimBase, Lane, LaneError, Pool, Sha, SlotIndex};

/// How long a check may wait for a directory when the session names no deadline.
pub const CHECK_QUEUE: Duration = Duration::from_secs(3_600);
const TICKETS_MAX: usize = 256;
const BACKOFF_START: Duration = Duration::from_millis(50);
const BACKOFF_MAX: Duration = Duration::from_secs(2);
/// What survives under `target/<profile>`: a binary at `target/debug/app` would run the last
/// borrower's with no build at all.
const KEPT_UNDER_PROFILE: [&str; 4] = ["deps", "build", ".fingerprint", "incremental"];

/// A check's answer. `Abstain` is no verdict on the work: past a bound, or refused by the sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum Verdict {
    Green,
    Red { exit: Option<i32> },
    Abstain { why: String },
}

#[derive(Debug, Clone)]
pub struct WarmRun {
    pub verdict: Verdict,
    /// What the check printed, its paths the model's. `None` when it never ran.
    pub capture: Option<yi_tools::CommandCapture>,
    pub waited: Duration,
    pub ran: Duration,
}

impl WarmRun {
    #[must_use]
    pub fn output(&self) -> String {
        self.capture.as_ref().map_or_else(String::new, |capture| {
            format!("{}{}", capture.stdout, capture.stderr)
        })
    }
}

impl Pool {
    /// Its own pool, since the verification lanes are capped for plan acceptances, not directories.
    pub fn warm(&self) -> Result<Self, LaneError> {
        let card = crate::node::card(&self.home).map_err(LaneError::Forge)?;
        Ok(Self {
            repo: self.repo.clone(),
            dir: self.dir.join("warm"),
            home: self.home.clone(),
            slots: card.slots.get(),
        })
    }
}

impl Lane {
    pub(super) fn let_go(&mut self) {
        self.released = true;
        crate::lsp_service::leave(&self.path);
    }

    /// Unlike a discard, cargo's output stays for the next borrower's build. Incident: a check that
    /// wrote `Cargo.lock` left the slot dirty, the pool read it as an orphan, and the next check waited.
    pub fn release_warm(mut self) -> Result<(), LaneError> {
        self.released = true;
        let _pool = self.pool.lock()?;
        self.pool.empty_warm(self.slot, Some(self.branch.as_str()))
    }
}

impl Pool {
    fn empty_warm(&self, slot: SlotIndex, branch: Option<&str>) -> Result<(), LaneError> {
        let path = self.slot_path(slot);
        let cleaned = git(&path, &["reset", "-q", "--hard"]).and_then(|_| scrub(&path));
        if let Err(error) = cleaned {
            self.remove_warm_tree(slot, branch)?;
            return Err(error);
        }
        self.detach(slot, None, super::reap::Handback::Deleted)?;
        if let Some(branch) = branch {
            let _kept_only_by_its_own_name = self.drop_branch("-D", branch, None);
        }
        self.clear_session(slot)
    }

    /// Frees every slot whose holder is gone, ending first what its check left running.
    /// Invariant: a dirty warm tree is nobody's work, so a free lock is all a free slot needs.
    fn free_dead(&self) -> Result<(), LaneError> {
        let _pool = self.lock()?;
        for slot in (0..self.slots).map(SlotIndex) {
            let (_guard, None) = self.probe(slot)? else {
                continue;
            };
            let session = self.read_state(slot)?.session;
            if let Some(holder) = session.as_deref().and_then(holder_of) {
                crate::runs::reap_host(&self.home, holder);
            }
            if !self.slot_path(slot).is_dir() || self.repo_gone(slot) {
                continue;
            }
            if session.is_some() || self.dirty(slot) {
                let branch = self.branch_of(slot);
                let _removed_when_it_cannot_be_cleaned = self.empty_warm(slot, branch.as_deref());
            }
        }
        Ok(())
    }

    /// Incident: a reset or a scrub that failed left the slot dirty with its session recorded, so
    /// every later check waited on it. A warm tree holds no work; gone, the next claim makes a new one.
    fn remove_warm_tree(&self, slot: SlotIndex, branch: Option<&str>) -> Result<(), LaneError> {
        let (repo, path) = (&self.repo, self.slot_path(slot));
        let text = path.to_string_lossy().into_owned();
        let _gone_already_is_fine = git(repo, &["worktree", "unlock", &text]);
        self.stop_warmer(slot)?;
        std::fs::remove_dir_all(&path).map_err(super::io_error(&path))?;
        let _the_next_add_prunes_too = git(repo, &["worktree", "prune", "--expire=now"]);
        if let Some(branch) = branch {
            let _kept_only_by_its_own_name = self.drop_branch("-D", branch, None);
        }
        self.write_state(slot, &yi_types::lane::SlotState::default())
    }
}

std::thread_local! {
    static UNSTORED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Runs `work` with every snapshot taken on this thread leaving out `names`, repository paths
/// that mean the same in every copy, so a launch wall's untracked reads never reach git's store.
pub fn leaving_out<T>(names: Vec<String>, work: impl FnOnce() -> T) -> T {
    let held = UNSTORED.with(|cell| cell.replace(names));
    let done = work();
    UNSTORED.with(|cell| cell.replace(held));
    done
}

/// Incident: `add` then `rm --cached` still wrote the walled file's blob to the store. Only the
/// tracked and unignored files under the left-out names are named; `add -A` skips the ignored.
fn unstored_files(
    run: &dyn Fn(&[&str]) -> Result<String, LaneError>,
) -> Result<Vec<String>, LaneError> {
    let names: Vec<String> = UNSTORED.with(|cell| cell.borrow().clone());
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec![
        "ls-files",
        "-z",
        "--full-name",
        "--cached",
        "--others",
        "--exclude-standard",
        "--",
    ];
    let specs: Vec<String> = names
        .iter()
        .map(|name| format!(":(top,literal){name}"))
        .collect();
    args.extend(specs.iter().map(String::as_str));
    let files = run(&args)?;
    let files = files.split('\0').filter(|file| !file.is_empty());
    Ok(files
        .map(|file| format!(":(exclude,top,literal){file}"))
        .collect())
}

/// `tree`'s files as a commit nobody's branch holds: the index is a copy, so the child's staging is
/// untouched, and ignored files stay out as they do from a person's own `git add`.
pub fn snapshot(tree: &Path, deadline: Option<Instant>) -> Result<Sha, LaneError> {
    let index = git(
        tree,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    )?;
    let (index, copy) = (PathBuf::from(index.trim()), temp_index(tree));
    let copied = yi_tools::copy_index(&index, &copy);
    let at = copy.to_string_lossy().into_owned();
    let run = |args: &[&str]| {
        let capture = super::hostgit::git_capture(
            tree,
            args,
            &[("GIT_INDEX_FILE", at.as_str())],
            deadline,
            super::PLUMBING_CAP,
        )?;
        super::hostgit::whole(capture, args, super::PLUMBING_CAP)
    };
    let result = copied
        .map_err(|error| LaneError::Forge(error.to_string()))
        .and_then(|_| {
            let mut add = vec!["add", "-A"];
            let left_out = unstored_files(&run)?;
            if !left_out.is_empty() {
                add.extend(["--", ":/"]);
                add.extend(left_out.iter().map(String::as_str));
            }
            run(&add)?;
            let written = run(&["write-tree"])?;
            let commit = ["commit-tree", written.trim(), "-p", "HEAD", "-m", "check"];
            run(&[&identity(tree)[..], &commit[..]].concat())
        });
    let _gone_already_is_fine = std::fs::remove_file(&copy);
    sha_of(result?.trim())
}

fn temp_index(tree: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = format!("yi-check-index-{}-{n}", std::process::id());
    // nosemgrep: yi-rust-temp-dir the pid and a process counter make every index name unique.
    std::env::temp_dir().join(tree.file_name().map_or_else(
        || name.clone(),
        |dir| format!("{name}-{}", dir.to_string_lossy()),
    ))
}

/// Every check, since a contained process wrote this tree last. What it keeps is only what cargo
/// rebuilds from if it doubts: `.venv` and `node_modules` go, since no tool here re-verifies them.
pub fn scrub(tree: &Path) -> Result<(), LaneError> {
    git(tree, &["clean", "-qffdx", "-e", "target"])?;
    let profiles = std::fs::read_dir(tree.join("target"))
        .into_iter()
        .flatten()
        .flatten();
    for profile in profiles.filter(|entry| entry.path().is_dir()) {
        for entry in std::fs::read_dir(profile.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            if KEPT_UNDER_PROFILE
                .iter()
                .any(|kept| entry.file_name() == *kept)
            {
                continue;
            }
            let path = entry.path();
            let removed = match entry.file_type() {
                Ok(kind) if kind.is_dir() => std::fs::remove_dir_all(&path),
                _ => std::fs::remove_file(&path),
            };
            removed.map_err(super::io_error(&path))?;
        }
    }
    Ok(())
}

fn fresh_session() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "warm-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// The other Yi that a [`fresh_session`] names.
fn holder_of(session: &str) -> Option<u32> {
    let (pid, _) = session.strip_prefix("warm-")?.split_once('-')?;
    pid.parse().ok().filter(|pid| *pid != std::process::id())
}

/// Flocks across processes have nothing to block on, so a full pool polls. Order is not FIFO, and
/// the wait is reported.
fn claim(
    warm: &Pool,
    commit: &Sha,
    queue_until: Instant,
) -> Result<Lane, Result<Duration, LaneError>> {
    let mut pause = BACKOFF_START;
    let base = || ClaimBase::Commit(commit.as_str().to_owned());
    loop {
        warm.free_dead().map_err(Err)?;
        match warm.claim(&fresh_session(), base()) {
            Ok(lane) => return Ok(lane),
            Err(LaneError::PoolFull { .. }) if Instant::now() < queue_until => {
                std::thread::sleep(pause);
                pause = pause.saturating_mul(2).min(BACKOFF_MAX);
            }
            Err(LaneError::PoolFull { .. }) => return Err(Ok(pause)),
            Err(error) => return Err(Err(error)),
        }
    }
}

/// `command` on `commit` in a warm directory, contained through `checker`. `shown_as` replaces the
/// directory's path in the output, since the model has no use for a path it never worked in.
pub fn check_commit(
    warm: &Pool,
    commit: &Sha,
    shown_as: &Path,
    command: &str,
    queue_until: Instant,
    budget: Duration,
    checker: &crate::goal::Checker,
) -> WarmRun {
    let _span = yi_types::trace::span("tree.check");
    let begun = Instant::now();
    let stopped = |why: String, begun: Instant| WarmRun {
        verdict: Verdict::Abstain { why },
        capture: None,
        waited: begun.elapsed(),
        ran: Duration::ZERO,
    };
    let lane = match claim(warm, commit, queue_until) {
        Ok(lane) => lane,
        Err(Ok(_)) => {
            return stopped(
                format!(
                    "no warm directory came free in {} s; {n} of {n} held (the node card's slots {n})",
                    begun.elapsed().as_secs(),
                    n = warm.slots
                ),
                begun,
            );
        }
        Err(Err(error)) => return stopped(format!("no warm directory: {error}"), begun),
    };
    let waited = begun.elapsed();
    let path = lane.path().to_path_buf();
    let prepared = scrub(&path).and_then(|()| {
        if !path.join("target").exists() {
            let _a_cold_build_is_slower_and_never_wrong =
                super::carry::carry_cargo(&warm.repo, &path, "warm");
        }
        // The snapshot holds what the holder's model wrote, so its scope holds the shared caches.
        let scope = checker.scope_globs();
        super::toolchain::sync_tree(
            (&path, &warm.home, &scope),
            &super::toolchain::detect(&path),
        )
    });
    if let Err(error) = prepared {
        let _released_or_reclaimed_by_the_next_claim = lane.release_warm();
        return stopped(
            format!("the warm directory could not be prepared: {error}"),
            begun,
        );
    }
    let ran = Instant::now();
    let until = ran.checked_add(budget).unwrap_or(ran);
    let capture = crate::goal::ShellCheck::new(command, &path, checker)
        .env(crate::goal::Env::Allowlist(&[]))
        .until(until)
        .run();
    let ran = ran.elapsed();
    let run = |verdict, capture| WarmRun {
        verdict,
        capture,
        waited,
        ran,
    };
    let shown = path.to_string_lossy().into_owned();
    let result = match capture {
        Err(error) => run(Verdict::Abstain { why: error }, None),
        Ok(mut capture) => {
            let named = shown_as.to_string_lossy();
            capture.stdout = capture.stdout.replace(&shown, &named);
            capture.stderr = capture.stderr.replace(&shown, &named);
            let verdict = if capture.cancelled {
                let why = format!("the check ran past its {} s budget", budget.as_secs());
                Verdict::Abstain { why }
            } else if capture.exit_code == Some(0) {
                Verdict::Green
            } else if let Some(why) = checker.refusal(&path, command, &capture) {
                Verdict::Abstain { why }
            } else {
                Verdict::Red {
                    exit: capture.exit_code,
                }
            };
            run(verdict, Some(capture))
        }
    };
    let _released_or_reclaimed_by_the_next_claim = lane.release_warm();
    result
}

/// One run per tree and command, which outlives the cell that started it and is read once.
#[derive(Default)]
struct Ticket {
    done: Mutex<Option<WarmRun>>,
    settled: Condvar,
}

/// What asking about a check answered.
#[derive(Debug, Clone)]
pub enum Asked {
    Finished(WarmRun),
    /// The notice names how to read it: a cell's 600 s abort does not end the run.
    Waiting {
        row: String,
    },
}

type Tickets = HashMap<(String, String), (Arc<Ticket>, Instant)>;

fn tickets() -> &'static Mutex<Tickets> {
    static TICKETS: OnceLock<Mutex<Tickets>> = OnceLock::new();
    TICKETS.get_or_init(Mutex::default)
}

/// The run for `(tree, command)`: started once, waited on up to `wait`, handed back once.
/// `start` runs on its own thread; a refused thread or a full table is an `Abstain`.
pub fn ticket(
    tree: &str,
    command: &str,
    wait: Duration,
    start: impl FnOnce() -> WarmRun + Send + 'static,
) -> Asked {
    let key = (tree.to_owned(), command.to_owned());
    let abstain = |why: String| WarmRun {
        verdict: Verdict::Abstain { why },
        capture: None,
        waited: Duration::ZERO,
        ran: Duration::ZERO,
    };
    let (held, begun) = {
        let mut table = tickets().lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((held, begun)) = table.get(&key) {
            (Arc::clone(held), *begun)
        } else {
            if table.len() >= TICKETS_MAX {
                return Asked::Finished(abstain(format!(
                    "[… {} checks unread (check.tickets {TICKETS_MAX}); read a finished one with its own call, or discard its tree]",
                    table.len()
                )));
            }
            let held = Arc::new(Ticket::default());
            let (filled, begun) = (Arc::clone(&held), Instant::now());
            let spawned = std::thread::Builder::new()
                .name("yi-tree-check".to_owned())
                .spawn(move || {
                    let run = start();
                    *filled.done.lock().unwrap_or_else(PoisonError::into_inner) = Some(run);
                    filled.settled.notify_all();
                });
            if let Err(error) = spawned {
                return Asked::Finished(abstain(format!("no thread for the check: {error}")));
            }
            table.insert(key.clone(), (Arc::clone(&held), begun));
            (held, begun)
        }
    };
    let done = held.done.lock().unwrap_or_else(PoisonError::into_inner);
    let (mut done, _timed_out) = held
        .settled
        .wait_timeout_while(done, wait, |run| run.is_none())
        .unwrap_or_else(PoisonError::into_inner);
    match done.take() {
        Some(run) => {
            drop(done);
            tickets()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&key);
            Asked::Finished(run)
        }
        None => Asked::Waiting {
            row: format!(
                "[check still running after {} s, in a warm directory or waiting for one (the node card's slots); the same call again reads this run]",
                begun.elapsed().as_secs()
            ),
        },
    }
}

/// A tree gone takes its unread runs with it.
pub fn forget_tickets(tree: &str) {
    let mut table = tickets().lock().unwrap_or_else(PoisonError::into_inner);
    table.retain(|(owner, _), _| owner != tree);
}
