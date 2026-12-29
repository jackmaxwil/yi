//! The message box while a turn runs: the steering row, and what Ctrl+C does to a draft.
use crate::common;

use std::error::Error;

use crate::scratch::Scratch;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use yi_tui::Command;
use yi_tui::app::{App, TuiOptions};
use yi_tui::colors::{ColorTier, Theme};
use yi_tui::keymap::default_keymap;
use yi_tui::port::Reply;
use yi_types::event::{AgentEvent, Wait};
use yi_types::message::{AgentMessage, UserContent};

type TestResult = Result<(), Box<dyn Error>>;

fn app() -> App {
    app_in("/tmp")
}

fn app_in(cwd: &str) -> App {
    let options = TuiOptions {
        session_name: "input".to_owned(),
        cwd: cwd.to_owned(),
        ..common::options()
    };
    App::new(
        options,
        Theme::new(ColorTier::TrueColor, true),
        default_keymap(),
        80,
    )
}

fn press(app: &mut App, tx: &UnboundedSender<Command>, code: KeyCode, modifiers: KeyModifiers) {
    let event = Event::Key(KeyEvent::new(code, modifiers));
    yi_tui::input::handle_terminal_event(app, tx, event);
}

fn type_text(app: &mut App, tx: &UnboundedSender<Command>, text: &str) {
    for c in text.chars() {
        press(app, tx, KeyCode::Char(c), KeyModifiers::NONE);
    }
}

fn ctrl_c(app: &mut App, tx: &UnboundedSender<Command>) {
    press(app, tx, KeyCode::Char('c'), KeyModifiers::CONTROL);
}

fn sent(rx: &mut UnboundedReceiver<Command>) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(command) = rx.try_recv() {
        out.push(match command {
            Command::Prompt(text) => format!("prompt {text}"),
            Command::Steer(text) => format!("steer {text}"),
            Command::Unsteer(text) => format!("unsteer {text}"),
            Command::Abort => "abort".to_owned(),
            Command::InterruptToSend => "interrupt-to-send".to_owned(),
            _ => "other".to_owned(),
        });
    }
    out
}

fn injected(text: &str) -> AgentEvent {
    AgentEvent::MessageStart {
        message: AgentMessage::user_input(UserContent::Text(text.to_owned()), 0),
    }
}

fn has_row(rows: &[String], needle: &str) -> bool {
    rows.iter().any(|row| row.contains(needle))
}

/// Dies with the `Steering` row outliving its message: the loop injected the steer after the
/// tool batch and the transcript shows it, while the HUD kept calling it queued until AgentEnd.
#[test]
fn a_steer_leaves_the_queued_row_when_the_loop_injects_it() -> TestResult {
    let mut app = app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    app.reduce_agent(AgentEvent::AgentStart);
    for line in ["fast forward main", "then run the tests"] {
        type_text(&mut app, &tx, line);
        press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    }
    assert_eq!(
        sent(&mut rx),
        ["steer fast forward main", "steer then run the tests"]
    );
    let rows = common::live_rows(&mut app)?;
    assert!(has_row(&rows, "Steering · 2"), "{rows:#?}");

    app.reduce_agent(injected("fast forward main"));
    let rows = common::live_rows(&mut app)?;
    assert!(has_row(&rows, "Steering · 1"), "{rows:#?}");
    assert!(has_row(&rows, "then run the tests"), "{rows:#?}");

    app.reduce_agent(injected("then run the tests"));
    let rows = common::live_rows(&mut app)?;
    assert!(!has_row(&rows, "Steering"), "{rows:#?}");
    Ok(())
}

/// Dies with a message sent while an idle session compacts gone from the screen until it runs,
/// or with the key that takes a queued message back finding none.
#[test]
fn a_message_sent_during_a_compaction_shows_as_queued() -> TestResult {
    let mut app = app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    app.reduce_agent(AgentEvent::Wait {
        wait: Some(Wait::Compaction { tokens: 92_000 }),
    });
    let text = "now the na\u{ef}ve docs";
    type_text(&mut app, &tx, text);
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    let rows = common::live_rows(&mut app)?;
    assert!(has_row(&rows, "Queued · 1"), "{rows:#?}");
    assert!(has_row(&rows, text), "{rows:#?}");

    press(&mut app, &tx, KeyCode::Up, KeyModifiers::NONE);
    assert!(!app.awaiting_turn(), "still waited for after it came back");
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    let (prompt, back) = (format!("prompt {text}"), format!("unsteer {text}"));
    assert_eq!(sent(&mut rx), [&*prompt, &*back, &*prompt]);

    app.reduce_agent(AgentEvent::Wait { wait: None });
    app.reduce_agent(AgentEvent::AgentStart);
    app.reduce_agent(injected(text));
    let rows = common::live_rows(&mut app)?;
    assert!(!has_row(&rows, "Queued"), "{rows:#?}");
    assert!(!has_row(&rows, "Steering"), "{rows:#?}");
    Ok(())
}

