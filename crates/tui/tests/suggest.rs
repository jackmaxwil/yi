//! The next-prompt suggestion: when it is asked for, what each key does to it, and what it never does.
use crate::common;

use std::error::Error;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use yi_tui::Command;
use yi_tui::app::{App, TuiOptions};
use yi_tui::colors::{ColorTier, Theme};
use yi_tui::keymap::default_keymap;
use yi_tui::motion::Clock;
use yi_tui::port::Reply;
use yi_types::event::{AgentEvent, RunEnd};

type TestResult = Result<(), Box<dyn Error>>;

const LINE: &str = "Run the tests for yi-tui.";

fn app() -> App {
    let options = TuiOptions {
        session_name: "suggest".to_owned(),
        cwd: "/tmp".to_owned(),
        ..common::options()
    };
    let mut app = App::new(
        options,
        Theme::new(ColorTier::TrueColor, true),
        default_keymap(),
        80,
    );
    app.set_clock(Clock::Fixed(Instant::now()));
    app.apply(Reply::Suggester);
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

fn asked(rx: &mut UnboundedReceiver<Command>) -> Option<u64> {
    while let Ok(command) = rx.try_recv() {
        if let Command::Suggest { ask } = command {
            return Some(ask);
        }
    }
    None
}

fn prompts(rx: &mut UnboundedReceiver<Command>) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(command) = rx.try_recv() {
        if let Command::Prompt(text) = command {
            out.push(text);
        }
    }
    out
}

fn showing(
    app: &mut App,
    tx: &UnboundedSender<Command>,
    rx: &mut UnboundedReceiver<Command>,
) -> TestResult {
    end(app, RunEnd::Stop);
    app.advance_clock(Duration::from_secs(2));
    app.poll_suggest(tx);
    let ask = asked(rx).ok_or("no suggestion was asked for")?;
    app.apply(Reply::Suggested {
        ask,
        outcome: Ok(Some(LINE.to_owned())),
    });
    Ok(())
}

#[test]
fn a_suggestion_is_asked_for_only_after_two_idle_seconds_of_a_stopped_turn() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    end(&mut app, RunEnd::Stop);
    app.advance_clock(Duration::from_millis(1900));
    app.poll_suggest(&tx);
    assert_eq!(asked(&mut rx), None, "asked before the idle window ended");
    app.advance_clock(Duration::from_millis(100));
    app.poll_suggest(&tx);
    assert!(asked(&mut rx).is_some(), "not asked once the window ended");
    Ok(())
}

#[test]
fn only_a_stopped_turn_arms_it_and_a_session_without_a_suggester_never_asks() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    for reason in [
        RunEnd::Error,
        RunEnd::Aborted,
        RunEnd::Length,
        RunEnd::Guard,
    ] {
        let mut app = app();
        end(&mut app, reason.clone());
        app.advance_clock(Duration::from_secs(5));
        app.poll_suggest(&tx);
        assert_eq!(asked(&mut rx), None, "{reason:?} armed a suggestion");
    }
    let options = TuiOptions {
        cwd: "/tmp".to_owned(),
        ..common::options()
    };
    let mut bare = App::new(
        options,
        Theme::new(ColorTier::TrueColor, true),
        default_keymap(),
        80,
    );
    bare.set_clock(Clock::Fixed(Instant::now()));
    end(&mut bare, RunEnd::Stop);
    bare.advance_clock(Duration::from_secs(5));
    bare.poll_suggest(&tx);
    assert_eq!(asked(&mut rx), None, "a session with no suggester asked");
    Ok(())
}

#[test]
fn a_key_typed_while_waiting_restarts_the_idle_window_and_a_draft_cancels_it() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    end(&mut app, RunEnd::Stop);
    app.advance_clock(Duration::from_millis(1500));
    press(&mut app, &tx, KeyCode::Char('x'));
    press(&mut app, &tx, KeyCode::Backspace);
    app.advance_clock(Duration::from_millis(1500));
    app.poll_suggest(&tx);
    assert_eq!(asked(&mut rx), None, "the window did not restart on a key");
    app.advance_clock(Duration::from_millis(600));
    press(&mut app, &tx, KeyCode::Char('h'));
    app.poll_suggest(&tx);
    assert_eq!(asked(&mut rx), None, "asked with a draft in the box");
    Ok(())
}

