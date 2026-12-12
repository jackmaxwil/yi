use crate::todo_hint::hinted;
use std::error::Error;

use unicode_width::UnicodeWidthStr;
use yi_tui::colors::{ColorTier, Theme};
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

fn panel(list: &TodoList, width: usize) -> Vec<String> {
    let lines =
        yi_tui::planpanel::lines(list, None, width, &theme(), yi_tui::planpanel::Drops::Fresh);
    lines
        .iter()
        .map(text)
        .map(|row| row.trim_end().to_owned())
        .collect()
}

/// The HUD is chrome, not the model's checklist: no ids to address and no `running:` echo, but
/// a count, a bead a row, and the row that needs the user named in its chip.
#[test]
fn the_panel_counts_open_work_and_hides_a_finished_list() -> TestResult {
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
    assert_eq!(
        panel(&open, 80),
        [
            " Plan  1 of 3 done  ●◉◉   ? Needs you  land it",
            "    which branch"
        ]
    );
    let finished = list(vec![item("read", TodoStateName::Done)?])?;
    assert!(
        panel(&finished, 80).is_empty(),
        "a finished list leaves the HUD alone"
    );
    let input = yi_tui::hud::HudInput {
        width: 80,
        ..yi_tui::hud::HudInput::default()
    };
    assert!(yi_tui::hud::render(&input, &theme()).is_empty());
    Ok(())
}

/// Each phase is a group: the one in hand with its step, a later one quiet; children are steps
/// of their group.
#[test]
fn every_phase_is_a_group_and_its_children_are_steps_of_it() -> TestResult {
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
    assert_eq!(
        panel(&two, 80),
        [
            " Plan  0 of 3 done",
            "  ▶ Ground  ◉  0 of 1   read the code",
            "  ○ Fix     ○○  0 of 2",
        ]
    );
    Ok(())
}

/// A list of one group is one row: where the work is, beads for the list, the item in hand and
/// the one after it. Dies with a row that says less than the list did.
#[test]
fn a_single_group_is_one_row_naming_the_item_in_hand_and_the_next() -> TestResult {
    let shown = |list: TodoList| -> Vec<String> {
        let input = yi_tui::hud::HudInput {
            todos: Some(list),
            width: 120,
            live: true,
            ..yi_tui::hud::HudInput::default()
        };
        (yi_tui::hud::render(&input, &theme()).iter().map(text)).collect()
    };
    assert_eq!(
        shown(ten(5)?),
        vec![" Plan  5 of 10 done  ●●●●●◉○○○○   ▶ item 6   next  item 7"]
    );
    assert_eq!(
        shown(ten(9)?),
        vec![" Plan  9 of 10 done  ●●●●●●●●●◉   ▶ item 10"],
        "the last item has no next"
    );
    let waiting = list(vec![
        item("read", TodoStateName::Done)?,
        item("write", TodoStateName::Pending)?,
    ])?;
    assert_eq!(
        shown(waiting),
        vec![" Plan  1 of 2 done  ●○"],
        "with nothing in hand the row counts what is done"
    );
    Ok(())
}

/// Under a goal the panel follows the goal's row, starting where it does, not indented under it.
#[test]
fn under_a_goal_the_panel_follows_the_goal_row() -> TestResult {
    let input = yi_tui::hud::HudInput {
        goal: Some(yi_tui::hud::GoalView {
            objective: "ship".to_owned(),
            status: "active".to_owned(),
            tokens_used: 0,
            token_budget: None,
        }),
        todos: Some(ten(0)?),
        width: 80,
        ..yi_tui::hud::HudInput::default()
    };
    let lines: Vec<String> = yi_tui::hud::render(&input, &theme())
        .iter()
        .map(text)
        .collect();
    assert_eq!(
        lines,
        [
            " Goal ship · active",
            " Plan  0 of 10 done  ◉○○○○○○○○○   ▶ item 1   next  item 2",
        ]
    );
    Ok(())
}

/// Dies with the stored state drawn as live: after the turn ended the plan line still said
/// `now:`, as though work were under way.
#[test]
fn a_step_left_running_reads_as_paused_once_the_turn_ends() -> TestResult {
    let plan = yi_tui::hud::PlanProgress {
        done: 1,
        total: 3,
        running: Some("rebase".to_owned()),
    };
    assert_eq!(plan.line(false), "Plan 1/3 · paused: rebase");
    assert_eq!(plan.line(true), "Plan 1/3 · now: rebase");
    Ok(())
}

/// Dies with the options cut off the end of a row at the terminal's width, or still listed once
/// the reply unblocked the item: the options are numbered while the item waits.
#[test]
fn a_question_to_the_user_lists_its_options_numbered() -> TestResult {
    let record: yi_types::todo::TodoRecord = serde_json::from_str(include_str!(
        "../../types/tests/fixtures/todo-record-ask-v1.json"
    ))?;
    assert_eq!(
        panel(&record.list, 80),
        [
            " Plan  0 of 1 done  ◉   ? Needs you  hero style",
            "    which hero?",
            "    1 Calm · soft grey hero, one line of copy",
            "    2 Bold · graph TD; Hero-->CTA",
            "    3 Dense · store://hero-dense",
        ]
    );
    let mut answered = record.list;
    answered.for_each_mut(|row| row.state = TodoState::Pending);
    assert_eq!(panel(&answered, 80), [" Plan  0 of 1 done  ○"]);
    Ok(())
}

/// Every todo record the recorded session wrote, then the three session fixtures: its checklist
/// as `yi todo` renders it; each open list's panel fits 40 columns with nothing cut.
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
        let shown = panel(&list, 40);
        let progress = list.progress();
        let open = progress.open.saturating_add(progress.blocked) > 0;
        assert_eq!(shown.is_empty(), !open, "{source} #{index}: {shown:#?}");
        assert!(
            shown
                .iter()
                .all(|row| row.width() <= 40 && !row.contains('…')),
            "{source} #{index}: {shown:#?}"
        );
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

/// The reference without its HUD sections: the panel replaced them, and
/// [`a_single_group_is_one_row_naming_the_item_in_hand_and_the_next`] holds its look.
fn unfolded(text: &str) -> String {
    let mut hud = false;
    let kept = text.lines().filter(|line| {
        if line.starts_with("-- ") || line.starts_with("== ") {
            hud = line.starts_with("-- hud");
        }
        !hud
    });
    kept.collect::<Vec<_>>().join("\n") + "\n"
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
    let shown = panel(&list(vec![blocked])?, 120);
    assert_eq!(
        shown,
        [format!(" Plan  0 of 1 done  ◉   ? Needs you  {label}")]
    );
    let mut other = item("ship it", TodoStateName::Blocked)?;
    other.state = TodoState::Blocked {
        on: BlockedOn::User,
        note: "needs the forge".to_owned(),
    };
    assert_eq!(
        panel(&list(vec![other])?, 120),
        [
            " Plan  0 of 1 done  ◉   ? Needs you  ship it",
            "    needs the forge"
        ]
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
