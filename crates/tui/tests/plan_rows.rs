//! A `plan` call in the transcript as a row a change, on the real plan a session made: a grid
//! that holds at every width, trouble in a chip, and a run of the same refusal as one block.
use crate::common;
use crate::common::flat;

use std::error::Error;

use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;
use yi_tui::app::App;
use yi_tui::cell::{ToolCell, ToolStatus, TranscriptMode};
use yi_tui::colors::{ColorTier, Theme};
use yi_types::entry::Entry;
use yi_types::event::AgentEvent;
use yi_types::message::{ATTRIBUTED_SINCE_MS, AgentMessage, UserContent};
use yi_types::plan::contract::ItemId;
use yi_types::plan::doc::{PlanId, TodoLabel, TodoStateName};
use yi_types::plan_row::{Change, Check, PlanCall, Refusal, RefusalKind, Step};

type TestResult = Result<(), Box<dyn Error>>;

pub(crate) const GOAL: &str = "Stop the Desktop notebook and file reader from lagging on large \
                               cells, long lines and mid-size files";
pub(crate) const STEPS: [&str; 5] = [
    "Add budget rows that measure the three lags, red today",
    "Keep each notebook cell's input between redraws and cap it at 500 lines",
    "Cut each drawn code line at 2,000 characters with a cut notice",
    "Colour only files under 64 KiB on the UI thread",
    "Land: full desktop gate, every budget, scene pictures, change file",
];
pub(crate) const QUESTION: &str = "The user asked for a plan, not the build. Waiting for the \
                                   go-ahead and for confirmation of the limits (500 lines, 2,000 \
                                   characters, 64 KiB).";
pub(crate) const OPTIONS: [&str; 3] = [
    "Build it with these limits",
    "Change the limits first",
    "Hold, plan only",
];
pub(crate) const DROPPED: &str = "Drive it live: run what changed, capture its text and a picture";
pub(crate) const DROP_WHY: &str = "Investigation only. No code changed, and the throwaway probe \
                                   was moved out to /tmp/lagprobe.rs. The tree is clean.";
const FAILED_CHECKS: &str = "Check “red-before-fix” failed: exit 1. “rows” and “static” passed.";
const EDITED: &str =
    "Its checks were edited after it started. Start the step again to use the new checks.";

pub(crate) fn step(at: usize) -> Result<&'static str, Box<dyn Error>> {
    Ok(STEPS.get(at.saturating_sub(1)).ok_or("no such step")?)
}

pub(crate) fn change(
    title: &str,
    at: u32,
    from: Option<TodoStateName>,
    to: TodoStateName,
) -> Result<Change, Box<dyn Error>> {
    Ok(Change {
        label: TodoLabel::new(title)?,
        at,
        of: 5,
        from,
        to,
        refused: None,
        asks: false,
        note: None,
        options: Vec::new(),
        picked: None,
        checks: None,
        extra: serde_json::Map::new(),
    })
}

pub(crate) fn check_failed() -> Result<Refusal, Box<dyn Error>> {
    let check = |id: &str, passed: bool| -> Result<Check, Box<dyn Error>> {
        Ok(Check {
            id: ItemId::new(id)?,
            passed,
            detail: (!passed).then(|| "exit 1".to_owned()),
            extra: serde_json::Map::new(),
        })
    };
    Ok(Refusal {
        wanted: TodoStateName::Done,
        kind: RefusalKind::CheckFailed,
        detail: String::new(),
        checks: vec![
            check("red-before-fix", false)?,
            check("rows", true)?,
            check("static", true)?,
        ],
        after: None,
        waits: None,
        extra: serde_json::Map::new(),
    })
}

fn checks_changed() -> Refusal {
    Refusal {
        wanted: TodoStateName::Done,
        kind: RefusalKind::ChecksChanged,
        detail: String::new(),
        checks: Vec::new(),
        after: None,
        waits: None,
        extra: serde_json::Map::new(),
    }
}

pub(crate) fn refused(at: u32, refusal: Refusal) -> Result<Change, Box<dyn Error>> {
    let title = step(usize::try_from(at)?)?;
    Ok(Change {
        refused: Some(refusal),
        ..change(
            title,
            at,
            Some(TodoStateName::Running),
            TodoStateName::Running,
        )?
    })
}

pub(crate) fn asking() -> Result<Change, Box<dyn Error>> {
    Ok(Change {
        asks: true,
        note: Some(QUESTION.to_owned()),
        options: OPTIONS
            .iter()
            .map(|o| TodoLabel::new(*o))
            .collect::<Result<_, _>>()?,
        ..change(
            step(1)?,
            1,
            Some(TodoStateName::Pending),
            TodoStateName::Blocked,
        )?
    })
}

