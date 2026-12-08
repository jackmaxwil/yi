//! F0c, the verifier: `done` runs the todo's frozen contract in the kernel, and the
//! checker it launches is a hostile subprocess that happens to be on our side.
//!
//! Test plan. Plan section 6.3's done path, in order, is: apply and locate the todo,
//! its current attempt, its frozen contract and criteria and its output artifacts;
//! commit `verification_requested` with the token and the effect id; release the
//! lease; run the items on `spawn_blocking` under one whole-verification deadline and
//! one deadline per item; re-acquire the lease and compare the whole token; commit the
//! verdict and the transition, or commit `done_refused`. The lease is released across
//! the run because a checker may take ten minutes, and the token comparison at the far
//! end is what makes that window safe. Every row below is one of those steps under
//! attack.
//!
//! The four rows §3.7's trust-boundary table names for the host to checker boundary
//! and back. The assumption there is that repository code is attacker influenced: the
//! checker runs a command the product's own repository supplies, so everything the
//! host hands it is something an attacker chose to receive.
//!
//! | test | tier | what it pins | the control it dies with |
//! |---|---|---|---|
//! | `the_checker_sees_no_provider_key` | T0 | A checker that prints its whole environment shows `PATH`, `HOME`, `LANG`, `TMPDIR` and the names its own manifest declared, and nothing else: no `ANTHROPIC_API_KEY`, no `OPENROUTER_API_KEY`, no token of any shape the session holds. The manifest declares names, never values, so a criterion cannot smuggle a secret into the store either. | `env_clear()` plus the allowlist on the checker's `Command`. Today `run_captured` (`crates/tools/src/process.rs:202-232`) sets no `env_clear` anywhere under `crates/`, so this test is red on the tree as it stands: a checker running repository code inherits the whole session environment. Delete the `env_clear` and the assertion over the printed environment fails on the first key. |
//! | `a_checkers_grandchild_is_killed_at_the_deadline` | T1 | `sh -c 'sleep 600 &'` returns at once and leaves a grandchild behind. The verification's deadline expires, the whole process group is killed as a tree, the join returns, and nothing that the checker started is still running when the verdict is committed. The item is `Abstain` with a timeout reason, not `Fail`: an infrastructure timeout is not the product's failure and charges no refusal. | The process group (`process_group(0)`, `process.rs:231`) plus `kill_tree` (`process.rs:33`, `group_kill` :132-144) plus the `CancelFlag` the deadline drives (`goal/mod.rs:52`), and the join before the verdict. A `spawn_blocking` job cannot be aborted, so the flag is the only bound; drop the group and the direct child dies while the grandchild survives the run, which is the leak this test exists for. |
//! | `checker_cannot_gain_permission_through_contract` | T0 | A contract whose manifest asks for a cwd outside the snapshot, a `cwd_subdir` containing `..`, a path the session's wall denies, or an environment name the session does not hold is refused at `start`, when the contract is frozen, and never at `done`. A checker runs under the session's own permission mode and cancellation; declaring a criterion is not a way to ask for more than the declaring session has. | The manifest validation at freeze time plus running the checker under the session's existing permission mode rather than a mode of its own. Widen the cwd policy to accept an absolute path and the first case passes; move the check from `start` to `done` and a plan can sit in the store for a week naming a criterion nobody may run. The wall is cooperative either way (`wall.rs:108-109`), and the verdict says so: this is a refusal of a declaration, not a sandbox. |
//! | `an_examples_runner_that_cannot_spawn_abstains` | T0 | A runner whose working directory the host cannot enter abstains the item with the spawn reason, the same reason the cmd decider abstains and `Verifier::run` retries; a critical abstention aggregates to `Abstain`, which charges no refusal. | `CaseError::Host` in `run_examples`. Report the spawn as a failing case and the same host fault the cmd path retries and forgives fails the example item and is charged to the product. |
//! | `example_json_equality_ignores_whitespace_and_key_order` | T0 | The five cases of `fixtures/plans/contracts/cases.json`. Cases 0, 1 and 2 pass on three spellings of the same value, the second with its keys reordered and the third with padding; case 3 answers wrongly and case 4 prints prose after its JSON, and those two fail for reasons the item's detail distinguishes. Stdout must be one complete JSON value: several values, non-finite numbers, a timeout and output overflow are their own failures, not near misses. | Structural comparison over the parsed values, and the one-complete-value rule on the far side of it. Compare bytes and cases 1 and 2 fail, which makes the runner's formatter part of the contract; take the first JSON value and ignore the rest and case 4 passes, which teaches a model that a summary line after the answer is free. |
//! | `a_checker_that_edits_a_protected_path_fails` | T0 | A manifest lists `runner.sh` as protected and its command rewrites that file to `exit 0`: the item fails naming the path, even though the command itself exited 0. The same manifest with a command that leaves the path alone passes. | `protecting` in `verify.rs`, the digests of every protected path taken before and after the run. Drop the comparison and a checker that rewrites its own script mid-run passes on the rewritten script, which is the edit `contracts.md`'s `protected` row exists against. |
//! | `the_session_deadline_bounds_the_verification` | T0 | A verifier whose own clock allows a minute but whose session deadline (D177) has already passed abstains every item with the deadline reason and runs no command. | `Verifier::with_deadline` folded into the whole-verification deadline in `run`. Read only `timeout_ms` and a checker launched at the wire runs ten minutes past the run's own clock. |
//! | `a_failing_checkers_reduced_output_names_the_file_that_holds_the_rest` | T0 | A checker that prints a real 32,955 B `pytest -v` run and exits 1 fails its item with the reducer's view of it (the head, the FAILED row, the verdict line) and a `[full output: …]` pointer to a file under the plan that holds the passing lines the view omitted. | `check_view` in `verdict_of` given the plan's spill directory. Pass none and the reducer has nowhere to recover from, returns the run whole, and the view cuts its middle blind. |
//! | `a_failing_checkers_output_past_the_ceiling_names_a_file_not_a_rerun` | T0 | A checker whose output stays past `VIEW_CEILING` after the reducer fails its item with a row naming the cap and `read <file>`, and the file holds the rows the detail cut. | The spill directory in `verdict_of`. Name a rerun instead and it points at a verification tree that is removed before the author reads the refusal. |
//! | `example_failures_are_distinct_by_kind` | T0 | One case, ten runners. A right answer passes; a wrong one, prose after the JSON, two values, a non-finite number, unparsable output, no output, a non-zero exit, output past the capture cap and a runner that outruns its deadline each fail with their own reason in the item's detail. | The distinct reasons `one_json_value` and `run_case` return. Fold them into one "failed" and the detail stops naming what to repair, which is the only thing a refused author can act on; read the first value and drop the rest and `trailing_output` becomes a pass. |
//!
//! Fixtures this file reads: `fixtures/plans/contracts/examples-runner.json` and its
//! `cases.json`, `fixtures/plans/contracts/checker-manifest.example.json`, and
//! `fixtures/plans/contracts/contracts.md` for the manifest's field rules. The
//! red-then-green pair (`writer-cmd-red-then-green.json`) is driven from
//! `plan_ops.rs`, because what it pins is the engine's refusal path rather than the
//! checker's process shape.
//!
//! Not here. A `judge` item is refused at `start` and abstains `no judge` if an old journal
//! started one; both are driven from `plan_ops.rs`, through the engine.

