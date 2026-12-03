use std::error::Error;
use std::time::{Duration, Instant};

use yi_tui::colors::{ColorTier, Theme};
use yi_tui::hud::{TODO_FULL_FOR, TodoClock, todo_rows};
use yi_types::plan::doc::{AgentId, BlockedOn, Todo, TodoLabel, TodoState, TodoStateName};
use yi_types::todo::{PhaseName, TodoList, TodoPhase};

type TestResult = Result<(), Box<dyn Error>>;

fn item(label: &str, state: TodoStateName) -> Result<Todo, Box<dyn Error>> {
    let mut item = Todo::pending(TodoLabel::new(label)?);
    item.state = match state {
        TodoStateName::Running => TodoState::Running {
            by: AgentId::owner(),
        },
        TodoStateName::Done => TodoState::Done {
            output: None,
            resolution: None,
        },
        TodoStateName::Blocked => TodoState::Blocked {
            on: BlockedOn::User,
            note: String::new(),
        },
        TodoStateName::Pending
        | TodoStateName::Failed
        | TodoStateName::Abandoned
        | TodoStateName::Other(_) => TodoState::Pending,
    };
    Ok(item)
}

fn phase(name: &str, items: Vec<Todo>) -> Result<TodoPhase, Box<dyn Error>> {
    Ok(TodoPhase {
        name: PhaseName::new(name)?,
        items,
        extra: serde_json::Map::new(),
    })
}

fn list(items: Vec<Todo>) -> Result<TodoList, Box<dyn Error>> {
    Ok(TodoList {
        phases: vec![phase("Tasks", items)?],
        ..TodoList::default()
    })
}

/// Ten items, the first `done` finished and the next one running.
fn ten(done: usize) -> Result<TodoList, Box<dyn Error>> {
    let items = (0..10)
        .map(|index| {
            let state = match index.cmp(&done) {
                std::cmp::Ordering::Less => TodoStateName::Done,
                std::cmp::Ordering::Equal => TodoStateName::Running,
                std::cmp::Ordering::Greater => TodoStateName::Pending,
            };
            item(&format!("item {}", index + 1), state)
        })
        .collect::<Result<Vec<_>, _>>()?;
    list(items)
}

fn theme() -> Theme {
    Theme::new(ColorTier::TrueColor, true)
}

fn text(line: &ratatui::text::Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.to_string())
        .collect()
}

fn rows(list: &TodoList) -> Result<(String, Vec<String>), Box<dyn Error>> {
    let (title, rows) =
        todo_rows(Some(list), true, &[], &theme()).ok_or("open work must render")?;
    Ok((title, rows.iter().map(text).collect()))
}

/// The HUD is chrome, not the model's checklist: no ids to address, no `running:` echo
/// of the row already marked with ▶, just a numbered list.
#[test]
fn the_block_numbers_open_work_and_hides_a_finished_list() -> TestResult {
    let mut blocked = item("land it", TodoStateName::Blocked)?;
    blocked.state = TodoState::Blocked {
        on: BlockedOn::User,
        note: "which branch".to_owned(),
    };
    let mut open = list(vec![
        item("read", TodoStateName::Done)?,
        item("write", TodoStateName::Running)?,
        blocked,
    ])?;
    open.for_each_mut(|row| row.id = yi_types::todo::TodoId::parse("t9"));
    let (title, rows) = rows(&open)?;
    assert_eq!(title, "Todos 1/3 · 1 blocked");
    assert_eq!(
        rows,
        vec![
            "1. ✓ read",
            "2. ▶ write",
            "3. ! land it (blocked on user: which branch)",
        ]
    );
    let finished = list(vec![item("read", TodoStateName::Done)?])?;
    assert!(
        todo_rows(Some(&finished), true, &[], &theme()).is_none(),
        "a finished list leaves the HUD alone"
    );
    assert!(todo_rows(None, true, &[], &theme()).is_none());
    Ok(())
}

/// Phases head their items in the full view; children number on in flat order.
#[test]
fn the_full_view_shows_every_phase_and_child() -> TestResult {
    let mut parent = item("write the fix", TodoStateName::Pending)?;
    parent
        .children
        .push(item("parser", TodoStateName::Pending)?);
    let two = TodoList {
        phases: vec![
            phase(
                "Ground",
                vec![item("read the code", TodoStateName::Running)?],
            )?,
            phase("Fix", vec![parent])?,
        ],
        ..TodoList::default()
    };
    let (_, full) = rows(&two)?;
    assert_eq!(
        full,
        vec![
            "Ground",
            "  1. ▶ read the code",
            "Fix",
            "  2. ○ write the fix",
            "    3. ○ parser",
        ]
    );
    Ok(())
}

