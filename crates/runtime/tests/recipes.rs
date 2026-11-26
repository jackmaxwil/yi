//! `yi.recipes` on a real kernel, real trees and a repository git built: the fake host in
//! `python/yi_runtime/tests/test_recipes.py` holds the arithmetic, this holds the verbs it leans on.
use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;

use yi_runtime::{HostRegistry, KernelService, KernelServiceOptions};
use yi_tools::{CancelFlag, KernelBridge};

use crate::git_lane::git;
use crate::scratch::Scratch;
use crate::support;

type TestResult = Result<(), Box<dyn Error>>;

struct Rig {
    _root: Scratch,
    _family: support::Family,
    repo: PathBuf,
    service: Arc<KernelService>,
}

fn rig(tag: &str) -> Result<Rig, Box<dyn Error>> {
    let root = Scratch::new(&format!("yi-recipes-{tag}"))?;
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo)?;
    git(&repo, &["init", "-q", "-b", "main"])?;
    let lines: Vec<String> = (0..40).map(|n| format!("line {n}")).collect();
    std::fs::write(repo.join("lib.txt"), lines.join("\n") + "\n")?;
    std::fs::write(repo.join("flag.txt"), "fine\n")?;
    git(&repo, &["add", "-A"])?;
    git(&repo, &["commit", "-q", "-m", "first"])?;
    let store = support::memory_store("recipes");
    let family = support::family(root.to_path_buf(), repo.clone(), store, Some("true"));
    let mut registry = HostRegistry::default();
    family.host.register(&mut registry);
    registry.register_exec((repo.clone(), None), || None);
    let service = Arc::new(KernelService::new(KernelServiceOptions {
        cwd: repo.clone(),
        home: std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default(),
        session_dir: None,
        family_dir: None,
        host: Arc::new(registry),
        on_restore: None,
        on_boot: None,
        sandbox: None,
        snapshot_key: None,
        per_session_state: false,
        cell_ceiling: None,
    }));
    Ok(Rig {
        _root: root,
        _family: family,
        repo,
        service,
    })
}

impl Rig {
    async fn cell(&self, code: &str) -> Result<String, Box<dyn Error>> {
        let (service, code) = (Arc::clone(&self.service), code.to_owned());
        let outcome = tokio::task::spawn_blocking(move || {
            let cancelled: CancelFlag = Arc::new(|| false);
            KernelBridge::execute_cell(service.as_ref(), &code, "", &cancelled, None)
        })
        .await??;
        Ok(format!("{:?}", outcome.result))
    }

    fn commit(&self, file: &str, text: &str, subject: &str) -> Result<String, Box<dyn Error>> {
        std::fs::write(self.repo.join(file), text)?;
        git(&self.repo, &["commit", "-q", "-am", subject])?;
        Ok(git(&self.repo, &["rev-parse", "HEAD"])?.trim().to_owned())
    }
}

/// Dies with the halving inverted, a probe cut at the wrong commit, or a fork left behind.
#[tokio::test]
#[ignore = "tier-2 journey: `just journeys`"]
async fn bisect_names_the_commit_that_broke_a_check_and_leaves_no_fork() -> TestResult {
    let rig = rig("bisect")?;
    let good = git(&rig.repo, &["rev-parse", "HEAD"])?.trim().to_owned();
    rig.commit("lib.txt", "one\n", "an innocent change")?;
    rig.commit("lib.txt", "two\n", "another")?;
    let broke = rig.commit("flag.txt", "bad\n", "break the flag")?;
    rig.commit("lib.txt", "three\n", "after the break")?;
    rig.commit("lib.txt", "four\n", "and again")?;
    let said = rig
        .cell(&format!(
            "import yi\nb = await yi.recipes.bisect('grep -q fine flag.txt', good='{good}')\nprint('found', b.commit, '|', b.subject, '|', b.changed, '|', b.checks)"
        ))
        .await?;
    assert!(
        said.contains(&format!("found {broke} | break the flag |")),
        "{said}"
    );
    assert!(said.contains("flag.txt"), "what it changed: {said}");
    let trees = git(&rig.repo, &["worktree", "list", "--porcelain"])?;
    assert!(
        !trees.contains("/.yi/forks/"),
        "every probe's fork is gone: {trees}"
    );
    rig.service.dispose().await;
    Ok(())
}

/// Dies with a mutant that is not the change minus one hunk: an uncommitted change that does not
/// reach a fork of a fork, or a hunk that does not come back out, reads as every hunk unnoticed.
#[tokio::test]
#[ignore = "tier-2 journey: `just journeys`"]
async fn refute_returns_only_the_hunk_the_check_does_not_notice() -> TestResult {
    let rig = rig("refute")?;
    let mut lines: Vec<String> = (0..40).map(|n| format!("line {n}")).collect();
    lines[2] = "covered".to_owned();
    lines[30] = "nobody checks this".to_owned();
    std::fs::write(rig.repo.join("lib.txt"), lines.join("\n") + "\n")?;
    let said = rig
        .cell(
            "import yi\nt = await rlm.tree().fork('change')\nr = await yi.recipes.refute(t, 'grep -q covered lib.txt')\nprint('unnoticed', [(row['path'], row['line']) for row in r.unnoticed], '| tried', r.tried, '| untried', r.untried)",
        )
        .await?;
    assert!(
        said.contains("unnoticed [('lib.txt', 28)] | tried 2 | untried []"),
        "{said}"
    );
    rig.service.dispose().await;
    Ok(())
}