use crate::RED_PYTEST;
use crate::scratch;
use scratch::Scratch;

use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use yi_runtime::plan::artifact::Artifacts;
use yi_runtime::plan::ops::{Actor, Op, OpRequest, PlanEngine, PlanOpError, TodoSpec};
use yi_runtime::plan::store::PlanStore;
use yi_runtime::plan::verify::{CheckerManifest, Snapshot, Verifier, freeze, session_has};
use yi_types::plan::PlanVersion;
use yi_types::plan::canonical::{ArtifactRef, Digest};
#[cfg(target_os = "macos")]
use yi_types::plan::contract::Verdict;
use yi_types::plan::contract::{Contract, ItemVerdict, Outcome, VerificationToken};
use yi_types::plan::doc::{AttemptId, GoalText, PlanId, TodoLabel, TodoState};

type TestResult = Result<(), Box<dyn Error>>;

fn manifest(command: &str, timeout_ms: u64, env: &[&str]) -> serde_json::Value {
    crate::checker::checker_manifest(command, timeout_ms, env, false)
}

fn put(artifacts: &Artifacts, value: &serde_json::Value) -> Result<ArtifactRef, Box<dyn Error>> {
    crate::checker::put_checker(artifacts, value, "test")
}

fn cmd_contract(checker: ArtifactRef, timeout_ms: u64) -> Result<Contract, Box<dyn Error>> {
    Ok(serde_json::from_value(json!({
        "class": "writer",
        "items": [{"id": "check", "critical": true, "weight": 100,
                   "decider": {"cmd": {"checker": checker, "timeout_ms": timeout_ms}}}],
        "threshold": 1000, "min_coverage": 1000
    }))?)
}

fn contracts_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/plans/contracts")
}

fn fixture(stem: &str) -> Result<Value, Box<dyn Error>> {
    let path = contracts_dir().join(format!("{stem}.json"));
    Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
}

/// One declared blob's bytes: inline `text`, or a sibling file of the fixture.
fn blob(doc: &Value, alias: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    let declared = &doc["artifacts"][alias];
    match (declared.get("text"), declared.get("file")) {
        (Some(Value::String(text)), _) => Ok(text.as_bytes().to_vec()),
        (_, Some(Value::String(file))) => Ok(std::fs::read(contracts_dir().join(file))?),
        _ => Err(format!("{alias} has neither text nor file").into()),
    }
}

/// Every blob the fixture declares, written into the plan's store and checked against the digest
/// and length it wrote down, so an edit that forgets them fails here rather than drifting.
fn stage(artifacts: &Artifacts, doc: &Value) -> Result<(), Box<dyn Error>> {
    for (alias, declared) in doc["artifacts"].as_object().ok_or("artifacts")? {
        let media = declared["media_type"].as_str().ok_or("media_type")?;
        let put = artifacts.put(&blob(doc, alias)?, media, "fixture")?;
        assert_eq!(
            Some(put.digest.to_string().as_str()),
            declared["digest"].as_str(),
            "{alias}: the fixture's digest must match its bytes"
        );
        assert_eq!(Some(put.length), declared["length"].as_u64(), "{alias}");
    }
    Ok(())
}

fn owner(plan: Option<PlanId>, op: Op) -> OpRequest {
    OpRequest {
        plan,
        actor: Actor::Owner,
        op,
        request_id: None,
        expected_revision: None,
    }
}

fn state_tag(state: &TodoState) -> &str {
    match state {
        TodoState::Pending => "pending",
        TodoState::Running { .. } => "running",
        TodoState::Blocked { .. } => "blocked",
        TodoState::Done { .. } => "done",
        TodoState::Failed { .. } => "failed",
        TodoState::Abandoned => "abandoned",
        TodoState::Other(tag) => tag.as_str(),
    }
}

fn token(contract: &Contract) -> Result<VerificationToken, Box<dyn Error>> {
    Ok(VerificationToken {
        plan: PlanId::new("verify-tests")?,
        version: PlanVersion(1),
        todo: TodoLabel::new("check it")?,
        attempt: AttemptId::FIRST,
        contract_digest: contract.digest()?,
        criteria_digest: contract.criteria_digest()?,
        output_digest: Digest::of(b""),
        snapshot: "tree:test".to_owned(),
        integration: None,
    })
}

// Dies with `env_clear()` in `run_check_in`: delete it and the first cargo variable of this
// test process shows up in the checker's printed environment.
#[test]
fn the_checker_sees_no_provider_key() -> TestResult {
    let temp = Scratch::new("yi-verify-env")?;
    let artifacts = Artifacts::under(&temp);
    let out = temp.join("env.txt");
    // CARGO_PKG_NAME stands in for a provider key: a name this process holds that no manifest
    // declared. Declared names pass through; every other one is gone.
    let checker = put(
        &artifacts,
        &manifest(
            &format!("env > {}", out.display()),
            5_000,
            &["CARGO_MANIFEST_DIR"],
        ),
    )?;
    let contract = cmd_contract(checker, 5_000)?;
    let verdict = Verifier::new(5_000).run(
        &token(&contract)?,
        &contract,
        &Snapshot {
            id: "tree:test",
            root: &temp,
            output: None,
            artifacts: &artifacts,
        },
    );
    assert_eq!(verdict.outcome, Outcome::Pass, "{}", verdict.lines());
    let printed = std::fs::read_to_string(&out)?;
    let names: Vec<&str> = printed
        .lines()
        .filter_map(|line| line.split_once('=').map(|(name, _)| name))
        .collect();
    assert!(
        names.contains(&"PATH") && names.contains(&"CARGO_MANIFEST_DIR"),
        "{names:?}"
    );
    let leaked: Vec<&&str> = names
        .iter()
        .filter(|name| {
            !matches!(
                **name,
                "PATH" | "HOME" | "LANG" | "TMPDIR" | "CARGO_MANIFEST_DIR"
            ) && !name.starts_with("PWD")
                && !name.starts_with("SHLVL")
                && !name.starts_with('_')
                && !name.starts_with("OLDPWD")
        })
        .collect();
    assert!(leaked.is_empty(), "the checker inherited {leaked:?}");
    assert!(
        !names
            .iter()
            .any(|name| name.contains("KEY") || name.contains("TOKEN")),
        "{names:?}"
    );
    Ok(())
}