pub(crate) fn call(changes: Vec<Change>) -> Result<PlanCall, Box<dyn Error>> {
    Ok(PlanCall {
        plan: PlanId::new("stop-the-desktop-notebook-and-file")?,
        goal: None,
        done: 0,
        total: 5,
        steps: Vec::new(),
        changes,
        extra: serde_json::Map::new(),
    })
}

pub(crate) fn made() -> Result<PlanCall, Box<dyn Error>> {
    let after: [&[u32]; 5] = [&[], &[1], &[1], &[1], &[2, 3, 4]];
    let steps = STEPS.iter().zip(after).map(|(title, after)| {
        Ok::<_, Box<dyn Error>>(Step {
            label: TodoLabel::new(*title)?,
            state: TodoStateName::Pending,
            after: after.to_vec(),
            at: 0,
            extra: serde_json::Map::new(),
        })
    });
    let changes = (1_u32..)
        .zip(STEPS)
        .map(|(at, title)| change(title, at, None, TodoStateName::Pending));
    Ok(PlanCall {
        goal: Some(GOAL.to_owned()),
        steps: steps.collect::<Result<_, _>>()?,
        ..call(changes.collect::<Result<_, _>>()?)?
    })
}

fn theme() -> Theme {
    Theme::new(ColorTier::TrueColor, true)
}

fn cell(call: &PlanCall) -> Result<ToolCell, Box<dyn Error>> {
    Ok(ToolCell {
        name: "plan".to_owned(),
        call_id: "c1".to_owned(),
        status: ToolStatus::Done,
        summary: ToolCell::summary_of("plan", "done"),
        digest: None,
        preview: vec!["plan stop-the-desktop-notebook-and-file: 0 of 5 done".to_owned()],
        elapsed_ms: 5,
        calls: 1,
        details: json!({ "plan": serde_json::to_value(call)? }),
        pictures: Vec::new(),
    })
}

fn rows(call: &PlanCall, width: usize) -> Result<Vec<String>, Box<dyn Error>> {
    let cell = cell(call)?;
    Ok(common::flat_trimmed(&cell.lines(
        width,
        &theme(),
        TranscriptMode::Thinking,
        0,
        "",
    )))
}

/// A row on the grid: each text at its column, then a note flush right at `width`.
pub(crate) fn grid(cols: &[(usize, &str)], note: Option<&str>, width: usize) -> String {
    let mut row = String::new();
    for (col, text) in cols {
        let pad = col
            .saturating_sub(row.width())
            .max(usize::from(!row.is_empty()));
        row.push_str(&" ".repeat(pad));
        row.push_str(text);
    }
    if let Some(note) = note {
        row.push_str(&" ".repeat(width.saturating_sub(row.width() + note.width())));
        row.push_str(note);
    }
    row
}

fn head(mark: &str, word: &str, at: &str, title: &str) -> String {
    grid(&[(2, mark), (4, word), (19, at), (28, title)], None, 0)
}

fn under(text: &str) -> String {
    grid(&[(28, text)], None, 0)
}

/// A reference greedy word wrap, written apart from the renderer's: words in order, a row full
/// at `room` columns.
pub(crate) fn wrapped(text: &str, room: usize) -> Vec<String> {
    let mut rows: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match rows.last_mut() {
            Some(row) if row.width() + 1 + word.width() <= room => {
                row.push(' ');
                row.push_str(word);
            }
            _ => rows.push(word.to_owned()),
        }
    }
    rows
}

/// `text` hung at `col`, wrapped whole at `width`.
pub(crate) fn hung(text: &str, col: usize, width: usize) -> Vec<String> {
    let rows = wrapped(text, width - col);
    rows.iter()
        .map(|row| grid(&[(col, row)], None, 0))
        .collect()
}

