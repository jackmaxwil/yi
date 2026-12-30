//! A minimal git repo for tests: `main` checked out, one commit, no dependence on
//! global git config. Shared by `#[path]` includes from other crates' test files.

use std::{error::Error, io::Write as _, path::Path};

pub fn init_repo(repo: &Path) -> Result<(), Box<dyn Error>> {
    std::fs::create_dir_all(repo)?;
    git(repo, &["init", "-q", "-b", "main"])?;
    // Written by hand: `git config` twice, then upkeep after each commit, were 9% of the lane tests' 7,051 git runs.
    let mut config = std::fs::OpenOptions::new()
        .append(true)
        .open(repo.join(".git/config"))?;
    config.write_all(
        b"[user]\n\temail = lanes@test\n\tname = lanes\n[maintenance]\n\tauto = false\n",
    )?;
    std::fs::write(repo.join("README.md"), "base\n")?;
    for args in [&["add", "README.md"][..], &["commit", "-qm", "base"][..]] {
        git(repo, args)?;
    }
    Ok(())
}

pub fn git(repo: &Path, args: &[&str]) -> Result<(), Box<dyn Error>> {
    #[expect(clippy::disallowed_methods, reason = "real git is the fixture builder")]
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(())
}