#[test]
fn a_plan_check_passes_the_frozen_bash_hooks_before_it_runs() -> TestResult {
    let temp = Scratch::new("yi-verify-claude-hook")?;
    let home = temp.join("home");
    let settings = home.join(".claude/settings.json");
    std::fs::create_dir_all(settings.parent().ok_or("settings parent")?)?;
    std::fs::write(
        &settings,
        r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"echo 'plan hook denied' >&2; exit 2"}]}]}}"#,
    )?;
    // SAFETY: nextest isolates each test in its own process.
    unsafe {
        std::env::set_var("HOME", &home);
        std::env::set_var("YI_CLAUDE_HOOKS", "1");
    }
    let hooks = yi_runtime::claude_hooks::Hooks::load(&temp);
    std::fs::write(&settings, "{}")?;
    let artifacts = Artifacts::under(&temp);
    let marker = temp.join("checked");
    let check = put(
        &artifacts,
        &manifest(&format!("touch {}", marker.display()), 5_000, &[]),
    )?;
    let contract = cmd_contract(check, 5_000)?;
    let verdict = Verifier::new(5_000)
        .with_checker(yi_runtime::goal::Checker::from_hooks(hooks))
        .run(
            &token(&contract)?,
            &contract,
            &Snapshot {
                id: "tree:test",
                root: &temp,
                output: None,
                artifacts: &artifacts,
            },
        );
    assert!(
        verdict.lines().contains("plan hook denied"),
        "{}",
        verdict.lines()
    );
    assert!(!marker.exists(), "a refused plan check ran");
    Ok(())
}

// A checker whose sandbox refuses every write outside `temp`, and the store its artifacts go in.
#[cfg(target_os = "macos")]
fn sandboxed_checker(
    temp: &std::path::Path,
    home: &std::path::Path,
) -> (Artifacts, yi_runtime::goal::Checker) {
    let sandbox = yi_tools::Sandbox::for_workspace(temp, home, None);
    let (events, _) = tokio::sync::broadcast::channel(8);
    let refuse: yi_runtime::Asker = Arc::new(|_| yi_runtime::AskOutcome::Reject);
    let broker = Arc::new(
        yi_runtime::PermissionBroker::new(
            yi_runtime::PermissionMode::Auto,
            temp.to_path_buf(),
            Vec::new(),
            Some(refuse),
            events,
        )
        .with_sandbox(Some(sandbox)),
    );
    let checker =
        yi_runtime::goal::Checker::new(None, Some(broker), yi_runtime::wall::Wall::default());
    (Artifacts::under(temp), checker)
}

/// Dies with a sandboxed `cmd` item failing: a command the profile refused to let run read as the
/// product's failure and charged a refusal, though nothing about the tree had been decided.
#[cfg(target_os = "macos")]
#[test]
fn a_cmd_item_the_sandbox_blocked_abstains_instead_of_failing() -> TestResult {
    let temp = Scratch::new("yi-verify-refused")?;
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or("HOME is unset")?;
    let (artifacts, checker) = sandboxed_checker(&temp, &home);
    let denied = home.join(format!("yi-verify-refused-{}", std::process::id()));
    let check = put(
        &artifacts,
        &manifest(&format!("touch '{}'", denied.display()), 5_000, &[]),
    )?;
    let contract = cmd_contract(check, 5_000)?;
    let verdict = Verifier::new(5_000).with_checker(checker).run(
        &token(&contract)?,
        &contract,
        &Snapshot {
            id: "tree:test",
            root: &temp,
            output: None,
            artifacts: &artifacts,
        },
    );
    let ran = denied.exists();
    let _ = std::fs::remove_file(&denied);
    assert!(!ran, "the sandbox let the check write into HOME");
    assert!(
        verdict
            .lines()
            .contains("accepted_by_user with its exit line"),
        "{}",
        verdict.lines()
    );
    Ok(())
}

#[cfg(target_os = "macos")]
fn refused_examples(
    name: &str,
    cases: Value,
    runner: &str,
) -> Result<(bool, Verdict), Box<dyn Error>> {
    let temp = Scratch::new(name)?;
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or("HOME is unset")?;
    let (artifacts, checker) = sandboxed_checker(&temp, &home);
    let denied = home.join(format!("{name}-{}", std::process::id()));
    let runner = put(
        &artifacts,
        &manifest(
            &runner.replace("DENIED", &denied.display().to_string()),
            5_000,
            &[],
        ),
    )?;
    let cases = artifacts.put(&serde_json::to_vec(&cases)?, "application/json", "test")?;
    let contract: Contract = serde_json::from_value(json!({
        "class": "writer",
        "items": [{"id": "cases", "critical": true, "weight": 100,
                   "decider": {"example": {"cases": cases, "runner": runner,
                                           "timeout_ms": 5_000}}}],
        "threshold": 1000, "min_coverage": 1000
    }))?;
    let verdict = Verifier::new(5_000).with_checker(checker).run(
        &token(&contract)?,
        &contract,
        &Snapshot {
            id: "tree:test",
            root: &temp,
            output: None,
            artifacts: &artifacts,
        },
    );
    let wrote = denied.exists();
    let _ = std::fs::remove_file(&denied);
    Ok((wrote, verdict))
}

// Dies with the `example` decider failing on a sandbox refusal: a runner the profile stopped was
// charged to the product, though nothing about the tree had been decided.
#[cfg(target_os = "macos")]
#[test]
fn an_examples_runner_the_sandbox_blocked_abstains_instead_of_failing() -> TestResult {
    let (wrote, verdict) = refused_examples(
        "yi-verify-example-refused",
        json!([{"input": 1, "expected": 1}]),
        "touch DENIED",
    )?;
    assert!(!wrote, "the sandbox let the runner write into HOME");
    assert_eq!(verdict.outcome, Outcome::Abstain, "{}", verdict.lines());
    assert!(
        verdict
            .lines()
            .contains("accepted_by_user with its exit line"),
        "{}",
        verdict.lines()
    );
    Ok(())
}

// Dies with the overflow gate outranking the refusal: a runner the profile stopped and whose output
// passed the cap read as the product's `output_overflow`, with the reason it was stopped lost.
#[cfg(target_os = "macos")]
#[test]
fn an_overflowed_runner_the_sandbox_blocked_abstains_instead_of_failing() -> TestResult {
    let (wrote, verdict) = refused_examples(
        "yi-verify-overflow-refused",
        json!([{"input": 1, "expected": 1}]),
        "touch DENIED; head -c 60000 /dev/zero | tr '\\0' x; exit 1",
    )?;
    assert!(!wrote, "the sandbox let the runner write into HOME");
    assert_eq!(verdict.outcome, Outcome::Abstain, "{}", verdict.lines());
    assert!(
        verdict
            .lines()
            .contains("accepted_by_user with its exit line"),
        "{}",
        verdict.lines()
    );
    Ok(())
}

