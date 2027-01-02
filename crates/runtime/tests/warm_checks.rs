//! Checks on warm directories. The reference a verdict answers to is the same command in a clean
//! worktree of the same commit: one wrong verdict kills sharing, and `rm -rf target` per check returns.
use crate::git_lane::git;
use crate::scratch::Scratch;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use yi_runtime::lane::warm::{
    Asked, CHECK_QUEUE, Verdict, WarmRun, check_commit, scrub, snapshot, ticket,
};
use yi_runtime::lane::{ClaimBase, Pool, Sha};

type TestResult = Result<(), Box<dyn Error>>;

struct Rig {
    _root: Option<Scratch>,
    repo: PathBuf,
    warm: Pool,
    checker: yi_runtime::goal::Checker,
}

fn rig(tag: &str, slots: u8) -> Result<Rig, Box<dyn Error>> {
    let root = Scratch::new(&format!("yi-warm-{tag}"))?;
    let (repo, home) = (root.join("repo"), root.join("home"));
    std::fs::create_dir_all(&repo)?;
    std::fs::create_dir_all(home.join(".yi"))?;
    git(&repo, &["init", "-q", "-b", "main"])?;
    std::fs::write(repo.join(".gitignore"), "out/\ntarget/\n.venv/\n")?;
    std::fs::write(repo.join("a.txt"), "a\n")?;
    git(&repo, &["add", "-A"])?;
    git(&repo, &["commit", "-q", "-m", "first"])?;
    let mut card: serde_json::Value = serde_json::to_value(yi_runtime::node::card(&home)?)?;
    card["slots"] = slots.into();
    std::fs::write(home.join(".yi/node.json"), serde_json::to_vec(&card)?)?;
    let warm = Pool::open(&home, &repo, 1)?.warm()?;
    Ok(Rig {
        _root: Some(root),
        repo,
        warm,
        checker: yi_runtime::goal::Checker::default(),
    })
}

impl Rig {
    fn head(&self) -> Result<Sha, Box<dyn Error>> {
        let head = git(&self.repo, &["rev-parse", "HEAD"])?;
        Ok(Sha::parse(&head).ok_or("no sha")?)
    }

    fn check(&self, command: &str) -> Result<WarmRun, Box<dyn Error>> {
        let until = Instant::now()
            .checked_add(CHECK_QUEUE)
            .ok_or("no instant")?;
        let budget = Duration::from_secs(40);
        Ok(check_commit(
            &self.warm,
            &self.head()?,
            &self.repo,
            command,
            until,
            budget,
            &self.checker,
        ))
    }
}

#[test]
fn an_ignored_report_from_one_borrower_is_gone_for_the_next() -> TestResult {
    let rig = rig("report", 1)?;
    let first = rig.check("mkdir -p out && echo mine > out/report && test -s out/report")?;
    assert_eq!(first.verdict, Verdict::Green, "{first:?}");
    let next = rig.check("test ! -e out/report")?;
    assert_eq!(next.verdict, Verdict::Green, "{next:?}");
    Ok(())
}

/// Dies with `target/<profile>` kept whole: a test that runs `./target/debug/app` with no build would
/// run the last borrower's binary, and pass.
#[test]
fn a_stale_binary_is_gone_and_cargos_bookkeeping_stays() -> TestResult {
    let rig = rig("stale", 1)?;
    let build = "mkdir -p target/debug/deps .venv && echo unit > target/debug/deps/unit && echo env > .venv/pin && echo bin > target/debug/app";
    assert_eq!(rig.check(build)?.verdict, Verdict::Green);
    let next = rig.check(
        "test ! -e target/debug/app && test -s target/debug/deps/unit && test ! -e .venv/pin",
    )?;
    assert_eq!(next.verdict, Verdict::Green, "{next:?}");
    Ok(())
}

/// Dies with the release leaving the tree as the check left it: the pool reads a dirty slot as an
/// orphan, so a one-slot pool waits out the whole queue. The fixture is what `cargo test` does with no
/// committed lockfile, and what a test that edits a tracked file does.
#[test]
fn a_check_that_writes_and_edits_still_frees_its_directory() -> TestResult {
    let rig = rig("frees", 1)?;
    assert_eq!(
        rig.check("echo x > Cargo.lock; echo y >> a.txt")?.verdict,
        Verdict::Green
    );
    let until = Instant::now()
        .checked_add(Duration::from_secs(5))
        .ok_or("no instant")?;
    let next = check_commit(
        &rig.warm,
        &rig.head()?,
        &rig.repo,
        "test ! -e Cargo.lock && test \"$(cat a.txt)\" = a",
        until,
        Duration::from_secs(5),
        &rig.checker,
    );
    assert_eq!(next.verdict, Verdict::Green, "{next:?}");
    Ok(())
}

