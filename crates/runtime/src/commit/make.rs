//! The commit and the push themselves: git's own, run from a private index with the person's hooks
//! and key, stoppable, and never on a timer.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use yi_tools::{CancelFlag, HostRefused, LiveOutput, OUTPUT_CAP, Program};
use yi_types::commit::{CommitParams, CommitPiece, CommitResult, CommitRun, Doing, FileState};

use super::push::hidden;
use super::{
    Found, Look, OWN, Repo, SCRATCH, Scratch, asked, both, common, forget, git, hold, let_run,
    list, lossy, names, os, own_reason, own_words, stamp, steady, surely, write,
};
use crate::lane::hostgit::writes::{self, By};

/// Tenths of a second a commit past its hooks waits for another git to let go of the index.
const LOCK_TRIES: u32 = 50;

/// One commit or push on its way, for as long as a [`Guard`] holds it.
pub struct Run {
    doing: Doing,
    top: PathBuf,
    /// Where Yi keeps its own files.
    pub(super) home: PathBuf,
    stop: AtomicBool,
    pub(super) live: Arc<LiveOutput>,
    /// The addresses of the remote a push goes to, whose keys no output shows.
    pub(super) addresses: OnceLock<Vec<String>>,
    /// How many put-back settings this process had logged before this run's first git.
    before: usize,
    /// What has the folder that this waits to be let into.
    waits: Mutex<Option<By>>,
    /// Whether git itself was started for it: until then nothing can have been made or sent.
    started: AtomicBool,
}

impl Run {
    #[must_use]
    pub fn shown(&self) -> CommitRun {
        CommitRun {
            doing: self.doing.clone(),
            running: true,
            output: self.waiting().unwrap_or_else(|| self.printed()),
            ..CommitRun::default()
        }
    }

    fn waiting(&self) -> Option<String> {
        let by = *self.waits.lock().unwrap_or_else(PoisonError::into_inner);
        let said = by?.runs_in(&self.top);
        let mut said = said.chars();
        let first = said.next()?.to_lowercase();
        Some(format!("Waiting: {first}{}", said.as_str()))
    }

