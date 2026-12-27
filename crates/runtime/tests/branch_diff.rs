//! What a lane's branch would land, as the console's Review pane asks the worker for it.
use std::error::Error;
use std::process::Command;

use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

fn git(root: &std::path::Path, args: &[&str]) -> TestResult {
    #[expect(
        clippy::disallowed_methods,
        reason = "the fixture is a real repository, built the way a lane's is"
    )]
    let status = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("git {args:?} failed").into())
    }
}

/// Dies without a base: the review had no view of what the branch would land. Dies too
/// with an uncommitted edit shown as landing, when `/land` pushes commits only.
#[test]
fn the_branch_diff_is_against_the_merge_base_with_main() -> TestResult {
    let dir = Scratch::new("yi-branch-diff")?;
    let root = dir.to_path_buf();
    let git = |args: &[&str]| git(&root, args);
    git(&["init", "-q", "-b", "main"])?;
    std::fs::write(root.join("kept.rs"), "one\n")?;
    git(&["add", "."])?;
    git(&["commit", "-q", "-m", "base"])?;
    git(&["checkout", "-q", "-b", "lane"])?;
    std::fs::write(root.join("kept.rs"), "one\ntwo\n")?;
    git(&["commit", "-q", "-am", "work"])?;
    std::fs::write(root.join("kept.rs"), "one\ntwo\nthree\n")?;
    std::fs::write(root.join("loose.rs"), "new\n")?;
    let branch = yi_runtime::environment::branch_diff(&root).ok_or("no base")?;
    assert_eq!(branch.files, vec![("kept.rs".to_owned(), 1, 0)]);
    assert_eq!(branch.untracked, 1);
    assert!(branch.patch.contains("+two"), "{}", branch.patch);
    assert!(!branch.patch.contains("+three"), "{}", branch.patch);
    Ok(())
}

/// Dies when a far client asking for the working tree is shown only the commits: the agent's
/// uncommitted edit is the change it came to see, and the answer says which diff it is.
#[test]
fn a_worktree_diff_carries_the_uncommitted_edit_and_says_so() -> TestResult {
    let dir = Scratch::new("yi-branch-diff-worktree")?;
    let root = dir.to_path_buf();
    let git = |args: &[&str]| git(&root, args);
    git(&["init", "-q", "-b", "main"])?;
    std::fs::write(root.join("kept.rs"), "one\n")?;
    git(&["add", "."])?;
    git(&["commit", "-q", "-m", "base"])?;
    git(&["checkout", "-q", "-b", "lane"])?;
    std::fs::write(root.join("kept.rs"), "one\ntwo\n")?;
    git(&["commit", "-q", "-am", "work"])?;
    std::fs::write(root.join("kept.rs"), "one\ntwo\nthree\n")?;
    std::fs::write(root.join("loose.rs"), "new\n")?;
    let tree = yi_runtime::environment::branch_diff_of(&root, true).ok_or("no base")?;
    assert_eq!(tree.files, vec![("kept.rs".to_owned(), 2, 0)]);
    assert!(tree.patch.contains("+three"), "{}", tree.patch);
    assert!(tree.worktree && tree.untracked == 1);
    let committed = serde_json::to_value(yi_runtime::environment::branch_diff(&root))?;
    assert_eq!(
        committed.get("worktree"),
        None,
        "a committed diff is written as before"
    );
    Ok(())
}