/// Once seen, the list folds to one row: where the item in hand sits, beads for the list,
/// the item, and the one after it. Dies with a fold that says less than the list did.
#[test]
fn a_seen_list_folds_to_one_row_naming_the_item_in_hand_and_the_next() -> TestResult {
    let folded = |list: TodoList| -> Vec<String> {
        let input = yi_tui::hud::HudInput {
            todos: Some(list),
            live: true,
            ..yi_tui::hud::HudInput::default()
        };
        (yi_tui::hud::render(&input, &theme()).iter().map(text)).collect()
    };
    assert_eq!(
        folded(ten(5)?),
        vec![" Plan 6 of 10  ●━●━●━●━●━◉─○─○─○─○   ▶ item 6   next  item 7"]
    );
    assert_eq!(
        folded(ten(9)?),
        vec![" Plan 10 of 10  ●━●━●━●━●━●━●━●━●━◉   ▶ item 10"],
        "the last item has no next"
    );
    let waiting = list(vec![
        item("read", TodoStateName::Done)?,
        item("write", TodoStateName::Pending)?,
    ])?;
    assert_eq!(
        folded(waiting),
        vec![" Plan 1 of 2 done  ●━◉"],
        "with nothing in hand the row counts what is done"
    );
    Ok(())
}

/// The full view lasts ten seconds from when a list first shows; stepping an item keeps
/// the clock, a changed set of labels restarts it.
#[test]
fn the_clock_restarts_only_for_a_new_list() -> TestResult {
    let start = Instant::now();
    let mut clock = TodoClock::default();
    clock.observe(Some(&ten(0)?), start);
    assert!(clock.full(start));
    let late = start + TODO_FULL_FOR;
    assert!(!clock.full(late));
    assert_eq!(clock.wake(start), TODO_FULL_FOR);
    assert_eq!(clock.wake(late), Duration::MAX);

    clock.observe(Some(&ten(3)?), late);
    assert!(!clock.full(late), "stepping items is the same list");

    let mut grown = ten(3)?;
    let extra = item("item 11", TodoStateName::Pending)?;
    if let Some(tasks) = grown.phases.first_mut() {
        tasks.items.push(extra);
    }
    clock.observe(Some(&grown), late);
    assert!(clock.full(late), "an appended item is a new list");

    clock.observe(None, late);
    assert_eq!(clock.wake(late), Duration::MAX);
    clock.observe(Some(&grown), late + TODO_FULL_FOR);
    assert!(
        clock.full(late + TODO_FULL_FOR),
        "a list that left and came back shows in full again"
    );
    Ok(())
}

/// Under a goal the list's title is a content row, so its items indent beneath it the way
/// steering items sit beneath theirs.
#[test]
fn under_a_goal_the_items_sit_beneath_their_title() -> TestResult {
    let input = yi_tui::hud::HudInput {
        goal: Some(yi_tui::hud::GoalView {
            objective: "ship".to_owned(),
            status: "active".to_owned(),
            tokens_used: 0,
            token_budget: None,
        }),
        todos: Some(ten(0)?),
        todo_full: true,
        ..yi_tui::hud::HudInput::default()
    };
    let render = |input: &yi_tui::hud::HudInput| -> Vec<String> {
        yi_tui::hud::render(input, &theme())
            .iter()
            .map(text)
            .collect()
    };
    let indent = |lines: &[String], needle: &str| {
        (lines.iter().find(|line| line.contains(needle)))
            .map(|line| line.len() - line.trim_start().len())
            .ok_or(format!("no {needle:?}: {lines:#?}"))
    };
    let lines = render(&input);
    let title = indent(&lines, "Todos 0/10")?;
    let first = indent(&lines, "item 1")?;
    assert_eq!(first, title + 2, "{lines:#?}");
    // Once the list is no longer new it folds to its one pinned row, still beneath the goal.
    let lines = render(&yi_tui::hud::HudInput {
        todo_full: false,
        ..input
    });
    let goal = indent(&lines, "Goal ship")?;
    let plan = indent(&lines, "Plan 1 of 10")?;
    let below = |needle: &str| lines.iter().position(|line| line.contains(needle));
    assert!(below("Goal ship") < below("Plan 1 of 10"), "{lines:#?}");
    assert_eq!(plan, goal + 2, "{lines:#?}");
    Ok(())
}

/// Dies with the stored state drawn as live: after the turn ended the idle screen still said
/// `▶` on the step and `now:` on the plan, as though work were under way.
#[test]
fn a_step_left_running_reads_as_paused_once_the_turn_ends() -> TestResult {
    let (_, idle) = todo_rows(Some(&ten(0)?), false, &[], &theme()).ok_or("open work")?;
    let first = idle.first().map(text).ok_or("no rows")?;
    assert_eq!(first, "1. ▷ item 1");
    let plan = yi_tui::hud::PlanProgress {
        done: 1,
        total: 3,
        running: Some("rebase".to_owned()),
    };
    assert_eq!(plan.line(false), "Plan 1/3 · paused: rebase");
    assert_eq!(plan.line(true), "Plan 1/3 · now: rebase");
    Ok(())
}

