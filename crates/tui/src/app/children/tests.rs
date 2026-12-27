use crate::TuiOptions;
use crate::app::App;
use yi_types::subagent::{ChildActivity, ChildId, ChildStatus, ChildUpdate};

fn update(id: &str, name: &str) -> ChildUpdate {
    ChildUpdate {
        id: ChildId(id.to_owned()),
        name: name.to_owned(),
        status: ChildStatus::Running,
        activity: ChildActivity::Waiting,
        tool_use_count: 0,
        token_count: 0,
        cost: None,
        answer_preview: None,
        error: None,
        exit: None,
        flag: None,
        session: None,
        role: None,
        task: None,
        elapsed_ms: None,
    }
}

fn fresh() -> App {
    let theme = crate::colors::Theme::new(crate::colors::ColorTier::TrueColor, true);
    let options = TuiOptions {
        model: crate::model::model_or_stub("faux", "faux-1"),
        session_name: String::new(),
        cwd: "/tmp".to_owned(),
        lane: None,
        context_window: 128_000,
        session_dir: String::new(),
        keys: Vec::new(),
        initial_prompt: None,
        pace: 0,
        follow: yi_types::config::FollowMode::default(),
        subagent_linger: std::time::Duration::from_secs(20),
        assist: None,
        start_notice: None,
    };
    App::new(options, theme, crate::keymap::default_keymap(), 80)
}
/// A finished child stays on the live table until its grace window expires.
#[test]
fn a_finished_child_stays_until_source_expires() {
    let mut app = fresh();
    let mut ended = update("c1", "Finished child");
    app.adopt(&ended, None, None);
    ended.status = ChildStatus::Completed;
    app.adopt(&ended, None, None);
    let listed = app.roster();
    assert_eq!(
        listed.len(),
        1,
        "the finished child left the live table too early"
    );
    app.sweep_finished(app.clock.now() + std::time::Duration::from_secs(20));
    assert!(
        app.roster().is_empty(),
        "the finished child outlived its grace window"
    );
}

#[test]
fn failed_shares_the_window_and_running_never_expires() {
    let mut app = fresh();
    let mut failed = update("c1", "Failed child");
    app.adopt(&failed, None, None);
    failed.status = ChildStatus::Error;
    app.adopt(&failed, None, None);
    let running = update("c2", "Running child");
    app.adopt(&running, None, None);
    let deadline = app
        .tasks
        .get("c1")
        .and_then(|state| state.grace_until)
        .unwrap_or(app.clock.now());
    app.sweep_finished(deadline - std::time::Duration::from_millis(1));
    assert_eq!(app.roster().len(), 2);
    app.sweep_finished(deadline);
    let ids: Vec<String> = app
        .roster()
        .iter()
        .map(|c| c.cell.child_id.clone())
        .collect();
    assert_eq!(ids, ["c2"], "failed expired, running must remain");
}

#[test]
fn pin_holds_and_resume_starts_a_fresh_window() {
    let mut app = fresh();
    let mut ended = update("c1", "Finished child");
    app.adopt(&ended, None, None);
    ended.status = ChildStatus::Completed;
    app.adopt(&ended, None, None);
    let deadline = app
        .tasks
        .get("c1")
        .and_then(|state| state.grace_until)
        .unwrap_or(app.clock.now());
    app.pin_child("c1", true);
    app.sweep_finished(deadline + std::time::Duration::from_secs(100));
    assert_eq!(app.roster().len(), 1, "a pinned row must stay");
    app.pin_child("c1", false);
    let fresh = app
        .tasks
        .get("c1")
        .and_then(|state| state.grace_until)
        .unwrap_or(app.clock.now());
    assert!(fresh > deadline, "unpin starts a fresh window");
    app.sweep_finished(fresh);
    assert!(app.roster().is_empty());
}

#[test]
fn close_finished_closes_finished_rows_and_keeps_a_running_sibling() {
    let mut app = fresh();
    let mut ended = update("c1", "Finished child");
    app.adopt(&ended, None, None);
    ended.status = ChildStatus::Completed;
    app.adopt(&ended, None, None);
    let running = update("c2", "Running child");
    app.adopt(&running, None, None);
    app.close_finished(app.clock.now());
    let ids: Vec<String> = app
        .roster()
        .iter()
        .map(|c| c.cell.child_id.clone())
        .collect();
    assert_eq!(ids, ["c2"]);
}

#[test]
fn expiry_wake_names_the_earliest_deadline() {
    let mut app = fresh();
    let mut ended = update("c1", "Finished child");
    app.adopt(&ended, None, None);
    ended.status = ChildStatus::Completed;
    app.adopt(&ended, None, None);
    let wake = app.expiry_wake();
    assert!(wake > std::time::Duration::ZERO && wake <= std::time::Duration::from_secs(20));
    app.pin_child("c1", true);
    assert_eq!(app.expiry_wake(), std::time::Duration::MAX);
}
