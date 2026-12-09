//! `yi lanes unlock` on real work trees: a lock goes only when nothing can be holding it.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Child, Output, Stdio};
use std::time::{Duration, Instant};

use crate::repo::{git, init_repo};
use crate::workspace::Workspace;
use crate::yi_bin::yi_command;

type TestResult = Result<(), Box<dyn Error>>;

/// The incident's shape: a linked work tree, whose lock is `.git/worktrees/<name>/index.lock`.
fn lane(tag: &str) -> Result<(Workspace, PathBuf, PathBuf), Box<dyn Error>> {
    let workspace = Workspace::new(tag)?;
    let main = workspace.project();
    init_repo(&main)?;
    let lane = workspace.0.join("lane");
    let path = lane.to_str().ok_or("lane path")?;
    git(&main, &["worktree", "add", "-q", "-b", "lane", path])?;
    let lock = main.join(".git/worktrees/lane/index.lock");
    Ok((workspace, lane, lock))
}

fn plant(lock: &Path, age: Duration) -> TestResult {
    let file = std::fs::File::create(lock)?;
    let written = file.metadata()?.modified()?;
    file.set_modified(written.checked_sub(age).ok_or("clock")?)?;
    Ok(())
}

fn unlock(workspace: &Workspace, tree: &Path) -> Result<(Output, String), Box<dyn Error>> {
    let mut command = yi_command(&workspace.0.join("home"));
    let ran = (command.args(["lanes", "unlock", "--cwd"]).arg(tree))
        .current_dir(tree)
        .output()?;
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr)
    );
    Ok((ran, said))
}

struct Git(Child);

impl Drop for Git {
    fn drop(&mut self) {
        let _gone = self.0.kill();
        let _reaped = self.0.wait();
    }
}

/// A git alive in `tree` until dropped, as one waiting on a hook is; back once a scan sees it.
fn live_git(tree: &Path) -> Result<Git, Box<dyn Error>> {
    #[expect(clippy::disallowed_methods, reason = "real git is the fixture")]
    let mut spawn = std::process::Command::new("git");
    let child = (spawn.args(["hash-object", "--stdin"]).current_dir(tree))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()?;
    let git = Git(child);
    let tree = tree.canonicalize()?;
    let until = Instant::now() + Duration::from_secs(20);
    while Instant::now() < until {
        let rows = yi_tools::cwds_of("git")?;
        if rows.iter().any(|(_, cwd)| cwd.as_deref() == Some(&tree)) {
            return Ok(git);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(format!("no scan saw the git started in {}", tree.display()).into())
}

/// Dies when a git elsewhere on the machine is taken for the holder: lane 16's session saw two
/// commits of other sessions running and had no way to tell the lock was not theirs.
#[test]
fn an_orphaned_lane_lock_is_removed_while_git_runs_in_another_tree() -> TestResult {
    let (workspace, lane, lock) = lane("unlock-orphan")?;
    plant(&lock, Duration::from_secs(60))?;
    let _elsewhere = live_git(&workspace.project())?;
    let (ran, said) = unlock(&workspace, &lane)?;
    assert!(ran.status.success(), "{said}");
    assert!(said.starts_with("removed "), "{said}");
    assert!(!lock.exists(), "{said}");
    git(&lane, &["add", "-A"])?;
    let (again, said) = unlock(&workspace, &lane)?;
    assert!(again.status.success(), "{said}");
    assert!(said.contains("nothing to remove"), "{said}");
    Ok(())
}

/// Dies when the process scan is dropped: the lock of a commit still waiting on its hook goes.
#[test]
fn a_lock_is_left_while_git_runs_in_its_own_tree() -> TestResult {
    let (workspace, lane, lock) = lane("unlock-held")?;
    plant(&lock, Duration::from_secs(60))?;
    let holder = live_git(&lane)?;
    let (ran, said) = unlock(&workspace, &lane)?;
    assert_eq!(ran.status.code(), Some(1), "{said}");
    assert!(said.contains("is left in place: git (pid "), "{said}");
    assert!(lock.exists(), "{said}");
    drop(holder);
    Ok(())
}

/// Dies when age stops counting: a lock just written is its writer's before any hook has forked.
#[test]
fn a_lock_inside_the_age_limit_is_left_and_one_past_it_removed() -> TestResult {
    let workspace = Workspace::new("unlock-age")?;
    let main = workspace.project();
    init_repo(&main)?;
    let lock = main.join(".git/index.lock");
    plant(&lock, Duration::ZERO)?;
    let (ran, said) = unlock(&workspace, &main)?;
    assert_eq!(ran.status.code(), Some(1), "{said}");
    assert!(said.contains("written under 10 s ago"), "{said}");
    assert!(lock.exists(), "{said}");
    plant(&lock, Duration::from_secs(11))?;
    let (ran, said) = unlock(&workspace, &main)?;
    assert!(ran.status.success(), "{said}");
    assert!(!lock.exists(), "{said}");
    Ok(())
}