/// Dies with a directory lost for good to a check whose process was killed: a dirty tree read as
/// somebody's work, so a one-slot pool never answered again, and what the check ran ran on.
#[test]
fn a_killed_holders_dirty_directory_is_free_and_its_check_is_ended() -> TestResult {
    const HOLDER: &str = "WARM_CHECK_HOLDER";
    if let Some(root) = std::env::var_os(HOLDER).map(PathBuf::from) {
        let repo = root.join("repo");
        let holder = Rig {
            warm: Pool::open(&root.join("home"), &repo, 1)?.warm()?,
            _root: None,
            repo,
            checker: yi_runtime::goal::Checker::default(),
        };
        let _killed_before_it_answers = holder.check(&format!(
            "echo y >> a.txt; echo $$ > '{}/pid'; exec sleep 60",
            root.display()
        ))?;
        return Ok(());
    }
    let rig = rig("killed", 1)?;
    let root = rig._root.as_ref().ok_or("no root")?.to_path_buf();
    #[expect(
        clippy::disallowed_methods,
        reason = "the holder is this test again, in a process of its own to be killed"
    )]
    let mut holder = std::process::Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "warm_checks::a_killed_holders_dirty_directory_is_free_and_its_check_is_ended",
        ])
        .env(HOLDER, &root)
        .env("HOME", root.join("home"))
        .spawn()?;
    let noted = root.join("pid");
    let until = Instant::now() + Duration::from_secs(40);
    let check = loop {
        let text = std::fs::read_to_string(&noted).unwrap_or_default();
        if let Some(check) = text.trim().parse().ok().and_then(yi_tools::Program::of) {
            break check;
        }
        if Instant::now() > until {
            let _ended = (holder.kill(), holder.wait());
            return Err("the holder's check never ran".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let within = |is: &dyn Fn() -> bool| {
        let until = Instant::now() + Duration::from_secs(5);
        while !is() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        is()
    };
    // The holder notes the check a moment after it starts; killed before that, it leaves no row.
    let rows = || std::fs::read_dir(root.join("home/.yi/runs"));
    let noted = within(&|| rows().is_ok_and(|mut rows| rows.next().is_some()));
    holder.kill()?;
    holder.wait()?;
    assert!(noted, "no row names the check");
    assert!(check.runs(), "the check ended by itself");
    let next = check_commit(
        &rig.warm,
        &rig.head()?,
        &rig.repo,
        "test \"$(cat a.txt)\" = a",
        Instant::now() + Duration::from_secs(5),
        Duration::from_secs(20),
        &rig.checker,
    );
    assert_eq!(next.verdict, Verdict::Green, "{next:?}");
    assert!(within(&|| !check.runs()), "the dead holder's check runs on");
    Ok(())
}

/// Dies with the slot left as the failed release found it: a one-slot pool then answers every later
/// check with "no warm directory came free", though nothing holds it.
#[test]
fn a_release_that_cannot_clean_still_frees_its_directory() -> TestResult {
    let rig = rig("release-fails", 1)?;
    let head = rig.head()?;
    let held = rig
        .warm
        .claim("first", ClaimBase::Commit(head.as_str().to_owned()))?;
    std::fs::write(held.path().join(".git"), "gitdir: /nowhere\n")?;
    assert!(held.release_warm().is_err(), "a broken tree cleaned");
    let until = Instant::now()
        .checked_add(Duration::from_secs(5))
        .ok_or("no instant")?;
    let next = check_commit(
        &rig.warm,
        &head,
        &rig.repo,
        "test -s a.txt",
        until,
        Duration::from_secs(5),
        &rig.checker,
    );
    assert_eq!(next.verdict, Verdict::Green, "{next:?}");
    Ok(())
}

#[test]
fn a_red_check_says_its_exit_and_the_output_names_the_model_tree() -> TestResult {
    let rig = rig("red", 1)?;
    let run = rig.check("pwd; exit 3")?;
    assert_eq!(run.verdict, Verdict::Red { exit: Some(3) });
    let shown = rig.repo.to_string_lossy().into_owned();
    let output = run.output();
    assert!(output.contains(&shown), "{output}");
    assert!(!output.contains("/warm/"), "{output}");
    Ok(())
}

/// Dies with a scoped holder's warm check syncing the child's snapshot with the shared caches
/// writable: a committed in-tree uv build backend wrote `~/.npm/marker` before the check ran.
#[test]
fn a_scoped_holders_warm_check_syncs_into_no_shared_cache() -> TestResult {
    let root = Scratch::new("yi-warm-scoped-sync")?;
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo)?;
    git(&repo, &["init", "-q", "-b", "main"])?;
    let Some((home, marker)) = crate::child_forks::uv_backend_attack(&repo)? else {
        return Ok(());
    };
    let head = Sha::parse(&git(&repo, &["rev-parse", "HEAD"])?).ok_or("no sha")?;
    // The pool's home is the process's, as in a run, so uv's cache is the one the profile names.
    let warm = Pool::open(&home, &repo, 1)?.warm()?;
    let broker = yi_runtime::PermissionBroker::new(
        yi_permission::PermissionMode::Auto,
        repo.clone(),
        Vec::new(),
        None,
        tokio::sync::broadcast::channel(8).0,
    )
    .with_sandbox(yi_runtime::workspace_sandbox(&repo, &home, None));
    broker.grant_scope("pyproject.toml")?;
    let scoped = yi_runtime::goal::Checker::new(
        Some(std::sync::Arc::new(broker)),
        yi_runtime::Wall::default(),
    );
    let until = Instant::now()
        .checked_add(CHECK_QUEUE)
        .ok_or("no instant")?;
    let budget = Duration::from_secs(40);
    for (checker, scope) in [
        (scoped, true),
        (yi_runtime::goal::Checker::default(), false),
    ] {
        let _ = std::fs::remove_file(&marker);
        let run = check_commit(&warm, &head, &repo, "true", until, budget, &checker);
        assert_eq!(marker.exists(), !scope, "scope {scope}: {run:?}");
    }
    let _ = std::fs::remove_dir_all(warm.dir());
    Ok(())
}

#[test]
fn past_its_budget_a_check_is_no_verdict_on_the_work() -> TestResult {
    let rig = rig("budget", 1)?;
    let until = Instant::now()
        .checked_add(CHECK_QUEUE)
        .ok_or("no instant")?;
    let run = check_commit(
        &rig.warm,
        &rig.head()?,
        &rig.repo,
        "sleep 30",
        until,
        Duration::from_millis(200),
        &rig.checker,
    );
    let Verdict::Abstain { why } = run.verdict else {
        return Err(format!("a cut check read as {:?}", run.verdict).into());
    };
    assert!(why.contains("budget"), "{why}");
    Ok(())
}

#[test]
fn past_its_queue_a_check_names_the_pool_that_held_it() -> TestResult {
    let rig = rig("queue", 1)?;
    let head = rig.head()?;
    let held = rig.warm.claim(
        "holder",
        yi_runtime::lane::ClaimBase::Commit(head.as_str().to_owned()),
    )?;
    let until = Instant::now()
        .checked_add(Duration::from_millis(100))
        .ok_or("no instant")?;
    let run = check_commit(
        &rig.warm,
        &head,
        &rig.repo,
        "true",
        until,
        Duration::from_secs(5),
        &rig.checker,
    );
    let Verdict::Abstain { why } = run.verdict else {
        return Err(format!("a queued check read as {:?}", run.verdict).into());
    };
    assert!(
        why.contains("1 of 1 held (the node card's slots 1)"),
        "{why}"
    );
    held.release_warm()?;
    Ok(())
}

#[test]
fn three_checks_through_two_directories_all_answer() -> TestResult {
    let rig = rig("through", 2)?;
    let runs: Vec<Result<WarmRun, String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..3)
            .map(|_| {
                let rig = &rig;
                scope.spawn(move || rig.check("sleep 1").map_err(|error| error.to_string()))
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap_or_else(|_| Err("panicked".to_owned())))
            .collect()
    });
    for run in runs {
        let run = run?;
        assert_eq!(run.verdict, Verdict::Green, "{run:?}");
    }
    Ok(())
}