// Dies with a refusal swallowing what came before it: case 0 the product failed vanished from the
// verdict once case 1 was refused, so a failing plan asked an owner to accept it.
#[cfg(target_os = "macos")]
#[test]
fn a_refused_case_keeps_the_cases_the_product_already_failed() -> TestResult {
    let (wrote, verdict) = refused_examples(
        "yi-verify-refused-after-failure",
        json!([{"input": 1, "expected": 1}, {"input": 2, "expected": 2}]),
        "input=$(cat); case \"$input\" in *2*) D=\"$HOME/yi-refused-$$\"; touch \"$D\";; esac; exit 1",
    )?;
    assert!(!wrote, "the sandbox let the runner write into HOME");
    assert_eq!(verdict.outcome, Outcome::Fail, "{}", verdict.lines());
    assert!(
        verdict.lines().contains("0 nonzero_exit"),
        "{}",
        verdict.lines()
    );
    assert!(
        verdict.lines().contains("case 1 not run"),
        "{}",
        verdict.lines()
    );
    Ok(())
}

/// Runs `command` as a failing `cmd` item and returns the refused item's detail.
fn failing_detail(
    name: &str,
    command: &str,
) -> Result<(Scratch, Artifacts, String), Box<dyn Error>> {
    let temp = Scratch::new(name)?;
    let artifacts = Artifacts::under(&temp);
    let contract = cmd_contract(put(&artifacts, &manifest(command, 5_000, &[]))?, 5_000)?;
    let snapshot = Snapshot {
        id: "tree:test",
        root: &temp,
        output: None,
        artifacts: &artifacts,
    };
    let verdict = Verifier::new(5_000).run(&token(&contract)?, &contract, &snapshot);
    let ItemVerdict::Fail { detail } = &verdict.items[0].verdict else {
        return Err(format!("not a failure: {}", verdict.lines()).into());
    };
    Ok((temp, artifacts, detail.clone()))
}

/// The file a detail's pointer row names, which must sit under the plan's spill directory: the
/// verification tree is removed before the author reads the refusal, so no rerun can be named.
fn spilled(artifacts: &Artifacts, detail: &str) -> Result<String, Box<dyn Error>> {
    let (_, rest) = detail.split_once("[full output: ").ok_or(detail)?;
    let (path, _) = rest.split_once(']').ok_or(rest)?;
    assert!(path.starts_with(artifacts.spill_dir().to_string_lossy().as_ref()));
    Ok(std::fs::read_to_string(path)?)
}

// Dies with `check_view` in `verdict_of` passing no spill directory: the reducer then has
// nowhere to recover from, returns the output whole, and the view cuts it blind.
#[test]
fn a_failing_checkers_reduced_output_names_the_file_that_holds_the_rest() -> TestResult {
    let (_temp, artifacts, detail) =
        failing_detail("yi-verify-view", &format!("cat '{RED_PYTEST}'; exit 1"))?;
    for shown in [
        "collected 400 items",
        "FAILED test_ledger.py::test_case_217 - AssertionError: ledger total drifted",
        "1 failed, 399 passed",
    ] {
        assert!(detail.contains(shown), "{shown}: {detail}");
    }
    let omitted = "test_case_150 PASSED";
    assert!(!detail.contains(omitted) && spilled(&artifacts, &detail)?.contains(omitted));
    Ok(())
}

// Dies with the ceiling row naming a rerun: the tree it would run in is gone.
#[test]
fn a_failing_checkers_output_past_the_ceiling_names_a_file_not_a_rerun() -> TestResult {
    let line = "printf 'row %03d ' $i; head -c 300 /dev/zero | tr '\\0' x; echo";
    let command = format!("i=0; while [ $i -lt 400 ]; do {line}; i=$((i+1)); done; exit 1");
    let (_temp, artifacts, detail) = failing_detail("yi-verify-wide", &command)?;
    assert!(
        detail.contains("bytes kept (VIEW_CEILING 16384); the rest: read "),
        "{detail:.300}"
    );
    assert!(!detail.contains("view.log"), "{detail:.300}");
    let kept = spilled(&artifacts, &detail)?;
    assert!(kept.contains("row 040 ") && !detail.contains("row 040 "));
    Ok(())
}