/// Dies when a far client gets only git's display spelling: a file named `a => b`, a rename
/// under `d{1}/`, a copy and a binary file are each sent as `-z` wrote them, and only on ask.
#[test]
fn a_worktree_diff_sends_the_names_and_counts_as_git_wrote_them() -> TestResult {
    let dir = Scratch::new("yi-branch-diff-z")?;
    let root = dir.to_path_buf();
    let git = |args: &[&str]| git(&root, args);
    let lines: String = (1..=12).map(|n| format!("line {n}\n")).collect();
    git(&["init", "-q", "-b", "main"])?;
    std::fs::create_dir(root.join("d{1}"))?;
    std::fs::write(root.join("d{1}/x.txt"), lines.replace("line", "row"))?;
    std::fs::write(root.join("seed.rs"), &lines)?;
    std::fs::write(root.join("pic.bin"), [0u8, 1, 2, 0])?;
    git(&["add", "."])?;
    git(&["commit", "-q", "-m", "base"])?;
    git(&["checkout", "-q", "-b", "lane"])?;
    git(&["config", "diff.renames", "copies"])?;
    git(&["mv", "d{1}/x.txt", "d{1}/y.txt"])?;
    std::fs::write(root.join("a => b"), "odd\n")?;
    std::fs::write(root.join("copy.rs"), &lines)?;
    std::fs::write(root.join("seed.rs"), format!("{lines}more\n"))?;
    std::fs::write(root.join("pic.bin"), [0u8, 3, 4, 0])?;
    git(&["add", "-A"])?;
    git(&["commit", "-q", "-m", "work"])?;
    let tree = yi_runtime::environment::branch_diff_of(&root, true).ok_or("no base")?;
    let numstat = tree.numstat_z.ok_or("no numstat")?;
    for record in [
        "1\t0\ta => b\0",
        "-\t-\tpic.bin\0",
        "0\t0\t\0d{1}/x.txt\0d{1}/y.txt\0",
    ] {
        assert!(numstat.contains(record), "{record:?} in {numstat:?}");
    }
    let status = tree.name_status_z.ok_or("no name status")?;
    assert!(status.contains("\0seed.rs\0copy.rs\0"), "{status:?}");
    assert!(
        status.starts_with('C') || status.contains("\0C"),
        "{status:?}"
    );
    let committed = yi_runtime::environment::branch_diff(&root).ok_or("no base")?;
    assert_eq!((committed.numstat_z, committed.name_status_z), (None, None));
    Ok(())
}

/// Dies with an untracked count cut at the 30,000-byte listing cap and sent as if whole.
#[test]
fn an_untracked_count_cut_at_its_cap_says_it_is_a_floor() -> TestResult {
    let dir = Scratch::new("yi-branch-diff-untracked")?;
    let root = dir.to_path_buf();
    let git = |args: &[&str]| git(&root, args);
    git(&["init", "-q", "-b", "main"])?;
    std::fs::write(root.join("seed.rs"), "seed\n")?;
    git(&["add", "."])?;
    git(&["commit", "-q", "-m", "base"])?;
    let whole = yi_runtime::environment::branch_diff_of(&root, true).ok_or("no base")?;
    assert!(!whole.untracked_cut);
    let name = "n".repeat(96);
    for n in 0..400 {
        std::fs::write(root.join(format!("{name}{n:03}")), "")?;
    }
    let cut = yi_runtime::environment::branch_diff_of(&root, true).ok_or("no base")?;
    assert!(
        cut.untracked_cut && cut.untracked < 400,
        "{} untracked",
        cut.untracked
    );
    Ok(())
}

/// Dies with a big branch cut mid-hunk by a 30 KB capture, its middle silently gone; a patch
/// over the cap ends on a whole file and says so, at the cap and one byte under it.
#[test]
fn a_big_branch_diff_is_whole_and_a_cut_one_ends_on_a_file_and_says_so() -> TestResult {
    let dir = Scratch::new("yi-branch-diff-big")?;
    let root = dir.to_path_buf();
    let git = |args: &[&str]| git(&root, args);
    git(&["init", "-q", "-b", "main"])?;
    std::fs::write(root.join("seed.rs"), "seed\n")?;
    git(&["add", "."])?;
    git(&["commit", "-q", "-m", "base"])?;
    git(&["checkout", "-q", "-b", "lane"])?;
    let body: String = (0..2_000)
        .map(|line| format!("let row_{line} = \"é{line}\";\n"))
        .collect();
    for name in ["a.rs", "b.rs", "c.rs"] {
        std::fs::write(root.join(name), &body)?;
    }
    git(&["add", "."])?;
    git(&["commit", "-q", "-m", "work"])?;
    let whole = yi_runtime::environment::branch_diff(&root).ok_or("no base")?;
    assert_eq!(whole.files.len(), 3);
    assert!(whole.patch.len() > 60_000, "{}", whole.patch.len());
    assert_eq!(whole.patch.matches("diff --git ").count(), 3);
    assert!(!whole.patch.contains("omitted") && !whole.patch.contains("[…"));
    let at_cap =
        yi_runtime::environment::branch_diff_capped(&root, whole.patch.len()).ok_or("no base")?;
    assert_eq!(at_cap.patch, whole.patch);
    let cut = yi_runtime::environment::branch_diff_capped(&root, whole.patch.len() - 1)
        .ok_or("no base")?;
    let (kept, notice) = cut.patch.rsplit_once("[… ").ok_or("no cut row")?;
    assert!(whole.patch.starts_with(kept), "the cut keeps a prefix");
    assert!(
        whole
            .patch
            .get(kept.len()..)
            .is_some_and(|rest| rest.starts_with("diff --git "))
    );
    assert!(
        notice.starts_with(&format!(
            "2 of 3 files shown: the review's patch cap is {} bytes",
            whole.patch.len() - 1
        )),
        "{notice}"
    );
    Ok(())
}