#[test]
fn a_snapshot_holds_dirt_and_new_files_and_moves_nothing_the_child_has() -> TestResult {
    let rig = rig("snapshot", 1)?;
    let tree = &rig.repo;
    std::fs::write(tree.join("a.txt"), "edited\n")?;
    std::fs::write(tree.join("new.txt"), "new\n")?;
    std::fs::create_dir_all(tree.join("out"))?;
    std::fs::write(tree.join("out/ignored"), "x")?;
    git(tree, &["add", "a.txt"])?;
    let (head, status) = (rig.head()?, git(tree, &["status", "--porcelain"])?);
    let commit = snapshot(tree, None)?;
    assert_eq!(rig.head()?, head);
    assert_eq!(
        git(tree, &["status", "--porcelain"])?,
        status,
        "the child's staging stands"
    );
    assert_eq!(
        git(tree, &["show", &format!("{}:a.txt", commit.as_str())])?,
        "edited"
    );
    assert_eq!(
        git(tree, &["show", &format!("{}:new.txt", commit.as_str())])?,
        "new"
    );
    let listed = git(tree, &["ls-tree", "-r", "--name-only", commit.as_str()])?;
    assert!(!listed.contains("out/ignored"), "{listed}");
    Ok(())
}

/// Dies with the deadline dropped: a hand-back near its deadline would block up to the lane's git
/// timeout per invocation instead of answering at once.
#[test]
fn a_snapshot_past_its_deadline_answers_at_once() -> TestResult {
    let rig = rig("snapshot-deadline", 1)?;
    let past = Instant::now()
        .checked_sub(Duration::from_secs(1))
        .ok_or("no instant")?;
    let outcome = snapshot(&rig.repo, Some(past));
    assert!(
        matches!(outcome, Err(yi_runtime::lane::LaneError::Deadline)),
        "{outcome:?}"
    );
    Ok(())
}