    /// All of what was printed that is still held, behind a `[…]` row once the front is gone.
    pub(super) fn printed(&self) -> String {
        let held = self.live.since(0);
        let addresses = self.addresses.get().into_iter().flatten();
        let text = addresses.fold(held.text, |text, address| hidden(&text, address));
        match held.dropped {
            0 => text,
            gone => format!(
                "[… the first {gone} of {} bytes are not kept: OUTPUT_CAP is {OUTPUT_CAP}; run the command in a terminal for the rest]\n{text}",
                held.next
            ),
        }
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

/// The repository `root` is in, though its settings were changed: it takes no program they name.
pub(super) fn repo_of(root: &Path) -> Result<Repo, String> {
    surely(|| Repo::of(root)).flatten()
}

/// Clears what a killed commit left in `root`'s repository. Incident: its `index.lock` stayed, and
/// every Finish failed with git's own words until somebody looked at the changes.
pub(crate) fn put_right(root: &Path) {
    if let Ok(repo) = repo_of(root) {
        sweep(&repo);
    }
}

/// Stops what runs in `root`'s repository, a message being drafted for it too; false when nothing
/// does.
pub fn stop(root: &Path) -> bool {
    let drafting = super::message::stop(root);
    let run = repo_of(root).ok().and_then(|repo| running_in(&repo.top));
    if let Some(run) = &run {
        run.stop.store(true, Ordering::SeqCst);
    }
    run.is_some() || drafting
}

pub struct Guard {
    pub run: Arc<Run>,
    /// The folder's one lock, which a merge that brings main in takes too; none until it is let in.
    folder: Option<writes::Held>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        runs().remove(&self.run.top);
    }
}

/// Takes `root`'s repository for one commit or push, once what else writes it lets go; the lock is
/// in `home`. `began` is given the run as it is listed, before that wait.
pub fn begin(
    home: &Path,
    root: &Path,
    doing: Doing,
    began: impl FnOnce(Arc<Run>),
) -> Result<Guard, String> {
    let before = yi_tools::restored_since(0).len();
    let repo = repo_of(root);
    changed_since(root, before).map_or(Ok(()), |why| Err(nothing(&doing, &why)))?;
    let top = repo?.top;
    let mut runs = runs();
    if let Some(run) = runs.get(&top) {
        let what = match run.doing {
            Doing::Push => "A push",
            Doing::Commit | Doing::Other(_) => "A commit",
        };
        return Err(format!("{what} is already running in this folder."));
    }
    let by = match doing {
        Doing::Push => By::Push,
        Doing::Commit | Doing::Other(_) => By::Commit,
    };
    let run = Arc::new(Run {
        doing: doing.clone(),
        top: top.clone(),
        home: home.to_path_buf(),
        stop: AtomicBool::new(false),
        live: Arc::default(),
        addresses: OnceLock::new(),
        before,
        waits: Mutex::new(None),
        started: AtomicBool::new(false),
    });
    runs.insert(top.clone(), Arc::clone(&run));
    // Every other folder's look asks for the list, so it is let go before the folder is asked for.
    drop(runs);
    let mut guard = Guard { run, folder: None };
    let run = Arc::clone(&guard.run);
    began(Arc::clone(&run));
    let waits = |by: Option<By>| {
        *run.waits.lock().unwrap_or_else(PoisonError::into_inner) = by;
        !run.stop.load(Ordering::SeqCst)
    };
    let folder = writes::hold_while(home, &top, by, |by| waits(Some(by)))?;
    if !waits(None) {
        return Err(format!("Stopped. Nothing was {}.", word(&doing)));
    }
    guard.folder = Some(folder.map_err(|by| nothing(&doing, &by.runs_in(&top)))?);
    Ok(guard)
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
}

pub(super) fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// How many copies the note of [`kept`] names.
const KEPT_NAMED: usize = 3;

/// Where settings of this repository that Yi put back are kept, for as long as they are: the git
/// that found them changed may have been another folder's.
pub(super) fn kept(repo: &Repo) -> Option<String> {
    let own = common(&repo.top)?;
    let copies = std::fs::read_dir(&own).ok()?.flatten();
    let mut copies: Vec<PathBuf> = copies
        .filter(|entry| lossy(entry.file_name().as_bytes()).contains(".yi-changed-"))
        .map(|entry| entry.path())
        .collect();
    copies.sort();
    let named: Vec<String> = (copies.iter().take(KEPT_NAMED))
        .map(|copy| copy.display().to_string())
        .collect();
    let more = (copies.len() > KEPT_NAMED).then(|| {
        format!(
            "[… {KEPT_NAMED} of {} copies named: KEPT_NAMED is {KEPT_NAMED}; `ls {}` lists the rest]",
            copies.len(),
            yi_tools::quoted(&own.display().to_string())
        )
    });
    let said = (!named.is_empty()).then(|| {
        format!(
            "Something changed git's settings here and Yi put back what was there before. The changed ones are kept in {}.",
            named.join(", ")
        )
    });
    both(said, more)
}

/// Runs git as the person would, its output told as it comes and Stop heard.
pub(super) fn told(
    top: &Path,
    run: &Arc<Run>,
    envs: &[(&str, &OsStr)],
    args: &[&str],
) -> Result<Ran, String> {
    let mut command = let_write(top, run.before, || yi_tools::person_git(top))?;
    run.started.store(true, Ordering::SeqCst);
    command
        .current_dir(top)
        .args(args)
        .envs(envs.iter().copied());
    let stop = Arc::clone(run);
    let cancelled: CancelFlag = Arc::new(move || stop.stop.load(Ordering::SeqCst));
    let (code, stopped) = yi_tools::run_told(command, &cancelled, &run.live)?;
    // What a hook changed is named in the result; the gits that see to the rest go on.
    let _the_result_names_it = yi_tools::restore_sealed();
    Ok(Ran { code, stopped })
}

/// [`let_run`] for the git that writes what a person pressed for: refused too when this repository's
/// own settings were put back since `before`, as whatever changed them may do so again.
pub(crate) fn let_write(
    top: &Path,
    before: usize,
    git: impl Fn() -> Result<Command, HostRefused>,
) -> Result<Command, String> {
    let command = let_run(top, git)?;
    // Another folder's git may have put them back.
    changed_since(top, before).map_or(Ok(command), Err)
}

/// The settings of `root`'s repository put back after the first `before` times, whichever folder's
/// git found them changed.
pub(crate) fn changed_since(root: &Path, before: usize) -> Option<String> {
    own_words(root, &yi_tools::restored_since(before))
}

fn word(doing: &Doing) -> &'static str {
    match doing {
        Doing::Push => "pushed",
        Doing::Commit | Doing::Other(_) => "committed",
    }
}