/// Dies with a change whose kind reads wrong or sits off the grid: each kind's mark and word,
/// trouble first, and what each says under its title.
#[test]
fn every_kind_of_change_is_one_row_on_the_grid() -> TestResult {
    use TodoStateName::{Abandoned, Blocked, Done, Failed, Pending, Running};
    let finished = Change {
        checks: Some(3),
        ..change(step(1)?, 1, Some(Running), Done)?
    };
    let started = Change {
        picked: Some(TodoLabel::new(OPTIONS[0])?),
        ..change(step(2)?, 2, Some(Pending), Running)?
    };
    let failed = Change {
        note: Some("The budget runner exited 2 before any row ran.".to_owned()),
        ..change(step(3)?, 3, Some(Running), Failed)?
    };
    let dropped = Change {
        note: Some(DROP_WHY.to_owned()),
        of: 6,
        ..change(DROPPED, 6, Some(Pending), Abandoned)?
    };
    let waits = Change {
        of: 6,
        ..change("Wait for the nightly budget run", 6, Some(Pending), Blocked)?
    };
    let all = call(vec![
        finished,
        change(step(5)?, 5, Some(Pending), Pending)?,
        change(step(4)?, 4, Some(Done), Pending)?,
        change("Snap the long-cell scene", 6, None, Pending)?,
        started,
        dropped,
        failed,
        waits,
        refused(1, check_failed()?)?,
        asking()?,
    ])?;
    let shown = rows(&all, 140)?;
    let options = "1 Build it with these limits   2 Change the limits first   3 Hold, plan only";
    let mut expected = vec![head("?", "Needs you", "1 of 5", step(1)?)];
    expected.extend(hung(QUESTION, 28, 140));
    expected.extend([
        under(options),
        head("✕", "Not finished", "1 of 5", step(1)?),
        under(FAILED_CHECKS),
        head("✕", "Failed", "3 of 5", step(3)?),
        under("The budget runner exited 2 before any row ran."),
        head("–", "Dropped", "6 of 6", DROPPED),
    ]);
    expected.extend(hung(DROP_WHY, 28, 140));
    expected.extend([
        head("·", "Waiting", "6 of 6", "Wait for the nightly budget run"),
        head("▶", "Started", "2 of 5", step(2)?),
        under("You chose: Build it with these limits"),
        grid(
            &[(2, "✓"), (4, "Finished"), (19, "1 of 5"), (28, step(1)?)],
            Some("3 checks passed"),
            140,
        ),
        head("+", "Added", "6 of 5", "Snap the long-cell scene"),
        head("○", "Back to do", "4 of 5", step(4)?),
        head("·", "No change", "5 of 5", step(5)?),
    ]);
    assert_eq!(shown, expected, "{shown:#?}");
    Ok(())
}

/// Dies with a made plan read as its tool's raw reply: the goal heads it, then a row a step
/// with what each waits on.
#[test]
fn a_made_plan_lists_its_steps_and_what_each_waits_on() -> TestResult {
    let shown = rows(&made()?, 120)?;
    let row = |at: &str, title: &str, after: Option<&str>| {
        grid(&[(2, "○"), (19, at), (28, title)], after, 120)
    };
    let goal = wrapped(GOAL, 120 - 28);
    let mut expected = vec![head(
        "≡",
        "Plan made",
        "5 steps",
        goal.first().ok_or("no goal")?,
    )];
    expected.extend(goal.iter().skip(1).map(|row| under(row)));
    expected.extend([
        row("1", step(1)?, None),
        row("2", step(2)?, Some("after 1")),
        row("3", step(3)?, Some("after 1")),
        row("4", step(4)?, Some("after 1")),
        row("5", step(5)?, Some("after 2, 3, 4")),
    ]);
    assert_eq!(shown, expected, "{shown:#?}");
    Ok(())
}

/// Dies with a dropped row hidden in the list, or with every unchanged row as loud as the one
/// that moved: the drop is spelled out above the plan, which it then lists.
#[test]
fn a_dropped_row_says_why_above_the_plan_it_leaves() -> TestResult {
    let dropped = Change {
        note: Some(DROP_WHY.to_owned()),
        of: 6,
        ..change(
            DROPPED,
            6,
            Some(TodoStateName::Pending),
            TodoStateName::Abandoned,
        )?
    };
    let mut plan = made()?;
    plan.goal = None;
    plan.changes = vec![
        dropped,
        change("Snap the scene", 7, None, TodoStateName::Pending)?,
    ];
    plan.steps.push(Step {
        label: TodoLabel::new(DROPPED)?,
        state: TodoStateName::Abandoned,
        after: Vec::new(),
        at: 0,
        extra: serde_json::Map::new(),
    });
    plan.steps.push(Step {
        label: TodoLabel::new("Snap the scene")?,
        state: TodoStateName::Pending,
        after: vec![5],
        at: 0,
        extra: serde_json::Map::new(),
    });
    let cell = cell(&plan)?;
    let lines = cell.lines(120, &theme(), TranscriptMode::Thinking, 0, "");
    let shown = common::flat_trimmed(&lines);
    assert_eq!(
        shown.first(),
        Some(&head("≡", "Plan", "5 steps", ""))
            .map(|r| r.trim_end().to_owned())
            .as_ref()
    );
    assert_eq!(shown.get(1), Some(&head("–", "Dropped", "6 of 6", DROPPED)));
    assert!(!shown.iter().any(|row| row.contains("Added")), "{shown:#?}");
    let tone = |title: &str| {
        lines.iter().find_map(|line| {
            let span = line.spans.iter().find(|span| span.content == title)?;
            let text = theme().text;
            Some(span.style.fg == Some(text))
        })
    };
    assert_eq!(
        tone("Snap the scene"),
        Some(true),
        "a row this call added is in the text tone"
    );
    assert_eq!(tone(step(1)?), Some(false), "a row it left alone is quiet");
    assert_eq!(shown.len(), 1 + 3 + 7, "{shown:#?}");
    Ok(())
}