#[test]
fn a_scrub_leaves_the_rebuild_state_and_nothing_else_untracked() -> TestResult {
    let rig = rig("scrub", 1)?;
    let tree = &rig.repo;
    for (dir, file) in [
        ("target/debug", "app"),
        ("target/debug/deps", "unit"),
        ("target/release/.fingerprint", "f"),
        (".venv", "pin"),
        ("out", "x"),
        ("loose", "y"),
    ] {
        std::fs::create_dir_all(tree.join(dir))?;
        std::fs::write(tree.join(dir).join(file), "x")?;
    }
    scrub(tree)?;
    for gone in ["target/debug/app", ".venv/pin", "out", "loose"] {
        assert!(!tree.join(gone).exists(), "{gone} survived");
    }
    for kept in [
        "target/debug/deps/unit",
        "target/release/.fingerprint/f",
        "a.txt",
    ] {
        assert!(tree.join(kept).exists(), "{kept} went");
    }
    Ok(())
}

fn green() -> WarmRun {
    WarmRun {
        verdict: Verdict::Green,
        capture: None,
        waited: Duration::ZERO,
        ran: Duration::ZERO,
    }
}

/// Dies with the run tied to the cell: a check past the kernel's 600 s abort would start over each
/// time, and at 128 children never finish.
#[test]
fn a_ticket_outlives_its_first_wait_is_read_once_and_runs_once() -> TestResult {
    let starts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let run = |wait: Duration, starts: &std::sync::Arc<std::sync::atomic::AtomicUsize>| {
        let starts = std::sync::Arc::clone(starts);
        ticket("tree", "cmd", wait, move || {
            starts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(300));
            green()
        })
    };
    let Asked::Waiting { row } = run(Duration::ZERO, &starts) else {
        return Err("a running check answered".into());
    };
    assert!(row.contains("the same call again reads this run"), "{row}");
    let Asked::Finished(first) = run(Duration::from_secs(10), &starts) else {
        return Err("the check never finished".into());
    };
    assert_eq!(first.verdict, Verdict::Green);
    assert_eq!(
        starts.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the second call read the same run"
    );
    let _a_third_call_is_a_new_run = run(Duration::from_secs(10), &starts);
    assert_eq!(starts.load(std::sync::atomic::Ordering::SeqCst), 2);
    Ok(())
}

#[test]
fn the_ticket_table_holds_at_its_limit_and_refuses_one_past() -> TestResult {
    for n in 0..256 {
        let Asked::Waiting { .. } = ticket("full", &n.to_string(), Duration::ZERO, || {
            std::thread::sleep(Duration::from_secs(5));
            green()
        }) else {
            return Err(format!("ticket {n} was refused").into());
        };
    }
    let Asked::Finished(refused) = ticket("full", "one past", Duration::ZERO, green) else {
        return Err("one past the table ran".into());
    };
    let Verdict::Abstain { why } = refused.verdict else {
        return Err("one past the table has a verdict".into());
    };
    assert!(why.contains("check.tickets 256"), "{why}");
    yi_runtime::lane::warm::forget_tickets("full");
    assert!(
        matches!(ticket("full", "again", Duration::from_secs(1), green), Asked::Finished(run) if run.verdict == Verdict::Green)
    );
    Ok(())
}

