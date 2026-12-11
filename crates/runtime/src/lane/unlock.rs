//! `yi lanes unlock`: remove a work tree's `index.lock` once nothing can be holding it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{LaneError, git};

/// Incident: a session called a lock seconds old "stale" while commits were still running.
/// A lock younger than this is its writer's, whatever the process scan finds.
const SETTLED: Duration = Duration::from_secs(10);

/// Invariant: while the lock exists no other git can take it, so removing it can only hurt its
/// own writer: a `git` running in this work tree. ponytail: a libgit2 holder is not seen.
pub fn unlock(cwd: &Path) -> Result<String, LaneError> {
    let asked = [
        "rev-parse",
        "--path-format=absolute",
        "--show-toplevel",
        "--git-path",
        "index.lock",
    ];
    let found = git(cwd, &asked)?;
    let mut rows = found.lines().map(PathBuf::from);
    let (Some(root), Some(lock)) = (rows.next(), rows.next()) else {
        return Err(LaneError::Git {
            args: asked.iter().map(|arg| (*arg).to_owned()).collect(),
            exit_code: Some(0),
            output: found,
        });
    };
    let Ok(meta) = std::fs::symlink_metadata(&lock) else {
        return Ok(format!("no {}; nothing to remove", lock.display()));
    };
    let held = |why: String| LaneError::LockHeld {
        lock: lock.clone(),
        why,
    };
    // A write time ahead of the clock reads as no age, and no age is too young.
    let written = meta.modified().ok();
    let age = written.and_then(|at| at.elapsed().ok());
    let Some(age) = age.filter(|age| *age >= SETTLED) else {
        let settled = SETTLED.as_secs();
        return Err(held(format!(
            "it was written under {settled} s ago and may be in use"
        )));
    };
    // ponytail: a git in a work tree nested under this one is counted as this one's.
    let root = root.canonicalize().unwrap_or(root);
    let scan = || yi_tools::cwds_of("git").map_err(&held);
    let mut rows = scan()?;
    if rows.iter().any(|(_, folder)| folder.is_none()) {
        // Incident: a git that exited between the listing and the folder read had no folder, and
        // an idle tree was refused. One both scans list and neither can place still counts.
        let first = std::mem::replace(&mut rows, scan()?);
        rows.retain(|(pid, folder)| folder.is_some() || first.contains(&(*pid, None)));
    }
    for (pid, folder) in rows {
        match folder {
            Some(folder) if !folder.starts_with(&root) => {}
            Some(folder) => {
                let folder = folder.display();
                return Err(held(format!("git (pid {pid}) is running in {folder}")));
            }
            None => {
                return Err(held(format!(
                    "git (pid {pid}) is running in a folder that cannot be read"
                )));
            }
        }
    }
    // A holder that finished mid-scan let another git in: that lock is new, and not this one.
    if std::fs::symlink_metadata(&lock)
        .and_then(|meta| meta.modified())
        .ok()
        != written
    {
        return Err(held("it changed while it was being checked".to_owned()));
    }
    std::fs::remove_file(&lock).map_err(|source| LaneError::Io {
        path: lock.clone(),
        source,
    })?;
    Ok(format!(
        "removed {}: written {} s ago, and no git is running in {}",
        lock.display(),
        age.as_secs(),
        root.display()
    ))
}
