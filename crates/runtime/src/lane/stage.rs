//! A kernel child's hand-back merged in the object store on git 2.43 and later: no checkout, so no
//! slot per merge. An older git takes the plan engine's [`super::settle::prepare`] and its directory.

use std::path::Path;
use std::sync::OnceLock;
use std::time::Instant;

use super::hostgit::{git, git_by, identity, past, sha_of};
use super::settle::{Conflict, Generation, Prepared, Staging, prepare};
use super::{LaneError, Pool, Sha};
use yi_types::settle::Blob;

/// Incident, from git's release notes: `--attr-source` "used to segfault", fixed in 2.43. The fold
/// and the hand-back both pass it, so both take the old road below this one floor.
pub const ATTR_SOURCE_SINCE: (u32, u32) = (2, 43);

/// `git version 2.54.0 (Apple Git-157)` to `(2, 54)`.
#[must_use]
pub fn git_version(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.trim().strip_prefix("git version ")?.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

/// Whether this git folds two snapshots: no checkout exists to fall back to below 2.43.
#[must_use]
pub fn folds(text: &str) -> bool {
    git_version(text).is_some_and(|at| at >= ATTR_SOURCE_SINCE)
}

/// The first git whose `merge-tree` has `--write-tree`.
const MERGES_SINCE: (u32, u32) = (2, 38);

/// Why the git at `at` cannot bring `from` into a chat, and what a person can do; none where it can.
pub(crate) fn too_old(at: &Path, from: &str) -> Option<String> {
    let text = git(at, &["--version"]).ok()?;
    let (major, minor) = git_version(&text).filter(|at| *at < MERGES_SINCE)?;
    Some(format!(
        "Bringing {from} into this chat needs git 2.38 or newer, and the computer Yi runs on has {major}.{minor}. Update git there, or ask the agent to merge {from} into this chat."
    ))
}

fn native(parent: &Path) -> bool {
    static NEW_ENOUGH: OnceLock<bool> = OnceLock::new();
    *NEW_ENOUGH.get_or_init(|| native_road(git(parent, &["--version"]).ok().as_deref()))
}

/// Whether a `git version` line is one whose `merge-tree` takes `--attr-source`: an absent or
/// unreadable line, and every version before 2.43, takes the checkout road.
#[must_use]
pub fn native_road(version: Option<&str>) -> bool {
    version
        .and_then(git_version)
        .is_some_and(|at| at >= ATTR_SOURCE_SINCE)
}

/// One side of a clashing path: `stage` 1 is what both began from, 2 ours, 3 theirs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stage {
    pub path: String,
    pub stage: u8,
    pub blob: Blob,
}

/// What `merge-tree` made of two commits: the merged tree, and each clashing path's sides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedTree {
    pub tree: String,
    pub stages: Vec<Stage>,
}

/// `merge-tree --write-tree -z`: the tree, then `mode oid stage\tpath` rows up to an empty field,
/// then messages. `None` on any other shape.
#[must_use]
pub fn merge_tree(stdout: &str) -> Option<MergedTree> {
    let mut fields = stdout.split('\0');
    let tree = fields
        .next()
        .map(str::trim)
        .filter(|tree| !tree.is_empty())?;
    let mut stages = Vec::new();
    for field in fields.take_while(|field| !field.trim().is_empty()) {
        let (meta, path) = field.split_once('\t')?;
        let mut meta = meta.split(' ');
        let (mode, oid) = (meta.next()?.to_owned(), meta.next()?.to_owned());
        stages.push(Stage {
            path: path.to_owned(),
            stage: meta.next()?.parse().ok()?,
            blob: Blob { mode, oid },
        });
    }
    Some(MergedTree {
        tree: tree.to_owned(),
        stages,
    })
}

/// `theirs` merged into `ours` in the object store alone: no folder, index or branch is touched.
/// Incident: a clash git names no file for, such as a split folder, read as a clean merge.
pub(crate) fn merge_commits(at: &Path, ours: &str, theirs: &str) -> Result<MergedTree, LaneError> {
    let args = ["merge-tree", "--write-tree", "-z", ours, theirs];
    let stdout = match git(at, &args) {
        Ok(stdout) => stdout,
        Err(LaneError::Git {
            exit_code: Some(1),
            output,
            ..
        }) => {
            if merge_tree(&output).is_some_and(|found| found.stages.is_empty()) {
                let said = output.split('\0').filter(|said| said.contains("): "));
                let said = said.map(str::trim).collect::<Vec<_>>().join(" ");
                return Err(LaneError::Forge(format!(
                    "Git cannot make this merge by itself: {said} Merge it with git in a terminal, or ask Yi to."
                )));
            }
            output
        }
        Err(error) => return Err(error),
    };
    merge_tree(&stdout)
        .ok_or_else(|| LaneError::Forge(format!("git's merge did not read: {stdout}")))
}