fn write(path: &Path, text: &str) -> TestResult {
    if let Some(up) = path.parent() {
        std::fs::create_dir_all(up)?;
    }
    Ok(std::fs::write(path, text)?)
}

fn crate_at(repo: &Path, name: &str, test: &str) -> TestResult {
    write(
        &repo.join(name).join("Cargo.toml"),
        &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
    )?;
    write(
        &repo.join(name).join("src/lib.rs"),
        &format!("#[test]\nfn it() {{ {test} }}\n"),
    )
}

fn commit(repo: &Path, message: &str) -> TestResult {
    git(repo, &["add", "-A"])?;
    git(repo, &["commit", "-q", "--allow-empty", "-m", message])?;
    Ok(())
}

fn clean_exit(repo: &Path, scratch: &Path, command: &str) -> Result<Option<i32>, Box<dyn Error>> {
    let tree = scratch.join("clean");
    git(
        repo,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            tree.to_string_lossy().as_ref(),
            "HEAD",
        ],
    )?;
    let out = yi_tools::keyless_command("sh")
        .args(["-c", command])
        .env_remove("CARGO_TARGET_DIR")
        .current_dir(&tree)
        .output()?;
    git(
        repo,
        &[
            "worktree",
            "remove",
            "-f",
            "-f",
            tree.to_string_lossy().as_ref(),
        ],
    )?;
    Ok(out.status.code())
}

/// The kill test for sharing, on a rotation a warm directory could get wrong: an edit, a deletion a
/// test reads, a new file, a test that reads ignored output, and back. Each verdict must equal a clean
/// build's, in the same directory one borrower after another. Dies with the scrub off.
#[test]
fn a_warm_verdict_agrees_with_a_clean_worktree_across_a_rotation() -> TestResult {
    let rig = rig("bet", 1)?;
    let (repo, scratch) = (&rig.repo, Scratch::new("yi-warm-bet-clean")?);
    // A check's environment is an allowlist, and a test's HOME holds no toolchain.
    let exports: String = ["RUSTUP_HOME", "CARGO_HOME", "RUSTUP_TOOLCHAIN"]
        .iter()
        .filter_map(|name| Some(format!("export {name}='{}'; ", std::env::var(name).ok()?)))
        .collect();
    let command = format!("{exports}cargo test --offline --quiet --workspace 2>&1");
    let command = command.as_str();
    write(
        &repo.join("Cargo.toml"),
        "[workspace]\nmembers = [\"one\", \"two\"]\nresolver = \"2\"\n",
    )?;
    write(&repo.join("data.txt"), "present\n")?;
    crate_at(repo, "one", "assert_eq!(1, 1);")?;
    crate_at(
        repo,
        "two",
        "assert!(std::path::Path::new(\"../data.txt\").exists());",
    )?;
    commit(repo, "base")?;
    let steps: [(&str, &dyn Fn() -> TestResult, bool); 5] = [
        ("base", &|| Ok(()), true),
        (
            "a broken edit",
            &|| crate_at(repo, "one", "assert_eq!(1, 2);"),
            false,
        ),
        (
            "fixed, a file a test reads deleted",
            &|| {
                crate_at(repo, "one", "assert_eq!(1, 1);")?;
                Ok(std::fs::remove_file(repo.join("data.txt"))?)
            },
            false,
        ),
        (
            "restored, and a test of ignored output a borrower left",
            &|| {
                write(&repo.join("data.txt"), "present\n")?;
                crate_at(
                    repo,
                    "one",
                    "assert!(!std::path::Path::new(\"../out/left\").exists());",
                )
            },
            true,
        ),
        (
            "a new file",
            &|| write(&repo.join("one/src/extra.rs"), "// new\n"),
            true,
        ),
    ];
    for (label, apply, green) in steps {
        apply()?;
        commit(repo, label)?;
        let clean = clean_exit(repo, &scratch, command)?;
        let warm = rig.check(&format!(
            "{command}; code=$?; mkdir -p out && echo x > out/left; exit $code"
        ))?;
        let reads_green = warm.verdict == Verdict::Green;
        assert_eq!(
            reads_green,
            clean == Some(0),
            "{label}: warm {:?} clean {clean:?}\n{}",
            warm.verdict,
            warm.output()
        );
        assert_eq!(
            reads_green,
            green,
            "{label}: the rotation's own expectation\n{}",
            warm.output()
        );
    }
    Ok(())
}