/// Dies at the limit or one past it: twelve steps show whole, a thirteenth is counted.
#[test]
fn twelve_steps_show_whole_and_a_thirteenth_is_counted() -> TestResult {
    let listed = |count: usize| -> Result<Vec<String>, Box<dyn Error>> {
        let mut plan = made()?;
        plan.steps = (1..=count)
            .map(|at| {
                Ok::<_, Box<dyn Error>>(Step {
                    label: TodoLabel::new(format!("Step number {at}"))?,
                    state: TodoStateName::Pending,
                    after: Vec::new(),
                    at: 0,
                    extra: serde_json::Map::new(),
                })
            })
            .collect::<Result<_, _>>()?;
        rows(&plan, 120)
    };
    let twelve = listed(12)?;
    assert_eq!(
        twelve.last(),
        Some(&grid(
            &[(2, "○"), (19, "12"), (28, "Step number 12")],
            None,
            0
        ))
    );
    let thirteen = listed(13)?;
    assert_eq!(thirteen.len(), twelve.len() + 1, "{thirteen:#?}");
    assert_eq!(thirteen.last(), Some(&under("1 more step")));
    Ok(())
}

/// Dies with a call that changed nothing drawn as an empty card.
#[test]
fn a_call_that_changes_nothing_says_so_with_the_count() -> TestResult {
    let mut quiet = call(Vec::new())?;
    quiet.done = 1;
    assert_eq!(
        rows(&quiet, 80)?,
        [grid(
            &[(2, "·"), (4, "No change"), (19, "1 of 5 done")],
            None,
            0
        )]
    );
    Ok(())
}

/// Dies with a failed call read as "No change": an error that refused no row, such as an
/// unknown label, lost its words to the count.
#[test]
fn a_failed_call_that_refused_no_row_keeps_its_error() -> TestResult {
    let error = "plan: no todo labelled \"nope\" in stop-the-desktop-notebook-and-file";
    let failed = ToolCell {
        status: ToolStatus::Failed,
        preview: vec![error.to_owned()],
        ..cell(&call(Vec::new())?)?
    };
    let shown = flat(&failed.lines(80, &theme(), TranscriptMode::Thinking, 0, ""));
    assert!(
        !shown.iter().any(|row| row.contains("No change")),
        "{shown:#?}"
    );
    assert!(shown.iter().any(|row| row.contains("nope")), "{shown:#?}");
    Ok(())
}

/// Dies with a word cut or a row past the edge: at 120, 80 and 40 columns every row fits and
/// every word of every title, reason, question and option is still there.
#[test]
fn no_width_clips_a_title_a_reason_or_an_option() -> TestResult {
    let wide = "Kürze jede gezeichnete Zeile — 日本語のテキストも — auf 2 000 Zeichen";
    let all = call(vec![
        asking()?,
        refused(1, check_failed()?)?,
        Change {
            note: Some(DROP_WHY.to_owned()),
            ..change(
                wide,
                3,
                Some(TodoStateName::Pending),
                TodoStateName::Abandoned,
            )?
        },
    ])?;
    let words = |rows: &[String]| -> Vec<String> {
        rows.iter()
            .flat_map(|row| row.split_whitespace().map(str::to_owned))
            .collect()
    };
    let reference = words(&rows(&all, 400)?);
    for width in [120, 80, 40] {
        let shown = rows(&all, width)?;
        for row in &shown {
            assert!(
                row.width() <= width,
                "{width}: {row:?} is {} wide",
                row.width()
            );
            assert!(!row.contains('…'), "{width}: {row:?}");
        }
        assert_eq!(words(&shown), reference, "{width}: {shown:#?}");
        let hang = if width < 60 { 4 } else { 28 };
        let sub = shown
            .iter()
            .find(|row| row.trim_start().starts_with("Investigation"));
        let at = sub.map(|row| row.width() - row.trim_start().width());
        assert_eq!(at, Some(hang), "{width}: {shown:#?}");
    }
    Ok(())
}

