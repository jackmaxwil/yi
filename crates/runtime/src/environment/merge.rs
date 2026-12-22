//! Bringing a Yi checkout's branch into its project folder, for a client that cannot run git.

use std::path::{Path, PathBuf};

use yi_types::lane::{MergePlan, MergeResult};

use super::PROBE;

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
    let pending = git(root, &["status", "--porcelain"]).map_err(refuse)?;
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

/// The plan for the checkout at `root`, merged into its project folder unless `dry`; a conflict
/// is left as git left it, and named.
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
    if dry {
        return MergeResult {
            plan: Some(plan),
            ..MergeResult::default()
        };
    }
    let home = Path::new(&plan.home);
    let merge = ["merge", "--no-ff", "--no-edit", &plan.branch];
    let args = [&crate::lane::hostgit::identity(home)[..], &merge[..]].concat();
    let merged = git(home, &args);
    let (branch, base) = (&plan.branch, &plan.base);
    let files = format!(
        "{} {}",
        plan.files,
        yi_types::text::plural(plan.files as usize, "file")
    );
    let said = match merged {
        Ok(_) => format!("Merged {branch} into {base} in {}: {files}.", plan.home),
        Err(why) => {
            let unmerged = git(home, &["diff", "--name-only", "--diff-filter=U"]);
            let names: Vec<String> = unmerged
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect();
            match names.is_empty() {
                true => format!(
                    "git could not merge {branch}: {why}. {} is as git left it.",
                    plan.home
                ),
                false => format!(
                    "The merge stopped on a conflict in {}; {} is left as git left it.",
                    names.join(", "),
                    plan.home
                ),
            }
        }
    };
    MergeResult {
        plan: Some(plan),
        said: Some(said),
        ..MergeResult::default()
    }
}
