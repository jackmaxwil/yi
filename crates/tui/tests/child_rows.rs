//! A live child's row and its timed or manual exit from the table.
use std::error::Error;
use std::time::{Duration, Instant};

use yi_runtime::ChildStatus;
use yi_tui::app::{App, TuiOptions};
use yi_tui::colors::{ColorTier, Theme};
use yi_tui::keymap::default_keymap;
use yi_tui::motion::Clock;
use yi_types::subagent::{ChildActivity, ChildExit, ChildId, ChildUpdate};

use crate::common;

type TestResult = Result<(), Box<dyn Error>>;

fn at_clock(clock: Clock) -> App {
    let mut app = App::new(
        TuiOptions {
            model: common::test_model("faux-1"),
            session_name: "child rows".to_owned(),
            cwd: "/tmp".to_owned(),
            lane: None,
            context_window: 128_000,
            session_dir: String::new(),
            keys: Vec::new(),
            initial_prompt: None,
            pace: 0,
            follow: yi_types::config::FollowMode::default(),
            subagent_linger: Duration::from_secs(20),
            assist: None,
            start_notice: None,
        },
        Theme::new(ColorTier::TrueColor, true),
        default_keymap(),
        112,
    );
    app.set_clock(clock);
    app
}

fn app() -> App {
    at_clock(Clock::Fixed(Instant::now()))
}

fn running(name: &str) -> ChildUpdate {
    ChildUpdate {
        id: ChildId(format!("sub-{name}")),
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

fn ended(name: &str) -> ChildUpdate {
    ChildUpdate {
        status: ChildStatus::Completed,
        tool_use_count: 2,
        token_count: 35,
        answer_preview: Some("Both rows replayed".to_owned()),
        exit: Some(ChildExit::Completed),
        elapsed_ms: Some(4_000),
        ..running(name)
    }
}

fn table(app: &mut App) -> Result<String, Box<dyn Error>> {
    let (rows, _) = common::screen(app, None, (112, 30))?;
    Ok(rows.join("\n"))
}

#[test]
fn a_finished_child_leaves_when_its_window_expires() -> TestResult {
    let start = Instant::now();
    let mut app = at_clock(Clock::Fixed(start));
    app.adopt(&running("scout"), None, None);
    app.adopt(&ended("scout"), None, None);
    assert!(table(&mut app)?.contains("Scout"));
    app.set_clock(Clock::Fixed(start + Duration::from_secs(19)));
    app.adopt(&ended("scout"), None, None);
    assert!(
        table(&mut app)?.contains("Scout"),
        "row left before its deadline"
    );
    app.set_clock(Clock::Fixed(start + Duration::from_secs(20)));
    app.adopt(&ended("scout"), None, None);
    assert!(
        !table(&mut app)?.contains("Scout"),
        "row stayed past its deadline"
    );
    Ok(())
}

#[test]
fn a_running_child_never_expires() -> TestResult {
    let start = Instant::now();
    let mut app = at_clock(Clock::Fixed(start));
    app.adopt(&running("scout"), None, None);
    app.set_clock(Clock::Fixed(start + Duration::from_secs(3_600)));
    app.adopt(&running("scout"), None, None);
    assert!(
        table(&mut app)?.contains("Scout"),
        "a running child disappeared"
    );
    Ok(())
}

#[test]
fn close_finished_keeps_a_running_sibling() -> TestResult {
    let mut app = app();
    app.adopt(&running("scout"), None, None);
    app.adopt(&ended("scout"), None, None);
    app.adopt(&running("writer"), None, None);
    app.dismiss_finished();
    let rows = table(&mut app)?;
    assert!(rows.contains("Writer"), "{rows}");
    assert!(!rows.contains("Scout"), "{rows}");
    Ok(())
}

#[test]
fn pin_holds_and_resume_gives_a_fresh_window() -> TestResult {
    let start = Instant::now();
    let mut app = at_clock(Clock::Fixed(start));
    app.adopt(&running("scout"), None, None);
    app.adopt(&ended("scout"), None, None);
    let id = ended("scout").id.as_str().to_owned();
    app.pin_child(&id, true);
    app.set_clock(Clock::Fixed(start + Duration::from_secs(100)));
    app.adopt(&ended("scout"), None, None);
    assert!(table(&mut app)?.contains("Scout"), "a pinned row left");
    app.pin_child(&id, false);
    app.set_clock(Clock::Fixed(start + Duration::from_secs(119)));
    app.adopt(&ended("scout"), None, None);
    assert!(
        table(&mut app)?.contains("Scout"),
        "the fresh window expired early"
    );
    app.set_clock(Clock::Fixed(start + Duration::from_secs(120)));
    app.adopt(&ended("scout"), None, None);
    assert!(
        !table(&mut app)?.contains("Scout"),
        "the fresh window never expired"
    );
    Ok(())
}
