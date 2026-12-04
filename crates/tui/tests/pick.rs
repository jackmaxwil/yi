//! Agent mode: Alt-Down over a table of children, a cursor a letter or an arrow moves.
use std::error::Error;

use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use yi_tui::app::App;
use yi_tui::input::handle_terminal_event;
use yi_tui::roster::REPLY_HINT;
use yi_types::subagent::{ChildActivity, ChildFlag, ChildId, ChildStatus, ChildUpdate};

use crate::common::{self, ListPort, VT100Backend};

type TestResult = Result<(), Box<dyn Error>>;

const SIZE: (u16, u16) = (100, 40);
const MARKS: [char; 6] = ['●', '✕', '◐', '○', '?', '!'];

pub(crate) fn working(name: &str) -> ChildUpdate {
    ChildUpdate {
        id: ChildId(format!("sub-{name}")),
        name: name.to_owned(),
        status: ChildStatus::Running,
        activity: ChildActivity::Executing,
        tool_use_count: 2,
        token_count: 1500,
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

fn asking(name: &str, question: &str) -> ChildUpdate {
    let note = format!("asks {name}-1: {question}");
    ChildUpdate {
        flag: Some(ChildFlag::NeedsYou { note }),
        ..working(name)
    }
}

fn starting(name: &str) -> ChildUpdate {
    ChildUpdate {
        activity: ChildActivity::Waiting,
        tool_use_count: 0,
        token_count: 0,
        ..working(name)
    }
}

fn done(name: &str, answer: &str) -> ChildUpdate {
    ChildUpdate {
        status: ChildStatus::Completed,
        answer_preview: Some(answer.to_owned()),
        ..working(name)
    }
}

fn app_with(children: &[ChildUpdate]) -> App {
    let mut app = App::new(
        common::options(),
        yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true),
        yi_tui::keymap::default_keymap(),
        usize::from(SIZE.0),
    );
    app.set_rows(usize::from(SIZE.1));
    for child in children {
        app.adopt(child, None, None);
    }
    app
}

/// A scout a number, as a wide fan-out names its children.
fn scouts(count: usize) -> Vec<ChildUpdate> {
    let scout = |index| working(&format!("scout-{index:02}"));
    (0..count).map(scout).collect()
}

/// One that asks and twelve at work: four rows and nine dots.
fn crowd() -> Vec<ChildUpdate> {
    let mut family = scouts(12);
    family.push(asking("writer", "Which file name?"));
    family
}

/// The keyboard, and what the app sent the runtime for the keys it got.
struct Keys {
    tx: tokio::sync::mpsc::UnboundedSender<yi_tui::Command>,
    rx: tokio::sync::mpsc::UnboundedReceiver<yi_tui::Command>,
}

impl Keys {
    fn new() -> Self {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        Self { tx, rx }
    }

    fn press(&self, app: &mut App, code: KeyCode) {
        let shift = matches!(code, KeyCode::Char(c) if c.is_uppercase());
        let held = if shift {
            KeyModifiers::SHIFT
        } else {
            KeyModifiers::NONE
        };
        handle_terminal_event(app, &self.tx, Event::Key(KeyEvent::new(code, held)));
    }

    fn alt_down(&self, app: &mut App) {
        let key = KeyEvent::new(KeyCode::Down, KeyModifiers::ALT);
        handle_terminal_event(app, &self.tx, Event::Key(key));
    }

    fn typed(&self, app: &mut App, text: &str) {
        for c in text.chars() {
            self.press(app, KeyCode::Char(c));
        }
    }

    /// One turn of the host loop, then every command sent so far, each as its words.
    fn sent(&mut self, app: &mut App) -> Vec<String> {
        let (_events, none) = std::sync::mpsc::channel();
        yi_tui::tick(app, &mut ListPort::default(), &none, &self.tx);
        let mut sent = Vec::new();
        while let Ok(command) = self.rx.try_recv() {
            sent.push(match command {
                yi_tui::Command::Prompt(text) => format!("prompt {text}"),
                yi_tui::Command::StopChild(child) => format!("stop {child}"),
                yi_tui::Command::Answer {
                    child_id,
                    question,
                    text,
                } => format!("answer {child_id} {question} {text}"),
                _ => "other".to_owned(),
            });
        }
        sent
    }
}

/// Alt-Down and the frame the loop draws before a person's next key.
fn open(app: &mut App, keys: &Keys) -> Result<Frame, Box<dyn Error>> {
    keys.alt_down(app);
    Frame::of(app)
}

/// A framed row's cells between its bars, trimmed.
fn cells(row: &str) -> Vec<&str> {
    let inner = row.trim().trim_start_matches('│').trim_end_matches('│');
    inner.split('│').map(str::trim).collect()
}

fn framed(row: &str) -> bool {
    row.trim_start().starts_with('│')
}

/// One settled frame: its rows, and the terminal that drew them for what text does not carry.
struct Frame {
    rows: Vec<String>,
    terminal: yi_tui::terminal::Terminal<VT100Backend>,
}

impl Frame {
    fn of(app: &mut App) -> Result<Self, Box<dyn Error>> {
        let (rows, terminal) = common::screen(app, None, SIZE)?;
        Ok(Self { rows, terminal })
    }

    /// The table's child rows as drawn: screen row, jump letter if any, and name.
    fn children(&self) -> Vec<(u16, Option<&str>, &str)> {
        let mut out = Vec::new();
        for (at, row) in (0_u16..).zip(&self.rows) {
            let cells = cells(row);
            let [lead, name, _, _, _] = cells.as_slice() else {
                continue;
            };
            if !framed(row) || name.is_empty() || *name == "Name" {
                continue;
            }
            let mut lead = lead.split_whitespace();
            let letter = lead.next().filter(|_| lead.next().is_some());
            out.push((at, letter, *name));
        }
        out
    }

    fn names(&self) -> Vec<&str> {
        self.children().iter().map(|(_, _, name)| *name).collect()
    }

    /// The jump letters down the first column, a blank for a row with none.
    fn letters(&self) -> String {
        let rows = self.children().into_iter();
        rows.map(|(_, letter, _)| letter.unwrap_or(" ")).collect()
    }

    /// The names of the rows drawn on a background: the cursor's row.
    fn lit(&self) -> Vec<&str> {
        let plain = Some(vt100::Color::Default);
        let lit = |at: u16| self.terminal.backend().bgcolor(at, 3) != plain;
        let rows = self.children().into_iter().filter(|(at, _, _)| lit(*at));
        rows.map(|(_, _, name)| name).collect()
    }

    /// Each row of dots: the letter in its first cell, and every dot as whether it is reversed.
    fn dots(&self) -> Vec<(&str, Vec<bool>)> {
        let mut out = Vec::new();
        for (at, row) in (0_u16..).zip(&self.rows) {
            let cells = cells(row);
            let [lead, _, _] = cells.as_slice() else {
                continue;
            };
            if !framed(row) {
                continue;
            }
            let marks = (0_u16..)
                .zip(row.chars())
                .filter(|(_, c)| MARKS.contains(c));
            let reversed = marks.map(|(col, _)| self.terminal.backend().inverse(at, col));
            out.push((*lead, reversed.collect()));
        }
        out
    }

    /// Where the cursor sits among the dots, counted across their rows; empty when on a row.
    fn picked_dots(&self) -> Vec<usize> {
        let dots = self.dots();
        let all = dots.iter().flat_map(|(_, reversed)| reversed);
        let picked = all.enumerate().filter(|(_, reversed)| **reversed);
        picked.map(|(at, _)| at).collect()
    }

    /// The mode's own line, drawn where the composer was.
    fn key_line(&self) -> Option<&str> {
        let line = |row: &&String| row.trim_start().starts_with("Agents  ·");
        self.rows.iter().find(line).map(|row| row.trim())
    }

    /// The row under the table's bottom border.
    fn under_table(&self) -> &str {
        let bottom = |row: &String| row.trim_start().starts_with('└');
        let at = self.rows.iter().position(bottom);
        let under = at.and_then(|at| self.rows.get(at.saturating_add(1)));
        under.map_or("", |row| row.trim())
    }

    fn has(&self, wanted: &str) -> bool {
        self.rows.iter().any(|row| row.trim() == wanted)
    }

    /// A table of one child has no frame: its row as words, the jump letter first.
    fn lone(&self) -> Vec<&str> {
        let child = |words: &Vec<&str>| {
            let mark = words.get(1).and_then(|word| word.chars().next());
            mark.is_some_and(|mark| MARKS.contains(&mark))
        };
        let rows = self.rows.iter().filter(|row| !framed(row));
        let mut rows = rows.map(|row| row.split_whitespace().collect::<Vec<_>>());
        rows.find(child).unwrap_or_default()
    }

    /// The composer's top border, where a reply's title is written.
    fn composer_title(&self) -> Option<&str> {
        let top = |row: &&String| row.trim_start().starts_with('╭');
        self.rows.iter().find(top).map(|row| row.trim())
    }
}

/// Dies with Alt-Down opening a picker over a single child, a keypress more than opening it
/// took; or with two children and no way to choose between them but the first.
#[test]
fn alt_down_opens_the_mode_for_two_children_and_opens_a_lone_child_outright() -> TestResult {
    let keys = Keys::new();
    let mut lone = app_with(&[working("scout")]);
    let frame = open(&mut lone, &keys)?;
    assert_eq!(lone.focused(), Some("sub-scout"), "one child is opened");
    assert_eq!(frame.key_line(), None, "{:#?}", frame.rows);

    let mut two = app_with(&[working("scout"), working("writer")]);
    let frame = open(&mut two, &keys)?;
    assert_eq!(two.focused(), None, "two children open the mode, not one");
    assert!(frame.key_line().is_some(), "{:#?}", frame.rows);
    assert_eq!(frame.letters(), "AS", "{:#?}", frame.rows);

    let mut inside = app_with(&[working("scout"), working("writer")]);
    inside.set_focus(Some("sub-writer".to_owned()));
    let frame = open(&mut inside, &keys)?;
    assert_eq!(inside.focused(), Some("sub-writer"), "the open child stays");
    assert_eq!(frame.key_line(), None, "{:#?}", frame.rows);
    Ok(())
}

/// Dies with `Alt-↓ to answer it` under the one child that asks opening another: a child that
/// ended and landed earlier is first in spawn order, and the key opened that one.
#[test]
fn alt_down_opens_the_one_live_child_past_one_that_already_landed() -> TestResult {
    let keys = Keys::new();
    let mut app = app_with(&[done("scout", "wrote notes.md")]);
    let landed = common::flat_trimmed(&app.take_commits());
    assert_eq!(common::agent_rows(&landed).len(), 1, "{landed:#?}");
    app.adopt(&asking("writer", "Which file name?"), None, None);
    let frame = Frame::of(&mut app)?;
    assert!(frame.has(REPLY_HINT), "{:#?}", frame.rows);
    keys.alt_down(&mut app);
    assert_eq!(
        app.focused(),
        Some("sub-writer"),
        "the key opens the child the hint sits under"
    );
    Ok(())
}

/// Dies with a letter on screen that is not the key that jumps there: a row with no letter, the
/// letters out of home-row order, or every row of dots claiming the one letter the dots share.
#[test]
fn every_row_shows_its_jump_letter_and_the_dots_show_the_next_one_once() -> TestResult {
    let ask = |index: usize| asking(&format!("asker-{index}"), "Which branch?");
    let mut family: Vec<ChildUpdate> = (0..8).map(ask).collect();
    family.extend(scouts(80));
    let mut app = app_with(&family);
    let before = Frame::of(&mut app)?;
    assert_eq!(before.letters(), " ".repeat(8), "{:#?}", before.rows);
    let frame = open(&mut app, &Keys::new())?;
    assert_eq!(frame.letters(), "ASDFGHJK", "{:#?}", frame.rows);
    let dots = frame.dots();
    let leads: Vec<&str> = dots.iter().map(|(lead, _)| *lead).collect();
    let drawn: usize = dots.iter().map(|(_, dots)| dots.len()).sum();
    assert_eq!(drawn, 80, "{:#?}", frame.rows);
    assert_eq!(
        leads,
        ["L", ""],
        "eighty dots take two rows: {:#?}",
        frame.rows
    );
    Ok(())
}

/// Dies with the cursor opening on whichever child was spawned first while one that asks waits
/// rows below it, or with no row lit and nothing to say where Enter will land.
#[test]
fn the_cursor_starts_on_the_child_that_needs_the_reader_most() -> TestResult {
    let family = [
        working("scout"),
        working("planner"),
        asking("writer", "Which file name?"),
    ];
    let mut app = app_with(&family);
    let frame = open(&mut app, &Keys::new())?;
    assert_eq!(frame.names(), ["Writer", "Scout", "Planner"]);
    assert_eq!(frame.lit(), ["Writer"], "{:#?}", frame.rows);
    assert_eq!(frame.picked_dots(), Vec::<usize>::new());
    Ok(())
}

/// Dies with a row's letter doing nothing, or landing a row off the one it is drawn on.
#[test]
fn a_rows_letter_moves_the_cursor_to_that_row() -> TestResult {
    let mut app = app_with(&crowd());
    let keys = Keys::new();
    let frame = open(&mut app, &keys)?;
    assert_eq!(frame.letters(), "ASDF", "{:#?}", frame.rows);
    for (letter, name) in [('d', "Scout 01"), ('F', "Scout 02"), ('a', "Writer")] {
        keys.press(&mut app, KeyCode::Char(letter));
        let frame = Frame::of(&mut app)?;
        assert_eq!(frame.lit(), [name], "{letter}: {:#?}", frame.rows);
    }
    Ok(())
}

/// Dies with the children drawn as dots out of the keyboard's reach: the letter on their cell
/// did nothing. The letter after it names nothing and must leave the cursor where it was.
#[test]
fn the_dots_letter_moves_the_cursor_to_the_first_dot() -> TestResult {
    let mut app = app_with(&crowd());
    let keys = Keys::new();
    let frame = open(&mut app, &keys)?;
    let leads: Vec<&str> = frame.dots().iter().map(|(lead, _)| *lead).collect();
    assert_eq!(leads, ["G"], "{:#?}", frame.rows);
    keys.press(&mut app, KeyCode::Char('h'));
    let frame = Frame::of(&mut app)?;
    assert_eq!(
        frame.lit(),
        ["Writer"],
        "h is past the dots: {:#?}",
        frame.rows
    );
    keys.press(&mut app, KeyCode::Char('g'));
    let frame = Frame::of(&mut app)?;
    assert_eq!(frame.picked_dots(), [0], "{:#?}", frame.rows);
    assert_eq!(frame.lit(), Vec::<&str>::new(), "{:#?}", frame.rows);
    Ok(())
}

/// Where the cursor is: a row's name, or a dot's place among the dots.
fn cursor(frame: &Frame) -> (Vec<&str>, Vec<usize>) {
    (frame.lit(), frame.picked_dots())
}

/// Dies with an arrow skipping a child or stopping at the last row: every child, a row or a
/// dot, is one press from its neighbour, and Left and Right walk as Up and Down do.
#[test]
fn arrows_walk_one_child_at_a_time_through_the_rows_then_the_dots() -> TestResult {
    let mut app = app_with(&crowd());
    let keys = Keys::new();
    open(&mut app, &keys)?;
    let walk = [
        (KeyCode::Down, (vec!["Scout 00"], vec![])),
        (KeyCode::Right, (vec!["Scout 01"], vec![])),
        (KeyCode::Down, (vec!["Scout 02"], vec![])),
        (KeyCode::Down, (vec![], vec![0])),
        (KeyCode::Right, (vec![], vec![1])),
        (KeyCode::Up, (vec![], vec![0])),
        (KeyCode::Left, (vec!["Scout 02"], vec![])),
        (KeyCode::Up, (vec!["Scout 01"], vec![])),
    ];
    for (step, (key, at)) in walk.into_iter().enumerate() {
        keys.press(&mut app, key);
        let frame = Frame::of(&mut app)?;
        assert_eq!(cursor(&frame), at, "step {step}: {:#?}", frame.rows);
    }
    Ok(())
}

/// Dies with a dot picked and nothing to say whose it is: a dot has no name, so the one under
/// the cursor is drawn reversed and a line under the table names it and what it is doing.
#[test]
fn a_picked_dot_is_reversed_and_named_under_the_table() -> TestResult {
    let mut family = crowd();
    family.push(starting("fresh"));
    family.push(done("early", "wrote notes.md"));
    let mut app = app_with(&family);
    let keys = Keys::new();
    let frame = open(&mut app, &keys)?;
    assert_eq!(
        frame.under_table(),
        "",
        "a row needs no name: {:#?}",
        frame.rows
    );
    keys.press(&mut app, KeyCode::Char('g'));
    let said = |frame: &Frame| -> Vec<String> {
        let words = frame.under_table().split_whitespace();
        words.map(str::to_owned).collect()
    };
    let named = [
        (0, vec!["◐", "Scout", "03", "Running", "a", "tool"]),
        (9, vec!["○", "Fresh"]),
        (10, vec!["●", "Early", "wrote", "notes.md"]),
    ];
    let mut at = 0;
    for (dot, words) in named {
        for _ in at..dot {
            keys.press(&mut app, KeyCode::Down);
        }
        at = dot;
        let frame = Frame::of(&mut app)?;
        assert_eq!(frame.picked_dots(), [dot], "{:#?}", frame.rows);
        assert_eq!(said(&frame), words, "dot {dot}: {:#?}", frame.rows);
    }
    Ok(())
}

/// Dies with Enter on a question opening the child's whole transcript when the reader meant to
/// answer it, or with the answer going to the first child that asks instead of the one picked.
#[test]
fn enter_on_a_child_that_asks_binds_the_composer_to_its_question() -> TestResult {
    let family = [
        asking("writer", "Which file name?"),
        working("scout"),
        asking("planner", "Which branch?"),
    ];
    let mut app = app_with(&family);
    let mut keys = Keys::new();
    let frame = open(&mut app, &keys)?;
    assert_eq!(frame.names(), ["Writer", "Planner", "Scout"]);
    keys.press(&mut app, KeyCode::Char('s'));
    keys.press(&mut app, KeyCode::Enter);
    let frame = Frame::of(&mut app)?;
    assert_eq!(frame.key_line(), None, "the mode closed: {:#?}", frame.rows);
    assert_eq!(app.focused(), None, "the child is answered, not opened");
    let title = frame.composer_title().unwrap_or_default();
    assert!(
        title.contains("reply to planner: asks planner-1: Which branch?"),
        "{:#?}",
        frame.rows
    );
    keys.typed(&mut app, "main");
    keys.press(&mut app, KeyCode::Enter);
    assert_eq!(keys.sent(&mut app), ["answer sub-planner planner-1 main"]);
    Ok(())
}

/// Dies with the next draft after an answer going to the same child as a second answer: the
/// child still asks until the runtime clears its flag, and the pick outlived the reply.
#[test]
fn the_draft_after_an_answer_goes_to_the_parent() -> TestResult {
    let mut app = app_with(&[working("scout"), asking("writer", "Which file name?")]);
    let mut keys = Keys::new();
    open(&mut app, &keys)?;
    keys.press(&mut app, KeyCode::Enter);
    Frame::of(&mut app)?;
    keys.typed(&mut app, "notes.md");
    keys.press(&mut app, KeyCode::Enter);
    Frame::of(&mut app)?;
    keys.typed(&mut app, "thanks");
    keys.press(&mut app, KeyCode::Enter);
    let sent = keys.sent(&mut app);
    assert_eq!(
        sent,
        ["answer sub-writer writer-1 notes.md", "prompt thanks"]
    );
    Ok(())
}

/// Dies with Enter on a question doing nothing the reader can see when the box already holds
/// words: the mode closed, no reply title came up, and the draft went to the root as a prompt.
#[test]
fn enter_on_a_child_that_asks_binds_a_draft_already_in_the_box() -> TestResult {
    let mut app = app_with(&[working("scout"), asking("writer", "Which file name?")]);
    let mut keys = Keys::new();
    keys.typed(&mut app, "notes.md");
    let frame = open(&mut app, &keys)?;
    assert_eq!(frame.lit(), ["Writer"], "{:#?}", frame.rows);
    keys.press(&mut app, KeyCode::Enter);
    let frame = Frame::of(&mut app)?;
    let title = frame.composer_title().unwrap_or_default();
    assert!(title.contains("reply to writer"), "{:#?}", frame.rows);
    keys.press(&mut app, KeyCode::Enter);
    assert_eq!(keys.sent(&mut app), ["answer sub-writer writer-1 notes.md"]);
    Ok(())
}

/// Dies with Enter on a child that asks nothing doing nothing: the mode closed and the child
/// the cursor was on stayed shut.
#[test]
fn enter_on_any_other_child_opens_it() -> TestResult {
    let family = [
        asking("writer", "Which file name?"),
        working("scout"),
        working("planner"),
    ];
    let mut app = app_with(&family);
    let keys = Keys::new();
    open(&mut app, &keys)?;
    keys.press(&mut app, KeyCode::Char('d'));
    let frame = Frame::of(&mut app)?;
    assert_eq!(frame.lit(), ["Planner"], "{:#?}", frame.rows);
    keys.press(&mut app, KeyCode::Enter);
    let frame = Frame::of(&mut app)?;
    assert_eq!(app.focused(), Some("sub-planner"));
    assert_eq!(frame.key_line(), None, "the mode closed: {:#?}", frame.rows);
    let title = frame.composer_title().unwrap_or_default();
    assert!(!title.contains("reply to"), "{title:?}");
    Ok(())
}

/// Dies with one stray `x` ending a child's run, which cannot be undone; or with the second
/// press stopping some other child than the one the cursor is on.
#[test]
fn a_second_x_stops_the_picked_child_and_the_first_stops_nothing() -> TestResult {
    let mut app = app_with(&[working("scout"), working("writer")]);
    let mut keys = Keys::new();
    open(&mut app, &keys)?;
    keys.press(&mut app, KeyCode::Char('s'));
    keys.press(&mut app, KeyCode::Char('x'));
    let frame = Frame::of(&mut app)?;
    assert_eq!(keys.sent(&mut app), Vec::<String>::new(), "one press");
    let line = frame.key_line().unwrap_or_default();
    assert!(line.contains("X again stops it"), "{:#?}", frame.rows);
    assert_eq!(frame.lit(), ["Writer"], "the mode stays: {:#?}", frame.rows);
    keys.press(&mut app, KeyCode::Char('x'));
    let frame = Frame::of(&mut app)?;
    assert_eq!(keys.sent(&mut app), ["stop sub-writer"]);
    assert_eq!(frame.key_line(), None, "the mode closed: {:#?}", frame.rows);
    Ok(())
}

/// Dies with a stop armed on one child carried to another, or still armed on return: `x`, a
/// look at a neighbour and back, `x` stopped a child whose confirm the reader had walked away from.
#[test]
fn moving_the_cursor_disarms_a_stop() -> TestResult {
    let moves = [
        [KeyCode::Down, KeyCode::Up],
        [KeyCode::Right, KeyCode::Left],
        [KeyCode::Char('s'), KeyCode::Char('a')],
    ];
    for there_and_back in moves {
        let mut app = app_with(&[working("scout"), working("writer")]);
        let mut keys = Keys::new();
        open(&mut app, &keys)?;
        keys.press(&mut app, KeyCode::Char('x'));
        for key in there_and_back {
            keys.press(&mut app, key);
        }
        let frame = Frame::of(&mut app)?;
        let line = frame.key_line().unwrap_or_default();
        assert_eq!(frame.lit(), ["Scout"], "{:#?}", frame.rows);
        assert!(line.contains("X stops"), "{there_and_back:?}: {line:?}");
        keys.press(&mut app, KeyCode::Char('x'));
        let frame = Frame::of(&mut app)?;
        assert_eq!(
            keys.sent(&mut app),
            Vec::<String>::new(),
            "{there_and_back:?}: the x after a move is a first press"
        );
        assert!(frame.key_line().is_some(), "{:#?}", frame.rows);
    }
    Ok(())
}

/// A plan's children, a hashed scout and two plain ones, as a real fan-out names them.
fn named_family() -> Vec<ChildUpdate> {
    let names = [
        "release-plan/écrire-les-notes",
        "release-plan/read-the-notes",
        "scout-82050ef6",
        "guardrail-scout",
        "writer",
    ];
    names.map(working).to_vec()
}

/// Dies with a filter that matches what the table does not show: typed capitals finding
/// nothing, or a plan's path and a hash tail matching rows that read neither.
#[test]
fn a_typed_filter_narrows_the_table_to_the_names_that_hold_it() -> TestResult {
    let mut app = app_with(&named_family());
    let keys = Keys::new();
    open(&mut app, &keys)?;
    let all = [
        "Écrire les notes",
        "Read the notes",
        "Scout",
        "Guardrail scout",
        "Writer",
    ];
    assert_eq!(Frame::of(&mut app)?.names(), all);
    keys.press(&mut app, KeyCode::Char('/'));
    keys.typed(&mut app, "SCOUT");
    let frame = Frame::of(&mut app)?;
    assert_eq!(frame.names(), ["Scout", "Guardrail scout"]);
    assert_eq!(frame.letters(), "AS", "the letters follow the rows left");
    let line = frame.key_line().unwrap_or_default();
    assert!(
        line.contains("/SCOUT"),
        "the line shows what was typed: {line:?}"
    );
    for _ in "SCOUT".chars() {
        keys.press(&mut app, KeyCode::Backspace);
    }
    assert_eq!(
        Frame::of(&mut app)?.names(),
        all,
        "backspace widens it again"
    );
    for (typed, row) in [
        ("the Notes", ["A", "◐", "Read", "the", "notes"]),
        ("ÉCRIRE", ["A", "◐", "Écrire", "les", "notes"]),
    ] {
        keys.typed(&mut app, typed);
        let frame = Frame::of(&mut app)?;
        let lone = frame.lone();
        assert_eq!(lone.get(..5), Some(row.as_slice()), "{:#?}", frame.rows);
        for _ in typed.chars() {
            keys.press(&mut app, KeyCode::Backspace);
        }
    }
    Ok(())
}

/// Dies with a search that finds nothing drawing an empty frame, or the whole table as if no
/// filter were typed: `release` is the plan's path and `8205` a hash tail, on no row's name.
#[test]
fn a_filter_that_matches_no_name_says_so() -> TestResult {
    for typed in ["zzz", "release", "8205"] {
        let mut app = app_with(&named_family());
        let keys = Keys::new();
        open(&mut app, &keys)?;
        keys.press(&mut app, KeyCode::Char('/'));
        keys.typed(&mut app, typed);
        let frame = Frame::of(&mut app)?;
        assert!(
            frame.has("No agent has that name"),
            "{typed}: {:#?}",
            frame.rows
        );
        assert_eq!(frame.names(), Vec::<&str>::new(), "{typed}");
        let boxed = frame.rows.iter().any(|row| row.contains('┌'));
        assert!(!boxed, "{typed}: no frame round nothing: {:#?}", frame.rows);
    }
    Ok(())
}

/// Dies with `X again stops it` on the key line when no child is under the cursor, and one `x`
/// closing the mode: nothing was armed, since a filter that found nothing leaves nothing to stop.
#[test]
fn nothing_is_armed_while_no_child_is_under_the_cursor() -> TestResult {
    let mut app = app_with(&named_family());
    let keys = Keys::new();
    open(&mut app, &keys)?;
    keys.press(&mut app, KeyCode::Char('/'));
    keys.typed(&mut app, "zzz");
    keys.press(&mut app, KeyCode::Enter);
    let frame = Frame::of(&mut app)?;
    let line = frame.key_line().unwrap_or_default();
    assert!(frame.has("No agent has that name"), "{:#?}", frame.rows);
    assert!(line.contains("/zzz") && !line.contains("again"), "{line:?}");
    keys.press(&mut app, KeyCode::Char('x'));
    let frame = Frame::of(&mut app)?;
    assert!(
        frame.key_line().is_some(),
        "x stops nothing and leaves nothing"
    );
    Ok(())
}

/// Dies with keys typed ahead of a frame dropped: Alt-Down, a letter and Enter read in one
/// turn of the loop, as a busy frame or a script delivers them, closed the mode on nothing.
#[test]
fn keys_typed_before_the_modes_first_frame_still_land() -> TestResult {
    let family = [working("scout"), working("writer"), working("planner")];
    let mut app = app_with(&family);
    let keys = Keys::new();
    keys.alt_down(&mut app);
    keys.press(&mut app, KeyCode::Char('s'));
    keys.press(&mut app, KeyCode::Enter);
    assert_eq!(app.focused(), Some("sub-writer"), "S is the second row");
    Ok(())
}

/// Dies with a filter that cannot be used: Enter dropped it, or left the letters typing into
/// it, so the rows it found were never one key away.
#[test]
fn enter_keeps_the_filter_and_gives_the_letters_back_to_jumping() -> TestResult {
    let mut app = app_with(&named_family());
    let keys = Keys::new();
    open(&mut app, &keys)?;
    keys.press(&mut app, KeyCode::Char('/'));
    keys.typed(&mut app, "scout");
    keys.press(&mut app, KeyCode::Enter);
    let frame = Frame::of(&mut app)?;
    let line = frame.key_line().unwrap_or_default();
    assert_eq!(frame.names(), ["Scout", "Guardrail scout"]);
    assert!(
        line.contains("/scout") && line.contains("jumps"),
        "{line:?}"
    );
    assert_eq!(frame.lit(), ["Scout"], "{:#?}", frame.rows);
    keys.press(&mut app, KeyCode::Char('s'));
    let frame = Frame::of(&mut app)?;
    assert_eq!(frame.names(), ["Scout", "Guardrail scout"], "s jumped");
    assert_eq!(frame.lit(), ["Guardrail scout"], "{:#?}", frame.rows);
    Ok(())
}

/// Dies with no way back from a filter but leaving the mode: Esc while typing clears what was
/// typed and keeps the table up, and only the next Esc leaves.
#[test]
fn esc_clears_a_filter_being_typed_and_the_next_esc_leaves() -> TestResult {
    let mut app = app_with(&named_family());
    let keys = Keys::new();
    open(&mut app, &keys)?;
    keys.press(&mut app, KeyCode::Char('/'));
    keys.typed(&mut app, "scout");
    keys.press(&mut app, KeyCode::Esc);
    let frame = Frame::of(&mut app)?;
    let line = frame.key_line().unwrap_or_default();
    assert_eq!(
        frame.names().len(),
        5,
        "every child is back: {:#?}",
        frame.rows
    );
    assert!(line.contains("/ filters"), "{line:?}");
    keys.press(&mut app, KeyCode::Esc);
    let frame = Frame::of(&mut app)?;
    assert_eq!(frame.key_line(), None, "{:#?}", frame.rows);
    Ok(())
}

/// What the mode adds to a frame and what it takes away: letters, its key line, the composer
/// and the hint that says how to answer.
fn chrome(frame: &Frame) -> (String, bool, bool, bool) {
    (
        frame.letters(),
        frame.key_line().is_some(),
        frame.composer_title().is_some(),
        frame.has(REPLY_HINT),
    )
}

/// Dies with the mode's letters and key line outliving it, or `Alt-↓ to answer it` under a table
/// already in the mode that key opens: Esc puts back the composer and the frame that was there.
#[test]
fn esc_leaves_the_mode_and_takes_its_letters_and_key_line_with_it() -> TestResult {
    let mut app = app_with(&[working("scout"), asking("writer", "Which file name?")]);
    let keys = Keys::new();
    let outside = ("  ".to_owned(), false, true, true);
    assert_eq!(chrome(&Frame::of(&mut app)?), outside);
    let frame = open(&mut app, &keys)?;
    assert_eq!(
        chrome(&frame),
        ("AS".to_owned(), true, false, false),
        "{:#?}",
        frame.rows
    );
    keys.press(&mut app, KeyCode::Esc);
    let frame = Frame::of(&mut app)?;
    assert_eq!(chrome(&frame), outside, "{:#?}", frame.rows);
    assert_eq!(app.focused(), None, "Esc opens nothing");
    Ok(())
}

/// Dies with the cursor sliding to another child when the table reorders under it: a child
/// starts asking and takes the top row, and Enter would have landed on whoever moved in.
#[test]
fn the_cursor_stays_on_its_child_when_the_rows_reorder() -> TestResult {
    let family = [working("scout"), working("writer"), working("planner")];
    let mut app = app_with(&family);
    let keys = Keys::new();
    let frame = open(&mut app, &keys)?;
    assert_eq!(frame.names(), ["Scout", "Writer", "Planner"]);
    assert_eq!(frame.lit(), ["Scout"]);
    app.reduce_child_update(&asking("planner", "Which branch?"));
    let frame = Frame::of(&mut app)?;
    assert_eq!(frame.names(), ["Planner", "Scout", "Writer"]);
    assert_eq!(frame.lit(), ["Scout"], "{:#?}", frame.rows);
    keys.press(&mut app, KeyCode::Enter);
    assert_eq!(app.focused(), Some("sub-scout"));
    Ok(())
}

/// Dies with Enter opening a child that is not on screen: the cursor's child left the table,
/// here by a filter, and the cursor must fall to the first row left, lit and acted on.
#[test]
fn the_cursor_falls_to_the_first_row_when_its_child_leaves_the_table() -> TestResult {
    let family = [working("scout"), working("writer"), working("planner")];
    let mut app = app_with(&family);
    let keys = Keys::new();
    open(&mut app, &keys)?;
    keys.press(&mut app, KeyCode::Char('d'));
    assert_eq!(Frame::of(&mut app)?.lit(), ["Planner"]);
    keys.press(&mut app, KeyCode::Char('/'));
    keys.typed(&mut app, "t");
    keys.press(&mut app, KeyCode::Enter);
    let frame = Frame::of(&mut app)?;
    assert_eq!(frame.names(), ["Scout", "Writer"]);
    assert_eq!(frame.lit(), ["Scout"], "{:#?}", frame.rows);
    keys.press(&mut app, KeyCode::Enter);
    assert_eq!(app.focused(), Some("sub-scout"), "Enter opens the lit row");
    Ok(())
}
