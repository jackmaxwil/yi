//! The commit and the push themselves: git's own, run from a private index with the person's hooks
//! and key, stoppable, and never on a timer.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use yi_tools::{CancelFlag, CommandCapture, LiveOutput, OUTPUT_CAP};
use yi_types::commit::{CommitParams, CommitPiece, CommitResult, CommitRun, Doing, PushParams};

use super::{Found, Look, Repo, Scratch, asked, branch, git, list, os, push_to, stamp, write};

/// Tenths of a second a commit past its hooks waits for another git to let go of the index.
const LOCK_TRIES: u32 = 50;

/// One commit or push on its way, for as long as a [`Guard`] holds it.
pub struct Run {
    doing: Doing,
    stop: AtomicBool,
    live: Arc<LiveOutput>,
}

impl Run {
    #[must_use]
    pub fn shown(&self) -> CommitRun {
        CommitRun {
            doing: self.doing.clone(),
            running: true,
            output: so_far(&self.live),
            ..CommitRun::default()
        }
    }
}

/// All of what was printed that is still held, behind a `[…]` row once the front is gone.
fn so_far(live: &LiveOutput) -> String {
    let held = live.since(0);
    match held.dropped {
        0 => held.text,
        gone => format!(
            "[… the first {gone} of {} bytes are not kept: OUTPUT_CAP is {OUTPUT_CAP}; run the command in a terminal for the rest]\n{}",
            held.next, held.text
        ),
    }
}

static RUNNING: Mutex<BTreeMap<PathBuf, Arc<Run>>> = Mutex::new(BTreeMap::new());

fn runs() -> MutexGuard<'static, BTreeMap<PathBuf, Arc<Run>>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Every folder this process commits or pushes in now.
#[must_use]
pub fn running() -> Vec<PathBuf> {
    runs().keys().cloned().collect()
}

pub(super) fn running_in(top: &Path) -> Option<Arc<Run>> {
    runs().get(top).cloned()
}

/// Stops what runs in `root`'s repository; false when nothing does.
pub fn stop(root: &Path) -> bool {
    let run = Repo::of(root).ok().and_then(|repo| running_in(&repo.top));
    if let Some(run) = &run {
        run.stop.store(true, Ordering::SeqCst);
    }
    run.is_some()
}

pub struct Guard {
    top: PathBuf,
    pub run: Arc<Run>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        runs().remove(&self.top);
    }
}

/// Takes `root`'s repository for one commit or push; a second is refused while the first runs.
pub fn begin(root: &Path, doing: Doing) -> Result<Guard, String> {
    let top = Repo::of(root)?.top;
    let mut runs = runs();
    if let Some(run) = runs.get(&top) {
        let what = match run.doing {
            Doing::Push => "A push",
            Doing::Commit | Doing::Other(_) => "A commit",
        };
        return Err(format!("{what} is already running in this folder."));
    }
    let run = Arc::new(Run {
        doing,
        stop: AtomicBool::new(false),
        live: Arc::default(),
    });
    runs.insert(top.clone(), Arc::clone(&run));
    Ok(Guard { top, run })
}

fn refused(why: impl Into<String>) -> CommitResult {
    CommitResult {
        refused: Some(why.into()),
        ..CommitResult::default()
    }
}

/// Runs git as the person would, its output told as it comes and Stop heard.
fn told(
    top: &Path,
    run: &Arc<Run>,
    envs: &[(&str, &OsStr)],
    args: &[&str],
) -> Result<CommandCapture, String> {
    let mut command = yi_tools::person_git(top).map_err(|error| error.to_string())?;
    command
        .current_dir(top)
        .args(args)
        .envs(envs.iter().copied());
    let stop = Arc::clone(run);
    let cancelled: CancelFlag = Arc::new(move || stop.stop.load(Ordering::SeqCst));
    let ran = yi_tools::run_captured_told(command, &cancelled, Arc::clone(&run.live));
    // A push that starts following its branch writes the config the seal holds, as may a hook.
    yi_tools::reseal();
    ran
}

fn moved_words(moved: &[String]) -> String {
    match moved {
        [one] => {
            format!("{one} changed since it was shown. Nothing was committed; look at it again.")
        }
        many => format!(
            "{} files changed since they were shown. Nothing was committed; look at them again.",
            many.len()
        ),
    }
}

