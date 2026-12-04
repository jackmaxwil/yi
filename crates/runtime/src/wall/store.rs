//! The launch's check of git's store for every copy of each `deny_read` entry (apex/yi#2589).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::{STORE_CHECK_SECS, StoredRead, Unlaunchable, real};

/// The most files under one walled folder whose bytes a launch is checked against the store for.
const STORE_FILES_MAX: usize = 4096;

/// How many copies are checked at once: each check is one or three short git runs.
const STORE_CHECK_THREADS: usize = 4;

/// An entry with the top of the working copy that holds it, and its pathspec there.
struct Copy {
    entry: PathBuf,
    top: PathBuf,
    spec: String,
}

/// Refused when git stores any `entries` path or one under it: the history once per repository
/// and path, then each copy's index and bytes on a few threads, all under `STORE_CHECK_SECS`.
pub(super) fn judge(entries: &[PathBuf]) -> Result<(), Unlaunchable> {
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(STORE_CHECK_SECS))
        .unwrap_or_else(Instant::now);
    let mut repos: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
    let mut copies = Vec::new();
    for entry in entries {
        let entry = real(entry);
        if let Some(copy) = placed(&entry, &mut repos, deadline)? {
            copies.push(copy);
        }
    }
    let mut asked: Vec<(PathBuf, &str)> = Vec::new();
    for copy in &copies {
        let common = yi_permission::git_dirs(&copy.top).pop().unwrap_or_default();
        if asked
            .iter()
            .any(|(at, spec)| *at == common && *spec == copy.spec)
        {
            continue;
        }
        let history = [
            "log",
            "--all",
            "--reflog",
            "--full-history",
            "-1",
            "--format=%H",
            "--",
            copy.spec.as_str(),
        ];
        let why = ask(
            &copy.top,
            &history,
            "a commit or the reflog holds it",
            deadline,
        );
        if why.is_some() && Instant::now() >= deadline {
            return Err(Unlaunchable::Slow(0, copies.len()));
        }
        refused(copy, why)?;
        asked.push((common, &copy.spec));
    }
    let (next, judged) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let first: Mutex<Option<Unlaunchable>> = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..STORE_CHECK_THREADS.min(copies.len()) {
            scope.spawn(|| {
                while let Some(copy) = copies.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let held = first
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if held.is_some() {
                        return;
                    }
                    drop(held);
                    let outcome = refused(copy, indexed(copy, deadline));
                    let outcome = match outcome {
                        Err(_) if Instant::now() >= deadline => Err(Unlaunchable::Slow(
                            judged.load(Ordering::Relaxed),
                            copies.len(),
                        )),
                        outcome => outcome,
                    };
                    judged.fetch_add(1, Ordering::Relaxed);
                    if let Err(error) = outcome {
                        let mut held = first
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        held.get_or_insert(error);
                    }
                }
            });
        }
    });
    match first
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
    {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// `entry` with the top of its working copy, from git's list of copies, or from git itself
/// for a copy that list does not name (a submodule); `None` outside any repository.
fn placed(
    entry: &Path,
    repos: &mut Vec<(PathBuf, Vec<PathBuf>)>,
    deadline: Instant,
) -> Result<Option<Copy>, Unlaunchable> {
    let refuse = |why: String| StoredRead {
        path: entry.display().to_string(),
        why,
    };
    let Some(dir) = entry.ancestors().find(|dir| dir.is_dir()) else {
        return Ok(None);
    };
    if !(dir.ancestors()).any(|at| at.join(".git").symlink_metadata().is_ok()) {
        return Ok(None);
    }
    let known = |copies: &Vec<PathBuf>| copies.iter().any(|copy| entry.starts_with(copy));
    if !repos.iter().any(|(_, copies)| known(copies))
        && let Some(found) = yi_permission::worktrees(entry).map_err(Unlaunchable::Copies)?
    {
        repos.push(found);
    }
    let known = repos.iter().flat_map(|(_, copies)| copies.iter());
    let deepest = known
        .filter(|copy| entry.starts_with(copy))
        .max_by_key(|copy| copy.components().count());
    let top = match deepest {
        Some(top) => top.clone(),
        None => {
            let named = crate::lane::git_by(dir, &["rev-parse", "--show-toplevel"], Some(deadline));
            let named =
                named.map_err(|e| refuse(format!("git could not name its repository ({e})")))?;
            real(Path::new(named.trim()))
        }
    };
    let Ok(rel) = entry.strip_prefix(&top) else {
        let why = format!(
            "it lies outside the repository git names, {}",
            top.display()
        );
        return Err(refuse(why).into());
    };
    let rel = rel.to_string_lossy();
    let spec = format!(":(literal,top){}", if rel.is_empty() { "." } else { &rel });
    Ok(Some(Copy {
        entry: entry.to_path_buf(),
        top,
        spec,
    }))
}

/// The copy's refusal for `why`, or none.
fn refused(copy: &Copy, why: Option<String>) -> Result<(), Unlaunchable> {
    match why {
        Some(why) => Err(StoredRead {
            path: copy.entry.display().to_string(),
            why,
        }
        .into()),
        None => Ok(()),
    }
}

/// `why` when git answers `args` with anything, or why git could not answer.
fn ask(top: &Path, args: &[&str], why: &str, deadline: Instant) -> Option<String> {
    match crate::lane::git_by(top, args, Some(deadline)) {
        Ok(found) if found.trim().is_empty() => None,
        Ok(_) => Some(why.to_owned()),
        Err(said) => Some(format!("git could not say whether it stores it ({said})")),
    }
}

/// Whether this copy's index tracks the entry, or the store holds the bytes it holds now.
fn indexed(copy: &Copy, deadline: Instant) -> Option<String> {
    let index = ["ls-files", "-z", "--", copy.spec.as_str()];
    if let Some(why) = ask(&copy.top, &index, "it is tracked in the index", deadline) {
        return Some(why);
    }
    let (files, total) = files_under(&copy.entry);
    if total > STORE_FILES_MAX {
        return Some(format!(
            "it holds {total} files and a launch checks git's store for at most {STORE_FILES_MAX} under one entry (STORE_FILES_MAX), so 0 of {total} were checked; wall a narrower folder, or protect this one with deny_write"
        ));
    }
    if files.is_empty() {
        return None;
    }
    let listed: Vec<String> = (files.iter())
        .map(|file| file.to_string_lossy().into_owned())
        .collect();
    if listed.iter().any(|file| file.contains('\n')) {
        let why =
            "a file under it has a newline in its name, which the store check cannot pass to git";
        return Some(why.to_owned());
    }
    let fed = |args: &[&str], input: String| {
        crate::lane::git_fed(&copy.top, args, &input, Some(deadline)).map_err(|e| e.to_string())
    };
    let checked = fed(&["hash-object", "--stdin-paths"], listed.join("\n"))
        .and_then(|hashes| fed(&["cat-file", "--batch-check"], hashes));
    let checked = match checked {
        Ok(checked) => checked,
        Err(said) => {
            return Some(format!(
                "git could not check its bytes against the store ({said})"
            ));
        }
    };
    let held = (checked.lines().zip(&listed)).find(|(row, _)| !row.ends_with(" missing"));
    held.map(|(_, file)| format!("git's store holds its bytes, from an add since undone ({file})"))
}

/// Every non-empty regular file at or under `entry`, links never followed, and how many files
/// there are in all: an empty file has no bytes to leak, and every empty file shares one blob.
pub(super) fn files_under(entry: &Path) -> (Vec<PathBuf>, usize) {
    let (mut files, mut total, mut walk) = (Vec::new(), 0_usize, vec![entry.to_path_buf()]);
    while let Some(at) = walk.pop() {
        let Ok(meta) = at.symlink_metadata() else {
            continue;
        };
        if meta.is_dir() {
            let listed = std::fs::read_dir(&at).into_iter().flatten().flatten();
            walk.extend(listed.map(|item| item.path()));
        } else if meta.is_file() {
            total = total.saturating_add(1);
            if meta.len() > 0 && total <= STORE_FILES_MAX {
                files.push(at);
            }
        }
    }
    (files, total)
}