/// Dies with a chat's Changes showing commits from before it began, every commit of a long history
/// at once with no word of the rest, or a pressed commit whose diff is not its own.
#[test]
fn commits_since_a_time_come_a_page_at_a_time_with_their_patch() -> TestResult {
    let dir = Scratch::new("yi-commits-page")?;
    let root = dir.to_path_buf();
    let git = |args: &[&str]| git(&root, args);
    git(&["init", "-q", "-b", "main"])?;
    let page = yi_runtime::environment::COMMITS_PAGE;
    for n in 0..=page + 1 {
        std::fs::write(root.join("count.txt"), format!("{n}\n"))?;
        git(&["add", "."])?;
        let date = format!("--date=@{}", 1_000_000 + n * 60);
        #[expect(
            clippy::disallowed_methods,
            reason = "the committer date sets when a commit was made"
        )]
        let made = Command::new("git")
            .arg("-C")
            .arg(&root)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(["commit", "-q", &date, "-m", &format!("count {n}")])
            .env(
                "GIT_COMMITTER_DATE",
                format!("@{} +0000", 1_000_000 + n * 60),
            )
            .status()?;
        if !made.success() {
            return Err("git commit failed".into());
        }
    }
    let all = yi_runtime::environment::commits(&root, None, 0).ok_or("no log")?;
    assert_eq!(
        (all.commits.len(), all.more),
        (page, true),
        "a page, and more to come"
    );
    let newest = all.commits.first().ok_or("no commit")?;
    let subject = format!("count {}", page + 1);
    assert_eq!(
        (newest.subject.as_str(), newest.files.as_slice()),
        (subject.as_str(), ["count.txt".to_owned()].as_slice())
    );
    let rest = yi_runtime::environment::commits(&root, None, page as u64).ok_or("no log")?;
    assert_eq!(
        (rest.commits.len(), rest.more),
        (2, false),
        "the page after it"
    );
    let since = (1_000_000 + 50 * 60) * 1000;
    let recent = yi_runtime::environment::commits(&root, Some(since), 0).ok_or("no log")?;
    let said: Vec<&str> = recent.commits.iter().map(|c| c.subject.as_str()).collect();
    assert_eq!(
        said,
        [format!("count {}", page + 1), format!("count {page}")],
        "only since then"
    );
    let patch = yi_runtime::environment::commit_patch(&root, &newest.sha).ok_or("no patch")?;
    assert!(
        patch.contains(&format!("-{page}\n+{}", page + 1)),
        "{patch}"
    );
    for name in ["HEAD; rm -rf", "HEAD", "--output=leak.txt"] {
        let shown = yi_runtime::environment::commit_patch(&root, name);
        assert_eq!(shown, None, "{name} is not a hash");
    }
    Ok(())
}

/// Dies with a branch's commit not marked ahead, or main's commit marked ahead: the host marks
/// each commit by the same base-to-HEAD range the lane's tree state counts.
#[test]
fn a_commit_on_the_branch_past_main_is_ahead_in_the_hosts_listing() -> TestResult {
    let dir = Scratch::new("yi-commits-ahead")?;
    let root = dir.to_path_buf();
    let git = |args: &[&str]| git(&root, args);
    git(&["init", "-q", "-b", "main"])?;
    std::fs::write(root.join("a.rs"), "one\n")?;
    git(&["add", "."])?;
    git(&["commit", "-q", "-m", "on main"])?;
    git(&["checkout", "-q", "-b", "yi/lane"])?;
    std::fs::write(root.join("a.rs"), "one\ntwo\n")?;
    git(&["commit", "-q", "-am", "lane work"])?;
    let listed = yi_runtime::environment::commits(&root, None, 0).ok_or("no log")?;
    let said: Vec<(&str, bool)> = listed
        .commits
        .iter()
        .map(|c| (c.subject.as_str(), c.ahead))
        .collect();
    assert_eq!(said, [("lane work", true), ("on main", false)]);
    Ok(())
}