/// Puts `pieces`, and nothing else, into `look`'s index of the last commit.
fn fill(look: &Look, pieces: &[CommitPiece]) -> Result<(), String> {
    let (patch, whole) = look.pick(pieces).map_err(|moved| moved_words(&moved))?;
    let (top, base) = (&look.repo.top, Some(look.base.as_path()));
    if !patch.is_empty() {
        let at = look.scratch.at("patch");
        write(&at, &patch)?;
        let apply = ["apply", "--cached", "--whitespace=nowarn", "-"];
        git(top, base, &apply, Some(&at))
            .map_err(|why| format!("git could not take the pieces: {why}"))?;
    }
    if !whole.is_empty() {
        let at = look.scratch.at("whole");
        let names = |found: &&Found| [found.raw.from.clone(), found.raw.to.clone()];
        let names: Vec<Vec<u8>> = whole.iter().flat_map(names).collect();
        write(&at, &list(names.iter().map(Vec::as_slice)))?;
        let add = ["update-index", "--add", "--remove", "-z", "--stdin"];
        git(top, base, &add, Some(&at))
            .map_err(|why| format!("git could not take the files: {why}"))?;
        // Read again after git did: one that moved in between is not what was ticked.
        let moved = |found: &&&Found| stamp(&top.join(os(&found.raw.to))) != found.file.id;
        let moved: Vec<String> = (whole.iter().filter(moved))
            .map(|found| found.file.path.clone())
            .collect();
        if !moved.is_empty() {
            return Err(moved_words(&moved));
        }
    }
    Ok(())
}

/// What git runs between the hooks and the commit: it takes the folder's own index until that has
/// caught up, and stops on a branch that moved, where a commit made meanwhile would be undone.
fn gate(repo: &Repo, ours: &Path, head: Option<&str>) -> String {
    let quoted = |path: &Path| yi_tools::quoted(&path.to_string_lossy());
    let (ours, lock) = (quoted(ours), quoted(&lock_of(repo)));
    let head = head.unwrap_or_default();
    format!(
        "yi_gate() {{ n=0; until ln {ours} {lock} 2>/dev/null; do n=$((n+1)); [ $n -lt {LOCK_TRIES} ] || exit 1; sleep 0.1; done; [ \"$(git rev-parse -q --verify HEAD)\" = \"{head}\" ]; }}; yi_gate"
    )
}

fn lock_of(repo: &Repo) -> PathBuf {
    let mut lock = repo.index.clone().into_os_string();
    lock.push(".lock");
    PathBuf::from(lock)
}

fn inode(at: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::symlink_metadata(at).ok()?;
    Some((meta.dev(), meta.ino()))
}

/// The commit made since `head`, if one was: git's exit alone does not say, since Stop can end a
/// hook that runs after it.
fn made(look: &Look, code: Option<i32>) -> Option<String> {
    let top = &look.repo.top;
    let now = look
        .repo
        .head()
        .filter(|now| Some(now) != look.head.as_ref())?;
    let ours = || {
        let parent = asked(top, &["rev-parse", "-q", "--verify", "HEAD^"]);
        let tree = asked(top, &["rev-parse", "HEAD^{tree}"]);
        let held = git(top, Some(&look.base), &["write-tree"], None).ok()?;
        let held = String::from_utf8(held).ok()?;
        (parent == look.head && tree.as_deref() == Some(held.trim())).then_some(())
    };
    (code == Some(0) || ours().is_some()).then_some(now)
}

/// Brings the folder's index up to the commit for the files it holds and no other, while this
/// commit still has the lock; what else is staged stays staged.
fn settle(repo: &Repo, scratch: &Scratch, sha: &str) -> Result<(), String> {
    let tree = [
        "diff-tree",
        "--root",
        "-r",
        "--no-renames",
        "--no-commit-id",
    ];
    let names = [&tree[..], &["--name-only", "-z", sha]].concat();
    let (at, next) = (scratch.at("paths"), scratch.at("next"));
    write(&at, &git(&repo.top, None, &names, None)?)?;
    if repo.index.exists() {
        std::fs::copy(&repo.index, &next).map_err(|error| error.to_string())?;
    }
    let reset = [
        "reset",
        "-q",
        "--pathspec-from-file=-",
        "--pathspec-file-nul",
    ];
    git(&repo.top, Some(&next), &reset, Some(&at))?;
    std::fs::rename(&next, &repo.index).map_err(|error| error.to_string())
}

/// Commits exactly `asked.pieces` with the person's hooks and signing, or says why not.
pub fn commit(root: &Path, asked: &CommitParams, run: &Arc<Run>) -> CommitResult {
    made_or_not(root, asked, run).unwrap_or_else(refused)
}

