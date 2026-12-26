//! The recap row: the quiet spell before it is asked for, what stops it, and how it is drawn.
use crate::common;

use std::error::Error;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use yi_tui::Command;
use yi_tui::app::App;
use yi_tui::motion::Clock;
use yi_tui::port::Reply;
use yi_types::entry::Entry;
use yi_types::event::{AgentEvent, RunEnd};
use yi_types::recap::AcpRecapResult;

type TestResult = Result<(), Box<dyn Error>>;

const SUMMARY: &str = "Phase 3 finished all 48 continuations. The compact backend ran 1.86× \
    faster. All four free-generation attempts were cut off, so training stays on hold.";
const NEXT: &str = "Test independent replication on the recalibrated tasks.";

fn app() -> App {
    let mut app = common::app();
    app.set_clock(Clock::Fixed(Instant::now()));
    app
}

fn press(app: &mut App, tx: &UnboundedSender<Command>, code: KeyCode) {
    let event = Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
    yi_tui::input::handle_terminal_event(app, tx, event);
}

fn end(app: &mut App, reason: RunEnd) {
    app.reduce_agent(AgentEvent::AgentStart);
    app.reduce_agent(AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: Some(reason),
    });
}

fn asked(rx: &mut UnboundedReceiver<Command>) -> Option<(u64, bool)> {
    while let Ok(command) = rx.try_recv() {
        if let Command::Recap { ask, auto } = command {
            return Some((ask, auto));
        }
    }
    None
}

/// Whether a recap is asked for once `secs` more have passed.
fn after(
    app: &mut App,
    tx: &UnboundedSender<Command>,
    rx: &mut UnboundedReceiver<Command>,
    secs: u64,
) -> Option<(u64, bool)> {
    app.advance_clock(Duration::from_secs(secs));
    app.poll_recap(tx);
    asked(rx)
}

fn result(text: Option<&str>, next: Option<&str>, reason: Option<&str>) -> AcpRecapResult {
    AcpRecapResult {
        text: text.map(str::to_owned),
        next: next.map(str::to_owned),
        reason: reason.map(str::to_owned),
        extra: serde_json::Map::new(),
    }
}

fn answer(app: &mut App, ask: Option<u64>, result: AcpRecapResult) -> Vec<String> {
    app.apply(Reply::Recap { ask, result });
    drawn(app)
}

fn drawn(app: &App) -> Vec<String> {
    common::flat_trimmed(&app.reflowed(200))
}

fn recaps(rows: &[String]) -> usize {
    rows.iter().filter(|row| row.contains("Recap:")).count()
}

#[test]
fn a_recap_is_asked_for_at_five_quiet_minutes_and_not_a_second_before() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    end(&mut app, RunEnd::Stop);
    assert_eq!(after(&mut app, &tx, &mut rx, 299), None, "asked at 4:59");
    assert_eq!(after(&mut app, &tx, &mut rx, 1), Some((1, true)));
    assert_eq!(after(&mut app, &tx, &mut rx, 900), None, "asked twice");
}

#[test]
fn a_key_a_draft_and_a_new_turn_each_put_it_off() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut keyed = app();
    end(&mut keyed, RunEnd::Stop);
    assert_eq!(after(&mut keyed, &tx, &mut rx, 299), None);
    press(&mut keyed, &tx, KeyCode::Left);
    assert_eq!(after(&mut keyed, &tx, &mut rx, 299), None, "a key restarts");
    assert!(after(&mut keyed, &tx, &mut rx, 1).is_some());

    let mut drafted = app();
    end(&mut drafted, RunEnd::Stop);
    press(&mut drafted, &tx, KeyCode::Char('h'));
    assert_eq!(after(&mut drafted, &tx, &mut rx, 300), None, "over a draft");
    press(&mut drafted, &tx, KeyCode::Backspace);
    assert!(after(&mut drafted, &tx, &mut rx, 300).is_some());

    let mut busy = app();
    end(&mut busy, RunEnd::Stop);
    busy.reduce_agent(AgentEvent::AgentStart);
    assert_eq!(after(&mut busy, &tx, &mut rx, 300), None, "mid-turn");

    for reason in [RunEnd::Error, RunEnd::Aborted, RunEnd::Length] {
        let mut app = app();
        end(&mut app, reason.clone());
        assert_eq!(after(&mut app, &tx, &mut rx, 300), None, "{reason:?}");
    }
}