/// `why`, and that nothing came of what was pressed.
fn nothing(doing: &Doing, why: &str) -> String {
    format!("{why} Nothing was {}; try again.", word(doing))
}

/// `result`, and what of the git settings of `root`'s repository was put back since the press: a
/// refusal when git was not started yet. Incident: a person's own was put back, and nothing said so.
pub(super) fn with_put_back(root: &Path, run: &Run, mut result: CommitResult) -> CommitResult {
    // Neither a commit nor a push writes these itself, so whatever did was another process.
    let broken = yi_tools::restore_sealed().err();
    let stuck = broken.filter(|broken| broken.stuck.is_some());
    let stuck = stuck.and_then(|broken| own_reason(root, &broken));
    let changed = changed_since(root, run.before);
    if let Some(why) = changed
        .as_ref()
        .filter(|_| !run.started.load(Ordering::SeqCst))
    {
        return CommitResult {
            note: stuck,
            ..refused(nothing(&run.doing, why))
        };
    }
    result.note = both(result.note, both(changed, stuck));
    result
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
    let began = yi_tools::BEGAN;
    format!(
        "yi_gate() {{ p=$PPID; {{ echo $p; {began}; }} > {git} || exit 1; n=0; until ln {ours} {lock} 2>/dev/null; do n=$((n+1)); [ $n -lt {LOCK_TRIES} ] || exit 1; sleep 0.1; done; [ \"$(git rev-parse -q --verify HEAD)\" = \"{head}\" ]; }}; yi_gate"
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
        let read = |name: &str| std::fs::read_to_string(at.join(name)).ok();
        if read("git").is_some_and(|git| Program::said(&git).is_some_and(|git| git.runs())) {
            continue;
        }
        let holding = inode(&lock).is_some_and(|it| Some(it) == inode(&ours));
        let head = read("head");
        let head = head
            .as_deref()
            .map(|head| Some(head.trim()).filter(|head| !head.is_empty()));
        // No head is said once the index was brought up to the commit.
        let owed = steady(|| {
            let head = head?;
            let now = repo.head().filter(|now| Some(now.as_str()) != head)?;
            (holding || is_ours(repo, &at.join("base"), head)).then_some((head, now))
        });
        let Ok(owed) = owed else { continue };
        // The lock is gone where a person removed it by hand: it is taken again for this.
        if owed.is_some() && !holding && std::fs::hard_link(&ours, &lock).is_err() {
            continue;
        }
        if let Some((head, now)) = &owed
            && settle(repo, &at, *head, now).is_err()
        {
            if !holding {
                let _nobody_waits_on_it = std::fs::remove_file(&lock);
            }
            continue;
        }
        if holding || owed.is_some() {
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
    let head = look.head.as_deref();
    let now = look.repo.head().filter(|now| Some(now.as_str()) != head)?;
    (code == Some(0) || is_ours(&look.repo, &look.base, head)).then_some(now)
}

/// Whether the last commit is the one made on `old` from the index `base`.
fn is_ours(repo: &Repo, base: &Path, old: Option<&str>) -> bool {
    let parent = asked(&repo.top, &["rev-parse", "-q", "--verify", "HEAD^"]);
    let tree = asked(&repo.top, &["rev-parse", "HEAD^{tree}"]);
    let held = git(&repo.top, Some(base), &["write-tree"], None).unwrap_or_default();
    parent.as_deref() == old && tree.is_some_and(|tree| tree == lossy(&held).trim())
}

/// Says which files ticked in part had staged text that neither the disk nor the commit `new`
/// has: once the index follows the commit, that text is staged no longer.
fn unstaged(look: &Look, pieces: &[CommitPiece], new: &str) -> Option<String> {
    let parts = pieces.iter().filter(|piece| !piece.hunks.is_empty());
    let mut parts: Vec<&Found> = parts.filter_map(|piece| look.file(&piece.path)).collect();
    for than in [
        &["--cached", look.head.as_deref()?][..],
        &["--cached", new],
        &[],
    ] {
        if parts.is_empty() {
            return None;
        }
        let diff = ["diff", "--name-only", "-z", "--no-renames"];
        let other = git(&look.repo.top, None, &[&diff[..], than].concat(), None).ok()?;
        parts.retain(|found| names(&other).any(|name| name == found.raw.to));
    }
    let paths: Vec<&str> = parts.iter().map(|found| found.file.path.as_str()).collect();
    (!paths.is_empty()).then(|| {
        format!(
            "Other text was staged in {}, and this commit took its place. What is on disk was not touched.",
            paths.join(", ")
        )
    })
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
    let result = made_or_not(root, asked, run).unwrap_or_else(refused);
    with_put_back(root, run, result)
}

fn made_or_not(root: &Path, ask: &CommitParams, run: &Arc<Run>) -> Result<CommitResult, String> {
    if ask.message.trim().is_empty() {
        return Err("Write a message first.".to_owned());
    }
    if ask.pieces.is_empty() {
        return Err("Nothing is ticked.".to_owned());
    }
    let look = Look::at(root)?;
    if let Some(busy) = steady(|| look.repo.busy())? {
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
    let keep = steady(|| asked(&repo.top, &["config", "--get", "commit.cleanup"]))?;
    let keep = match keep {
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
    let code = ran.as_ref().ok().and_then(|ran| ran.code);
    let sha = surely(|| made(&look, code));
    let lock = lock_of(repo);
    let holding = inode(&lock).is_some_and(|at| Some(at) == inode(&ours));
    let ours_made = sha.as_ref().ok().and_then(Option::as_ref);
    let replaced = ours_made.and_then(|sha| unstaged(&look, &ask.pieces, sha));
    let settled = match ours_made {
        Some(sha) if holding => settle(repo, &held.at, head, sha),
        Some(_) => Err("another program took its lock away".to_owned()),
        None => Ok(()),
    };
    let blocked = !holding && lock.exists();
    if holding {
        if settled.is_ok() {
            let _the_folder_goes_next = std::fs::remove_file(held.at("head"));
        }
        let _the_next_git_says_if_it_stayed = std::fs::remove_file(&lock);
    }
    let output = run.printed();
    let ran = ran?;
    let sha = sha.map_err(|why| {
        format!(
            "Whether the commit was made could not be read, so look at the last one first. {why}"
        )
    })?;
    if let Some(sha) = sha {
        let behind = settled.err().map(|why| {
            let why = match why.starts_with(OWN) {
                // Which ones is said once, after this.
                true => "git's settings here changed again",
                false => why.trim_end_matches('.'),
            };
            let remedy = by_hand(repo, head, &sha);
            format!("The commit is made, but the staging area was not brought up to it: {why}. Run `{remedy}` in the folder before the next commit.")
        });
        return Ok(CommitResult {
            sha: Some(sha),
            output,
            note: behind.or(replaced),
            ..CommitResult::default()
        });
    }
    let moved = surely(|| repo.head())? != look.head;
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
        ..refused(why)
    })
}

/// How often a watcher of [`Run::shown`] looks.
pub const TOLD_EVERY: Duration = Duration::from_millis(250);