/// Dies with the new rows drawn where the old card is still owed: a session saved before the
/// record existed, the verbose view and a call still running all draw today's card.
#[test]
fn old_sessions_verbose_and_running_calls_draw_the_card() -> TestResult {
    let with = cell(&call(vec![refused(1, check_failed()?)?])?)?;
    let without = ToolCell {
        details: json!({}),
        ..with.clone()
    };
    let lines = |cell: &ToolCell, mode| flat(&cell.lines(100, &theme(), mode, 0, ""));
    let card = lines(&without, TranscriptMode::Thinking);
    assert!(
        !card.iter().any(|row| row.contains("Not finished")),
        "{card:#?}"
    );
    assert_eq!(
        lines(&with, TranscriptMode::Verbose),
        lines(&without, TranscriptMode::Verbose)
    );
    let running = |cell: &ToolCell| ToolCell {
        status: ToolStatus::Running,
        ..cell.clone()
    };
    assert_eq!(
        lines(&running(&with), TranscriptMode::Thinking),
        lines(&running(&without), TranscriptMode::Thinking)
    );
    assert_ne!(lines(&with, TranscriptMode::Thinking), card);
    Ok(())
}

fn app() -> App {
    let mut app = common::app();
    app.set_clock(yi_tui::motion::Clock::Fixed(std::time::Instant::now()));
    app
}

pub(crate) fn planned_call(app: &mut App, id: &str, call: &PlanCall) -> Result<(), Box<dyn Error>> {
    app.reduce_agent(AgentEvent::ToolExecutionStart {
        tool_call_id: id.to_owned(),
        tool_name: "plan".to_owned(),
        args: json!({"op": "done"}),
    });
    let details = json!({ "plan": serde_json::to_value(call)? });
    common::tool_ended(app, (id, "plan"), "plan: 0 of 5 done", false, details);
    Ok(())
}

fn ended(app: &mut App) -> Vec<String> {
    app.reduce_agent(AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: None,
    });
    common::flat_trimmed(&app.take_commits())
}

fn chips(rows: &[String]) -> Vec<&String> {
    rows.iter()
        .filter(|row| row.contains("Not finished") || row.contains("Can't start"))
        .collect()
}

/// Dies with a run of the same refusal drawn once a call: two alike are one block that counts
/// its tries, the latest reason under it and the first one quiet below.
#[test]
fn two_refusals_of_one_move_on_one_step_are_one_block() -> TestResult {
    let mut app = app();
    app.reduce_agent(AgentEvent::AgentStart);
    planned_call(&mut app, "c1", &call(vec![refused(1, check_failed()?)?])?)?;
    app.advance_clock(std::time::Duration::from_secs(21));
    planned_call(&mut app, "c2", &call(vec![refused(1, checks_changed())?])?)?;
    let held = common::live_rows(&mut app)?;
    assert_eq!(
        chips(&held).len(),
        1,
        "the held block is on screen: {held:#?}"
    );
    let shown = ended(&mut app);
    let at = shown
        .iter()
        .position(|row| row.contains("Not finished"))
        .ok_or("no block")?;
    let width = 80 - 2;
    let title = wrapped(step(1)?, width - 28);
    let mut want = vec![head(
        "✕",
        "Not finished",
        "1 of 5",
        title.first().ok_or("no title")?,
    )];
    want.extend(title.iter().skip(1).map(|row| under(row)));
    want.push(under("2 tries in 21s"));
    want.extend(hung(EDITED, 28, width));
    let first = format!("First try: c{}", FAILED_CHECKS.get(1..).ok_or("short")?);
    want.extend(hung(&first, 28, width));
    assert_eq!(
        shown.get(at..at + want.len()),
        Some(&want[..]),
        "{shown:#?}"
    );
    assert_eq!(chips(&shown).len(), 1, "{shown:#?}");
    Ok(())
}

