//! The working copies of a repository: its checkout and the linked worktrees git lists.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::catastrophic::{git_dirs, resolve_links};

/// `dir`'s repository by its common git dir, and each working copy git lists for it (checkout,
/// lanes, fork trees, others'); `Ok(None)` outside any, `Err` naming a part it could not read.
pub fn worktrees(dir: &Path) -> Result<Option<(PathBuf, Vec<PathBuf>)>, String> {
    let Some(common) = git_dirs(dir).pop() else {
        return Ok(None);
    };
    let common = resolve_links(&common);
    let admin = common.join("worktrees");
    let unread = |at: &Path, error: std::io::Error| format!("{}: {error}", at.display());
    let listed = match std::fs::read_dir(&admin) {
        Ok(listed) => listed,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Some(checkout(common))),
        Err(error) => return Err(unread(&admin, error)),
    };
    let (_, mut copies) = checkout(common.clone());
    for entry in listed {
        let entry = entry.map_err(|error| unread(&admin, error))?;
        // git reads only folders here, so a stray file (a Mac's `.DS_Store`) names no worktree.
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let file = entry.path().join("gitdir");
        let text = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            // Invariant: `git worktree add` makes the admin folder before its `gitdir` file, so a
            // folder without one is a worktree still being made, with no files to wall yet.
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(unread(&file, error)),
        };
        // Incident: git 2.48's `worktree.useRelativePaths` writes the path relative to this file.
        let dot = entry.path().join(text.trim_end());
        copies.extend(dot.parent().map(resolve_links));
    }
    Ok(Some((common, copies)))
}

/// The common dir and its main checkout, none for a bare repository.
fn checkout(common: PathBuf) -> (PathBuf, Vec<PathBuf>) {
    let main = (common.file_name() == Some(".git".as_ref()))
        .then(|| common.parent().map(resolve_links))
        .flatten();
    (common, main.into_iter().collect())
}

/// `dir`'s place in every other working copy of its repository, under the copy that holds it
/// deepest, so a scope given in one copy names the same files in each.
pub fn same_place(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let dir = resolve_links(dir);
    let Some((_, copies)) = worktrees(&dir)? else {
        return Ok(Vec::new());
    };
    let top = (copies.iter().filter(|copy| dir.starts_with(copy)))
        .max_by_key(|copy| copy.components().count());
    let Some((top, place)) = top.and_then(|top| Some((top, dir.strip_prefix(top).ok()?))) else {
        return Ok(Vec::new());
    };
    Ok((copies.iter().filter(|copy| *copy != top))
        .map(|copy| copy.join(place))
        .collect())
}