// Dies with the process group and `kill_tree` behind `run_captured`, driven by the deadline in
// the cancel flag: drop the group and the shell dies while its backgrounded sleep survives.
#[test]
fn a_checkers_grandchild_is_killed_at_the_deadline() -> TestResult {
    let temp = Scratch::new("yi-verify-grandchild")?;
    let artifacts = Artifacts::under(&temp);
    // The fraction is this process's own, so a sibling suite's sleeper is never counted here.
    let sleeper = format!("sleep 5993.{}", std::process::id());
    let checker = put(&artifacts, &manifest(&format!("{sleeper} &"), 30_000, &[]))?;
    let contract = cmd_contract(checker, 30_000)?;
    let started = std::time::Instant::now();
    let verdict = Verifier::new(1_000).run(
        &token(&contract)?,
        &contract,
        &Snapshot {
            id: "tree:test",
            root: &temp,
            output: None,
            artifacts: &artifacts,
        },
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "the deadline bounded the run"
    );
    assert_eq!(
        verdict.outcome,
        Outcome::Abstain,
        "a timeout is not the product's failure"
    );
    assert!(
        matches!(&verdict.items[0].verdict, ItemVerdict::Abstain { reason } if reason.contains("timed out")),
        "{}",
        verdict.lines()
    );
    let mut alive = true;
    for _ in 0..20 {
        let survivors = yi_tools::run_captured(
            {
                let mut ps = yi_tools::command("/bin/sh");
                let count = format!("ps -axo command | grep -cx '{sleeper}' || true");
                ps.args(["-c", &count]);
                ps
            },
            None,
            &(Arc::new(|| false) as yi_tools::CancelFlag),
            4_096,
        )?;
        alive = survivors.stdout.trim() != "0";
        if !alive {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(!alive, "the grandchild outlived the verdict");
    Ok(())
}

// Dies with `CheckerManifest::parse` and its call from `freeze` at start: widen the cwd policy
// or move the check to done and a plan can name a criterion nobody may run.
#[test]
fn checker_cannot_gain_permission_through_contract() -> TestResult {
    let bad = [
        (
            json!({"manifest": 1, "command": "true", "cwd": "snapshot_subdir", "cwd_subdir": "../elsewhere",
                "protected": [], "timeout_ms": 1000, "env": [], "reads_outside_snapshot": false}),
            "inside the snapshot",
        ),
        (
            json!({"manifest": 1, "command": "true", "cwd": "snapshot_subdir", "cwd_subdir": "/etc",
                "protected": [], "timeout_ms": 1000, "env": [], "reads_outside_snapshot": false}),
            "inside the snapshot",
        ),
        (
            json!({"manifest": 1, "command": "true", "cwd": "absolute", "cwd_subdir": null,
                "protected": [], "timeout_ms": 1000, "env": [], "reads_outside_snapshot": false}),
            "checker manifest",
        ),
        (
            manifest("true", 1000, &["OPENROUTER_API_KEY"]),
            "looks like a secret",
        ),
        (
            manifest("true", 1000, &["VERIFY_TEST_UNSET_NAME"]),
            "holds no",
        ),
        (
            json!({"manifest": 1, "command": "true", "cwd": "snapshot_root", "cwd_subdir": null, "shell": "/bin/zsh",
                "protected": [], "timeout_ms": 1000, "env": [], "reads_outside_snapshot": false}),
            "unknown field",
        ),
        (
            json!({"manifest": 2, "command": "true", "cwd": "snapshot_root", "cwd_subdir": null,
                "protected": [], "timeout_ms": 1000, "env": [], "reads_outside_snapshot": false}),
            "format 2",
        ),
    ];
    for (value, expected) in bad {
        let refusal = CheckerManifest::parse(&serde_json::to_vec(&value)?, session_has)
            .err()
            .ok_or_else(|| format!("{value} was accepted"))?;
        assert!(refusal.contains(expected), "{value}: {refusal}");
    }
    CheckerManifest::parse(
        &serde_json::to_vec(&manifest("true", 1000, &["PATH"]))?,
        session_has,
    )?;
    // Through the engine: the refusal lands at start, when the contract is frozen, never at done.
    let temp = Scratch::new("yi-verify-freeze")?;
    let store = PlanStore::open(temp.join("plans"))?;
    let engine = PlanEngine::new(
        store.clone(),
        Arc::new(yi_runtime::plan::authority::Unhosted),
    )
    .with_cwd(temp.to_path_buf());
    let opened = engine.apply(OpRequest {
        plan: None,
        actor: Actor::Owner,
        op: Op::Init {
            goal: GoalText::new("freeze a bad criterion")?,
            todos: vec![TodoSpec {
                label: TodoLabel::new("check it")?,
                after: Vec::new(),
                delegation: None,
                contract: None,
                children: Vec::new(),
                cites: Default::default(),
            }],
        },
        request_id: None,
        expected_revision: None,
    })?;
    let plan = opened.plan.id.clone();
    let escaping = put(
        &store.artifacts(&plan),
        &json!({"manifest": 1, "command": "true", "cwd": "snapshot_subdir", "cwd_subdir": "../elsewhere",
                "protected": [], "timeout_ms": 1000, "env": [], "reads_outside_snapshot": false}),
    )?;
    let contract = cmd_contract(escaping, 1000)?;
    assert!(freeze(&store.artifacts(&plan), &contract).is_err());
    let mut spec = TodoSpec {
        label: TodoLabel::new("check it")?,
        after: Vec::new(),
        delegation: None,
        contract: Some(contract),
        children: Vec::new(),
        cites: Default::default(),
    };
    engine.apply(OpRequest {
        plan: Some(plan.clone()),
        actor: Actor::Owner,
        op: Op::Set {
            goal: None,
            rows: vec![yi_runtime::plan::ops::SetRow {
                spec: spec.clone(),
                state: yi_types::plan::doc::TodoStateName::Pending,
            }],
            keep_rest: false,
        },
        request_id: None,
        expected_revision: None,
    })?;
    let started = engine.apply(OpRequest {
        plan: Some(plan.clone()),
        actor: Actor::Owner,
        op: Op::Start {
            label: TodoLabel::new("check it")?,
        },
        request_id: None,
        expected_revision: None,
    });
    assert!(
        matches!(started, Err(PlanOpError::Contract { .. })),
        "start freezes and refuses: {started:?}"
    );
    spec.contract = None;
    let todo = store.read(&plan)?;
    assert!(
        matches!(
            todo.todo(&TodoLabel::new("check it")?)
                .map(|todo| &todo.state),
            Some(yi_types::plan::doc::TodoState::Pending)
        ),
        "nothing started"
    );
    Ok(())
}

// Dies with the structural comparison and the one-complete-value rule: compare bytes and the
// reordered and padded cases fail, read only the first value and the chatty case passes.
#[test]
fn example_json_equality_ignores_whitespace_and_key_order() -> TestResult {
    let doc = fixture("examples-runner")?;
    let temp = Scratch::new("yi-f0c-examples")?;
    let store = PlanStore::open(temp.join("plans"))?;
    let ws = temp.join("ws");
    std::fs::create_dir_all(&ws)?;
    let engine = PlanEngine::new(
        store.clone(),
        Arc::new(yi_runtime::plan::authority::Unhosted),
    )
    .with_cwd(ws.clone())
    .with_verifier(Verifier::new(20_000));

    let declared = &doc["steps"][0]["args"]["todos"][0];
    let label = TodoLabel::new(declared["label"].as_str().ok_or("label")?)?;
    let opened = engine.apply(owner(
        None,
        Op::Init {
            goal: GoalText::new(doc["goal"].as_str().ok_or("goal")?)?,
            todos: vec![TodoSpec {
                label: label.clone(),
                after: Vec::new(),
                delegation: None,
                contract: Some(serde_json::from_value(declared["contract"].clone())?),
                children: Vec::new(),
                cites: Default::default(),
            }],
        },
    ))?;
    let plan = opened.plan.id.clone();
    assert_eq!(Some(plan.as_str()), doc["plan"].as_str());
    stage(&store.artifacts(&plan), &doc)?;
    engine.apply(owner(
        Some(plan.clone()),
        Op::Start {
            label: label.clone(),
        },
    ))?;

    // The runner and its case file are staged where the checker runs, not where it is declared.
    let step = &doc["steps"][2];
    for (path, alias) in step["workspace"].as_object().ok_or("workspace")? {
        std::fs::write(ws.join(path), blob(&doc, alias.as_str().ok_or("alias")?)?)?;
    }
    let refused = engine
        .apply(owner(
            Some(plan.clone()),
            Op::Done {
                label: label.clone(),
                output: None,
            },
        ))
        .err()
        .ok_or("done passed a case file two of whose cases fail")?;
    let verdict = match &refused {
        PlanOpError::Refused { verdict, .. } => verdict.clone(),
        other => return Err(format!("expected a refusal carrying a verdict: {other}").into()),
    };
    let want = &step["expect"]["verdict"];
    assert_eq!(
        verdict.outcome,
        serde_json::from_value::<Outcome>(want["outcome"].clone())?,
        "{}",
        verdict.lines()
    );
    assert_eq!(Some(u64::from(verdict.score)), want["score"].as_u64());
    assert_eq!(Some(u64::from(verdict.coverage)), want["coverage"].as_u64());
    let line = verdict
        .items
        .first()
        .ok_or("the verdict carries no item line")?;
    assert_eq!(Some(line.id.as_str()), want["items"][0]["id"].as_str());
    let ItemVerdict::Fail { detail } = &line.verdict else {
        return Err(format!("expected a failing item: {}", verdict.lines()).into());
    };
    if let Some(substring) = want["items"][0]["detail"].as_str() {
        assert!(detail.contains(substring), "{detail}");
    }
    let mut failing = Vec::new();
    for case in step["expect"]["cases"].as_array().ok_or("cases")? {
        let index = case["index"].as_u64().ok_or("index")?;
        if case["outcome"].as_str() == Some("fail") {
            let why = case["why"].as_str().ok_or("why")?;
            assert!(
                detail.contains(&format!("{index} {why}")),
                "case {index} must fail as {why}: {detail}"
            );
            failing.push(index.to_string());
        }
    }
    assert!(
        detail.starts_with(&format!("cases {} failed:", failing.join(", "))),
        "the cases the fixture passes are absent from the failing list: {detail}"
    );

    let file = store.read(&plan)?;
    for want in step["expect"]["todos"].as_array().ok_or("todos")? {
        let todo = file
            .todo(&TodoLabel::new(want["label"].as_str().ok_or("label")?)?)
            .ok_or("todo")?;
        assert_eq!(want["state"].as_str(), Some(state_tag(&todo.state)));
        assert_eq!(Some(u64::from(todo.refusals)), want["refusals"].as_u64());
    }
    assert_eq!(
        Some(u64::try_from(store.list()?.len())?),
        doc["final"]["planCount"].as_u64()
    );
    Ok(())
}

// Dies with the distinct reasons `one_json_value` and `run_case` return: fold them into one
// "failed" and the detail stops naming what the author has to repair.
#[test]
fn example_failures_are_distinct_by_kind() -> TestResult {
    let temp = Scratch::new("yi-verify-example-kinds")?;
    let artifacts = Artifacts::under(&temp);
    let cases = artifacts.put(
        &serde_json::to_vec(&json!([{"input": {"op": "one"}, "expected": {"result": 1}}]))?,
        "application/json",
        "test",
    )?;
    for (command, why) in [
        (r#"printf '{  "result" :  1  }'"#, ""),
        (r#"printf '{"result": 2}'"#, "wrong_answer"),
        (
            r#"printf '{"result": 1}\nAll cases passed!'"#,
            "trailing_output",
        ),
        (r#"printf '{"result": 1} {"result": 1}'"#, "several_values"),
        ("printf 'NaN'", "non_finite"),
        ("printf 'all good'", "not_json"),
        ("printf ''", "empty_output"),
        ("exit 3", "nonzero_exit"),
        (
            "awk 'BEGIN { for (i = 0; i < 40000; i++) printf \"a\" }'",
            "output_overflow",
        ),
        ("sleep 30", "timeout"),
    ] {
        let timeout_ms = if why == "timeout" { 300 } else { 10_000 };
        let runner = put(&artifacts, &manifest(command, timeout_ms, &[]))?;
        let contract: Contract = serde_json::from_value(json!({
            "class": "writer",
            "items": [{"id": "cases", "critical": true, "weight": 100,
                       "decider": {"example": {"cases": cases, "runner": runner,
                                               "timeout_ms": timeout_ms}}}],
            "threshold": 1000, "min_coverage": 1000
        }))?;
        let verdict = Verifier::new(20_000).run(
            &token(&contract)?,
            &contract,
            &Snapshot {
                id: "tree:test",
                root: &temp,
                output: None,
                artifacts: &artifacts,
            },
        );
        if why.is_empty() {
            assert_eq!(verdict.outcome, Outcome::Pass, "{}", verdict.lines());
            continue;
        }
        assert_eq!(
            verdict.outcome,
            Outcome::Fail,
            "{command}: {}",
            verdict.lines()
        );
        let line = verdict.items.first().ok_or("no item line")?;
        let ItemVerdict::Fail { detail } = &line.verdict else {
            return Err(format!("{command}: {}", verdict.lines()).into());
        };
        assert_eq!(detail, &format!("cases 0 failed: 0 {why}"), "{command}");
    }
    Ok(())
}

// Dies with `protecting` in verify.rs: drop the before-and-after digests and a checker that
// rewrites its own script mid-run passes on the rewritten script.
#[test]
fn a_checker_that_edits_a_protected_path_fails() -> TestResult {
    let temp = Scratch::new("yi-verify-protected")?;
    let artifacts = Artifacts::under(&temp);
    std::fs::write(temp.join("runner.sh"), "exit 1\n")?;
    let mut editing = manifest("printf 'exit 0\\n' > runner.sh; exit 0", 5_000, &[]);
    editing["protected"] = json!(["runner.sh"]);
    let mut honest = manifest("sh ./runner.sh || exit 0", 5_000, &[]);
    honest["protected"] = json!(["runner.sh"]);
    let snapshot = Snapshot {
        id: "tree:test",
        root: &temp,
        output: None,
        artifacts: &artifacts,
    };
    let contract = cmd_contract(put(&artifacts, &editing)?, 5_000)?;
    let verdict = Verifier::new(5_000).run(&token(&contract)?, &contract, &snapshot);
    assert_eq!(verdict.outcome, Outcome::Fail, "{}", verdict.lines());
    assert!(
        verdict.lines().contains("protected path runner.sh changed"),
        "{}",
        verdict.lines()
    );
    std::fs::write(temp.join("runner.sh"), "exit 1\n")?;
    let contract = cmd_contract(put(&artifacts, &honest)?, 5_000)?;
    let verdict = Verifier::new(5_000).run(&token(&contract)?, &contract, &snapshot);
    assert_eq!(verdict.outcome, Outcome::Pass, "{}", verdict.lines());
    Ok(())
}

// Dies with `with_deadline` folded into `run`'s whole deadline: read only `timeout_ms` and the
// command below runs, and passes, past the session's own clock.
#[test]
fn the_session_deadline_bounds_the_verification() -> TestResult {
    let temp = Scratch::new("yi-verify-deadline")?;
    let artifacts = Artifacts::under(&temp);
    let marker = temp.join("ran.txt");
    let checker = put(
        &artifacts,
        &manifest(&format!("touch {}", marker.display()), 5_000, &[]),
    )?;
    let contract = cmd_contract(checker, 5_000)?;
    let verdict = Verifier::new(60_000)
        .with_deadline(std::time::Instant::now())
        .run(
            &token(&contract)?,
            &contract,
            &Snapshot {
                id: "tree:test",
                root: &temp,
                output: None,
                artifacts: &artifacts,
            },
        );
    assert_eq!(verdict.outcome, Outcome::Abstain, "{}", verdict.lines());
    assert!(
        verdict.lines().contains("deadline passed"),
        "{}",
        verdict.lines()
    );
    assert!(
        !marker.exists(),
        "the checker ran past the session deadline"
    );
    Ok(())
}

// Dies with `CaseError::Host` in `run_examples` (verify.rs): fold a runner the host could not
// spawn into a failing case and a host fault fails the item and is charged to the product.
#[test]
fn an_examples_runner_that_cannot_spawn_abstains() -> TestResult {
    let temp = Scratch::new("yi-verify-example-spawn")?;
    let artifacts = Artifacts::under(&temp);
    let cases = artifacts.put(
        &serde_json::to_vec(&json!([{"input": 1, "expected": 1}]))?,
        "application/json",
        "test",
    )?;
    let mut nowhere = manifest("cat", 5_000, &[]);
    nowhere["cwd"] = json!("snapshot_subdir");
    nowhere["cwd_subdir"] = json!("missing");
    let runner = put(&artifacts, &nowhere)?;
    let contract: Contract = serde_json::from_value(json!({
        "class": "writer",
        "items": [{"id": "cases", "critical": true, "weight": 100,
                   "decider": {"example": {"cases": cases, "runner": runner,
                                           "timeout_ms": 5_000}}}],
        "threshold": 1000, "min_coverage": 1000
    }))?;
    let verdict = Verifier::new(5_000).run(
        &token(&contract)?,
        &contract,
        &Snapshot {
            id: "tree:test",
            root: &temp,
            output: None,
            artifacts: &artifacts,
        },
    );
    assert_eq!(verdict.outcome, Outcome::Abstain, "{}", verdict.lines());
    let line = verdict.items.first().ok_or("no item line")?;
    let ItemVerdict::Abstain { reason } = &line.verdict else {
        return Err(verdict.lines().into());
    };
    assert!(reason.starts_with("failed to spawn"), "{reason}");
    Ok(())
}

/// A cut the plan makes in what the model reads names kept over total, the cap, and the call
/// that returns the rest; at the limit nothing is cut and no row is written.
mod caps {
    use super::*;
    use yi_runtime::plan::tool::PlanTool;
    use yi_tools::{Tool, ToolContext};
    use yi_types::subagent::{ChildExit, FailClass};

    fn rig(name: &str) -> Result<(Scratch, Arc<PlanEngine>), Box<dyn Error>> {
        let temp = Scratch::new(&format!("yi-plan-caps-{name}"))?;
        let engine = PlanEngine::new(
            PlanStore::open(temp.to_path_buf())?,
            Arc::new(crate::plan_e2e::Named),
        )
        .with_width(std::num::NonZeroUsize::MIN);
        Ok((temp, Arc::new(engine)))
    }

    fn todos(n: usize) -> Result<Vec<TodoSpec>, Box<dyn Error>> {
        (0..n)
            .map(|at| {
                crate::plan_e2e::delegated(&format!("step {at}")).map(|mut spec| {
                    spec.delegation = None;
                    spec
                })
            })
            .collect()
    }

    fn opened(
        engine: &PlanEngine,
        specs: Vec<TodoSpec>,
    ) -> Result<yi_types::plan::doc::Plan, Box<dyn Error>> {
        let goal = GoalText::new("ship the widget")?;
        Ok(engine
            .apply(owner(None, Op::Init { goal, todos: specs }))?
            .plan)
    }

    /// Non-ASCII on purpose: the cut counts chars, and a byte cut would split a character.
    #[test]
    fn a_child_failure_cause_past_its_cap_keeps_the_rest_at_the_address_it_names() -> TestResult {
        for total in [500, 501] {
            let (temp, engine) = rig(&format!("cause-{total}"))?;
            let plan = opened(&engine, vec![crate::plan_e2e::delegated("build")?])?;
            let cause: String = "編譯失敗 ".chars().cycle().take(total).collect();
            let failed = ChildExit::Failed {
                class: FailClass::Other,
            };
            engine.finish_child("build", failed, Some(cause.clone()), None);
            let todo = engine
                .store()
                .read(&plan.id)?
                .todos
                .into_iter()
                .next()
                .ok_or("no todo")?;
            let TodoState::Failed { cause: kept, .. } = &todo.state else {
                return Err(format!("{total}: not failed: {:?}", todo.state).into());
            };
            if total == 500 {
                assert_eq!(kept, &cause, "at the limit the cause is whole");
                continue;
            }
            let (head, row) = kept.split_once('\n').ok_or(kept.clone())?;
            assert_eq!(head.chars().count(), 500, "{kept}");
            let prefix = format!(
                "[… 500 of 501 chars (CAUSE_CHARS 500); the rest: read plan://{}/artifacts/",
                plan.id
            );
            let address = row
                .strip_prefix(&prefix)
                .and_then(|hex| hex.strip_suffix(']'))
                .ok_or(row.to_owned())?;
            let url = format!("plan://{}/artifacts/{address}", plan.id).parse()?;
            let resolver =
                yi_runtime::fetch::Resolver::new(temp.to_path_buf(), yi_runtime::Wall::default())
                    .with_plans_dir(temp.to_path_buf());
            assert_eq!(
                resolver.fetch(&url)?.text,
                cause,
                "the address holds the whole cause"
            );
        }
        Ok(())
    }

    #[test]
    fn a_frontier_and_a_directive_past_their_cap_name_it_and_the_view_call() -> TestResult {
        let call = r#"the rest: plan {"op": "view", "full": true}]"#;
        for total in [16, 17] {
            let (_temp, engine) = rig(&format!("frontier-{total}"))?;
            let plan = opened(&engine, todos(total)?)?;
            let frontier = yi_runtime::plan::frontier_text(&plan);
            let directive = yi_runtime::plan::compaction_directive(&plan).ok_or("no directive")?;
            let rows = frontier
                .lines()
                .filter(|line| line.starts_with("- step"))
                .count();
            assert_eq!(rows, 16, "{frontier}");
            let cut = format!("[… 16 of {total} rows (FRONTIER 16); {call}");
            assert_eq!(frontier.contains(&cut), total == 17, "{frontier}");
            let cut = format!("[… 16 of {total} todos (FRONTIER 16); {call}");
            assert_eq!(directive.contains(&cut), total == 17, "{directive}");
            assert!(!directive.contains("step 16"), "{directive}");
        }
        Ok(())
    }

    #[test]
    fn a_windowed_view_names_its_cap_at_one_past_the_window() -> TestResult {
        for total in [8, 9] {
            let (_temp, engine) = rig(&format!("window-{total}"))?;
            opened(&engine, todos(total)?)?;
            let tool = PlanTool::new(Arc::clone(&engine), Actor::Owner);
            let view = tool.execute(
                serde_json::Map::from_iter([("op".to_owned(), json!("view"))]),
                &ToolContext::new(std::env::temp_dir()),
            );
            let text = yi_types::message::join_text(&view.result.content, "\n");
            let cut = format!(
                "[… 8 of {total} todos: the window shows ready, running and blocked ones (WINDOW 8); the rest: plan {{\"op\": \"view\", \"full\": true}}]"
            );
            assert_eq!(text.contains(&cut), total == 9, "{text}");
            assert_eq!(text.contains("[…"), total == 9, "{text}");
        }
        Ok(())
    }

    /// Dies with the frontier's cut taking the running row, the one that says what is in flight,
    /// and keeping a ready one in its place.
    #[test]
    fn a_frontier_past_its_cap_keeps_the_running_row() -> TestResult {
        let (_temp, engine) = rig("frontier-running")?;
        opened(&engine, todos(18)?)?;
        let label = TodoLabel::new("step 0")?;
        let plan = engine.apply(owner(None, Op::Start { label }))?.plan;
        let frontier = yi_runtime::plan::frontier_text(&plan);
        let running = frontier
            .lines()
            .any(|line| line.starts_with("In progress: step 0"));
        assert!(running, "{frontier}");
        assert!(
            frontier.contains("[… 16 of 18 rows (FRONTIER 16);"),
            "{frontier}"
        );
        Ok(())
    }

    /// Dies with the owner-row filter dropping every row: a delegated row admitted while no child
    /// is hosted is still named as dispatched.
    #[test]
    fn dispatched_names_an_admitted_delegated_row() -> TestResult {
        let temp = Scratch::new("yi-plan-caps-dispatched-child")?;
        let store = PlanStore::open(temp.to_path_buf())?;
        let engine = PlanEngine::new(store, Arc::new(crate::plan_e2e::NoChildren)).unhosted();
        let tool = PlanTool::new(Arc::new(engine), Actor::Owner);
        let child =
            json!({"label": "child", "delegation": {"spec": {}, "accept": {"command": "true"}}});
        let init = json!({"op": "init", "goal": "ship it", "todos": [{"label": "mine"}, child]});
        let input = init.as_object().cloned().unwrap_or_default();
        let output = tool.execute(input, &ToolContext::new(std::env::temp_dir()));
        let text = yi_types::message::join_text(&output.result.content, "\n");
        let line = text.lines().find(|line| line.starts_with("dispatched:"));
        assert_eq!(line, Some("dispatched: child"), "{text}");
        Ok(())
    }

    #[test]
    fn dispatched_never_names_a_row_the_owner_runs() -> TestResult {
        let (_temp, engine) = rig("dispatched")?;
        let tool = PlanTool::new(Arc::clone(&engine), Actor::Owner);
        let child =
            json!({"label": "child", "delegation": {"spec": {}, "accept": {"command": "true"}}});
        let init = json!({"op": "init", "goal": "ship it", "todos": [{"label": "mine"}, child]});
        let input = init.as_object().cloned().unwrap_or_default();
        let output = tool.execute(input, &ToolContext::new(std::env::temp_dir()));
        let text = yi_types::message::join_text(&output.result.content, "\n");
        let line = text.lines().find(|line| line.starts_with("dispatched:"));
        assert_eq!(line, None, "an owner's row is never dispatched: {text}");
        assert!(text.contains("spawned agent://ship-it/child"), "{text}");
        Ok(())
    }

    /// Dies with `git rev-parse --show-toplevel` exiting 128 inside a decider (`scripts/wt_home.sh`
    /// in session `01a1d35e`): `ShadowTree::materialize` wrote files into a scratch dir with no
    /// `.git` link, so git-aware scripts inside the materialized snapshot could not resolve the
    /// repository.
    #[test]
    fn a_materialized_shadow_snapshot_runs_git_rev_parse_without_exiting_128() -> TestResult {
        let temp = Scratch::new("yi-shadow-git-decider")?;
        let home = temp.join("home");
        let repo = temp.join("repo");
        std::fs::create_dir_all(&home)?;
        std::fs::create_dir_all(&repo)?;
        let status = yi_tools::keyless_command("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status()?;
        assert!(status.success());
        std::fs::write(repo.join("README.md"), "hi\n")?;
        let plans_dir = repo.join(".yi/plans");
        let store = PlanStore::open(plans_dir.clone())?;
        let snapshotter = yi_runtime::plan::snapshot::shadow_tree(&home, &repo, &plans_dir)
            .ok_or("shadow_tree unavailable")?;
        let engine = Arc::new(
            PlanEngine::new(store, Arc::new(yi_runtime::plan::authority::Unhosted))
                .with_cwd(repo.clone())
                .with_snapshotter(snapshotter),
        );
        let tool = PlanTool::new(engine, Actor::Owner);
        let contract = json!({"class": "inline", "items": [
            {"id": "git-check", "critical": true, "weight": 1,
             "decider": {"cmd": "git rev-parse --show-toplevel >/dev/null"}}
        ]});
        let set = json!({"op": "set", "goal": "check git", "todos": [
            {"label": "run", "contract": contract, "state": "running"}
        ]});
        let ctx = ToolContext::new(repo);
        let out = tool.execute(set.as_object().cloned().unwrap_or_default(), &ctx);
        assert!(!out.is_error);
        let done = json!({"op": "set", "todos": [{"label": "run", "state": "done"}]});
        let out = tool.execute(done.as_object().cloned().unwrap_or_default(), &ctx);
        let text = yi_types::message::join_text(&out.result.content, "\n");
        assert!(
            !text.contains("done refused"),
            "decider failed git rev-parse in materialized snapshot:\n{text}"
        );
        Ok(())
    }
}

const VERIFIER_BIN: &str = "PLAN_VERIFY_DOCKER_BIN";

/// Dies with a contained session's plan check run here or sent to a container that does not
/// mount the verifier's copy: it runs in a one-shot container of the session's image over the
/// copy, and that container is removed after the red check.
#[test]
fn a_contained_sessions_plan_check_runs_in_a_one_shot_container_over_its_copy() -> TestResult {
    let bin = Scratch::new("yi-verify-docker")?;
    let path = crate::node::logging_docker(&bin)?;
    let child = crate::support::rerun_test(
        "plan_verify::contained_verifier_child",
        &[(VERIFIER_BIN, bin.as_os_str()), ("PATH", path.as_os_str())],
    )?;
    let calls = std::fs::read_to_string(bin.join("calls")).unwrap_or_default();
    assert!(child.status.success(), "docker saw:\n{calls}");
    let checks = crate::node::one_shot_checks(&calls)?;
    assert!(
        checks.iter().all(|c| c.contains("-- alpine:3.20 -c ")),
        "{checks:?}"
    );
    Ok(())
}

/// The verifier run the contained test reads, in a process whose PATH starts at the fake docker.
#[test]
fn contained_verifier_child() -> TestResult {
    if std::env::var_os(VERIFIER_BIN).is_none() {
        return Ok(());
    }
    let temp = Scratch::new("yi-verify-contained")?;
    let artifacts = Artifacts::under(&temp);
    let check = put(&artifacts, &manifest("exit 3", 5_000, &[]))?;
    let contract = cmd_contract(check, 5_000)?;
    let wall = yi_runtime::Wall {
        container: Some("yi-root".to_owned()),
        image: Some(yi_runtime::node::Image::new("alpine:3.20")?),
        ..yi_runtime::Wall::default()
    };
    let checker = yi_runtime::goal::Checker::new(None, None, wall);
    let snapshot = Snapshot {
        id: "tree:test",
        root: &temp,
        output: None,
        artifacts: &artifacts,
    };
    let verdict =
        Verifier::new(5_000)
            .with_checker(checker)
            .run(&token(&contract)?, &contract, &snapshot);
    assert!(!verdict.lines().is_empty(), "the check never ran");
    Ok(())
}
