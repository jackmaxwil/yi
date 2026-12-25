//! Bringing a Yi checkout's branch into its project folder, for a client that cannot run git.

use std::path::{Path, PathBuf};

use yi_types::lane::{MergePlan, MergeResult};

use super::PROBE;
use crate::lane::hostgit::{git_writes, identity};

/// Why a checkout whose work is all uncommitted has nothing to merge, in a person's words.
const UNCOMMITTED: &str =
    "The agent's changes are not committed yet. Ask it to commit, then merge.";

fn git(at: &Path, args: &[&str]) -> Result<String, String> {
    crate::lane::capture(at, "git", args, PROBE)
}

/// What merging the checkout at `root` would take, or why the project folder must not take it.
fn plan(root: &Path) -> Result<MergePlan, (String, bool)> {
    let refuse = |why: String| (why, false);
    let branch = git(root, &["rev-parse", "--abbrev-ref", "HEAD"]).map_err(refuse)?;
    let branch = branch.trim();
    if !branch.starts_with("yi/") {
        return Err(refuse(format!(
            "{branch} is not a Yi checkout's branch: nothing to merge."
        )));
    }
    let base = crate::lane::hostgit::trunk(root).to_string();
    let listed = git(root, &["worktree", "list", "--porcelain"]).map_err(refuse)?;
    let home = listed
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("worktree "))
        .map(PathBuf::from)
        .ok_or_else(|| refuse("the project folder of this checkout was not found".to_owned()))?;
    let on = git(&home, &["rev-parse", "--abbrev-ref", "HEAD"]).map_err(refuse)?;
    if on.trim() != base {
        let on = on.trim();
        return Err(refuse(format!(
            "The project folder is on {on}, not {base}: nothing was merged."
        )));
    }
    if merging(&home).is_some() {
        return Err(refuse(
            "The project folder has a merge of its own under way: finish or stop that one first."
                .to_owned(),
        ));
    }
    let changed = git(&home, &["status", "--porcelain", "--untracked-files=no"]).map_err(refuse)?;
    let changed = changed.lines().count() as u64;
    if changed > 0 {
        let n = format!(
            "{changed} {}",
            yi_types::text::plural(changed as usize, "uncommitted change")
        );
        return Err(refuse(format!(
            "The project folder has {n}: commit or stash them first."
        )));
    }
    let pending = ["status", "--porcelain", "--untracked-files=normal"];
    let pending = git(root, &pending).map_err(refuse)?;
    if !pending.trim().is_empty() {
        return Err((UNCOMMITTED.to_owned(), true));
    }
    let range = format!("{base}..{branch}");
    let commits = git(root, &["rev-list", "--count", &range]).map_err(refuse)?;
    let commits = commits.trim().parse::<u64>().unwrap_or(0);
    if commits == 0 {
        return Err(refuse(format!(
            "{branch} has no commit that {base} lacks: nothing to merge."
        )));
    }
    let files = git(
        root,
        &["diff", "--name-only", &format!("{base}...{branch}")],
    )
    .map_err(refuse)?;
    Ok(MergePlan {
        branch: branch.to_owned(),
        base,
        home: home.to_string_lossy().into_owned(),
        commits,
        files: files.lines().count() as u64,
    })
}

/// The commit a merge under way in `home` brings in.
fn merging(home: &Path) -> Option<String> {
    git(home, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).ok()
}

/// The files the merge would clash in, by a merge made in the object store alone.
fn clashes(plan: &MergePlan) -> Vec<String> {
    let home = Path::new(&plan.home);
    // ponytail: a git before 2.38 cannot tell here; its merge is undone below if it clashes.
    let found = crate::lane::stage::merge_commits(home, &plan.base, &plan.branch);
    let stages = found.map(|found| found.stages).unwrap_or_default();
    let mut names: Vec<String> = stages.into_iter().map(|row| row.path).collect();
    names.dedup();
    names
}

fn clashed(plan: MergePlan, clashes: Vec<String>) -> MergeResult {
    let base = &plan.base;
    let files = yi_types::text::plural(clashes.len(), "file");
    let why = format!(
        "{base} and this chat changed the same lines in {} {files}, so nothing was merged. Bring {base} into this chat first and settle them there.",
        clashes.len()
    );
    MergeResult {
        plan: Some(plan),
        refused: Some(why),
        clashes,
        ..MergeResult::default()
    }
}

/// The plan for the checkout at `root`, merged into its project folder unless `dry`. A git that
/// dies as it writes can leave half of it there, which is then said with how to put it back.
pub fn merge(root: &Path, dry: bool) -> MergeResult {
    let plan = match plan(root) {
        Ok(plan) => plan,
        Err((why, uncommitted)) => {
            return MergeResult {
                refused: Some(why),
                uncommitted,
                ..MergeResult::default()
            };
        }
    };
    let names = clashes(&plan);
    if !names.is_empty() {
        return clashed(plan, names);
    }
    if dry {
        return MergeResult {
            plan: Some(plan),
            ..MergeResult::default()
        };
    }
    let home = Path::new(&plan.home);
    // Each names what `branch.<name>.mergeOptions` or `merge.autostash` could have turned around.
    let merge = [
        "merge",
        "--no-ff",
        "--commit",
        "--no-squash",
        "--no-autostash",
        "--no-edit",
        &plan.branch,
    ];
    let args = [&identity(home)[..], &merge[..]].concat();
    let (branch, base) = (&plan.branch, &plan.base);
    let files = format!(
        "{} {}",
        plan.files,
        yi_types::text::plural(plan.files as usize, "file")
    );
    let said = match git_writes(home, &args) {
        Ok(()) => format!("Merged {branch} into {base} in {}: {files}.", plan.home),
        Err(why) => {
            let unmerged = ["-c", "core.quotePath=false", "diff", "--name-only"];
            let unmerged = git(home, &[&unmerged[..], &["--diff-filter=U"]].concat());
            let names = unmerged.unwrap_or_default();
            let names: Vec<String> = names.lines().map(str::to_owned).collect();
            // Only a merge this call began is undone: one a person made meanwhile is theirs.
            let ours = git(home, &["rev-parse", branch]).ok();
            let began = ours.is_some() && merging(home) == ours;
            if began && !names.is_empty() && git_writes(home, &["merge", "--abort"]).is_ok() {
                return clashed(plan, names);
            }
            format!("git could not merge {branch}. {why}")
        }
    };
    MergeResult {
        plan: Some(plan),
        said: Some(said),
        ..MergeResult::default()
    }
}