fn made_or_not(root: &Path, ask: &CommitParams, run: &Arc<Run>) -> Result<CommitResult, String> {
    if ask.message.trim().is_empty() {
        return Err("Write a message first.".to_owned());
    }
    if ask.pieces.is_empty() {
        return Err("Nothing is ticked.".to_owned());
    }
    let look = Look::at(root)?;
    if let Some(busy) = look.repo.busy() {
        return Err(busy);
    }
    fill(&look, &ask.pieces)?;
    let repo = &look.repo;
    // Beside the index, so the lock can be a link to it and the new index a rename.
    let held = Scratch::new(&repo.gitdir)?;
    let (ours, message) = (held.at("lock"), held.at("message"));
    write(&ours, b"")?;
    write(&message, ask.message.trim().as_bytes())?;
    let gate = gate(repo, &ours, look.head.as_deref());
    let envs = [
        ("GIT_INDEX_FILE", look.base.as_os_str()),
        ("GIT_EDITOR", OsStr::new(&gate)),
    ];
    let message = message.to_string_lossy();
    // A message given as a file keeps its `#` lines; the editor's place would strip them.
    let keep = match asked(&repo.top, &["config", "--get", "commit.cleanup"]) {
        Some(_) => &[][..],
        None => &["-c", "commit.cleanup=whitespace"],
    };
    let commit = [
        "commit",
        "-q",
        "--edit",
        "--no-status",
        "--no-verbose",
        "-F",
        &message,
    ];
    let ran = told(&repo.top, run, &envs, &[keep, &commit].concat());
    let sha = made(&look, ran.as_ref().ok().and_then(|ran| ran.exit_code));
    let lock = lock_of(repo);
    let holding = inode(&lock).is_some_and(|at| Some(at) == inode(&ours));
    let settled = match &sha {
        Some(sha) if holding => settle(repo, &held, sha),
        Some(_) => Err("another git holds it".to_owned()),
        None => Ok(()),
    };
    let blocked = !holding && lock.exists();
    if holding {
        let _the_next_git_says_if_it_stayed = std::fs::remove_file(&lock);
    }
    let output = so_far(&run.live);
    let ran = ran?;
    if let Some(sha) = sha {
        return Ok(CommitResult {
            sha: Some(sha),
            output,
            note: settled.err().map(|why| {
                format!("The commit is made, but the staging area was not brought up to it: {why}. Run `git reset` in the folder before the next commit.")
            }),
            ..CommitResult::default()
        });
    }
    let moved = repo.head() != look.head;
    let why = if ran.cancelled {
        "Stopped. Nothing was committed.".to_owned()
    } else if moved {
        "Another commit was made here meanwhile. Nothing was committed; look again, then commit."
            .to_owned()
    } else if blocked {
        format!(
            "Another git is using this folder. Nothing was committed. If none is running, remove {} and try again.",
            lock.display()
        )
    } else {
        "Nothing was committed: git or one of its hooks refused.".to_owned()
    };
    Ok(CommitResult {
        output,
        ..refused(why)
    })
}

/// Pushes the branch to the one of its own name, never by force. To the main branch only once
/// `asked.confirm` names it.
pub fn push(root: &Path, asked: &PushParams, run: &Arc<Run>) -> CommitResult {
    pushed_or_not(root, asked, run).unwrap_or_else(refused)
}

fn pushed_or_not(root: &Path, ask: &PushParams, run: &Arc<Run>) -> Result<CommitResult, String> {
    let repo = Repo::of(root)?;
    let on = branch(&repo).ok_or("This folder is on no branch, so there is nothing to push.")?;
    let to = push_to(&repo, &on).ok_or("This project has no remote to push to.")?;
    if to.main && ask.confirm.as_deref() != Some(&on) {
        return Ok(CommitResult {
            confirm: Some(on),
            ..CommitResult::default()
        });
    }
    let follows = asked(
        &repo.top,
        &["config", "--get", &format!("branch.{on}.merge")],
    );
    let track = if follows.is_none() { &["-u"][..] } else { &[] };
    let there = format!("refs/heads/{on}:refs/heads/{on}");
    let push = crate::lane::land::push_args(track, &to.remote, &there);
    let ran = told(&repo.top, run, &[], &push)?;
    let (output, name) = (so_far(&run.live), format!("{}/{on}", to.remote));
    if ran.exit_code == Some(0) {
        return Ok(CommitResult {
            pushed: Some(name),
            output,
            ..CommitResult::default()
        });
    }
    let why = if ran.cancelled {
        format!("Stopped. {name} may or may not have the commits; look again.")
    } else if output.contains("[rejected]") {
        format!("{name} has commits this folder lacks. Nothing was pushed; bring them in first.")
    } else {
        "Nothing was pushed: git or one of its hooks refused.".to_owned()
    };
    Ok(CommitResult {
        output,
        ..refused(why)
    })
}

/// How often a watcher of [`Run::shown`] looks.
pub const TOLD_EVERY: Duration = Duration::from_millis(250);
