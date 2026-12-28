//! Bringing a Yi checkout's branch into its project folder, for a client that cannot run git.

use std::path::{Path, PathBuf};

use yi_types::lane::{MergeParams, MergePlan, MergeResult};
use yi_types::text::plural;

use super::PROBE;
use crate::commit::{steady, surely};
use crate::lane::hostgit::identity;
use crate::lane::hostgit::writes::{By, hold, holder, stop};
use crate::lane::stage::{merge_commits, too_old};

/// Why a checkout whose work is all uncommitted has nothing to merge, in a person's words.
const UNCOMMITTED: &str =
    "The agent's changes are not committed yet. Ask it to commit, then merge.";

fn git(at: &Path, args: &[&str]) -> Result<String, String> {
    crate::lane::capture(at, "git", args, PROBE)
}

/// Why no merge is made, as the words alone or as the answer that says more.
struct Refused(Box<MergeResult>);

impl From<String> for Refused {
    fn from(why: String) -> Self {
        Self(Box::new(MergeResult {
            refused: Some(why),
            ..MergeResult::default()
        }))
    }
}

/// The folder of the repository's main checkout.
fn project(root: &Path) -> Result<PathBuf, String> {
    let listed = git(root, &["worktree", "list", "--porcelain"])?;
    let first = listed.lines().next();
    let first = first.and_then(|line| line.strip_prefix("worktree "));
    first
        .map(PathBuf::from)
        .ok_or_else(|| "the project folder of this checkout was not found".to_owned())
}

