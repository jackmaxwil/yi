//! The working copies of a repository: its checkout and the linked worktrees git lists.

use std::path::{Path, PathBuf};

use crate::catastrophic::{git_dirs, read_pointer, resolve_links};

/// The common git dir of the repository `dir` lies in, and every working copy of it: its main
/// checkout and each linked worktree git keeps an admin folder for (lanes, fork trees, others').
pub fn worktrees(dir: &Path) -> Option<(PathBuf, Vec<PathBuf>)> {
    let common = git_dirs(dir).pop()?;
    let listed = std::fs::read_dir(common.join("worktrees"))
        .into_iter()
        .flatten()
        .flatten();
    let linked = listed
        .filter_map(|admin| read_pointer(&admin.path().join("gitdir")))
        .filter_map(|dot| Some(resolve_links(Path::new(&dot).parent()?)));
    let checkout = (common.file_name() == Some(".git".as_ref()))
        .then(|| common.parent().map(resolve_links))
        .flatten();
    Some((common, checkout.into_iter().chain(linked).collect()))
}

/// `dir`'s place in every other working copy of its repository, under the copy that holds it
/// deepest, so a scope given in one copy names the same files in each.
pub fn same_place(dir: &Path) -> Vec<PathBuf> {
    let dir = resolve_links(dir);
    let Some((_, copies)) = worktrees(&dir) else {
        return Vec::new();
    };
    let top = (copies.iter().filter(|copy| dir.starts_with(copy)))
        .max_by_key(|copy| copy.components().count());
    let Some((top, place)) = top.and_then(|top| Some((top, dir.strip_prefix(top).ok()?))) else {
        return Vec::new();
    };
    (copies.iter().filter(|copy| *copy != top))
        .map(|copy| copy.join(place))
        .collect()
}
