//! The commit and the push themselves: git's own, run from a private index with the person's hooks
//! and key, stoppable, and never on a timer.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use yi_tools::{CancelFlag, LiveOutput, OUTPUT_CAP};
use yi_types::commit::{CommitParams, CommitPiece, CommitResult, CommitRun, Doing, FileState};

use super::{
    Found, Look, Repo, SCRATCH, Scratch, asked, both, forget, git, hold, list, lossy, names, os,
    stamp, write,
};

/// Tenths of a second a commit past its hooks waits for another git to let go of the index.
const LOCK_TRIES: u32 = 50;

/// One commit or push on its way, for as long as a [`Guard`] holds it.
pub struct Run {
    doing: Doing,
    stop: AtomicBool,
    pub(super) live: Arc<LiveOutput>,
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
pub(super) fn so_far(live: &LiveOutput) -> String {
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

/// Stops every commit and push of this process and waits until each has put its folder in order.
/// Incident: a worker that just left gave its hooks two seconds and died with the lock held.
pub fn wind_down() {
    loop {
        for run in runs().values() {
            run.stop.store(true, Ordering::SeqCst);
        }
        if runs().is_empty() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Stops what runs in `root`'s repository, a message being drafted for it too; false when nothing
/// does.
pub fn stop(root: &Path) -> bool {
    let drafting = super::message::stop(root);
    let run = Repo::of(root).ok().and_then(|repo| running_in(&repo.top));
    if let Some(run) = &run {
        run.stop.store(true, Ordering::SeqCst);
    }
    run.is_some() || drafting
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

pub(super) fn refused(why: impl Into<String>) -> CommitResult {
    CommitResult {
        refused: Some(why.into()),
        ..CommitResult::default()
    }
}

/// How a git the person asked for ended.
pub(super) struct Ran {
    pub code: Option<i32>,
    pub stopped: bool,
    /// Set when something wrote the config or hooks the host's own git reads while this one ran.
    pub changed: Option<String>,
}

/// Runs git as the person would, its output told as it comes and Stop heard.
pub(super) fn told(
    top: &Path,
    run: &Arc<Run>,
    envs: &[(&str, &OsStr)],
    args: &[&str],
) -> Result<Ran, String> {
    let mut command = yi_tools::person_git(top).map_err(|error| error.to_string())?;
    command
        .current_dir(top)
        .args(args)
        .envs(envs.iter().copied());
    let stop = Arc::clone(run);
    let cancelled: CancelFlag = Arc::new(move || stop.stop.load(Ordering::SeqCst));
    let ran = yi_tools::run_told(command, &cancelled, &run.live);
    // Neither a commit nor a push writes these itself, so whatever did was another process.
    let changed = match yi_tools::restore_sealed() {
        Ok(changed) if changed.is_empty() => None,
        Ok(changed) => Some(format!(
            "While this ran, a hook or another program changed {}. What was there before was put back.",
            changed.join(", ")
        )),
        Err(why) => Some(why.to_string()),
    };
    let (code, stopped) = ran?;
    Ok(Ran {
        code,
        stopped,
        changed,
    })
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

/// The lines a `-U0` patch takes from the old file, or adds to the new, by their numbers there.
fn lines(patch: &str, side: char) -> Vec<(u64, u64)> {
    let range = |line: &str| {
        let line = line.strip_prefix("@@ ")?;
        let numbers = line.split(' ').find_map(|word| word.strip_prefix(side))?;
        let (from, count) = numbers.split_once(',').unwrap_or((numbers, "1"));
        let from: u64 = from.parse().ok()?;
        Some((from, from.saturating_add(count.parse().ok()?)))
    };
    patch.lines().filter_map(range).collect()
}

/// Refuses a file whose staged text the disk no longer has: once it is committed its staged side
/// follows the commit, and that text would be nowhere.
fn staged_only(look: &Look, picked: &[&Found]) -> Result<(), String> {
    let top = &look.repo.top;
    let diff = ["diff", "--no-ext-diff", "--no-textconv", "--no-renames"];
    let ask = |more: &[&OsStr]| {
        let args: Vec<&OsStr> = diff
            .iter()
            .map(OsStr::new)
            .chain(more.iter().copied())
            .collect();
        git(top, None, &args, None)
    };
    let (cached, only) = (
        OsStr::new("--cached"),
        ["--name-only", "-z"].map(OsStr::new),
    );
    let staged = ask(&[&[cached], &only[..]].concat())?;
    let edited = ask(&only)?;
    let edited: std::collections::BTreeSet<&[u8]> = names(&edited).collect();
    let twice: Vec<&[u8]> = names(&staged)
        .filter(|name| edited.contains(name))
        .collect();
    let mine = |name: &&&[u8]| {
        let is = |found: &&Found| found.raw.to == **name || found.raw.from == **name;
        picked.iter().any(is)
    };
    for name in twice.iter().filter(mine) {
        let of = ["-U0", "--"].map(OsStr::new);
        let staged = lossy(&ask(&[&[cached], &of[..], &[os(name)]].concat())?);
        let edited = lossy(&ask(&[&of[..], &[os(name)]].concat())?);
        let binary = |patch: &str| patch.lines().any(|line| line.starts_with("Binary files "));
        let (added, taken) = (lines(&staged, '+'), lines(&edited, '-'));
        let lost = |added: &(u64, u64)| {
            let meets = |taken: &(u64, u64)| added.0 < taken.1 && taken.0 < added.1;
            taken.iter().any(meets)
        };
        if (binary(&staged) && binary(&edited)) || added.iter().any(lost) {
            let name = lossy(name);
            let quoted = yi_tools::quoted(&name);
            return Err(format!(
                "{name} has staged text that the file on disk no longer has, and this commit would drop it. Commit it with git first, or let it go with `git reset -- {quoted}`. Nothing was committed."
            ));
        }
    }
    Ok(())
}

/// Refuses a new file whose place in the tree a file that is not ticked still holds.
fn takes_a_place(look: &Look, picked: &[&Found]) -> Result<(), String> {
    let is_in = |one: &str, other: &str| {
        (one.strip_prefix(other)).is_some_and(|rest| rest.starts_with('/'))
    };
    let gone = |found: &&Found| found.file.state == FileState::Deleted;
    let ticked = |found: &Found| picked.iter().any(|one| one.file.path == found.file.path);
    for left in look
        .found
        .iter()
        .filter(gone)
        .filter(|found| !ticked(found))
    {
        let was = &left.file.path;
        let clash = |found: &&&Found| {
            let is = &found.file.path;
            !gone(found) && (is_in(is, was) || is_in(was, is))
        };
        if let Some(found) = picked.iter().find(clash) {
            let is = &found.file.path;
            return Err(format!(
                "{is} takes the place of {was}: tick {was} too. Nothing was committed."
            ));
        }
    }
    Ok(())
}

/// Puts `pieces`, and nothing else, into `look`'s index of the last commit.
fn fill(look: &Look, pieces: &[CommitPiece]) -> Result<(), String> {
    let picked = look.pick(pieces).map_err(|moved| moved_words(&moved))?;
    let files: Vec<&Found> = picked.iter().map(|(found, _)| *found).collect();
    takes_a_place(look, &files)?;
    staged_only(look, &files)?;
    let (top, base) = (&look.repo.top, Some(look.base.as_path()));
    // What goes, goes first: a file that became a folder stands in the way of what is now in it.
    let (gone, stays): (Vec<_>, Vec<_>) =
        (picked.into_iter()).partition(|(found, _)| found.file.state == FileState::Deleted);
    if !gone.is_empty() {
        let names = gone.iter().map(|(found, _)| found.raw.to.as_slice());
        forget(top, &look.base, &look.scratch, names)
            .map_err(|why| format!("git could not take the files: {why}"))?;
    }
    let patch: Vec<u8> = (stays.iter())
        .filter_map(|(_, patch)| patch.as_deref())
        .flatten()
        .copied()
        .collect();
    if !patch.is_empty() {
        let at = look.scratch.at("patch");
        write(&at, &patch)?;
        let apply = ["apply", "--cached", "--whitespace=nowarn", "-"];
        git(top, base, &apply, Some(&at))
            .map_err(|why| format!("git could not take the pieces: {why}"))?;
    }
    let whole: Vec<&Found> = (stays.iter())
        .filter(|(_, patch)| patch.is_none())
        .map(|(found, _)| *found)
        .collect();
    if !whole.is_empty() {
        let at = look.scratch.at("whole");
        let names = |found: &&Found| [found.raw.from.clone(), found.raw.to.clone()];
        let names: Vec<Vec<u8>> = whole.iter().flat_map(names).collect();
        write(&at, &list(names.iter().map(Vec::as_slice)))?;
        let add = ["update-index", "--add", "--remove", "-z", "--stdin"];
        git(top, base, &add, Some(&at))
            .map_err(|why| format!("git could not take the files: {why}"))?;
    }
    // Read again after git did: one that moved in between is not what was ticked.
    let whole = whole
        .into_iter()
        .chain(gone.iter().map(|(found, _)| *found));
    let moved: Vec<String> = whole
        .filter(|found| found.hunks.is_empty())
        .filter(|found| stamp(&top.join(os(&found.raw.to))) != found.file.id)
        .map(|found| found.file.path.clone())
        .collect();
    match moved.is_empty() {
        true => Ok(()),
        false => Err(moved_words(&moved)),
    }
}

/// What git runs between the hooks and the commit: it says which process git is, locks the
/// folder's index, and stops on a branch that moved, where a commit made meanwhile would be undone.
fn gate(repo: &Repo, scratch: &Scratch, head: Option<&str>) -> String {
    let quoted = |path: &Path| yi_tools::quoted(&path.to_string_lossy());
    let (ours, lock) = (quoted(&scratch.at("lock")), quoted(&lock_of(repo)));
    let (git, head) = (quoted(&scratch.at("git")), head.unwrap_or_default());
    format!(
        "yi_gate() {{ echo $PPID > {git} || exit 1; n=0; until ln {ours} {lock} 2>/dev/null; do n=$((n+1)); [ $n -lt {LOCK_TRIES} ] || exit 1; sleep 0.1; done; [ \"$(git rev-parse -q --verify HEAD)\" = \"{head}\" ]; }}; yi_gate"
    )
}

/// Brings the staging area up to a commit whose Yi died, then clears its lock and folder.
/// Invariant: a lock is Yi's only when it is the same file as one in a folder no process holds.
pub(super) fn sweep(repo: &Repo) {
    let entries = std::fs::read_dir(&repo.gitdir)
        .into_iter()
        .flatten()
        .flatten();
    for entry in entries {
        if !entry.file_name().as_bytes().starts_with(SCRATCH.as_bytes()) {
            continue;
        }
        let at = entry.path();
        let Some(held) = hold(&at) else { continue };
        // Out of the gate's reach first, so a git that still runs cannot take the lock from here on.
        let (lock, ours) = (lock_of(repo), at.join("taken"));
        let _taken_before = std::fs::rename(at.join("lock"), &ours);
        let read = |name: &str| std::fs::read_to_string(at.join(name)).unwrap_or_default();
        if inode(&lock).is_some_and(|it| Some(it) == inode(&ours)) {
            let git = read("git").trim().parse().ok();
            let head = read("head");
            let head = Some(head.trim()).filter(|head| !head.is_empty());
            let now = repo.head();
            let caught_up = match &now {
                _ if git.is_some_and(yi_tools::process_alive) => false,
                Some(now) if Some(now.as_str()) != head => settle(repo, &at, head, now).is_ok(),
                _ => true,
            };
            if !caught_up {
                continue;
            }
            let _the_next_look_tries_again = std::fs::remove_file(&lock);
        }
        drop(Scratch { at, _held: held });
    }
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

/// How `git diff-tree` names the files a commit holds.
fn holds<'a>(old: Option<&'a str>, new: &'a str) -> Vec<&'a str> {
    let tree = ["diff-tree", "-r", "--no-renames", "--name-only", "-z"];
    let of = match old {
        Some(old) => [old, new],
        None => ["--root", new],
    };
    [&tree[..], &["--no-commit-id"], &of].concat()
}

/// Brings the folder's index up to the commit `new` for the files it holds and no other, while
/// this commit still has the lock; what else is staged stays staged.
fn settle(repo: &Repo, scratch: &Path, old: Option<&str>, new: &str) -> Result<(), String> {
    let (at, next) = (scratch.join("paths"), scratch.join("next"));
    write(&at, &git(&repo.top, None, &holds(old, new), None)?)?;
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

/// The command that does by hand what [`settle`] could not, for the committed files alone.
fn by_hand(repo: &Repo, old: Option<&str>, new: &str) -> String {
    const NAMED: usize = 10;
    let holds = holds(old, new);
    let listed = git(&repo.top, None, &holds, None).unwrap_or_default();
    let files: Vec<&str> = names(&listed)
        .filter_map(|name| std::str::from_utf8(name).ok())
        .collect();
    if files.is_empty() || files.len() > NAMED || files.len() < names(&listed).count() {
        let reset = "git reset --pathspec-from-file=- --pathspec-file-nul";
        return format!("git {} | {reset}", holds.join(" "));
    }
    let quoted: Vec<String> = files.into_iter().map(yi_tools::quoted).collect();
    format!("git reset -- {}", quoted.join(" "))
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
    look.repo.still_on(ask.branch.as_deref())?;
    fill(&look, &ask.pieces)?;
    let repo = &look.repo;
    let (held, head) = (&look.scratch, look.head.as_deref());
    // Beside the index, so the lock can be a link to it and the new index a rename.
    let (ours, message) = (held.at("lock"), held.at("message"));
    write(&ours, b"")?;
    write(&held.at("head"), head.unwrap_or_default().as_bytes())?;
    write(&message, ask.message.trim().as_bytes())?;
    std::fs::hard_link(&ours, held.at("link")).map_err(|error| {
        format!("This disk cannot hold the link a commit from here locks the folder with ({error}). Nothing was committed; commit with git in a terminal.")
    })?;
    let gate = gate(repo, held, head);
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
    let sha = made(&look, ran.as_ref().ok().and_then(|ran| ran.code));
    let lock = lock_of(repo);
    let holding = inode(&lock).is_some_and(|at| Some(at) == inode(&ours));
    let settled = match &sha {
        Some(sha) if holding => settle(repo, &held.at, head, sha),
        Some(_) => Err("another program took its lock away".to_owned()),
        None => Ok(()),
    };
    let blocked = !holding && lock.exists();
    if holding {
        let _the_next_git_says_if_it_stayed = std::fs::remove_file(&lock);
    }
    let output = so_far(&run.live);
    let ran = ran?;
    if let Some(sha) = sha {
        let behind = settled.err().map(|why| {
            let remedy = by_hand(repo, head, &sha);
            format!("The commit is made, but the staging area was not brought up to it: {why}. Run `{remedy}` in the folder before the next commit.")
        });
        return Ok(CommitResult {
            sha: Some(sha),
            output,
            note: both(behind, ran.changed),
            ..CommitResult::default()
        });
    }
    let moved = repo.head() != look.head;
    let why = if ran.stopped {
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
        note: ran.changed,
        ..refused(why)
    })
}

/// How often a watcher of [`Run::shown`] looks.
pub const TOLD_EVERY: Duration = Duration::from_millis(250);