/// What merging the checkout at `root` into `home` would take, and its one commit; or why not.
/// Incident: one made meanwhile came in by the branch's name and wrote over a file git ignores.
fn plan(root: &Path, home: &Path) -> Result<(MergePlan, String), Refused> {
    let branch = git(root, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    let branch = branch.trim();
    if !branch.starts_with("yi/") {
        return Err(format!("{branch} is not a Yi checkout's branch: nothing to merge.").into());
    }
    let goal = git(root, &["rev-parse", "HEAD"])?.trim().to_owned();
    let base = crate::lane::hostgit::trunk(root).to_string();
    let on = git(home, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    if on.trim() != base {
        let on = on.trim();
        return Err(
            format!("The project folder is on {on}, not {base}: nothing was merged.").into(),
        );
    }
    if git(home, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).is_ok() {
        let why =
            "The project folder has a merge of its own under way: finish or stop that one first.";
        return Err(why.to_owned().into());
    }
    let changed = git(home, &["status", "--porcelain", "--untracked-files=no"])?;
    let changed = changed.lines().count();
    if changed > 0 {
        let n = format!("{changed} {}", plural(changed, "uncommitted change"));
        return Err(format!("The project folder has {n}: commit or stash them first.").into());
    }
    let pending = ["status", "--porcelain", "--untracked-files=normal"];
    if !git(root, &pending)?.trim().is_empty() {
        return Err(Refused(Box::new(MergeResult {
            refused: Some(UNCOMMITTED.to_owned()),
            uncommitted: true,
            ..MergeResult::default()
        })));
    }
    let range = format!("{base}..{goal}");
    let commits = git(root, &["rev-list", "--count", &range])?;
    let commits = commits.trim().parse::<u64>().unwrap_or(0);
    if commits == 0 {
        return Err(format!("{branch} has no commit that {base} lacks: nothing to merge.").into());
    }
    let range = format!("{base}...{goal}");
    let files = git(root, &["diff", "--name-only", &range])?;
    let plan = MergePlan {
        branch: branch.to_owned(),
        base,
        home: home.to_string_lossy().into_owned(),
        commits,
        files: files.lines().count() as u64,
    };
    Ok((plan, goal))
}

fn clashed(plan: MergePlan, mut clashes: Vec<String>) -> Refused {
    clashes.dedup();
    let base = &plan.base;
    let files = plural(clashes.len(), "file");
    let next = too_old(Path::new(&plan.home), base)
        .unwrap_or_else(|| format!("Bring {base} into this chat first and settle them there."));
    let why = format!(
        "{base} and this chat changed the same lines in {} {files}, so nothing was merged. {next}",
        clashes.len()
    );
    Refused(Box::new(MergeResult {
        plan: Some(plan),
        refused: Some(why),
        clashes,
        ..MergeResult::default()
    }))
}

/// The plan for the checkout at `root`, merged into its project folder unless `dry`; with `stop`
/// the merge under way there is ended. `home` is where Yi keeps its own files.
pub fn merge(home: &Path, root: &Path, asked: &MergeParams) -> MergeResult {
    merged(home, root, asked).unwrap_or_else(|Refused(why)| *why)
}

fn merged(yi: &Path, root: &Path, asked: &MergeParams) -> Result<MergeResult, Refused> {
    if asked.stop {
        let home = surely(|| project(root)).flatten()?;
        let (held, was) = stop(yi, &home)?;
        let said = match was {
            Some(was) if held.done(was.goal()) => "It was done before it could be stopped.".into(),
            Some(was) => format!("Stopped. {}", held.left(&was, "")),
            None => "No merge is running in the project folder.".to_owned(),
        };
        return Ok(MergeResult {
            said: Some(said),
            ..MergeResult::default()
        });
    }
    let nothing = |why: String| format!("{why} Nothing was merged.");
    let home = steady(|| project(root)).map_err(nothing)??;
    let runs = |by: By| {
        let why = match by {
            By::Merge => "A merge is already running in the project folder.".to_owned(),
            by => format!(
                "{} Nothing was merged; try again once it is done.",
                by.runs_in(&home)
            ),
        };
        Refused(Box::new(MergeResult {
            refused: Some(why),
            running: by == By::Merge,
            ..MergeResult::default()
        }))
    };
    let held = match asked.dry {
        true => holder(yi, &home)?.map_or(Ok(None), |by| Err(runs(by)))?,
        false => Some(hold(yi, &home, By::Merge)?.map_err(runs)?),
    };
    let (plan, goal) = steady(|| plan(root, &home)).map_err(nothing)??;
    let on = git(&home, &["rev-parse", "HEAD"])?;
    let on = on.trim();
    // ponytail: a git before 2.38 cannot tell here; its merge is undone below if it clashes, and
    // writes over a file git ignores that is made after the look at the folder. 2.38 ends both.
    let found = match merge_commits(&home, on, &goal) {
        Ok(found) => Some(found),
        // Not asked again in the folder, where repositories lie.
        Err(why) if too_old(&home, &plan.base).is_none() => {
            return Err(format!("Nothing was merged. {why}").into());
        }
        Err(_) => None,
    };
    let stages = found.iter().flat_map(|found| &found.stages);
    let names: Vec<String> = stages.map(|row| row.path.clone()).collect();
    if !names.is_empty() {
        return Err(clashed(plan, names));
    }
    let Some(held) = held else {
        return Ok(MergeResult {
            plan: Some(plan),
            ..MergeResult::default()
        });
    };
    let range = format!("{on}...{goal}");
    let diff = match &found {
        Some(found) => vec![on, &found.tree],
        None => vec![&*range],
    };
    let incoming = held.incoming(&goal, &diff);
    let incoming = incoming.map_err(|why| format!("Nothing was merged: {why}"))?;
    let words = format!("Merge branch '{}'", plan.branch);
    // Each names what `branch.<name>.mergeOptions` or `merge.autostash` could have turned around.
    let merge = [
        "merge",
        "--no-ff",
        "--commit",
        "--no-squash",
        "--no-autostash",
        "-m",
        &words,
        &goal,
    ];
    // Made here where git can: from 2.38 on its `merge` goes into a repository inside the folder,
    // whose settings an agent may have written, and moving to a commit does not.
    let made = found.as_ref().map(|found| {
        let commit = [
            "commit-tree",
            &found.tree,
            "-p",
            on,
            "-p",
            &goal,
            "-m",
            &words,
        ];
        git(&home, &[&identity(&home)[..], &commit].concat())
    });
    let made = made.transpose()?;
    let args = match &made {
        Some(made) => [
            "merge",
            "--ff-only",
            "--no-squash",
            "--no-autostash",
            "--no-overwrite-ignore",
            made.trim(),
        ]
        .to_vec(),
        None => [&identity(&home)[..], &merge[..]].concat(),
    };
    let (branch, base) = (&plan.branch, &plan.base);
    let files = format!("{} {}", plan.files, plural(plan.files as usize, "file"));
    let said = match held.run(&incoming, &args) {
        Ok(()) => format!("Merged {branch} into {base} in {}: {files}.", plan.home),
        Err(why) => {
            let unmerged = ["-c", "core.quotePath=false", "diff", "--name-only"];
            let unmerged = git(&home, &[&unmerged[..], &["--diff-filter=U"]].concat());
            let names = unmerged.unwrap_or_default();
            let names: Vec<String> = names.lines().map(str::to_owned).collect();
            let left = held.left(&incoming, &why);
            if !names.is_empty() && left.starts_with("Nothing") {
                return Err(clashed(plan, names));
            }
            format!("{branch} was not merged. {left}")
        }
    };
    // A failure names it already where it is what stopped the merge.
    let put_back = held.put_back().filter(|why| !said.contains(why));
    let said = [Some(said), put_back].into_iter().flatten();
    Ok(MergeResult {
        plan: Some(plan),
        said: Some(said.collect::<Vec<_>>().join(" ")),
        ..MergeResult::default()
    })
}