/// Dies with every done row alike: evidence the ledger holds and evidence nothing checks drew
/// the same `✓`, so a circular close looked finished.
#[test]
fn a_done_row_whose_evidence_nothing_checks_says_claimed() -> TestResult {
    let open = list(vec![
        item("run the suite", TodoStateName::Done)?,
        item("write the report", TodoStateName::Done)?,
        item("land it", TodoStateName::Running)?,
    ])?;
    let claims = [
        yi_types::todo::Claim {
            label: "run the suite".to_owned(),
            observed: Some("c1".to_owned()),
        },
        yi_types::todo::Claim {
            label: "write the report".to_owned(),
            observed: None,
        },
    ];
    let (title, rows) = todo_rows(Some(&open), true, &claims, &theme()).ok_or("open")?;
    let rows: Vec<String> = rows.iter().map(text).collect();
    assert_eq!(title, "Todos 2/3 · 1 observed · 1 claimed");
    assert_eq!(
        rows,
        vec![
            "1. ✓ run the suite",
            "2. ✓ write the report  claimed",
            "3. ▶ land it"
        ]
    );
    Ok(())
}

/// Dies with the options cut off the end of one row at the terminal's width, or still listed once
/// the reply unblocked the item: each option is its own numbered row while the item waits.
#[test]
fn a_question_to_the_user_lists_its_options_one_per_row() -> TestResult {
    let record: yi_types::todo::TodoRecord = serde_json::from_str(include_str!(
        "../../types/tests/fixtures/todo-record-ask-v1.json"
    ))?;
    let (_, shown) = rows(&record.list)?;
    assert_eq!(
        shown,
        [
            "land-the-page",
            "  1. ! hero style (blocked on user: which hero?)",
            "       1. Calm · soft grey hero, one line of copy",
            "       2. Bold · graph TD; Hero-->CTA",
            "       3. Dense · store://hero-dense",
        ]
    );
    let mut answered = record.list;
    answered.for_each_mut(|row| row.state = TodoState::Pending);
    let (_, shown) = rows(&answered)?;
    assert_eq!(shown, ["land-the-page", "  1. ○ hero style"]);
    Ok(())
}

/// Dies with a diagram's source shown as its first line alone, as if that were the whole preview.
#[test]
fn a_preview_longer_than_its_row_says_how_many_lines_it_hides() -> TestResult {
    let record: yi_types::todo::TodoRecord = serde_json::from_str(include_str!(
        "../../types/tests/fixtures/todo-record-ask-v1.json"
    ))?;
    let mut list = record.list;
    list.for_each_mut(|row| {
        if let Some(option) = row.ask.as_mut().and_then(|ask| ask.options.get_mut(1)) {
            option.preview = Some("graph TD\n  Hero-->CTA\n  CTA-->Footer".to_owned());
        }
    });
    let (_, shown) = rows(&list)?;
    assert_eq!(
        shown.get(3).map(String::as_str),
        Some("       2. Bold · graph TD (+2 lines)")
    );
    Ok(())
}

/// Every todo record the recorded session wrote, then the three session fixtures: its checklist
/// as `yi todo` renders it, then the HUD, full and folded.
fn before_and_after() -> Result<String, Box<dyn Error>> {
    let mut sources: Vec<(&str, serde_json::Value)> = Vec::new();
    for line in include_str!("fixtures/sessions/01a0d6e4.jsonl").lines() {
        let row: serde_json::Value = serde_json::from_str(line)?;
        if row.get("customType").and_then(serde_json::Value::as_str) == Some("todo") {
            sources.push(("01a0d6e4", row.get("data").cloned().ok_or("no data")?));
        }
    }
    for (name, raw) in [
        (
            "v1",
            include_str!("../../types/tests/fixtures/todo-record-v1.json"),
        ),
        (
            "intent",
            include_str!("../../types/tests/fixtures/todo-record-intent-v1.json"),
        ),
        (
            "ask",
            include_str!("../../types/tests/fixtures/todo-record-ask-v1.json"),
        ),
    ] {
        sources.push((name, serde_json::from_str(raw)?));
    }
    let mut out = Vec::new();
    for (index, (source, data)) in sources.into_iter().enumerate() {
        let list = serde_json::from_value::<yi_types::todo::TodoRecord>(data)?.list;
        out.push(format!("== {source} #{index}"));
        out.push(yi_runtime::todo::text::render(&list));
        match todo_rows(Some(&list), true, &[], &theme()) {
            Some((title, rows)) => {
                out.push(format!("-- hud full=true: {title}"));
                out.extend(rows.iter().map(text));
            }
            None => out.push("-- hud full=true: hidden".to_owned()),
        }
    }
    Ok(out.join("\n") + "\n")
}

