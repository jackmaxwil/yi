//! Leak regressions. This file compiles at the head the fix started from, where they are red.
//! The value typed into `/secret` never reaches a prompt, history, the rewriter or a draft file.
use std::error::Error;

use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use yi_tui::Command;
use yi_tui::app::{App, TuiOptions};
use yi_tui::colors::{ColorTier, Theme};
use yi_tui::keymap::default_keymap;
use yi_tui::port::Reply;

use crate::common;

type TestResult = Result<(), Box<dyn Error>>;

const VALUE: &str = "ghp_abc";

fn app() -> App {
    let options = TuiOptions {
        session_name: "secret".to_owned(),
        cwd: "/tmp".to_owned(),
        ..common::options()
    };
    App::new(
        options,
        Theme::new(ColorTier::TrueColor, true),
        default_keymap(),
        100,
    )
}

fn press(app: &mut App, tx: &UnboundedSender<Command>, code: KeyCode, mods: KeyModifiers) {
    let event = Event::Key(KeyEvent::new(code, mods));
    yi_tui::input::handle_terminal_event(app, tx, event);
}

fn type_text(app: &mut App, tx: &UnboundedSender<Command>, text: &str) {
    for c in text.chars() {
        press(app, tx, KeyCode::Char(c), KeyModifiers::NONE);
    }
}

fn commands(rx: &mut UnboundedReceiver<Command>) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(command) = rx.try_recv() {
        out.push(match command {
            Command::KeepSecret { .. } => "keep".to_owned(),
            Command::Prompt(text) | Command::Steer(text) => format!("text {text}"),
            Command::Rewrite { draft, .. } => format!("rewrite {draft}"),
            _ => "other".to_owned(),
        });
    }
    out
}

fn open_secret(app: &mut App, tx: &UnboundedSender<Command>, name: &str) {
    type_text(app, tx, &format!("/secret {name}"));
    press(app, tx, KeyCode::Enter, KeyModifiers::NONE);
}

#[test]
fn a_secret_is_kept_once_and_never_sent_as_text() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    app.apply(Reply::Rewriter(yi_types::config::RewriteLength::Medium));
    open_secret(&mut app, &tx, "github.token");
    type_text(&mut app, &tx, VALUE);
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    let seen = commands(&mut rx);
    assert_eq!(seen, vec!["keep".to_owned()], "{seen:?}");
    Ok(())
}

#[test]
fn a_secret_never_comes_back_from_prompt_history() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    open_secret(&mut app, &tx, "github.token");
    type_text(&mut app, &tx, VALUE);
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    let _ = commands(&mut rx);
    press(&mut app, &tx, KeyCode::Char('r'), KeyModifiers::CONTROL);
    type_text(&mut app, &tx, "ghp");
    assert!(
        !app.composer_text().contains(VALUE),
        "history recalled the value into the prompt: {}",
        app.composer_text()
    );
    Ok(())
}

#[test]
fn the_external_editor_never_opens_over_a_secret() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    open_secret(&mut app, &tx, "github.token");
    type_text(&mut app, &tx, VALUE);
    press(&mut app, &tx, KeyCode::Char('g'), KeyModifiers::CONTROL);
    let _ = commands(&mut rx);
    assert!(
        !app.take_pending_editor(),
        "the editor would write the value to a draft file"
    );
    Ok(())
}

/// Dies with what a press beside the chat adds to it typed into the secret that is asked for, and
/// kept with it, or into the search of what was sent.
#[test]
fn words_added_to_the_prompt_go_nowhere_else() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    type_text(&mut app, &tx, "look:");
    assert!(yi_tui::input::add_to_prompt(&mut app, "tests/é.rs::adds"));
    assert_eq!(app.composer_text(), "look:\ntests/é.rs::adds");
    press(&mut app, &tx, KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert!(!yi_tui::input::add_to_prompt(&mut app, "in the search"));
    let mut app = self::app();
    open_secret(&mut app, &tx, "github.token");
    assert!(!yi_tui::input::add_to_prompt(&mut app, "in the secret"));
    type_text(&mut app, &tx, VALUE);
    let _ = commands(&mut rx);
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    let mut kept = None;
    while let Ok(command) = rx.try_recv() {
        if let Command::KeepSecret { value, .. } = command {
            kept = Some(value.0.clone());
        }
    }
    assert_eq!(kept.as_deref(), Some(VALUE));
    assert_eq!(app.composer_text(), "");
    Ok(())
}

#[test]
fn a_path_is_not_a_secret_name() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    open_secret(&mut app, &tx, "../etc/passwd");
    type_text(&mut app, &tx, VALUE);
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    let seen = commands(&mut rx);
    assert!(
        !seen.contains(&"keep".to_owned()),
        "a path was accepted as a name: {seen:?}"
    );
    Ok(())
}

#[test]
fn escape_cancels_without_history_or_a_command() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    open_secret(&mut app, &tx, "github.token");
    type_text(&mut app, &tx, VALUE);
    press(&mut app, &tx, KeyCode::Esc, KeyModifiers::NONE);
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    let seen = commands(&mut rx);
    assert!(seen.is_empty(), "{seen:?}");
    press(&mut app, &tx, KeyCode::Char('r'), KeyModifiers::CONTROL);
    type_text(&mut app, &tx, "ghp");
    assert!(
        !app.composer_text().contains(VALUE),
        "cancel left the value in prompt history: {}",
        app.composer_text()
    );
    Ok(())
}

#[test]
fn the_value_never_enters_the_composer() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    open_secret(&mut app, &tx, "github.token");
    type_text(&mut app, &tx, VALUE);
    let _ = commands(&mut rx);
    assert!(
        app.composer_text().is_empty(),
        "the composer holds {}",
        app.composer_text()
    );
    Ok(())
}

#[test]
fn a_kept_secret_closes_the_card_and_a_refused_one_keeps_it_open() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    open_secret(&mut app, &tx, "github.token");
    type_text(&mut app, &tx, VALUE);
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    let _ = commands(&mut rx);
    app.apply(Reply::SecretOutcome {
        ok: false,
        text: "keychain refused".to_owned(),
    });
    assert!(
        app.bottom_open(),
        "a refusal closed the card over the value"
    );
    app.apply(Reply::SecretOutcome {
        ok: true,
        text: "saved github.token".to_owned(),
    });
    assert!(!app.bottom_open(), "a kept secret left the card open");
    Ok(())
}