/// Dies with each refused start drawn alone: a start behind an unfinished step is an error
/// result, and errors never joined a run.
#[test]
fn refused_starts_that_came_back_as_errors_are_one_block() -> TestResult {
    let waits = Refusal {
        wanted: TodoStateName::Running,
        kind: RefusalKind::WaitsOn,
        detail: String::new(),
        checks: Vec::new(),
        after: Some(1),
        waits: None,
        extra: serde_json::Map::new(),
    };
    let mut app = app();
    app.reduce_agent(AgentEvent::AgentStart);
    for id in ["c1", "c2"] {
        app.reduce_agent(AgentEvent::ToolExecutionStart {
            tool_call_id: id.to_owned(),
            tool_name: "plan".to_owned(),
            args: json!({"op": "start"}),
        });
        let details = json!({ "plan": call(vec![refused(2, waits.clone())?])? });
        common::tool_ended(&mut app, (id, "plan"), "start refused", true, details);
    }
    let shown = ended(&mut app);
    assert_eq!(chips(&shown).len(), 1, "{shown:#?}");
    assert!(
        shown.iter().any(|row| row.contains("2 tries")),
        "{shown:#?}"
    );
    Ok(())
}

/// Dies with two steps' refusals merged, or a refusal folded across another call: only the
/// same step refused the same move folds, and any other call ends the run.
#[test]
fn another_step_or_another_call_ends_the_run() -> TestResult {
    let mut app = app();
    app.reduce_agent(AgentEvent::AgentStart);
    planned_call(&mut app, "c1", &call(vec![refused(1, check_failed()?)?])?)?;
    planned_call(&mut app, "c2", &call(vec![refused(2, check_failed()?)?])?)?;
    let shown = ended(&mut app);
    assert_eq!(chips(&shown).len(), 2, "{shown:#?}");
    let mut app = self::app();
    app.reduce_agent(AgentEvent::AgentStart);
    planned_call(&mut app, "c1", &call(vec![refused(1, check_failed()?)?])?)?;
    app.reduce_agent(AgentEvent::ToolExecutionStart {
        tool_call_id: "c2".to_owned(),
        tool_name: "read".to_owned(),
        args: json!({"path": "crates/desktop/budget.rs"}),
    });
    common::tool_ended(
        &mut app,
        ("c2", "read"),
        "1:fn budget() {}",
        false,
        Value::Null,
    );
    planned_call(&mut app, "c3", &call(vec![refused(1, check_failed()?)?])?)?;
    let shown = ended(&mut app);
    assert_eq!(chips(&shown).len(), 2, "{shown:#?}");
    assert!(!shown.iter().any(|row| row.contains("tries")), "{shown:#?}");
    let bash = shown.iter().position(|row| row.contains("budget.rs"));
    let refusals: Vec<usize> = (shown.iter().enumerate())
        .filter(|(_, row)| row.contains("Not finished"))
        .map(|(at, _)| at)
        .collect();
    assert!(
        refusals.first() < bash.as_ref() && bash.as_ref() < refusals.get(1),
        "{shown:#?}"
    );
    Ok(())
}

fn entry(seq: u64, at: u64, message: AgentMessage) -> Entry {
    Entry::Message {
        id: format!("e{seq}"),
        message,
        terminate: None,
        parent_id: None,
        seq,
        timestamp: ATTRIBUTED_SINCE_MS + at,
    }
}

