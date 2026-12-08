//! The Python SDK (`python/yi_sdk`) driving the binary cargo built: its use cases and every
//! documented example, over a private `yi acp` on the stand-in model and over a `yi serve`.

use std::error::Error;
use std::process::Command;

use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// Runs the repo's Python on `args` from `cwd` against the built binary, in a home of its own
/// with no provider key; `what` names the run when it fails.
fn python(what: &str, cwd: &str, args: &[&str]) -> TestResult {
    let dir = Scratch::new("yi-python-sdk")?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the repo's one interpreter ladder picks a Python >= 3.11"
    )]
    let python = Command::new("bash")
        .arg(format!("{ROOT}/scripts/py.sh"))
        .output()?;
    let python = String::from_utf8(python.stdout)?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the contract is a Python program driving the spawned binary"
    )]
    let mut command = Command::new(python.trim());
    command
        .args(args)
        .current_dir(cwd)
        .env("PYTHONPATH", format!("{ROOT}/python/yi_sdk/src"))
        .env("YI_BIN", crate::yi_bin::bin())
        .env("HOME", dir.home()?);
    for (_, key) in yi_types::PROVIDER_KEY_VARS {
        command.env_remove(key);
    }
    let output = command.output()?;
    assert!(
        output.status.success(),
        "{what} failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

/// Runs one unittest target; the Python harness gives each test its own home and git repository
/// under target/, and fails a test that leaves a `yi acp` child or a daemon's worker alive.
fn live(target: &str) -> TestResult {
    python(
        &format!("python/yi_sdk {target}"),
        &format!("{ROOT}/python/yi_sdk/tests"),
        &["-m", "unittest", "-v", target],
    )
}

#[test]
fn the_sdk_hello_world_prints_the_answer_from_the_built_binary() -> TestResult {
    live("live_sdk.Hello")
}

/// The forge bots' one model call on the stand-in model, through `yi ask` and through the SDK:
/// single calls and a whole review round must read alike on both.
#[test]
fn the_bots_model_call_and_a_review_round_read_alike_through_yi_ask_and_the_sdk() -> TestResult {
    python(
        "scripts/pr_review.py --sdk-cases",
        ROOT,
        &["scripts/pr_review.py", "--sdk-cases"],
    )
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn the_sdk_use_cases_and_every_example_run_on_the_built_binary() -> TestResult {
    live("live_sdk")
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn the_sdk_check_word_reruns_a_prompts_check_until_green_on_the_built_binary() -> TestResult {
    live("live_check")
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn the_sdk_joins_a_daemon_session_beside_another_client() -> TestResult {
    live("live_daemon")
}