/// Dies with Esc on a running turn that holds a queued message only arming the hint, or with the
/// habitual second Esc sending another interrupt that stops the turn the message opens.
#[test]
fn escape_with_a_queued_message_interrupts_to_send_it_once() -> TestResult {
    let mut app = app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    app.reduce_agent(AgentEvent::AgentStart);
    type_text(&mut app, &tx, "do this instead");
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    press(&mut app, &tx, KeyCode::Esc, KeyModifiers::NONE);
    press(&mut app, &tx, KeyCode::Esc, KeyModifiers::NONE);
    assert_eq!(
        sent(&mut rx),
        ["steer do this instead", "interrupt-to-send"]
    );
    Ok(())
}

/// Dies with a lone Esc on a running turn with nothing queued aborting at once: it still arms.
#[test]
fn escape_with_nothing_queued_still_needs_a_second_press() -> TestResult {
    let mut app = app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    app.reduce_agent(AgentEvent::AgentStart);
    press(&mut app, &tx, KeyCode::Esc, KeyModifiers::NONE);
    assert!(sent(&mut rx).is_empty());
    press(&mut app, &tx, KeyCode::Esc, KeyModifiers::NONE);
    assert_eq!(sent(&mut rx), ["abort"]);
    Ok(())
}

/// Dies with a typed ask nothing can stop: no turn runs while the advisor works, so Esc opened the
/// entry tree and Ctrl-C only quit. An answered one leaves Esc as it was.
#[test]
fn esc_twice_or_ctrl_c_stops_an_advise_while_no_turn_runs() -> TestResult {
    let mut app = app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ask = |app: &mut App| {
        type_text(app, &tx, "/advise right?");
        press(app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    };
    ask(&mut app);
    press(&mut app, &tx, KeyCode::Esc, KeyModifiers::NONE);
    press(&mut app, &tx, KeyCode::Esc, KeyModifiers::NONE);
    assert_eq!(sent(&mut rx), ["abort"]);
    ask(&mut app);
    press(&mut app, &tx, KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(sent(&mut rx), ["abort"]);
    ask(&mut app);
    app.apply(Reply::Notice("/advise: answered; Yi decides".to_owned()));
    press(&mut app, &tx, KeyCode::Esc, KeyModifiers::NONE);
    press(&mut app, &tx, KeyCode::Esc, KeyModifiers::NONE);
    assert!(sent(&mut rx).is_empty(), "nothing is left to stop");
    Ok(())
}

/// Dies with `wait-idle` walking on before a turn started (A10): a busy prompt was counted off the
/// moment the runtime called it a steer, so one that missed the run's last boundary and opened a
/// turn of its own left every later prompt looking already begun.
#[test]
fn a_busy_prompt_is_awaited_until_a_run_reads_it() -> TestResult {
    for opens_its_own_turn in [false, true] {
        let mut app = app();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        for line in ["first", "second"] {
            type_text(&mut app, &tx, line);
            press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
        }
        app.apply(Reply::Notice("a turn was already running".to_owned()));
        app.reduce_agent(AgentEvent::AgentStart);
        app.reduce_agent(injected("first"));
        if opens_its_own_turn {
            app.reduce_agent(AgentEvent::AgentEnd {
                messages: Vec::new(),
                reason: None,
            });
            assert!(!app.turn_idle(), "the steer's own turn is about to start");
            app.reduce_agent(AgentEvent::AgentStart);
        }
        app.reduce_agent(injected("second"));
        app.reduce_agent(AgentEvent::AgentEnd {
            messages: Vec::new(),
            reason: None,
        });
        assert!(app.turn_idle(), "own turn {opens_its_own_turn}: both read");
        type_text(&mut app, &tx, "third");
        press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            app.awaiting_turn(),
            "own turn {opens_its_own_turn}: a later prompt reads as already begun"
        );
    }
    Ok(())
}

/// Dies with a popup swallowing Ctrl+C: `/` on an empty box and `@` after a word each opened a
/// view whose key handler ignored the key, so the box looked frozen.
#[test]
fn ctrl_c_closes_an_open_popup_before_it_clears_the_draft() -> TestResult {
    let mut app = app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    type_text(&mut app, &tx, "/");
    assert!(app.bottom_open());
    ctrl_c(&mut app, &tx);
    assert!(!app.bottom_open(), "the slash list stays after ctrl-c");
    assert_eq!(app.composer_text(), "/");
    ctrl_c(&mut app, &tx);
    assert_eq!(app.composer_text(), "");

    let dir = Scratch::new("yi-ctrl-c-files")?;
    std::fs::write(dir.join("notes.md"), "")?;
    let mut files = app_in(&dir.display().to_string());
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    type_text(&mut files, &tx, "mail bob@");
    assert!(files.bottom_open());
    ctrl_c(&mut files, &tx);
    assert!(!files.bottom_open(), "the file list stays after ctrl-c");
    assert_eq!(
        files.composer_text(),
        "mail bob@",
        "closing keeps the draft"
    );
    ctrl_c(&mut files, &tx);
    assert_eq!(files.composer_text(), "");
    assert!(sent(&mut rx).is_empty());
    Ok(())
}

/// Dies with a box of only blank lines counted empty by Ctrl+C: nothing cleared, and the press
/// aborted the running turn and armed the quit window instead.
#[test]
fn ctrl_c_clears_a_whitespace_only_draft_without_aborting() -> TestResult {
    let mut app = app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    app.reduce_agent(AgentEvent::AgentStart);
    app.set_draft_if_empty("  \n \n");
    assert!(!app.composer_text().is_empty());
    ctrl_c(&mut app, &tx);
    assert_eq!(app.composer_text(), "");
    assert!(sent(&mut rx).is_empty(), "the clear aborted the run");

    ctrl_c(&mut app, &tx);
    assert_eq!(sent(&mut rx), ["abort"], "an empty box still aborts");
    Ok(())
}

/// Dies with one injected message removing every queued row of the same text: the row count
/// must fall by one, since each queued steer is its own message in the loop.
#[test]
fn an_injected_message_leaves_one_of_two_identical_queued_rows() -> TestResult {
    let mut app = app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    app.reduce_agent(AgentEvent::AgentStart);
    for _ in 0..2 {
        type_text(&mut app, &tx, "go on");
        press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    }
    assert_eq!(sent(&mut rx), ["steer go on", "steer go on"]);
    app.reduce_agent(injected("go on"));
    let rows = common::live_rows(&mut app)?;
    assert!(has_row(&rows, "Steering · 1"), "{rows:#?}");
    app.reduce_agent(AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: None,
    });
    let rows = common::live_rows(&mut app)?;
    assert!(!has_row(&rows, "Steering"), "{rows:#?}");
    Ok(())
}