#[test]
fn a_recap_still_being_written_is_dropped_by_a_new_turn() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    end(&mut app, RunEnd::Stop);
    let (ask, _) = after(&mut app, &tx, &mut rx, 300).ok_or("not asked")?;
    end(&mut app, RunEnd::Stop);
    let rows = answer(&mut app, Some(ask), result(Some(SUMMARY), None, None));
    assert_eq!(recaps(&rows), 0, "{rows:#?}");
    Ok(())
}

#[test]
fn the_next_step_hangs_under_the_summary_and_is_left_out_when_there_is_none() {
    let mut both = app();
    let rows = answer(&mut both, None, result(Some(SUMMARY), Some(NEXT), None));
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    assert_eq!(
        rows,
        [
            "",
            "  ↳ Recap: Phase 3 finished all 48 continuations. The compact backend ran",
            "           1.86× faster. All four free-generation attempts were cut off, so",
            "           training stays on hold.",
            "           Next: Test independent replication on the recalibrated tasks.",
        ]
    );
    let mut alone = app();
    let rows = answer(&mut alone, None, result(Some("Fixed it."), None, None));
    assert_eq!(rows, ["", "  ↳ Recap: Fixed it."]);
}

#[test]
fn a_narrow_pane_and_wide_characters_stay_inside_the_width() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    yi_tui::input::handle_terminal_event(&mut app, &tx, Event::Resize(30, 24));
    let wide = "修正了侧边栏的计数并且运行了测试，全部通过，但还没有部署到服务器。";
    let rows = answer(&mut app, None, result(Some(wide), Some(NEXT), None));
    assert!(rows.len() > 4, "{rows:#?}");
    for row in &rows {
        let used = unicode_width::UnicodeWidthStr::width(row.as_str());
        assert!(used <= 30, "{used} columns: {row:?}");
    }
    assert!(
        rows.iter().any(|row| row.starts_with("    Next: Test")),
        "{rows:#?}"
    );
}

#[test]
fn a_saved_recap_is_drawn_on_reopen_and_the_ask_on_return_does_not_repeat_it() -> TestResult {
    let entry: Entry = serde_json::from_value(serde_json::json!({
        "type": "custom", "id": "r1", "parentId": null,
        "timestamp": 1, "seq": 1, "customType": "recap",
        "data": {"through": "m9", "summary": SUMMARY, "next": NEXT}
    }))?;
    let mut app = app();
    app.apply(Reply::History(vec![entry]));
    assert_eq!(recaps(&drawn(&app)), 1, "{:#?}", drawn(&app));
    let rows = answer(&mut app, None, result(Some(SUMMARY), Some(NEXT), None));
    assert_eq!(recaps(&rows), 1, "{rows:#?}");
    Ok(())
}

#[test]
fn a_typed_recap_says_why_there_is_none_and_an_automatic_one_stays_silent() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    let mut typed = |app: &mut App| {
        for key in "/recap".chars() {
            press(app, &tx, KeyCode::Char(key));
        }
        press(app, &tx, KeyCode::Enter);
        press(app, &tx, KeyCode::Enter);
        asked(&mut rx).ok_or("/recap asked for nothing")
    };
    let (ask, auto) = typed(&mut app)?;
    assert!(!auto, "a typed ask is not automatic");
    let rows = answer(&mut app, Some(ask), result(None, None, Some("no model")));
    assert!(
        rows.iter().any(|row| row.contains("no recap: no model")),
        "{rows:#?}"
    );
    let (ask, _) = typed(&mut app)?;
    let rows = answer(&mut app, Some(ask), result(None, None, None));
    let said = "nothing to recap: no work since your last message";
    assert!(rows.iter().any(|row| row.contains(said)), "{rows:#?}");

    let mut quiet = common::app();
    let rows = answer(&mut quiet, None, result(None, None, Some("no model")));
    assert!(
        !rows.iter().any(|row| row.contains("no model")),
        "{rows:#?}"
    );
    Ok(())
}
