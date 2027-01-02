//! Commands run in a container or a microVM box, and the sweep of what a killed one left there.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use super::interpreter;
use crate::process::{OUTPUT_CAP, command};
use crate::tool::CancelFlag;

/// Where a microVM box answers: the program the host resolved, its loopback `serve` port and the
/// key only the host holds.
#[derive(Debug, Clone)]
pub struct PlacedBox {
    pub program: String,
    pub port: u16,
    pub key: String,
}

fn placed_boxes() -> &'static Mutex<HashMap<String, PlacedBox>> {
    static BOXES: OnceLock<Mutex<HashMap<String, PlacedBox>>> = OnceLock::new();
    BOXES.get_or_init(Mutex::default)
}

/// Invariant: a name here is a microVM box, so [`in_container`] runs its commands through that
/// box's `serve` and never through docker.
pub fn register_placed_box(name: &str, placed: PlacedBox) {
    if let Ok(mut boxes) = placed_boxes().lock() {
        boxes.insert(name.to_owned(), placed);
    }
}

pub fn unregister_placed_box(name: &str) {
    if let Ok(mut boxes) = placed_boxes().lock() {
        boxes.remove(name);
    }
}

fn placed_box(name: &str) -> Option<PlacedBox> {
    placed_boxes().lock().ok()?.get(name).cloned()
}

/// The sweep's result: a timeout is unknown work still running, never a failed exit.
pub enum SweepOutcome {
    Completed,
    TimedOut,
    Failed(String),
}

/// What a killed `docker exec` left behind. Incident: an engine asleep answers nothing, so a
/// sweep on a caller's own thread held a check past the deadline it had just hit.
pub fn run_sweep_within(sweep: &str, bound: Option<Duration>) -> SweepOutcome {
    let mut process = command(interpreter());
    process.arg("-c").arg(sweep);
    let until = bound.and_then(|bound| std::time::Instant::now().checked_add(bound));
    let past: CancelFlag =
        Arc::new(move || until.is_some_and(|until| std::time::Instant::now() >= until));
    sweep_outcome(crate::process::run_captured(
        process, None, &past, OUTPUT_CAP,
    ))
}

pub(super) fn sweep_outcome(run: Result<crate::process::CommandCapture, String>) -> SweepOutcome {
    match run {
        Ok(capture) if capture.exit_code == Some(0) => SweepOutcome::Completed,
        Ok(capture) if capture.cancelled => SweepOutcome::TimedOut,
        Ok(capture) => SweepOutcome::Failed(capture.exit_code.map_or_else(
            || "failed without an exit code".to_owned(),
            |code| format!("failed with exit code {code}"),
        )),
        Err(error) => SweepOutcome::Failed(format!("could not run: {error}")),
    }
}

/// The bound the check path sweeps under, since the sweep runs on the thread that owes an answer.
pub const SWEEP_BOUND: Duration = Duration::from_secs(5);

pub fn run_sweep(sweep: &str) {
    run_sweep_within(sweep, None);
}

/// `docker exec` of `command` under `sh -c` in `cwd` inside `container`, quoted for the host shell,
/// and the sweep that kills what a killed call left there; a [`register_placed_box`] name runs `boxlite exec`.
pub fn in_container(container: &str, cwd: &Path, command: &str) -> (String, String) {
    static CALLS: AtomicU64 = AtomicU64::new(0);
    let quote = crate::process::quoted;
    // Invariant: a killed host `docker exec` leaves its process running in the container, and
    // every descendant inherits this mark; the trailing dash keeps call 1's out of call 12's.
    let mark = format!(
        "yi_call={}-{}-",
        std::process::id(),
        CALLS.fetch_add(1, Ordering::Relaxed)
    );
    let (cwd, name) = (quote(&cwd.to_string_lossy()), quote(container));
    let sweep = format!(
        "[ -d /proc/self ] || exit 1; for p in /proc/[0-9]*; do grep -qsF {mark} $p/environ || continue; kill -9 ${{p#/proc/}} || test ! -d \"$p\" || exit 1; done"
    );
    if let Some(placed) = placed_box(container) {
        let prefix = format!(
            "BOXLITE_API_KEY={} {} --url http://127.0.0.1:{} exec",
            quote(&placed.key),
            quote(&placed.program),
            placed.port
        );
        return (
            format!(
                "{prefix} -e {mark} -w {cwd} {name} -- sh -c {}",
                quote(command)
            ),
            format!("{prefix} {name} -- sh -c {}", quote(&sweep)),
        );
    }
    let run = format!(
        "docker exec -e {mark} -w {cwd} {name} sh -c {}",
        quote(command)
    );
    (run, format!("docker exec {name} sh -c {}", quote(&sweep)))
}