/// Dies with up doing nothing in the box: a prompt already sent has to be retyped to be seen or
/// changed again.
#[test]
fn up_recalls_the_last_prompt_and_down_hands_the_draft_back() -> TestResult {
    let mut app = app();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    for line in ["first thing", "second thing"] {
        type_text(&mut app, &tx, line);
        press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    }
    type_text(&mut app, &tx, "half a thought");
    press(&mut app, &tx, KeyCode::Up, KeyModifiers::NONE);
    assert_eq!(app.composer_text(), "second thing");
    press(&mut app, &tx, KeyCode::Up, KeyModifiers::NONE);
    assert_eq!(app.composer_text(), "first thing");
    press(&mut app, &tx, KeyCode::Down, KeyModifiers::NONE);
    assert_eq!(app.composer_text(), "second thing");
    press(&mut app, &tx, KeyCode::Down, KeyModifiers::NONE);
    assert_eq!(
        app.composer_text(),
        "half a thought",
        "the draft never came back"
    );
    Ok(())
}

/// Dies with up recalling a prompt out of a multi-row draft: the cursor had a row above it and
/// could not reach it any more.
#[test]
fn up_in_a_multirow_draft_moves_the_cursor_before_it_recalls() -> TestResult {
    let mut app = app();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    type_text(&mut app, &tx, "an older prompt");
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    app.set_draft_if_empty("one\ntwo");
    press(&mut app, &tx, KeyCode::Up, KeyModifiers::NONE);
    assert_eq!(app.composer_text(), "one\ntwo", "the cursor left the draft");
    press(&mut app, &tx, KeyCode::Up, KeyModifiers::NONE);
    assert_eq!(
        app.composer_text(),
        "an older prompt",
        "up on the top row did not recall"
    );
    Ok(())
}

/// Dies with up showing an older prompt while a message waits to be sent: the queued one is what
/// the person means to change, and it stays queued until the run takes it.
#[test]
fn up_edits_a_queued_message_instead_of_recalling_an_older_prompt() -> TestResult {
    let mut app = app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    type_text(&mut app, &tx, "an older prompt");
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    let _ = sent(&mut rx);
    app.reduce_agent(AgentEvent::AgentStart);
    type_text(&mut app, &tx, "queued to change");
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(sent(&mut rx), ["steer queued to change"]);
    press(&mut app, &tx, KeyCode::Up, KeyModifiers::NONE);
    assert_eq!(app.composer_text(), "queued to change");
    assert_eq!(sent(&mut rx), ["unsteer queued to change"]);
    let rows = common::live_rows(&mut app)?;
    assert!(
        !has_row(&rows, "Steering"),
        "the queued row outlived the take-back: {rows:#?}"
    );
    Ok(())
}

/// Dies with a refused take-back leaving the words in the box: sending them again would hand the
/// model a second copy of a message that is still queued.
#[test]
fn a_refused_take_back_empties_the_box_and_says_so() -> TestResult {
    let mut app = app();
    app.set_draft_if_empty("queued to change");
    app.apply(Reply::Untaken("queued to change".to_owned()));
    assert_eq!(app.composer_text(), "");
    app.set_draft_if_empty("something newer");
    app.apply(Reply::Untaken("queued to change".to_owned()));
    assert_eq!(
        app.composer_text(),
        "something newer",
        "a later draft was wiped"
    );
    Ok(())
}