fn reply(content: Value) -> Result<AgentMessage, Box<dyn Error>> {
    Ok(serde_json::from_value(json!({
        "role": "assistant", "content": content, "api": "faux", "provider": "faux",
        "model": "faux-1", "stopReason": "stop", "timestamp": 0,
        "usage": {"input": 9, "output": 0, "cacheRead": 0, "cacheWrite": 0,
            "totalTokens": 9, "unknown": false,
            "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}},
    }))?)
}

fn result(id: &str, call: &PlanCall) -> Result<AgentMessage, Box<dyn Error>> {
    Ok(serde_json::from_value(json!({
        "role": "toolResult", "toolCallId": id, "toolName": "plan", "isError": false,
        "content": [{"type": "text", "text": "plan: 0 of 5 done"}], "timestamp": 0,
        "details": { "plan": serde_json::to_value(call)? },
    }))?)
}

fn calling(id: &str, thought: Option<&str>) -> Result<AgentMessage, Box<dyn Error>> {
    let call = json!({"type": "toolCall", "id": id, "name": "plan", "arguments": {"op": "done"}});
    let content = match thought {
        Some(thought) => json!([{"type": "thinking", "thinking": thought}, call]),
        None => json!([call]),
    };
    reply(content)
}

/// The saved session the fold and timing tests replay: a start, a finish 6m 49s later, then two
/// refusals of one step with a thought between them.
fn saved() -> Result<Vec<Entry>, Box<dyn Error>> {
    use TodoStateName::{Done, Pending, Running};
    let started = change(step(1)?, 1, Some(Pending), Running)?;
    let finished = Change {
        checks: Some(3),
        ..change(step(1)?, 1, Some(Running), Done)?
    };
    let typed = AgentMessage::user_input(UserContent::Text("go".to_owned()), 0);
    let thought = "the contract changed under the step, so finishing it needs a fresh start";
    Ok(vec![
        entry(1, 0, typed),
        entry(2, 1_000, calling("c1", None)?),
        entry(3, 2_000, result("c1", &call(vec![started])?)?),
        entry(4, 3_000, calling("c2", None)?),
        entry(5, 411_000, result("c2", &call(vec![finished])?)?),
        entry(6, 412_000, calling("c3", None)?),
        entry(
            7,
            413_000,
            result("c3", &call(vec![refused(2, check_failed()?)?])?)?,
        ),
        entry(8, 420_000, calling("c4", Some(thought))?),
        entry(
            9,
            434_000,
            result("c4", &call(vec![refused(2, checks_changed())?])?)?,
        ),
        entry(
            10,
            435_000,
            reply(json!([{"type": "text", "text": "Waiting on the checks."}]))?,
        ),
    ])
}

/// Dies with a finish untimed, or a thought between two refusals splitting their block: a
/// replayed session times the step from its start and folds across the thought.
#[test]
fn a_replay_times_the_finish_and_folds_across_a_thought() -> TestResult {
    let mut app = common::app();
    app.replay_entries(&saved()?);
    let shown = common::flat_trimmed(&app.take_commits());
    let finished = grid(
        &[(2, "✓"), (4, "Finished"), (19, "1 of 5"), (28, step(1)?)],
        Some("3 checks passed · 6m 49s"),
        80,
    );
    let not_whole = shown.iter().any(|row| row == &finished);
    let split = shown
        .iter()
        .any(|row| row.starts_with(&head("✓", "Finished", "1 of 5", "")));
    assert!(not_whole || split, "{shown:#?}");
    assert!(shown.iter().any(|row| row.contains("6m 49s")), "{shown:#?}");
    assert_eq!(chips(&shown).len(), 1, "{shown:#?}");
    assert!(
        shown.iter().any(|row| row.ends_with("2 tries in 21s")),
        "{shown:#?}"
    );
    let thought = shown.iter().position(|row| row.contains('∴'));
    let block = shown.iter().position(|row| row.contains("Not finished"));
    assert!(
        thought.is_some() && thought < block,
        "the thought lands above the block: {shown:#?}"
    );
    Ok(())
}

/// Dies with the live screen and a resumed one parting: the same calls at the same times draw
/// the same rows, the step's time and the fold included.
#[test]
fn a_live_turn_and_its_replay_draw_the_same_rows() -> TestResult {
    let entries = saved()?;
    let mut replayed = common::app();
    replayed.replay_entries(&entries);
    let replayed = common::flat_trimmed(&replayed.take_commits());
    let mut live = app();
    let mut last = 0;
    for entry in &entries {
        let Entry::Message {
            message, timestamp, ..
        } = entry
        else {
            continue;
        };
        let at = timestamp.saturating_sub(ATTRIBUTED_SINCE_MS);
        live.advance_clock(std::time::Duration::from_millis(at.saturating_sub(last)));
        last = at;
        match message {
            AgentMessage::User { .. } => live.reduce_agent(AgentEvent::AgentStart),
            AgentMessage::ToolResult {
                tool_call_id,
                details,
                ..
            } => {
                let call = details
                    .as_ref()
                    .and_then(PlanCall::read)
                    .ok_or("no record")?;
                planned_call(&mut live, tool_call_id, &call)?;
            }
            message => {
                live.reduce_agent(AgentEvent::MessageStart {
                    message: message.clone(),
                });
                live.reduce_agent(AgentEvent::MessageEnd {
                    message: message.clone(),
                });
            }
        }
    }
    let live = ended(&mut live);
    let plan_rows = |rows: &[String]| -> Vec<String> {
        let ours = |row: &&String| row.contains(" of 5") || row.starts_with(&" ".repeat(28));
        rows.iter().filter(ours).cloned().collect()
    };
    assert!(!plan_rows(&replayed).is_empty(), "{replayed:#?}");
    assert_eq!(
        plan_rows(&live),
        plan_rows(&replayed),
        "live {live:#?}\nreplayed {replayed:#?}"
    );
    Ok(())
}

/// Dies with the chip's fill lost on a real screen whose viewport does not start at row zero:
/// the loud row reads on the grid there and its word sits on the state colour.
#[test]
fn a_refusal_chip_is_filled_at_a_nonzero_viewport_offset() -> TestResult {
    use std::io::Write;
    let mut app = app();
    app.reduce_agent(AgentEvent::AgentStart);
    planned_call(&mut app, "c1", &call(vec![refused(1, check_failed()?)?])?)?;
    let _ = ended(&mut app);
    planned_call(&mut app, "c2", &call(vec![refused(1, check_failed()?)?])?)?;
    let mut backend = common::VT100Backend::with_scrollback(100, 30, 200);
    backend.write_all(b"\n\n\n\n\n\n\n\n")?;
    let mut terminal = yi_tui::terminal::Terminal::new(backend, 3)?;
    yi_tui::render::draw(&mut app, &mut terminal, None);
    let backend = terminal.backend();
    let want = head("✕", "Not finished", "1 of 5", "Add budget rows");
    let row = (0..30_u16).find(|row| backend.row_text(*row).starts_with(&want));
    let row = row.ok_or_else(|| {
        format!(
            "{:#?}",
            (0..30).map(|r| backend.row_text(r)).collect::<Vec<_>>()
        )
    })?;
    assert!(row >= 8, "the block sits below the offset: {row}");
    let plain = Some(vt100::Color::Default);
    assert_ne!(
        backend.bgcolor(row, 4),
        plain,
        "the word sits in the filled chip"
    );
    assert_eq!(backend.bgcolor(row, 28), plain, "the title is not filled");
    Ok(())
}

const RECORDED: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/sessions/01a23e00.jsonl"
);