#[test]
fn enter_sends_the_suggested_line_but_not_in_the_instant_after_it_appears() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    showing(&mut app, &tx, &mut rx)?;
    press(&mut app, &tx, KeyCode::Enter);
    assert!(
        prompts(&mut rx).is_empty(),
        "Enter inside the grace sent a prompt"
    );
    app.advance_clock(Duration::from_millis(300));
    press(&mut app, &tx, KeyCode::Enter);
    assert_eq!(prompts(&mut rx), vec![LINE.to_owned()]);
    press(&mut app, &tx, KeyCode::Enter);
    assert!(prompts(&mut rx).is_empty(), "a second Enter sent again");
    Ok(())
}

#[test]
fn space_takes_the_line_without_its_period_and_leaves_the_cursor_to_go_on() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    showing(&mut app, &tx, &mut rx)?;
    press(&mut app, &tx, KeyCode::Char(' '));
    assert_eq!(app.composer_text(), "Run the tests for yi-tui ");
    assert!(prompts(&mut rx).is_empty(), "Space sent the line");
    press(&mut app, &tx, KeyCode::Char('x'));
    assert_eq!(app.composer_text(), "Run the tests for yi-tui x");
    Ok(())
}

#[test]
fn backspace_and_escape_dismiss_it_until_the_next_turn_ends() -> TestResult {
    for code in [KeyCode::Backspace, KeyCode::Esc] {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = app();
        showing(&mut app, &tx, &mut rx)?;
        press(&mut app, &tx, code);
        app.advance_clock(Duration::from_secs(5));
        press(&mut app, &tx, KeyCode::Enter);
        assert!(prompts(&mut rx).is_empty(), "{code:?} left it to be sent");
        assert_eq!(app.composer_text(), "", "{code:?} left text in the box");
        app.poll_suggest(&tx);
        assert_eq!(asked(&mut rx), None, "{code:?} did not stay dismissed");
        end(&mut app, RunEnd::Stop);
        app.advance_clock(Duration::from_secs(2));
        app.poll_suggest(&tx);
        assert!(asked(&mut rx).is_some(), "{code:?} blocked the next turn's");
    }
    Ok(())
}

#[test]
fn any_other_key_dismisses_it_and_types_normally() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    showing(&mut app, &tx, &mut rx)?;
    press(&mut app, &tx, KeyCode::Char('h'));
    assert_eq!(app.composer_text(), "h");
    app.advance_clock(Duration::from_secs(1));
    press(&mut app, &tx, KeyCode::Backspace);
    press(&mut app, &tx, KeyCode::Enter);
    assert!(prompts(&mut rx).is_empty(), "the dismissed line was sent");
    Ok(())
}

#[test]
fn the_line_is_drawn_dimmed_in_an_empty_box_and_gone_once_dismissed() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    showing(&mut app, &tx, &mut rx)?;
    let rows = common::live_rows(&mut app)?;
    assert!(rows.iter().any(|row| row.contains(LINE)), "{rows:#?}");
    press(&mut app, &tx, KeyCode::Esc);
    let rows = common::live_rows(&mut app)?;
    assert!(!rows.iter().any(|row| row.contains(LINE)), "{rows:#?}");
    Ok(())
}

#[test]
fn a_late_answer_for_a_dismissed_ask_is_ignored_and_a_failure_speaks_once() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    end(&mut app, RunEnd::Stop);
    app.advance_clock(Duration::from_secs(2));
    app.poll_suggest(&tx);
    let ask = asked(&mut rx).ok_or("not asked")?;
    press(&mut app, &tx, KeyCode::Char('a'));
    press(&mut app, &tx, KeyCode::Backspace);
    app.apply(Reply::Suggested {
        ask,
        outcome: Ok(Some(LINE.to_owned())),
    });
    let rows = common::live_rows(&mut app)?;
    assert!(
        !rows.iter().any(|row| row.contains(LINE)),
        "a stale answer showed"
    );
    for round in 0..2 {
        end(&mut app, RunEnd::Stop);
        app.advance_clock(Duration::from_secs(2));
        app.poll_suggest(&tx);
        let ask = asked(&mut rx).ok_or("not asked")?;
        app.apply(Reply::Suggested {
            ask,
            outcome: Err("rate limited".to_owned()),
        });
        let said = common::live_rows(&mut app)?
            .iter()
            .any(|row| row.contains("no next-prompt suggestion: rate limited"));
        assert_eq!(said, round == 0, "round {round}");
    }
    Ok(())
}