/// Dies with a resumed session recalling nothing: its own turns are what up arrow is for, and
/// the box stayed empty until something was typed.
#[test]
fn a_resumed_session_recalls_its_own_prompts() -> TestResult {
    let mut app = app();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let said = |seq: u64, text: &str| yi_types::entry::Entry::Message {
        id: format!("e{seq}"),
        message: AgentMessage::user_input(UserContent::Text(text.to_owned()), 0),
        terminate: None,
        parent_id: None,
        seq,
        timestamp: yi_types::message::ATTRIBUTED_SINCE_MS + seq,
    };
    app.apply(Reply::History(vec![said(0, "from before the restart")]));
    press(&mut app, &tx, KeyCode::Up, KeyModifiers::NONE);
    assert_eq!(app.composer_text(), "from before the restart");
    Ok(())
}

/// Opens an `@` picker over `cwd` and types `typed` into it.
fn picker_over(cwd: &str, typed: &str) -> App {
    let mut app = app_in(cwd);
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    type_text(&mut app, &tx, &format!("@{typed}"));
    app
}

/// The `[…]` row an `@` picker draws over `cwd`, if it draws one.
fn picker_note(cwd: &str) -> Result<Option<String>, Box<dyn Error>> {
    let mut app = picker_over(cwd, "");
    Ok(common::live_rows(&mut app)?
        .into_iter()
        .find(|row| row.contains("[…]"))
        .map(|row| row.trim().to_owned()))
}

/// Picks what `typed` leaves selected in an `@` picker over `cwd`: what the composer then holds.
fn picked(cwd: &str, typed: &str) -> String {
    let mut app = picker_over(cwd, typed);
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    app.composer_text()
}

fn files_in(dir: &Scratch, numbers: std::ops::Range<usize>) -> TestResult {
    for n in numbers {
        std::fs::File::create(dir.join(format!("f{n:04}.txt")))?;
    }
    Ok(())
}

/// Dies with a picker whose row said "type a path for the rest" while typing a path found
/// nothing: only the first hundred names were searchable, a root `justfile` sorted behind a busy
/// directory fell out of them, and Enter on no match threw the typed text away.
#[test]
fn a_name_typed_into_the_picker_reaches_a_file_past_its_first_hundred() -> TestResult {
    let dir = Scratch::new("yi-picker")?;
    std::fs::File::create(dir.join("justfile"))?;
    std::fs::create_dir(dir.join("alpha"))?;
    for n in 0..150 {
        std::fs::File::create(dir.join(format!("alpha/a{n:03}.txt")))?;
    }
    let at = dir.display().to_string();
    assert_eq!(picked(&at, "justfile"), "justfile ");
    assert_eq!(picked(&at, "a149"), "alpha/a149.txt ");
    assert_eq!(picker_note(&at)?, None, "151 files are all of them");
    Ok(())
}

/// The walk is bounded, and says so: 5,000 names are all of them, 5,001 are a floor.
#[test]
fn a_picker_names_its_cap_one_file_past_five_thousand() -> TestResult {
    let dir = Scratch::new("yi-picker-big")?;
    files_in(&dir, 0..5_000)?;
    let at = dir.display().to_string();
    assert_eq!(picker_note(&at)?, None, "5000 files are all of them");
    files_in(&dir, 5_000..5_001)?;
    assert_eq!(
        picker_note(&at)?.as_deref(),
        Some("[…] 5000 of 5000+ files · picker cap 5000 · Esc, then type the path")
    );
    Ok(())
}

/// The crates tree of this checkout is the life-sized one: hundreds of tracked files, ignored
/// ones skipped. (The checkout root holds the test HOME, which the walk refuses to enter.)
#[test]
fn the_picker_over_this_checkouts_crates_reaches_a_file_deep_in_the_tree() -> TestResult {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()?;
    let at = crates.display().to_string();
    assert_eq!(picked(&at, "tui/src/input.rs"), "tui/src/input.rs ");
    Ok(())
}

fn paste(app: &mut App, tx: &UnboundedSender<Command>, text: &str) {
    yi_tui::input::handle_terminal_event(app, tx, Event::Paste(text.to_owned()));
}

/// Dies with a pasted Makefile recipe reaching the model with its tabs turned into three spaces
/// (and a terminal capture with its escapes dropped): `make` then refuses the recipe it was shown.
#[test]
fn a_pasted_makefile_recipe_reaches_the_prompt_with_its_tabs() -> TestResult {
    let mut app = app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    paste(
        &mut app,
        &tx,
        "build:\r\n\tcc -o app main.c\r\n\t./app --check\x1b[0m",
    );
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(
        sent(&mut rx),
        ["prompt build:\n\tcc -o app main.c\n\t./app --check\x1b[0m"]
    );
    Ok(())
}

/// The box draws what the model will read: a tab as four cells and an escape as its picture, so
/// no control byte reaches the terminal and the row still ends where the text does.
#[test]
fn a_pasted_tab_and_escape_are_drawn_as_cells_not_sent_to_the_terminal() -> TestResult {
    let mut app = app();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    paste(&mut app, &tx, "a\tb\x1b[31mc");
    let rows = common::live_rows(&mut app)?;
    assert!(has_row(&rows, "a    b\u{241b}[31mc"), "{rows:#?}");
    Ok(())
}