/// The plan rows a transcript drew, spaces run together, a finished step's clock cut off: a
/// live turn and a resumed one time a step on different clocks.
fn plan_marks(lines: &[String]) -> Vec<String> {
    const OPEN: [&str; 6] = ["≡ Plan", "? ", "▶ ", "✕ ", "✓ ", "– "];
    let squeezed = |row: &String| row.split_whitespace().collect::<Vec<_>>().join(" ");
    let rows = lines.iter().map(squeezed);
    let rows = rows.filter(|row| OPEN.iter().any(|open| row.starts_with(open)));
    rows.map(|row| match row.split_once(" checks passed") {
        Some((said, _)) => format!("{said} checks passed"),
        None => row,
    })
    .collect()
}

/// Dies if the rows come from what the screen remembers instead of each call's own record, or
/// on one path only: a resumed session then shows the raw cards, or a step whose number moved.
///
/// The session is a run of the built binary on 2026-12-03 over a scripted model: the plan
/// engine wrote every record and ran the checks, and `evals/record.py --scrub-only` masked it.
#[test]
fn a_recorded_plan_draws_the_same_rows_live_and_resumed() -> TestResult {
    let text = std::fs::read_to_string(RECORDED)?;
    let mut entries = Vec::new();
    for line in text.lines() {
        let row: Value = serde_json::from_str(line)?;
        let field = |key: &str| row.get(key).and_then(Value::as_str);
        if (field("kind"), field("lane")) == (Some("entry"), Some("main")) {
            entries.push(serde_json::from_value::<Entry>(row.clone())?);
        }
    }
    let wide = || {
        let mut app = app();
        app.set_width(120);
        app
    };
    let mut resumed = wide();
    resumed.replay_entries(&entries);
    let resumed = common::flat_trimmed(&resumed.take_commits());
    let mut live = wide();
    common::replay_stream(&mut live, std::path::Path::new(RECORDED))?;
    let live = common::flat_trimmed(&live.take_commits());
    let (one, two) = (STEPS[0], STEPS[1]);
    let want = [
        "≡ Plan made 5 steps Stop notebook and reader lag".to_owned(),
        format!("? Needs you 1 of 5 {one}"),
        format!("▶ Started 1 of 5 {one}"),
        format!("✕ Not finished 1 of 5 {one} 3 tries"),
        format!("✕ Failed 1 of 5 {one}"),
        format!("▶ Started 1 of 5 {one}"),
        format!("✓ Finished 1 of 5 {one} 2 checks passed"),
        format!("▶ Started 2 of 5 {two}"),
        format!("– Dropped 5 of 5 {}", STEPS[4]),
    ];
    assert_eq!(plan_marks(&live), want, "live: {live:#?}");
    assert_eq!(plan_marks(&resumed), want, "resumed: {resumed:#?}");
    for rows in [&live, &resumed] {
        assert!(
            !rows.iter().any(|row| row.contains(" todos: ")),
            "the tool's own text is drawn beside the rows: {rows:#?}"
        );
    }
    Ok(())
}