/// Dies with an old session's list reading differently after the todo merge: the reference is
/// what the pre-merge code printed for the same records, byte for byte.
#[test]
fn old_session_lists_read_as_they_did_before_the_merge() -> TestResult {
    let now = before_and_after()?;
    assert_eq!(
        now,
        hinted(&unfolded(include_str!("fixtures/todo-before.txt")))
    );
    Ok(())
}

/// The reference without its folded-list sections: the fold is one pinned row now, which
/// [`a_seen_list_folds_to_one_row_naming_the_item_in_hand_and_the_next`] holds.
fn unfolded(text: &str) -> String {
    let mut folded = false;
    let kept = text.lines().filter(|line| {
        if line.starts_with("-- ") || line.starts_with("== ") {
            folded = line.starts_with("-- hud full=false");
        }
        !folded
    });
    kept.collect::<Vec<_>>().join("\n") + "\n"
}

/// The reference's `next:` lines in today's words: a tick and a start ride the call that does
/// the work, so the hint names that call where the pre-merge code named a todo op.
fn hinted(text: &str) -> String {
    let line = |line: &str| -> String {
        let done = (line.strip_prefix("next: done "))
            .and_then(|rest| rest.split_once(" evidence=`<command>` <output line> · "));
        let start = (line.strip_prefix("next: start ")).and_then(|rest| rest.split_once(" · "));
        match (done, start) {
            (Some((name, rest)), _) => {
                format!("next: the call that finishes it carries todo `{name} done` · {rest}")
            }
            (None, Some((name, rest))) => {
                format!("next: its first call carries todo `{name}` · {rest}")
            }
            (None, None) => line.to_owned(),
        }
    };
    text.split('\n').map(line).collect::<Vec<_>>().join("\n")
}

/// Seen in the console: a model blocked a todo with its own label as the reason, and the row
/// read the sentence twice before running off the screen.
#[test]
fn a_block_reason_that_repeats_the_label_shows_once() -> TestResult {
    let label = "Put a check that cannot run here to the classifier via accepted_by_user";
    let mut blocked = item(label, TodoStateName::Blocked)?;
    blocked.state = TodoState::Blocked {
        on: BlockedOn::User,
        note: label.to_owned(),
    };
    let (_, shown) = rows(&list(vec![blocked])?)?;
    let row = shown.first().ok_or("one row")?;
    assert_eq!(row.matches("Put a check").count(), 1, "{row}");
    assert!(row.ends_with("(blocked on user)"), "{row}");
    let mut other = item("ship it", TodoStateName::Blocked)?;
    other.state = TodoState::Blocked {
        on: BlockedOn::User,
        note: "needs the forge".to_owned(),
    };
    let (_, shown) = rows(&list(vec![other])?)?;
    assert_eq!(
        shown.first().map(String::as_str),
        Some("1. ! ship it (blocked on user: needs the forge)")
    );
    Ok(())
}

/// A row wider than the screen keeps what fits and says it was cut, at the edge; wide
/// characters count two columns, and a row that fits is left as it is.
#[test]
fn a_hud_row_wider_than_the_screen_ends_in_an_ellipsis_at_the_edge() -> TestResult {
    use ratatui::text::{Line, Span};
    use unicode_width::UnicodeWidthStr;
    let row = Line::from(vec![
        Span::raw("  "),
        Span::raw("1. ! Put a check that cannot run here to the classifier via accepted_by_user"),
        Span::raw(" (blocked on user: the forge is unreachable from this sandbox)"),
    ]);
    let cut = yi_tui::wrap::fit(row, 100);
    let shown = text(&cut);
    assert_eq!(shown.width(), 100, "{shown}");
    assert!(shown.ends_with('…'), "{shown}");
    assert!(shown.starts_with("  1. ! Put a check"), "{shown}");
    // A wide character that would straddle the edge goes whole: 日本語 is six columns.
    let wide = yi_tui::wrap::fit(Line::from("日本語のテキスト"), 7);
    assert_eq!(text(&wide), "日本語…");
    let exact = yi_tui::wrap::fit(Line::from("1. ○ ship it"), 12);
    assert_eq!(text(&exact), "1. ○ ship it", "at the limit nothing is cut");
    let over = yi_tui::wrap::fit(Line::from("1. ○ ship it"), 11);
    assert_eq!(
        text(&over),
        "1. ○ ship …",
        "one past it keeps width - 1 and the mark"
    );
    Ok(())
}