/// Dies with a paste into an open `/` list missing the bordered box: the text belongs in the
/// composer, which stays on screen above the matches.
#[test]
fn a_paste_with_a_command_list_open_fills_the_composer() -> TestResult {
    for (pasted, text, tail) in [("mod\nel", "/mod\nel", 0), ("mod\r\nel\n", "/mod\nel\n", 1)] {
        let mut app = app();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        type_text(&mut app, &tx, "/");
        paste(&mut app, &tx, pasted);
        assert_eq!(app.composer_text(), text, "{pasted:?}");
        let rows = common::live_rows(&mut app)?;
        let first = rows
            .iter()
            .position(|row| *row == format!(" │{:<76}│", "/mod"))
            .ok_or_else(|| format!("{pasted:?}: no /mod row: {rows:#?}"))?;
        let want = [format!(" │{:<76}│", "el"), format!(" │{:<76}│", "")];
        assert_eq!(rows.get(first + 1), want.first(), "{pasted:?}: {rows:#?}");
        if tail == 1 {
            assert_eq!(rows.get(first + 2), want.get(1), "{pasted:?}: {rows:#?}");
        }
    }
    Ok(())
}

fn submitted(app: &mut App, tx: &UnboundedSender<Command>, line: &str) {
    paste(app, tx, line);
    press(app, tx, KeyCode::Enter, KeyModifiers::NONE);
}