/// Dies with a commit's patch past the cap sent whole, or cut with no word of the rest: a pressed
/// commit's diff stops at 4 MiB under a row naming the cap and the command that shows it all.
#[test]
fn a_commit_patch_past_its_cap_is_cut_under_a_row_naming_the_rest() -> TestResult {
    let dir = Scratch::new("yi-commit-cap")?;
    let root = dir.to_path_buf();
    let git = |args: &[&str]| git(&root, args);
    git(&["init", "-q", "-b", "main"])?;
    let line = "x".repeat(99) + "\n";
    std::fs::write(root.join("big.txt"), line.repeat(50_000))?;
    git(&["add", "."])?;
    git(&["commit", "-q", "-m", "big"])?;
    let listed = yi_runtime::environment::commits(&root, None, 0).ok_or("no log")?;
    let sha = &listed.commits.first().ok_or("no commit")?.sha;
    let patch = yi_runtime::environment::commit_patch(&root, sha).ok_or("no patch")?;
    let cap = 4 << 20;
    assert!(patch.len() < cap + 200, "{} bytes", patch.len());
    let last = patch.lines().last().unwrap_or_default();
    let said = format!(
        "[… the patch is cut at its cap of {cap} bytes; `git show {sha}` on the host has the rest]"
    );
    assert_eq!(last, said);
    Ok(())
}

/// Dies with "N untracked files not shown" over a file the agent made and never added: a far
/// client sees each one as a new file, with its lines.
#[test]
fn a_worktree_diff_shows_each_untracked_file_as_new() -> TestResult {
    let dir = Scratch::new("yi-branch-diff-untracked")?;
    let root = dir.to_path_buf();
    let git = |args: &[&str]| git(&root, args);
    git(&["init", "-q", "-b", "main"])?;
    std::fs::write(root.join("kept.rs"), "one\n")?;
    git(&["add", "."])?;
    git(&["commit", "-q", "-m", "base"])?;
    std::fs::write(root.join("notes.md"), "# Notes\nfirst\n")?;
    std::fs::write(root.join("blob.bin"), [0_u8, 1, 2])?;
    let diff = yi_runtime::environment::branch_diff_of(&root, true).ok_or("no base")?;
    let patch = diff.untracked_patch.ok_or("no untracked patch")?;
    assert!(
        patch.contains("+++ b/notes.md\n@@ -0,0 +1,2 @@\n+# Notes\n+first\n"),
        "{patch}"
    );
    assert!(
        patch.contains("Binary files /dev/null and b/blob.bin differ"),
        "{patch}"
    );
    let committed = yi_runtime::environment::branch_diff(&root).ok_or("no base")?;
    assert_eq!(
        committed.untracked_patch, None,
        "the commits-only diff stays commits only"
    );
    Ok(())
}

/// Dies with the outside file's bytes in the patch: git lists an untracked link by its own name,
/// and a far client would be sent what the link points at.
#[test]
fn an_untracked_link_to_a_file_outside_the_checkout_is_not_read() -> TestResult {
    let dir = Scratch::new("yi-branch-diff-link")?;
    let root = dir.to_path_buf();
    let outside = Scratch::new("yi-branch-diff-link-outside")?;
    let secret = outside.to_path_buf().join("secret.txt");
    std::fs::write(&secret, "TOP-SECRET\n")?;
    let git = |args: &[&str]| git(&root, args);
    git(&["init", "-q", "-b", "main"])?;
    std::fs::write(root.join("kept.rs"), "one\n")?;
    git(&["add", "."])?;
    git(&["commit", "-q", "-m", "base"])?;
    std::os::unix::fs::symlink(&secret, root.join("link.txt"))?;
    let diff = yi_runtime::environment::branch_diff_of(&root, true).ok_or("no base")?;
    let patch = diff.untracked_patch.ok_or("no untracked patch")?;
    assert!(patch.contains("b/link.txt"), "{patch}");
    assert!(!patch.contains("TOP-SECRET"), "{patch}");
    Ok(())
}