#[must_use]
pub fn merge_tree_rows(stdout: &str) -> Option<Vec<(String, u8)>> {
    let rows = merge_tree(stdout)?.stages.into_iter();
    Some(rows.map(|row| (row.path, row.stage)).collect())
}

fn conflicts(rows: &[(String, u8)], base: &Sha) -> Vec<Conflict> {
    let mut paths: Vec<&str> = rows.iter().map(|(path, _)| path.as_str()).collect();
    paths.dedup();
    let has = |at: &str, stage: u8| rows.iter().any(|(path, row)| path == at && *row == stage);
    (paths.into_iter())
        .map(|path| Conflict {
            path: path.to_owned(),
            side: match (has(path, 2), has(path, 3)) {
                (true, true) => "both",
                (true, false) => "ours",
                (false, true) => "theirs",
                (false, false) => "unknown",
            }
            .to_owned(),
            base: base.as_str().to_owned(),
        })
        .collect()
}

/// `candidate` onto `generation`, the same answer [`prepare`] gives. Exit 1 is a conflict and any
/// other failure an error, so a broken git never reads as a clean merge or as a conflict.
pub fn merged(
    pool: &Pool,
    parent: &Path,
    session: &str,
    generation: &Generation,
    candidate: &Sha,
    deadline: Option<Instant>,
) -> Result<Prepared, LaneError> {
    past(deadline)?;
    if !native(parent) {
        return prepare(pool, session, generation, candidate, deadline);
    }
    let base = generation.base.as_str();
    let source = format!("--attr-source={base}");
    let args = [
        source.as_str(),
        "merge-tree",
        "--write-tree",
        "-z",
        base,
        candidate.as_str(),
    ];
    let tree = match git_by(parent, &args, deadline) {
        Ok(stdout) => stdout,
        Err(LaneError::Git {
            exit_code: Some(1),
            output,
            ..
        }) => {
            let rows = merge_tree_rows(&output).filter(|rows| !rows.is_empty());
            let Some(rows) = rows else {
                return Err(LaneError::Forge(format!(
                    "merge-tree said conflict and named none: {output}"
                )));
            };
            let found = git_by(parent, &["merge-base", base, candidate.as_str()], deadline);
            let merge_base = found.ok().and_then(|text| Sha::parse(&text));
            let merge_base = merge_base.unwrap_or_else(|| generation.base.clone());
            return Ok(Prepared::Conflict {
                base: generation.base.clone(),
                conflicts: conflicts(&rows, &merge_base),
            });
        }
        Err(error) => return Err(error),
    };
    let tree = tree.split('\0').next().unwrap_or_default().trim();
    let message = format!(
        "Integrate {} onto {}",
        candidate.short(),
        generation.base.short()
    );
    let commit = [
        "commit-tree",
        tree,
        "-p",
        base,
        "-p",
        candidate.as_str(),
        "-m",
        &message,
    ];
    let integrated = git_by(
        parent,
        &[&identity(parent)[..], &commit[..]].concat(),
        deadline,
    )?;
    Ok(Prepared::Merged(Staging::laneless(
        generation.base.clone(),
        candidate.clone(),
        sha_of(&integrated)?,
    )))
}

#[cfg(test)]
mod tests {
    use super::native_road;

    /// Invariant: 2.43 is the floor `--attr-source` needs, so a gate that drifts either side of it
    /// sends every host down the road the other one proves.
    #[test]
    fn the_object_store_road_opens_at_2_43() {
        assert!(!native_road(None));
        assert!(!native_road(Some("git version 2.34.1")));
        assert!(!native_road(Some("git version 2.42.9")));
        assert!(!native_road(Some("no version here")));
        assert!(native_road(Some("git version 2.43.0")));
        assert!(native_road(Some("git version 2.54.0 (Apple Git-157)")));
    }
}