/// The transcript's rows as the person reads them, one string.
fn transcript(app: &App) -> String {
    app.reflowed(200)
        .iter()
        .map(|row| row.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Dies with `/plna` reaching the model as a prompt: a typo'd command cost a turn and was
/// answered as prose, where a typo should be told so for nothing.
#[test]
fn a_slash_line_naming_no_command_answers_locally_and_names_the_escape() -> TestResult {
    let mut app = app();
    app.set_width(120);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    submitted(&mut app, &tx, "/plna now");
    assert_eq!(sent(&mut rx), Vec::<String>::new(), "a model turn started");
    let rows = transcript(&app);
    assert!(
        rows.contains("unknown command: /plna · start the line with // to send it as a prompt"),
        "{rows}"
    );
    Ok(())
}

/// The popup is where a typo is typed: Enter on a name nothing matches threw the line away
/// without a word.
#[test]
fn a_typo_entered_in_the_slash_popup_gets_the_same_notice() -> TestResult {
    let mut app = app();
    app.set_width(120);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    type_text(&mut app, &tx, "/plna");
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    assert!(!app.bottom_open());
    assert_eq!(sent(&mut rx), Vec::<String>::new());
    assert!(transcript(&app).contains("unknown command: /plna"));
    Ok(())
}

/// `//word` is the escape, and anything that is no word (a path, a code comment) is a prompt as
/// typed: neither may be taken for a command.
#[test]
fn a_double_slash_and_a_slash_path_are_prompts() -> TestResult {
    let mut app = app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    for line in [
        "//plna is a word",
        "/usr/local/bin is on my PATH",
        "// a comment",
        "/* a block comment */",
    ] {
        submitted(&mut app, &tx, line);
    }
    assert_eq!(
        sent(&mut rx),
        [
            "prompt /plna is a word",
            "prompt /usr/local/bin is on my PATH",
            "prompt // a comment",
            "prompt /* a block comment */",
        ]
    );
    Ok(())
}

/// Dies with `/learn` panicking off the runtime thread or starting a turn that never opens its
/// skill: it is sent as a prompt, carrying the user's focus.
#[test]
fn learn_is_sent_as_a_prompt_that_opens_its_skill() -> TestResult {
    let mut app = app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    submitted(&mut app, &tx, "/learn the stale tag");
    let sent = sent(&mut rx);
    let [line] = sent.as_slice() else {
        return Err(format!("{sent:?}").into());
    };
    assert!(
        line.starts_with("prompt /learn: read(\"yi://skills/learn\")"),
        "{line}"
    );
    assert!(line.ends_with("the stale tag"), "{line}");
    Ok(())
}

/// The notice says to type `//`, and a typed `/` opens the popup: Enter there ran `//model` and
/// `//undo` as commands and answered `//plna` with the notice that had just named the escape.
#[test]
fn a_double_slash_typed_in_the_popup_is_a_prompt() -> TestResult {
    let mut app = app();
    app.set_width(120);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    for line in [
        "//plna is a word",
        "//model",
        "//undo",
        "/usr/local/bin is on my PATH",
    ] {
        type_text(&mut app, &tx, line);
        press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
        assert!(!app.bottom_open(), "{line}: a view stayed open");
    }
    assert_eq!(
        sent(&mut rx),
        [
            "prompt /plna is a word",
            "prompt /model",
            "prompt /undo",
            "prompt /usr/local/bin is on my PATH",
        ]
    );
    let rows = transcript(&app);
    assert!(!rows.contains("unknown command"), "{rows}");
    Ok(())
}

fn enter(app: &mut App, tx: &UnboundedSender<Command>) {
    press(app, tx, KeyCode::Enter, KeyModifiers::NONE);
}

/// Dies with Enter in the `/` list submitting the typed `/mo` as a command of that name, which
/// answers "unknown command"; the highlighted match is what runs.
#[test]
fn enter_in_the_command_list_runs_the_highlighted_match() -> TestResult {
    let mut app = app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    type_text(&mut app, &tx, "/mo");
    assert_eq!(
        app.composer_text(),
        "/mo",
        "the typed name lives in the box"
    );
    assert!(app.bottom_open());
    enter(&mut app, &tx);
    assert!(app.bottom_open(), "/model opens the model picker");
    assert_eq!(app.composer_text(), "");
    assert!(sent(&mut rx).is_empty());
    assert!(!transcript(&app).contains("unknown command"));
    Ok(())
}

/// Dies with Esc throwing the typed `/pl` away, or leaving the list up over it: every list sits
/// over the user's own draft, so closing one keeps the draft and the next key edits it.
#[test]
fn escape_closes_the_command_list_and_keeps_the_draft() -> TestResult {
    let mut app = app();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    type_text(&mut app, &tx, "/pl");
    assert_eq!(
        app.composer_text(),
        "/pl",
        "the typed name lives in the box"
    );
    assert!(app.bottom_open());
    press(&mut app, &tx, KeyCode::Esc, KeyModifiers::NONE);
    assert!(!app.bottom_open());
    assert_eq!(app.composer_text(), "/pl");
    type_text(&mut app, &tx, "x");
    assert_eq!(app.composer_text(), "/plx");
    Ok(())
}

/// Dies with Tab dropping the list's highlight: it fills the highlighted name, not the typed prefix.
#[test]
fn tab_in_the_command_list_fills_the_highlighted_name_for_arguments() -> TestResult {
    let mut app = app();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    type_text(&mut app, &tx, "/p");
    press(&mut app, &tx, KeyCode::Down, KeyModifiers::NONE);
    press(&mut app, &tx, KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(app.composer_text(), "/plantree ");
    assert!(!app.bottom_open(), "arguments are typed in the box");
    Ok(())
}

/// Dies with Tab on a pasted `/name` draft, where no list is open, doing nothing: one match fills
/// in place, several open the list and keep the draft.
#[test]
fn tab_on_a_slash_draft_fills_one_match_and_lists_several() -> TestResult {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut one = app();
    paste(&mut one, &tx, "/mod");
    press(&mut one, &tx, KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(one.composer_text(), "/model ");
    assert!(!one.bottom_open());
    let mut several = app();
    paste(&mut several, &tx, "/p");
    press(&mut several, &tx, KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(several.composer_text(), "/p");
    assert!(several.bottom_open(), "several matches open the list");
    Ok(())
}

/// Dies with the list replacing the box: the matches sit above a box that holds the typed text,
/// painted at a pane that does not start at the screen's origin.
#[test]
fn the_command_list_sits_above_the_box_at_a_nonzero_offset() -> TestResult {
    use ratatui::layout::Rect;
    let mut app = app();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    type_text(&mut app, &tx, "/mo");
    let backend = common::VT100Backend::with_scrollback(80, 40, 200);
    let mut terminal = yi_tui::terminal::Terminal::new(backend, 3)?;
    terminal.set_viewport_area(Rect::new(0, 0, 80, 40));
    let area = Rect::new(7, 5, 60, 30);
    let mut scroll = 0;
    terminal.draw(|frame| {
        let _ = yi_tui::render::paint_pane(&mut app, None, frame.buffer_mut(), area, &mut scroll);
    })?;
    let rows: Vec<String> = (0..40)
        .map(|row| terminal.backend().row_text(row))
        .collect();
    let at = |needle: &str| rows.iter().position(|row| row.contains(needle));
    let list = at("model").ok_or_else(|| format!("no match row: {rows:#?}"))?;
    let draft = at("│/mo").ok_or_else(|| format!("no draft row: {rows:#?}"))?;
    assert!(list < draft, "matches above the box: {rows:#?}");
    assert!(rows.get(list).is_some_and(|row| row.starts_with("       ")));
    Ok(())
}

/// Dies with Esc and Ctrl-C throwing away a draft the list was opened over: Tab on a pasted `/p`
/// opens the list, and closing it must leave the draft.
#[test]
fn closing_a_tab_opened_list_keeps_the_draft() -> TestResult {
    for close in [
        (KeyCode::Esc, KeyModifiers::NONE),
        (KeyCode::Char('c'), KeyModifiers::CONTROL),
    ] {
        let mut app = app();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        paste(&mut app, &tx, "/p");
        press(&mut app, &tx, KeyCode::Tab, KeyModifiers::NONE);
        assert!(app.bottom_open());
        press(&mut app, &tx, close.0, close.1);
        assert!(!app.bottom_open());
        assert_eq!(app.composer_text(), "/p", "{close:?}");
    }
    Ok(())
}

/// Dies with Shift-Tab filling the highlighted command like a plain Tab.
#[test]
fn a_modified_tab_in_the_command_list_does_not_fill() -> TestResult {
    let mut app = app();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    type_text(&mut app, &tx, "/p");
    press(&mut app, &tx, KeyCode::Tab, KeyModifiers::SHIFT);
    assert_eq!(app.composer_text(), "/p");
    assert!(app.bottom_open());
    Ok(())
}

/// Dies with the list reappearing over the draft once an approval card that replaced it closes.
#[test]
fn an_approval_replacing_the_command_list_closes_it_and_keeps_the_draft() -> TestResult {
    let mut app = app();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    type_text(&mut app, &tx, "/mo");
    assert_eq!(app.composer_text(), "/mo");
    let (reply, _answer) = std::sync::mpsc::channel();
    app.open_approval(yi_tui::AskRequest {
        title: "run it".to_owned(),
        description: String::new(),
        grants: Vec::new(),
        tool_call_id: None,
        reply,
    });
    press(&mut app, &tx, KeyCode::Char('n'), KeyModifiers::NONE);
    assert!(!app.bottom_open(), "the list is gone with the card");
    assert_eq!(app.composer_text(), "/mo");
    Ok(())
}

/// Dies with the list taller than the screen: the box that holds the typed text was pushed off,
/// so the text was invisible. On kitty the orb's five rows sit above the list too.
#[test]
fn the_command_list_leaves_the_box_on_a_short_screen() -> TestResult {
    for (kitty, height, kept) in [(false, 9, true), (true, 15, true), (true, 9, false)] {
        let mut app = app();
        app.set_width(60);
        app.set_rows(height);
        app.set_kitty(kitty);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        type_text(&mut app, &tx, "/");
        for _ in 0..7 {
            press(&mut app, &tx, KeyCode::Down, KeyModifiers::NONE);
        }
        let rows = common::rows_sized(&mut app, 60, u16::try_from(height)?)?;
        assert!(
            !kept || rows.iter().any(|row| row.starts_with(" › ")),
            "kitty {kitty}: the highlighted row is kept: {rows:#?}"
        );
        assert!(
            rows.iter().any(|row| row.starts_with(" │/")),
            "kitty {kitty}: the box with the typed `/` is on screen: {rows:#?}"
        );
        assert!(
            rows.iter()
                .any(|row| row.contains("[… ") && row.contains("screen cap")),
            "kitty {kitty}: the cut is named: {rows:#?}"
        );
    }
    Ok(())
}

/// Dies with a card row reserved the screen does not have: on a kitty screen where the orb and
/// the box already fill every row, the list's notice pushed the floor past the screen and the
/// box lost its text row.
#[test]
fn the_command_list_yields_when_the_orb_and_box_fill_the_screen() -> TestResult {
    let mut app = app();
    app.set_width(60);
    app.set_rows(8);
    app.set_kitty(true);
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    type_text(&mut app, &tx, "/");
    let rows = common::rows_sized(&mut app, 60, 8)?;
    assert!(
        rows.iter().any(|row| row.starts_with(" │/")),
        "the box with the typed `/` is on screen: {rows:#?}"
    );
    Ok(())
}

/// Dies with the console's pane painter handing the layout an unbounded height: the list never
/// trimmed there and the box vanished on a short pane.
#[test]
fn the_command_list_leaves_the_box_in_a_short_pane() -> TestResult {
    use ratatui::layout::Rect;
    for (kitty, height) in [(false, 9u16), (true, 15), (true, 9)] {
        let mut app = app();
        app.set_kitty(kitty);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        type_text(&mut app, &tx, "/");
        let backend = common::VT100Backend::with_scrollback(80, 40, 200);
        let mut terminal = yi_tui::terminal::Terminal::new(backend, 3)?;
        terminal.set_viewport_area(Rect::new(0, 0, 80, 40));
        let area = Rect::new(7, 5, 60, height);
        let mut scroll = 0;
        terminal.draw(|frame| {
            let _ =
                yi_tui::render::paint_pane(&mut app, None, frame.buffer_mut(), area, &mut scroll);
        })?;
        let rows: Vec<String> = (0..40)
            .map(|row| terminal.backend().row_text(row))
            .collect();
        let inside = &rows[usize::from(area.top())..usize::from(area.bottom())];
        assert!(
            inside.iter().any(|row| row.contains("│/")),
            "kitty {kitty} height {height}: the box is in the pane: {inside:#?}"
        );
        assert!(
            inside
                .iter()
                .any(|row| row.contains("[… ") && row.contains("screen cap")),
            "kitty {kitty} height {height}: the cut is named: {inside:#?}"
        );
    }
    Ok(())
}

#[test]
fn slash_mcp_opens_the_mcp_page() -> TestResult {
    let mut app = app();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    type_text(&mut app, &tx, "/mcp");
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    let rows = common::live_rows(&mut app)?;
    assert!(has_row(&rows, "MCP"), "{rows:#?}");
    Ok(())
}

#[test]
fn escape_after_a_proposal_puts_the_typed_words_back() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    app.apply(Reply::Rewriter(yi_types::config::RewriteLength::Medium));
    type_text(&mut app, &tx, "fix the tset");
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    let Ok(Command::Rewrite { ask, .. }) = rx.try_recv() else {
        return Err("Enter on a typed draft asked no rewrite".into());
    };
    app.apply(Reply::Rewritten {
        ask,
        outcome: Ok("Fix the test.".to_owned()),
    });
    press(&mut app, &tx, KeyCode::Esc, KeyModifiers::NONE);
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(sent(&mut rx), vec!["prompt fix the tset".to_owned()]);
    Ok(())
}

#[test]
fn enter_on_an_empty_composer_sends_nothing_and_asks_no_rewrite() -> TestResult {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app();
    app.apply(Reply::Rewriter(yi_types::config::RewriteLength::Medium));
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    assert!(rx.try_recv().is_err(), "empty Enter sent a command");
    Ok(())
}

#[test]
fn the_secret_field_keeps_the_value_instead_of_prompting() -> TestResult {
    let mut app = app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    type_text(&mut app, &tx, "/secret github.token");
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    type_text(&mut app, &tx, "ghp_abc");
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    let mut seen = Vec::new();
    while let Ok(command) = rx.try_recv() {
        seen.push(match command {
            Command::KeepSecret { name, value } => {
                format!("keep {} {}", name.as_str(), value.expose())
            }
            Command::Prompt(text) => format!("prompt {text}"),
            _ => "other".to_owned(),
        });
    }
    assert_eq!(
        seen,
        vec!["keep github.token ghp_abc".to_owned()],
        "{seen:?}"
    );
    Ok(())
}

/// Dies with Enter sending from inside a list: a numbered brief went out half written, and every
/// marker was typed by hand.
#[test]
fn enter_counts_a_list_and_its_empty_last_item_sends_it() -> TestResult {
    let mut app = app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    type_text(&mut app, &tx, "1. gate is red");
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(
        app.composer_text(),
        "1. gate is red\n2. ",
        "Enter made the next item"
    );
    type_text(&mut app, &tx, "run check");
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.composer_text(), "1. gate is red\n2. run check\n3. ");
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(
        sent(&mut rx),
        vec!["prompt 1. gate is red\n2. run check".to_owned()],
        "the finished list ships with no bare marker"
    );
    assert_eq!(app.composer_text(), "");
    Ok(())
}

/// Dies with a marker a stray key took, or a refused one taken by the next Enter: the right-hand
/// keys take the item, and the left-hand ones leave the box as it was.
#[test]
fn tab_and_right_take_the_marker_where_the_left_side_keys_refuse_it() -> TestResult {
    let mut app = app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    type_text(&mut app, &tx, "- a");
    press(&mut app, &tx, KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(app.composer_text(), "- a\n- ", "Tab took the item");
    type_text(&mut app, &tx, "b");
    press(&mut app, &tx, KeyCode::Right, KeyModifiers::NONE);
    assert_eq!(app.composer_text(), "- a\n- b\n- ", "Right took the item");
    type_text(&mut app, &tx, "c");
    press(&mut app, &tx, KeyCode::Esc, KeyModifiers::NONE);
    assert_eq!(app.composer_text(), "- a\n- b\n- c", "Esc wrote nothing");
    assert!(sent(&mut rx).is_empty(), "Esc wrote no command");
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(
        sent(&mut rx),
        vec!["prompt - a\n- b\n- c".to_owned()],
        "a refused marker stayed refused, so Enter sent the list"
    );
    type_text(&mut app, &tx, "- x");
    press(&mut app, &tx, KeyCode::Left, KeyModifiers::NONE);
    press(&mut app, &tx, KeyCode::Right, KeyModifiers::NONE);
    assert_eq!(
        app.composer_text(),
        "- x",
        "Right did not take the item Left refused"
    );
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(
        sent(&mut rx),
        vec!["prompt - x".to_owned()],
        "Enter sent the draft, the refused item never taken"
    );
    Ok(())
}

/// Dies with a marker offered inside a fence, where a dash is code and not prose.
#[test]
fn a_fence_offers_no_marker() -> TestResult {
    let mut app = app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    app.set_draft_if_empty("```\n- code");
    press(&mut app, &tx, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(
        sent(&mut rx),
        vec!["prompt ```\n- code".to_owned()],
        "a line in a fence is code, so Enter sent it rather than making an item"
    );
    Ok(())
}

/// Dies with the pick that never reached the session: cycling the improve control sends the
/// chosen length so the session and the saved default follow it.
#[test]
fn cycling_the_rewrite_length_tells_the_session() -> TestResult {
    let mut app = app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    app.apply(Reply::Rewriter(yi_types::config::RewriteLength::Medium));
    press(&mut app, &tx, KeyCode::Char('i'), KeyModifiers::ALT);
    let mut picked = Vec::new();
    while let Ok(command) = rx.try_recv() {
        if let Command::RewriteLength(length) = command {
            picked.push(length);
        }
    }
    assert_eq!(picked, vec![yi_types::config::RewriteLength::Long]);
    Ok(())
}
