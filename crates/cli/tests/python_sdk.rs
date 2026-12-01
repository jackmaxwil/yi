//! The Python SDK (`python/yi_sdk`) driving the binary cargo built: its use cases and every
//! documented example, over a private `yi acp` on the stand-in model and over a `yi serve`.

use std::error::Error;
use std::process::Command;

use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

/// Runs one unittest target; the Python harness gives each test its own home and git repository
/// under target/, and fails a test that leaves a `yi acp` child or a daemon's worker alive.
fn live(target: &str) -> TestResult {
    let dir = Scratch::new("yi-python-sdk")?;
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let sdk = format!("{root}/python/yi_sdk");
    #[expect(
        clippy::disallowed_methods,
        reason = "the repo's one interpreter ladder picks a Python >= 3.11"
    )]
    let python = Command::new("bash")
        .arg(format!("{root}/scripts/py.sh"))
        .output()?;
    let python = String::from_utf8(python.stdout)?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the contract is a Python program driving the spawned binary"
    )]
    let mut command = Command::new(python.trim());
    command
        .args(["-m", "unittest", "-v", target])
        .current_dir(format!("{sdk}/tests"))
        .env("PYTHONPATH", format!("{sdk}/src"))
        .env("YI_BIN", crate::yi_bin::bin())
        .env("HOME", dir.home()?);
    for (_, key) in yi_types::PROVIDER_KEY_VARS {
        command.env_remove(key);
    }
    let output = command.output()?;
    assert!(
        output.status.success(),
        "python/yi_sdk {target} failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[test]
fn the_sdk_hello_world_prints_the_answer_from_the_built_binary() -> TestResult {
    live("live_sdk.Hello")
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn the_sdk_use_cases_and_every_example_run_on_the_built_binary() -> TestResult {
    live("live_sdk")
}

/// Dies when examples/same_program.py, unchanged, prints one thing as a program outside Yi and
/// another as a cell inside it, or when the cell's child lands anywhere but the cell's own session.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn one_sdk_program_runs_unchanged_outside_yi_and_as_a_cell_inside() -> TestResult {
    live("live_sdk.SameProgram")
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn the_sdk_joins_a_daemon_session_beside_another_client() -> TestResult {
    live("live_daemon")
}