/// Dies with both hunks put back, or with a hunk that changed since it was shown put back: a
/// revert from a far client takes the one hunk it names by its lines, and only while they hold.
#[test]
fn a_revert_puts_back_the_one_hunk_its_lines_name() -> TestResult {
    let dir = Scratch::new("yi-branch-diff-revert")?;
    let (home, root) = (dir.join("home"), dir.join("repo"));
    std::fs::create_dir_all(&root)?;
    let git = |args: &[&str]| git(&root, args);
    let twelve: Vec<String> = (1..=12).map(|n| n.to_string()).collect();
    git(&["init", "-q", "-b", "main"])?;
    std::fs::write(root.join("a.rs"), twelve.join("\n") + "\n")?;
    git(&["add", "."])?;
    git(&["commit", "-q", "-m", "base"])?;
    let mut edited = twelve.clone();
    edited[0] = "uno".to_owned();
    edited[11] = "doce".to_owned();
    std::fs::write(root.join("a.rs"), edited.join("\n") + "\n")?;
    let stale = "-1\n+one\n 2\n 3\n 4";
    let refused = yi_runtime::environment::revert_hunk(&home, &root, "a.rs", stale);
    assert!(
        refused.is_err_and(|why| why.contains("changed since")),
        "a stale hunk refused"
    );
    yi_runtime::environment::revert_hunk(&home, &root, "a.rs", "-1\n+uno\n 2\n 3\n 4")?;
    let now = std::fs::read_to_string(root.join("a.rs"))?;
    assert!(
        now.starts_with("1\n2\n") && now.ends_with("11\ndoce\n"),
        "{now}"
    );
    Ok(())
}

/// Dies with a phone that cannot bring a checkout's work home, or one told to merge work that
/// is not committed: the plan names what a merge takes, and the merge lands it in the project.
#[test]
fn a_checkouts_branch_merges_into_its_project_folder() -> TestResult {
    let dir = Scratch::new("yi-branch-diff-merge")?;
    let home = dir.to_path_buf();
    let lane = home.with_file_name(format!("{}-lane", home.display()));
    git(&home, &["init", "-q", "-b", "main"])?;
    std::fs::write(home.join("a.rs"), "one\n")?;
    git(&home, &["add", "."])?;
    git(&home, &["commit", "-q", "-m", "base"])?;
    let text = lane.to_str().ok_or("a path that is not text")?;
    git(&home, &["worktree", "add", "-q", "-b", "yi/0f3e", text])?;
    std::fs::write(lane.join("a.rs"), "one\ntwo\n")?;
    let kept = Scratch::new("yi-branch-diff-home")?;
    let merge = |dry: bool| {
        let asked = yi_types::lane::MergeParams {
            dry,
            ..Default::default()
        };
        yi_runtime::environment::merge(&kept, &lane, &asked)
    };
    let waiting = merge(true);
    assert!(waiting.uncommitted && waiting.plan.is_none(), "{waiting:?}");
    git(&lane, &["commit", "-q", "-am", "work"])?;
    let plan = merge(true).plan.ok_or("no plan")?;
    assert_eq!(
        (
            plan.branch.as_str(),
            plan.base.as_str(),
            plan.commits,
            plan.files
        ),
        ("yi/0f3e", "main", 1, 1)
    );
    assert_eq!(
        std::fs::read_to_string(home.join("a.rs"))?,
        "one\n",
        "a dry run merges nothing"
    );
    let merged = merge(false);
    let said = merged.said.ok_or("the merge said nothing")?;
    assert!(said.starts_with("Merged yi/0f3e into main"), "{said}");
    assert_eq!(std::fs::read_to_string(home.join("a.rs"))?, "one\ntwo\n");
    let _ = std::fs::remove_dir_all(&lane);
    Ok(())
}

/// Dies with an untracked patch past its cap sent whole, or cut with no row saying so: a phone
/// sees new files up to the cap and a row naming the cut.
#[test]
fn an_untracked_patch_past_its_cap_ends_on_a_cut_row() -> TestResult {
    let dir = Scratch::new("yi-untracked-cap")?;
    let root = dir.to_path_buf();
    let git = |args: &[&str]| git(&root, args);
    git(&["init", "-q", "-b", "main"])?;
    std::fs::write(root.join("a.rs"), "one\n")?;
    git(&["add", "."])?;
    git(&["commit", "-q", "-m", "base"])?;
    std::fs::write(root.join("big.txt"), "x".repeat(5 << 20))?;
    let diff = yi_runtime::environment::branch_diff_of(&root, true).ok_or("no base")?;
    let patch = diff.untracked_patch.ok_or("no untracked patch")?;
    let cap = 4 << 20;
    assert!(patch.len() < cap + 200, "{} bytes", patch.len());
    let last = patch.lines().last().unwrap_or_default();
    assert!(
        last.starts_with(&format!(
            "[… 0 of 1 untracked files shown: the patch cap is {cap} bytes"
        )),
        "{last}"
    );
    Ok(())
}
