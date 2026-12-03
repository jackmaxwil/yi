use super::tests::{session, user_texts};
use super::*;
use crate::session::{AgentSession, user_input};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A re-prompt tagged `msg_p1/1` left queued by an aborted run, beside a note of its text.
async fn held_after_an_abort(session: &AgentSession) -> Result<Arc<Shared>, &'static str> {
    let parts = session.parts();
    *parts.shared.status.lock().map_err(|_| "status poisoned")? = Status::Running;
    let tagged = Queued {
        tag: Some("msg_p1/1".to_owned()),
        ..Queued::new(user_input("re-prompt 1"), false, None)
    };
    (parts.shared.follow_up.lock().map_err(|_| "poisoned")?).push(tagged);
    let twin = Queued::new(super::super::task("re-prompt 1"), false, None);
    (parts.shared.steer.lock().map_err(|_| "poisoned")?).push_back(twin);
    parts.shared.signal.fire();
    let shared = Arc::clone(&parts.shared);
    settle(parts, true).await;
    Ok(shared)
}

/// Dies with a check loop that waits forever for a re-prompt the session dropped: a note of
/// the same text left queued kept the wait open.
#[tokio::test]
async fn a_check_loop_releases_a_reprompt_the_session_dropped() -> TestResult {
    let (ours, halt) = (
        ("re-prompt 1", "msg_p1/1"),
        std::sync::atomic::AtomicBool::new(false),
    );
    let session = session(1);
    let mut events = session.subscribe();
    let shared = held_after_an_abort(&session).await?;
    shared.follow_up.lock().map_err(|_| "poisoned")?.clear();
    let run = crate::goal::chase::run_end(&mut events, &session, ours, &halt);
    let dropped = tokio::time::timeout(std::time::Duration::from_secs(10), run).await;
    assert_eq!(dropped, Ok(None));
    Ok(())
}

/// Dies with a check loop that gives up on a re-prompt the session still holds: once the
/// held re-prompt runs, the loop reads that run's own end.
#[tokio::test]
async fn a_check_loop_waits_on_a_held_reprompt_until_it_runs() -> TestResult {
    let (ours, halt) = (
        ("re-prompt 1", "msg_p1/1"),
        std::sync::atomic::AtomicBool::new(false),
    );
    let session = session(2);
    let mut events = session.subscribe();
    held_after_an_abort(&session).await?;
    let run = crate::goal::chase::run_end(&mut events, &session, ours, &halt);
    let starts = async {
        tokio::task::yield_now().await;
        session.follow_up("go on");
    };
    let both = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(run, starts).0
    });
    assert_eq!(both.await, Ok(Some(yi_types::ask_close::FinalKind::Stop)));
    Ok(())
}

/// Dies with a cancelled loop released while its run still ran: the turn's end went out
/// before the run's own, and the client read a second idle. Halted, it waits for idle.
#[tokio::test]
async fn a_halted_wait_returns_only_once_the_run_is_idle() -> TestResult {
    let (ours, halt) = (
        ("re-prompt 1", "msg_p1/1"),
        std::sync::atomic::AtomicBool::new(true),
    );
    let session = session(1);
    let mut events = session.subscribe();
    let parts = session.parts();
    *parts.shared.status.lock().map_err(|_| "status poisoned")? = Status::Running;
    let settled = std::sync::atomic::AtomicBool::new(false);
    let run = async {
        let end = crate::goal::chase::run_end(&mut events, &session, ours, &halt).await;
        (end, settled.load(std::sync::atomic::Ordering::SeqCst))
    };
    let ends = async {
        tokio::task::yield_now().await;
        settled.store(true, std::sync::atomic::Ordering::SeqCst);
        settle(parts, false).await;
    };
    let both = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(run, ends).0
    });
    assert_eq!(both.await, Ok((None, true)));
    Ok(())
}

/// Dies with a cancelled run that ignores its abort holding the loop forever: no idle and
/// no record went out. Past the shutdown grace the loop releases saying the run outlived it.
#[tokio::test(start_paused = true)]
async fn a_halted_wait_on_a_run_that_never_stops_releases_after_the_grace() -> TestResult {
    let (ours, halt) = (
        ("re-prompt 1", "msg_p1/1"),
        std::sync::atomic::AtomicBool::new(true),
    );
    let session = session(1);
    let mut events = session.subscribe();
    *session
        .parts()
        .shared
        .status
        .lock()
        .map_err(|_| "status poisoned")? = Status::Running;
    let end = crate::goal::chase::run_end(&mut events, &session, ours, &halt).await;
    let unstopped = crate::goal::chase::UNSTOPPED.to_owned();
    let mut chase = crate::goal::chase::Chase::new(&session, vec!["true".to_owned()], ".".into());
    chase
        .halt()
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let crate::goal::chase::Step::Release(released) = chase.after(Some(unstopped.clone())).await
    else {
        return Err("re-prompted".into());
    };
    let record = released.record();
    assert_eq!(
        (end, record.kind, record.evidence.contains("SHUTDOWN_GRACE")),
        (
            Some(yi_types::ask_close::FinalKind::Other(unstopped.clone())),
            yi_types::ask_close::CheckKind::Other(unstopped),
            true
        )
    );
    Ok(())
}

/// Dies with a wake starting a run while a checked loop's check runs: that run's end and
/// usage were folded into the checked prompt's record. Paused, only the loop's prompt starts.
#[tokio::test]
async fn a_paused_session_starts_only_a_tagged_prompt_and_wakes_after() -> TestResult {
    let session = session(2);
    session.pause_wakes(true);
    session.submit_queued_alone(user_input("the checked prompt"), "msg_p1".to_owned())?;
    session.wait_idle().await;
    let woke = session.deliver(super::super::task("a heartbeat"), true);
    let held = (session.status(), user_texts(&session).len());
    session.pause_wakes(false);
    session.wait_idle().await;
    assert_eq!(
        (woke, held, user_texts(&session).len()),
        (Delivery::Inboxed, (Status::Idle, 1), 2)
    );
    Ok(())
}

/// Dies with an admit that could not spawn putting a tagged prompt back where a paused
/// session never starts it: the loop that tagged it waited on it until a cancel.
#[test]
fn an_abandoned_admit_keeps_the_prompts_tag() -> TestResult {
    let session = session(1);
    let spawned = session.submit_queued_alone(user_input("ours"), "msg_p1".to_owned());
    let held = (spawned.is_err(), session.holds("msg_p1"));
    let reactor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let ran = reactor.block_on(async {
        session.pause_wakes(true);
        kick(&session.parts());
        session.wait_idle().await;
        user_texts(&session)
    });
    assert_eq!((held, ran), ((true, true), vec!["ours".to_owned()]));
    Ok(())
}
