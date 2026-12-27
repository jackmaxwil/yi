//! The harness runs the check: `sh -c <command>` in the cwd, bounded by the spec's timeout,
//! its stdout parsed as TAP. A bash run by the model is not a run.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use yi_types::spec::{
    CHECK_TIMEOUT_FACTOR, CHECK_TIMEOUT_MAX, CHECK_TIMEOUT_MIN, CheckCommand, Exit, NotRun,
    Outcome, Run, RunKind,
};

pub const CAPTURE_CAP: usize = 262_144;
pub const TAIL_CHARS: usize = 2_000;

fn tail(capture: &yi_tools::CommandCapture) -> String {
    let mut combined = String::new();
    if !capture.stdout.trim().is_empty() {
        combined.push_str(capture.stdout.trim_end());
    }
    if !capture.stderr.trim().is_empty() {
        if !combined.is_empty() {
            combined.push('\n');
        }
        combined.push_str(capture.stderr.trim_end());
    }
    let start = combined
        .char_indices()
        .rev()
        .nth(TAIL_CHARS.saturating_sub(1))
        .map_or(0, |(index, _)| index);
    let mut out = String::new();
    if let Some((kept, total)) = capture.cut {
        out.push_str(&format!(
            "[… kept {kept} of {total} output bytes, CAPTURE_CAP {CAPTURE_CAP}: TAP lines in the cut middle were not read; print only TAP lines to stdout]\n"
        ));
    }
    if start > 0 {
        out.push_str(&format!(
            "[… last {TAIL_CHARS} of {} chars shown, TAIL_CHARS; run the check with bash for the rest]\n",
            combined.chars().count()
        ));
    }
    out.push_str(combined.get(start..).unwrap_or(&combined));
    out
}

/// The baseline's duration times the factor, within the bounds.
pub fn timeout_for(baseline: Duration) -> Duration {
    baseline
        .saturating_mul(CHECK_TIMEOUT_FACTOR)
        .clamp(CHECK_TIMEOUT_MIN, CHECK_TIMEOUT_MAX)
}

#[must_use]
pub fn run_check(
    check: &CheckCommand,
    cwd: &Path,
    timeout: Duration,
    kind: RunKind,
    sandbox: Result<Option<&yi_tools::Sandbox>, &str>,
    container: Option<&str>,
) -> Run {
    let started = Instant::now();
    // A profile that could not be built refuses the run; it never runs the check unconfined.
    let sandbox = match (sandbox, container) {
        (Err(why), None) => {
            let error = why.to_owned();
            let (at, outcome) = (
                yi_session::now_ms(),
                Outcome::NotRun(NotRun::Spawn { error }),
            );
            let duration = started.elapsed();
            return Run {
                at,
                kind,
                duration,
                tail: String::new(),
                outcome,
            };
        }
        (sandbox, _) => sandbox.ok().flatten(),
    };
    // Invariant: a contained session's check runs in its container, as a todo check does.
    let placed = container.map(|name| yi_tools::jobs::in_container(name, cwd, check.as_str()));
    let mut command = match &placed {
        Some((run, _)) => {
            let mut shell = yi_tools::keyless_command("sh");
            shell.args(["-c", run]);
            shell
        }
        None => check_command(check, sandbox),
    };
    command.current_dir(cwd);
    let deadline = started.checked_add(timeout).unwrap_or(started);
    let cancelled: yi_tools::CancelFlag = Arc::new(move || Instant::now() >= deadline);
    let at = yi_session::now_ms();
    let outcome = match yi_tools::run_captured(command, None, &cancelled, CAPTURE_CAP) {
        Err(error) => (Outcome::NotRun(NotRun::Spawn { error }), String::new()),
        Ok(capture) if capture.cancelled => {
            if let Some((_, sweep)) = &placed {
                yi_tools::jobs::run_sweep_within(sweep, Some(yi_tools::jobs::SWEEP_BOUND));
            }
            let after = timeout;
            (Outcome::NotRun(NotRun::Timeout { after }), tail(&capture))
        }
        Ok(capture) => {
            let parsed = super::tap::parse(&capture.stdout);
            let tail = tail(&capture);
            if !parsed.any {
                (Outcome::NotRun(NotRun::NoTap), tail)
            } else {
                let exit = capture.exit_code.map_or(Exit::Signal, Exit::Code);
                (
                    Outcome::Ran {
                        exit,
                        status: parsed.status,
                        diag: parsed.diag,
                        said: parsed.said,
                        metrics: parsed.metrics,
                        unbound: parsed.unbound,
                    },
                    tail,
                )
            }
        }
    };
    Run {
        at,
        kind,
        duration: started.elapsed(),
        tail: outcome.1,
        outcome: outcome.0,
    }
}

/// The check as the model's own command: keyless always, and contained when the session is.
fn check_command(
    check: &CheckCommand,
    sandbox: Option<&yi_tools::Sandbox>,
) -> std::process::Command {
    let (program, args) = match sandbox {
        Some(sandbox) => sandbox.wrap("sh", &["-c", check.as_str()]),
        None => (
            "sh".to_owned(),
            vec!["-c".to_owned(), check.as_str().to_owned()],
        ),
    };
    let mut command = yi_tools::keyless_command(program);
    command.args(args);
    command
}
