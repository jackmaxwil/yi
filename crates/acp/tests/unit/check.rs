use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Dies with an old loop switching off the pause a new checked prompt opened between the
/// close and the unpause: the wakes resume while the loop is still open, then it closes.
#[test]
fn a_finished_loop_resumes_wakes_before_it_takes_prompts() {
    let (done, _released) = tokio::sync::mpsc::unbounded_channel();
    let checks = super::Checks::new(done);
    checks.open("msg_p1", Arc::default());
    let seen = std::cell::Cell::new(false);
    checks.finish(|| seen.set(checks.is_open()));
    assert_eq!((seen.get(), checks.is_open()), (true, false));
}

/// Dies with a loop that ended without releasing: the check stayed open and the wakes
/// paused for good. Dropped unsent, the guard sends a release, or unpauses with none to read.
#[test]
fn a_loop_that_ends_unreleased_still_releases_or_unpauses() {
    let unpaused = Arc::new(AtomicBool::new(false));
    let owed = |done| {
        let flag = Arc::clone(&unpaused);
        super::Owed {
            done: Some(done),
            fallback: super::fallback(&["cargo test".to_owned()]),
            unpause: Some(Box::new(move || flag.store(true, Ordering::SeqCst))),
        }
    };
    let (done, mut released) = tokio::sync::mpsc::unbounded_channel();
    drop(owed(done));
    let sent = released.try_recv().map(|(line, _)| line.kind);
    let first = unpaused.load(Ordering::SeqCst);
    let (done, released) = tokio::sync::mpsc::unbounded_channel();
    drop(released);
    drop(owed(done));
    let kind = yi_types::ask_close::CheckKind::Ended;
    assert_eq!(
        (sent, first, unpaused.load(Ordering::SeqCst)),
        (Ok(kind), false, true)
    );
}

/// Dies with a prompt told the check still runs while a cancelled run that outlived its
/// grace holds the session: the refusal says the run has not stopped.
#[test]
fn a_run_that_outlived_its_cancel_is_named_in_the_refusal() {
    let (done, _released) = tokio::sync::mpsc::unbounded_channel();
    let checks = super::Checks::new(done);
    checks.open("msg_p1", Arc::default());
    checks.outlived();
    let said = checks.refusal().map(|(_, why)| why).unwrap_or_default();
    assert!(
        said.contains("cancelled run of prompt msg_p1 has not stopped"),
        "{said}"
    );
}

/// Dies with a release that waits for a run end the forwarder never read: after a gap
/// dropped it, the turn hung and the session stayed checking. The release sends an idle.
#[test]
fn a_release_after_a_gap_that_dropped_every_end_still_sends_the_idle() {
    let hold = super::Hold::default();
    let (idle, span) = hold.release(false);
    assert!(super::idle(&idle), "{idle:?}");
    assert!(span.is_none());
    let (cancelled, _) = super::Hold::default().release(true);
    let json = serde_json::to_value(&cancelled).unwrap_or_default();
    assert_eq!(json["stopReason"], "cancelled", "{json}");
}
