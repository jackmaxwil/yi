//! The plan panel above the composer, on the real plan a session made: a row a group, the
//! step in hand and the trouble on it, from one group to eight.
use crate::common;
use crate::plan_rows::{
    DROP_WHY, DROPPED, OPTIONS, QUESTION, STEPS, asking, call, check_failed, grid, hung,
    planned_call, refused,
};

use std::error::Error;

use unicode_width::UnicodeWidthStr;
use yi_tui::colors::{ColorTier, Theme};
use yi_types::plan::ask::{Ask, AskOption, OptionId};
use yi_types::plan::doc::{AgentId, BlockedOn, Note, Todo, TodoLabel, TodoState, TodoStateName};
use yi_types::plan_row::Change;
use yi_types::todo::{PhaseName, TodoList, TodoPhase};

type TestResult = Result<(), Box<dyn Error>>;

const INVESTIGATE: [&str; 4] = [
    "Find where the notebook view and the file reader live",
    "Trace the render path for a large notebook cell",
    "Trace the render path for a large file in the reader",
    "Reproduce or measure each lag and name the cause at file:line",
];

fn theme() -> Theme {
    Theme::new(ColorTier::TrueColor, true)
}

fn row(label: &str, state: TodoStateName) -> Result<Todo, Box<dyn Error>> {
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
            note: QUESTION.to_owned(),
        },
        TodoStateName::Abandoned => TodoState::Abandoned,
        TodoStateName::Pending | TodoStateName::Failed | TodoStateName::Other(_) => {
            TodoState::Pending
        }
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

fn list(phases: Vec<TodoPhase>) -> TodoList {
    TodoList {
        phases,
        ..TodoList::default()
    }
}

/// The plan's five steps, the first `done` finished and the next in `now`.
fn fix(done: usize, now: TodoStateName) -> Result<Vec<Todo>, Box<dyn Error>> {
    (STEPS.iter().enumerate())
        .map(|(at, title)| {
            let state = match at.cmp(&done) {
                std::cmp::Ordering::Less => TodoStateName::Done,
                std::cmp::Ordering::Equal => now.clone(),
                std::cmp::Ordering::Greater => TodoStateName::Pending,
            };
            row(title, state)
        })
        .collect()
}

fn earlier() -> Result<Vec<TodoPhase>, Box<dyn Error>> {
    let investigate = INVESTIGATE
        .iter()
        .map(|title| row(title, TodoStateName::Done));
    let mut gone = row(DROPPED, TodoStateName::Abandoned)?;
    gone.note = Some(Note::new(DROP_WHY)?);
    Ok(vec![
        phase("Investigate", investigate.collect::<Result<_, _>>()?)?,
        phase(
            "Report",
            vec![
                row(
                    "Report causes with evidence and fix options",
                    TodoStateName::Done,
                )?,
                gone,
            ],
        )?,
    ])
}

fn panel(list: &TodoList, refusal: Option<&Change>, width: usize) -> Vec<String> {
    panel_at(list, refusal, width, yi_tui::planpanel::Drops::Fresh)
}

fn panel_at(
    list: &TodoList,
    refusal: Option<&Change>,
    width: usize,
    drops: yi_tui::planpanel::Drops,
) -> Vec<String> {
    let lines = yi_tui::planpanel::lines(list, refusal, width, &theme(), drops);
    common::flat_trimmed(&lines)
}

fn head(done: usize, total: usize) -> String {
    format!(" Plan  {done} of {total} done")
}

/// Dies with a lone group drawn as a list: it is one row with its count, a bead a step, the
/// step in hand and the step after it, which goes when it would not fit whole.
#[test]
fn a_single_group_is_one_row_with_the_step_in_hand_and_the_next() -> TestResult {
    let one = list(vec![phase("Fix", fix(1, TodoStateName::Running)?)?]);
    let wide = format!(
        "{}  ●◉○○○   ▶ {}   next  {}",
        head(1, 5),
        STEPS[1],
        STEPS[2]
    );
    assert_eq!(panel(&one, None, 200), [wide]);
    let narrow = format!("{}  ●◉○○○   ▶ {}", head(1, 5), STEPS[1]);
    assert_eq!(panel(&one, None, 120), [narrow]);
    let done = list(vec![phase("Fix", fix(5, TodoStateName::Done)?)?]);
    assert!(
        panel(&done, None, 120).is_empty(),
        "a finished plan leaves no panel"
    );
    Ok(())
}

/// Dies with the old numbered list: three groups are a folded row of what is finished, the
/// group in hand with its beads and step, and the dropped row's count kept out of the total.
#[test]
fn three_groups_fold_what_is_finished_and_show_the_group_in_hand() -> TestResult {
    let mut phases = earlier()?;
    phases.push(phase("fix-the-lags", fix(1, TodoStateName::Running)?)?);
    let shown = panel(&list(phases), None, 120);
    let in_hand = grid(&[(2, "▶"), (4, "Fix the lags"), (18, "●◉○○○")], None, 0);
    assert_eq!(
        shown,
        [
            head(6, 10),
            grid(
                &[(2, "✓"), (4, "Investigate · Report")],
                Some("5 finished"),
                120
            ),
            format!("{in_hand}  1 of 5   {}", STEPS[1]),
        ],
        "{shown:#?}"
    );
    Ok(())
}

fn forty() -> Result<TodoList, Box<dyn Error>> {
    let groups: [(&str, [&str; 5]); 8] = [
        (
            "Investigate",
            [
                "Find where the notebook view and the file reader live",
                "Trace the render path for a large notebook cell",
                "Trace the render path for a large file in the reader",
                "Reproduce or measure each lag",
                "Name each cause at its line",
            ],
        ),
        (
            "Report",
            [
                "Report causes with evidence",
                "List the fix options",
                "Agree the limits: 500 lines, 2,000 characters, 64 KiB",
                "Write the plan with its checks",
                "Get the go-ahead",
            ],
        ),
        (
            "Budget rows",
            [
                "Add the notebook rerun budget row",
                "Add the long-line open budget row",
                "Add the colour-on-UI-thread budget row",
                "Give the budget runner a way to run one row",
                "See all three rows red today",
            ],
        ),
        (
            "Notebook cells",
            [
                "Keep each cell's input between redraws",
                "Cap a cell at 500 lines with a cut notice",
                "Make the notice copy the whole cell",
                "Test 500 and 501 lines",
                "Add the long-cell scene",
            ],
        ),
        (
            "Long lines",
            [
                "Cut a drawn line at 2,000 characters",
                "Never copy or click the cut notice",
                "Stop sizing the scroll to the widest line",
                "Test a non-ASCII line at the limit",
                "Add the long-lines scene",
            ],
        ),
        (
            "Big files",
            [
                "Colour only files under 64 KiB on the UI thread",
                "Rewrite the limit note with the measured number",
                "Check a 65 KiB file colours in the background",
                "Check the LSP and debugger panes",
                "See the colour budget row green",
            ],
        ),
        (
            "Scenes",
            [
                "Snap the long-cell scene",
                "Snap the long-lines scene",
                "Look at both pictures",
                "Compare with the pictures before",
                "Keep the pictures with the change",
            ],
        ),
        (
            "Land",
            [
                "Run the whole Desktop gate",
                "Run every budget",
                "Write the change file with before and after",
                "Update the budget table",
                "Hand back for review",
            ],
        ),
    ];
    let mut phases = Vec::new();
    for (group, (name, titles)) in groups.iter().enumerate() {
        let items = titles.iter().enumerate().map(|(at, title)| {
            let state = match (group, at) {
                (0..=2, _) | (3, 0..=1) => TodoStateName::Done,
                (3, 2) => TodoStateName::Running,
                _ => TodoStateName::Pending,
            };
            row(title, state)
        });
        phases.push(phase(name, items.collect::<Result<_, _>>()?)?);
    }
    Ok(list(phases))
}

/// Dies with a long plan's shape lost: forty steps in eight groups are six rows, the two later
/// groups shown and the rest counted.
#[test]
fn eight_groups_keep_their_shape_in_six_rows() -> TestResult {
    let shown = panel(&forty()?, None, 120);
    let group = |mark: &str, name: &str, beads: &str, count: &str| {
        format!(
            "{}  {count}",
            grid(&[(2, mark), (4, name), (20, beads)], None, 0)
        )
    };
    assert_eq!(
        shown,
        [
            head(17, 40),
            grid(
                &[(2, "✓"), (4, "Investigate · Report · Budget rows")],
                Some("15 finished"),
                120
            ),
            format!(
                "{}   Make the notice copy the whole cell",
                group("▶", "Notebook cells", "●●◉○○", "2 of 5")
            ),
            group("○", "Long lines", "○○○○○", "0 of 5"),
            group("○", "Big files", "○○○○○", "0 of 5"),
            grid(&[(4, "2 more groups")], None, 0),
        ],
        "{shown:#?}"
    );
    Ok(())
}

/// Dies at the bead limit or one past it: sixteen steps get a bead each, seventeen only a count.
#[test]
fn sixteen_steps_have_beads_and_seventeen_a_count() -> TestResult {
    let group = |count: usize| -> Result<TodoList, Box<dyn Error>> {
        let items = (1..=count).map(|at| {
            let state = if at == 1 {
                TodoStateName::Running
            } else {
                TodoStateName::Pending
            };
            row(&format!("Step number {at}"), state)
        });
        let mut phases = earlier()?;
        phases.push(phase("Fix", items.collect::<Result<_, _>>()?)?);
        Ok(list(phases))
    };
    let in_hand = |shown: &[String]| shown.get(2).cloned().unwrap_or_default();
    let sixteen = in_hand(&panel(&group(16)?, None, 120));
    let beads = format!("◉{}", "○".repeat(15));
    assert_eq!(
        sixteen,
        format!(
            "{}  0 of 16   Step number 1",
            grid(&[(2, "▶"), (4, "Fix"), (9, &beads)], None, 0)
        )
    );
    let seventeen = in_hand(&panel(&group(17)?, None, 120));
    assert_eq!(
        seventeen,
        format!(
            "{}   Step number 1",
            grid(&[(2, "▶"), (4, "Fix"), (11, "0 of 17")], None, 0)
        )
    );
    Ok(())
}

/// Dies with the panel reading 5/11 beside a plan of five: a list that mirrors a plan counts
/// only that plan's rows.
#[test]
fn a_list_mirroring_a_plan_counts_only_the_plans_rows() -> TestResult {
    let mut steps = fix(1, TodoStateName::Running)?;
    for item in &mut steps {
        item.extra
            .insert("plan".to_owned(), "stop-the-desktop".into());
    }
    let mut phases = earlier()?;
    phases.push(phase("stop-the-desktop", steps)?);
    let mut mirrored = list(phases);
    mirrored
        .extra
        .insert("plan".to_owned(), "stop-the-desktop".into());
    let shown = panel(&mirrored, None, 120);
    assert_eq!(shown.first(), Some(&head(1, 5)), "{shown:#?}");
    mirrored.extra.remove("plan");
    assert_eq!(panel(&mirrored, None, 120).first(), Some(&head(6, 10)));
    Ok(())
}

fn asked() -> Result<TodoList, Box<dyn Error>> {
    let mut items = fix(0, TodoStateName::Blocked)?;
    if let Some(first) = items.first_mut() {
        let options = OPTIONS.iter().enumerate().map(|(at, label)| {
            Ok::<_, Box<dyn Error>>(AskOption {
                id: OptionId::try_from(format!("o{at}"))?,
                label: TodoLabel::new(*label)?,
                preview: None,
                extra: serde_json::Map::new(),
            })
        });
        first.ask = Some(Ask {
            options: options.collect::<Result<_, _>>()?,
            after: None,
            answer: None,
            extra: serde_json::Map::new(),
        });
    }
    let mut phases = earlier()?;
    phases.push(phase("fix-the-lags", items)?);
    Ok(list(phases))
}

/// Dies with a question to the user cut at the screen's edge, or its options gone: the chip
/// names it, the question wraps whole under it and the options are one row, numbered.
#[test]
fn a_step_that_needs_you_shows_the_question_and_its_options() -> TestResult {
    let shown = panel(&asked()?, None, 120);
    let in_hand = grid(&[(2, "▶"), (4, "Fix the lags"), (18, "◉○○○○")], None, 0);
    assert_eq!(
        shown.get(2..),
        Some(
            &[
                format!("{in_hand}  0 of 5   ? Needs you  {}", STEPS[0]),
                grid(
                    &[(
                        4,
                        "The user asked for a plan, not the build. Waiting for the go-ahead and for confirmation of the limits (500 lines,"
                    )],
                    None,
                    0
                ),
                grid(&[(4, "2,000 characters, 64 KiB).")], None, 0),
                grid(
                    &[(
                        4,
                        "1 Build it with these limits   2 Change the limits first   3 Hold, plan only"
                    )],
                    None,
                    0
                ),
            ][..]
        ),
        "{shown:#?}"
    );
    for width in [80, 40] {
        let shown = panel(&asked()?, None, width);
        assert!(
            shown.iter().all(|row| row.width() <= width),
            "{width}: {shown:#?}"
        );
        let words: String = shown.join(" ");
        for word in ["confirmation", "KiB).", "plan", "only"] {
            assert!(words.contains(word), "{width} lost {word}: {shown:#?}");
        }
    }
    Ok(())
}

/// Dies with a refusal nowhere on the panel, or still shown once it no longer stands: it is
/// named on the step while the step stays where the refusal left it.
#[test]
fn a_refusal_shows_on_its_step_until_the_step_moves() -> TestResult {
    let refusal = refused(2, check_failed()?)?;
    let mut phases = earlier()?;
    phases.push(phase("fix-the-lags", fix(1, TodoStateName::Running)?)?);
    let open = list(phases);
    let shown = panel(&open, Some(&refusal), 140);
    let in_hand = grid(&[(2, "▶"), (4, "Fix the lags"), (18, "●◉○○○")], None, 0);
    assert_eq!(
        shown.get(2..),
        Some(
            &[
                format!("{in_hand}  1 of 5   ✕ Not finished  {}", STEPS[1]),
                grid(
                    &[(
                        4,
                        "Check “red-before-fix” failed: exit 1. “rows” and “static” passed."
                    )],
                    None,
                    0
                ),
            ][..]
        ),
        "{shown:#?}"
    );
    let mut phases = earlier()?;
    phases.push(phase("fix-the-lags", fix(2, TodoStateName::Running)?)?);
    let moved = panel(&list(phases), Some(&refusal), 140);
    assert!(
        !moved
            .iter()
            .any(|row| row.contains("Not finished") || row.contains("Check")),
        "{moved:#?}"
    );
    Ok(())
}

/// Dies with a dropped row struck and cut mid-sentence, the old look: an unfinished group lists
/// it quietly with its reason whole.
#[test]
fn a_dropped_row_of_an_open_group_says_why() -> TestResult {
    let mut items = fix(1, TodoStateName::Running)?;
    let mut gone = row(DROPPED, TodoStateName::Abandoned)?;
    gone.note = Some(Note::new(DROP_WHY)?);
    items.push(gone);
    let shown = panel(&list(vec![phase("Fix", items)?]), None, 120);
    assert_eq!(
        shown.get(1..),
        Some(
            &[format!(
                "{}  Drive it live: run what changed, capture its text and a picture",
                grid(&[(2, "–"), (4, "Dropped")], None, 0)
            ),][..]
        )
        .map(|head| [head, &hung(DROP_WHY, 4, 120)[..]].concat())
        .as_deref(),
        "{shown:#?}"
    );
    Ok(())
}

/// Dies with a bulk drop holding the screen: past two rows the panel names what it kept and the
/// call that lists the rest, and once the drop is no longer news the rows go and the count stays.
#[test]
fn a_bulk_drop_stops_at_two_rows_and_closes_on_its_own() -> TestResult {
    let mut items = fix(0, TodoStateName::Pending)?;
    for at in 0..5_usize {
        let mut gone = row(
            format!("Close step {at} of the old list").as_str(),
            TodoStateName::Abandoned,
        )?;
        gone.note = Some(Note::new(format!("Waits on step {at}"))?);
        items.push(gone);
    }
    let list = list(vec![phase("Fix", items)?]);
    let shown = panel(&list, None, 120);
    assert_eq!(
        shown.iter().filter(|row| row.contains("Dropped")).count(),
        2,
        "{shown:#?}"
    );
    assert!(
        shown
            .iter()
            .any(|row| row.contains("[…] 2 of 5 dropped · drops cap 2 · /plantree")),
        "{shown:#?}"
    );
    let closed = panel_at(&list, None, 120, yi_tui::planpanel::Drops::Closed);
    assert_eq!(
        closed.iter().filter(|row| row.contains("Dropped")).count(),
        0,
        "{closed:#?}"
    );
    assert!(
        closed
            .iter()
            .any(|row| row.contains("[…] 0 of 5 dropped · closed after 5s · /plantree")),
        "{closed:#?}"
    );
    assert_eq!(
        closed.len(),
        2,
        "a closed drop costs the header one row: {closed:#?}"
    );
    Ok(())
}

/// Dies with the window off by a moment: a drop keeps its rows until `DROPS_FOR` and never past
/// it, and a list that arrived before this frame keeps none.
#[test]
fn dropped_rows_close_at_the_window() {
    use std::time::Duration;

    use yi_tui::planpanel::{DROPS_FOR, Drops, drops_state};

    assert_eq!(
        drops_state(None),
        Drops::Closed,
        "a replayed list has no window"
    );
    assert_eq!(
        drops_state(Some(Duration::from_millis(1))),
        Drops::Fresh,
        "a drop a moment old is news"
    );
    assert_eq!(
        drops_state(Some(DROPS_FOR.saturating_sub(Duration::from_millis(1)))),
        Drops::Fresh,
        "the last moment of the window still shows the rows"
    );
    assert_eq!(
        drops_state(Some(DROPS_FOR)),
        Drops::Closed,
        "at the window the rows are gone"
    );
}

#[test]
fn a_drop_closes_on_the_clock_with_no_input() -> TestResult {
    use std::time::{Duration, Instant};

    use yi_tui::motion::Clock;
    use yi_tui::planpanel::{DROPS_FOR, Drops};

    let mut items = fix(0, TodoStateName::Pending)?;
    let mut gone = row("Close step 1 of the old list", TodoStateName::Abandoned)?;
    gone.note = Some(Note::new("Waits on step 1".to_owned())?);
    items.push(gone);
    let todos = list(vec![phase("Fix", items)?]);
    let mut app = common::app();
    app.set_clock(Clock::Fixed(Instant::now()));
    app.sync_port(Some(&common::ListPort {
        todos: Some(todos),
        ..Default::default()
    }));
    assert_eq!(
        app.drops(),
        Drops::Fresh,
        "a list that just moved shows its drops"
    );
    assert_eq!(
        app.drops_wake(),
        DROPS_FOR,
        "the frame wakes at the window's end"
    );
    app.advance_clock(DROPS_FOR.saturating_sub(Duration::from_millis(1)));
    assert_eq!(
        app.drops(),
        Drops::Fresh,
        "a moment before the window the rows stay"
    );
    assert_eq!(
        app.drops_wake(),
        Duration::from_millis(1),
        "one moment left to the close"
    );
    app.advance_clock(Duration::from_millis(1));
    assert_eq!(
        app.drops(),
        Drops::Closed,
        "the window is out with no key pressed"
    );
    assert_eq!(
        app.drops_wake(),
        Duration::MAX,
        "an idle screen is not polled"
    );
    Ok(())
}
#[test]
fn replayed_drops_are_closed() -> TestResult {
    let todos = list(vec![phase(
        "Fix",
        vec![
            row("working", TodoStateName::Pending)?,
            row("old drop", TodoStateName::Abandoned)?,
        ],
    )?]);
    let mut port = common::ListPort {
        todos: Some(todos),
        ..Default::default()
    };
    let mut app = common::app();
    app.load_history(&mut port);
    app.sync_port(Some(&port));
    assert_eq!(
        app.drops(),
        yi_tui::planpanel::Drops::Closed,
        "replayed drops are not new"
    );
    Ok(())
}
#[test]
fn independent_drop_windows() -> TestResult {
    use std::time::{Duration, Instant};
    use yi_tui::motion::Clock;
    use yi_tui::planpanel::DROPS_FOR;
    use yi_types::todo::TodoId;

    let mut running = row("working", TodoStateName::Pending)?;
    running.id = Some(TodoId::minted(1));
    let mut old = row("old drop", TodoStateName::Abandoned)?;
    old.id = Some(TodoId::minted(2));
    let mut later = row("new drop", TodoStateName::Pending)?;
    later.id = Some(TodoId::minted(3));
    let mut port = common::ListPort {
        todos: Some(list(vec![phase("Fix", vec![running, old, later])?])),
        ..Default::default()
    };
    let mut app = common::app();
    app.set_clock(Clock::Fixed(Instant::now()));
    app.sync_port(Some(&port));
    app.advance_clock(Duration::from_secs(4));
    if let Some(todos) = &mut port.todos {
        todos.for_each_mut(|item| {
            if item.label.as_str() == "working" {
                item.state = TodoState::Running {
                    by: AgentId::owner(),
                };
            }
        });
    }
    app.sync_port(Some(&port));
    assert_eq!(
        app.drops_wake(),
        Duration::from_secs(1),
        "unrelated moves do not extend the old drop"
    );
    app.advance_clock(Duration::from_secs(1));
    let (_events_tx, events) = std::sync::mpsc::channel();
    let (commands, _commands_rx) = yi_tui::app::command_channel();
    let mut phase = 0;
    app.take_redraw(&mut phase);
    yi_tui::tick(&mut app, &mut port, &events, &commands);
    assert!(
        app.take_redraw(&mut phase),
        "expiry requests a frame without input"
    );
    let todos = port.todos.as_ref().ok_or("missing list")?;
    let shown = panel_at(todos, None, 120, app.drops());
    assert!(
        !shown.iter().any(|line| line.contains("Dropped  old drop")),
        "{shown:?}"
    );
    if let Some(todos) = &mut port.todos {
        todos.for_each_mut(|item| {
            if item.label.as_str() == "new drop" {
                item.state = TodoState::Abandoned;
            }
        });
    }
    app.sync_port(Some(&port));
    let todos = port.todos.as_ref().ok_or("missing list")?;
    let shown = panel_at(todos, None, 120, app.drops());
    assert!(
        !shown.iter().any(|line| line.contains("Dropped  old drop")),
        "{shown:?}"
    );
    assert!(
        shown.iter().any(|line| line.contains("Dropped  new drop")),
        "{shown:?}"
    );
    assert_eq!(app.drops_wake(), DROPS_FOR);
    app.advance_clock(DROPS_FOR);
    let shown = panel_at(todos, None, 120, app.drops());
    assert!(
        !shown.iter().any(|line| line.contains("Dropped  new drop")),
        "{shown:?}"
    );
    assert_eq!(app.drops_wake(), Duration::MAX);
    let update = |port: &mut common::ListPort, label: &str, state: TodoState| {
        if let Some(todos) = &mut port.todos {
            todos.for_each_mut(|item| {
                if item.label.as_str() == label {
                    item.state = state.clone();
                }
            });
        }
    };
    update(&mut port, "old drop", TodoState::Pending);
    update(&mut port, "new drop", TodoState::Pending);
    app.sync_port(Some(&port));
    update(&mut port, "old drop", TodoState::Abandoned);
    app.sync_port(Some(&port));
    app.advance_clock(Duration::from_secs(3));
    update(&mut port, "new drop", TodoState::Abandoned);
    app.sync_port(Some(&port));
    assert_eq!(app.drops_wake(), Duration::from_secs(2));
    app.advance_clock(Duration::from_secs(2));
    let todos = port.todos.as_ref().ok_or("missing list")?;
    let shown = panel_at(todos, None, 120, app.drops());
    assert!(
        !shown.iter().any(|line| line.contains("Dropped  old drop")),
        "{shown:?}"
    );
    assert!(
        shown.iter().any(|line| line.contains("Dropped  new drop")),
        "{shown:?}"
    );
    assert_eq!(app.drops_wake(), Duration::from_secs(3));
    app.advance_clock(Duration::from_secs(3));
    assert_eq!(app.drops_wake(), Duration::MAX);
    Ok(())
}
/// Dies with the panel's step left on screen after the refusal is answered: a later plan call
/// that refuses nothing clears it from the screen a session draws.
#[test]
fn the_screen_forgets_a_refusal_a_later_call_does_not_repeat() -> TestResult {
    use std::io::Write;
    let mut phases = earlier()?;
    phases.push(phase("fix-the-lags", fix(1, TodoStateName::Running)?)?);
    let port = common::ListPort {
        todos: Some(list(phases)),
        claims: Some(vec![yi_types::todo::Claim {
            label: STEPS[0].to_owned(),
            observed: None,
        }]),
    };
    let mut app = common::app();
    app.reduce_agent(yi_types::event::AgentEvent::AgentStart);
    planned_call(&mut app, "c1", &call(vec![refused(2, check_failed()?)?])?)?;
    let mut backend = common::VT100Backend::with_scrollback(80, 30, 200);
    backend.write_all(b"\n\n\n\n\n\n")?;
    let mut terminal = yi_tui::terminal::Terminal::new(backend, 3)?;
    yi_tui::render::draw(&mut app, &mut terminal, Some(&port));
    let screen = |terminal: &yi_tui::terminal::Terminal<common::VT100Backend>| -> Vec<String> {
        (0..30)
            .map(|row| terminal.backend().row_text(row).trim_end().to_owned())
            .collect()
    };
    let rows = screen(&terminal);
    let in_hand = format!(
        "{}  1 of 5",
        grid(&[(2, "▶"), (4, "Fix the lags"), (18, "●◉○○○")], None, 0)
    );
    let at = rows
        .iter()
        .position(|row| *row == in_hand)
        .ok_or(format!("{rows:#?}"))?;
    assert!(at >= 6, "{rows:#?}");
    let under = rows.get(at + 1).cloned().unwrap_or_default();
    assert!(
        under.starts_with("    ✕ Not finished  Keep each"),
        "{rows:#?}"
    );
    assert!(
        !rows
            .iter()
            .any(|row| row.contains("observed") || row.contains("claimed")),
        "{rows:#?}"
    );
    planned_call(&mut app, "c2", &call(vec![asking()?])?)?;
    yi_tui::render::draw(&mut app, &mut terminal, Some(&port));
    let rows = screen(&terminal);
    let at = rows
        .iter()
        .position(|row| *row == in_hand)
        .ok_or(format!("{rows:#?}"))?;
    assert_eq!(
        rows.get(at + 1),
        Some(&format!("    {}", STEPS[1])),
        "{rows:#?}"
    );
    assert!(
        !rows.iter().skip(at).any(|row| row.contains("Not finished")),
        "{rows:#?}"
    );
    Ok(())
}

/// Dies with the plan counted twice: a goal heads the panel, and the separate `Plan 1/5` line
/// shows only when there is no list to draw.
#[test]
fn the_panel_sits_under_a_goal_and_replaces_the_plan_line() -> TestResult {
    let input = yi_tui::hud::HudInput {
        goal: Some(yi_tui::hud::GoalView {
            objective: "ship".to_owned(),
            status: "active".to_owned(),
            tokens_used: 0,
            token_budget: None,
        }),
        plan: Some(yi_tui::hud::PlanProgress {
            done: 1,
            total: 5,
            running: Some(STEPS[1].to_owned()),
        }),
        todos: Some(list(vec![phase("Fix", fix(1, TodoStateName::Running)?)?])),
        width: 120,
        live: true,
        ..yi_tui::hud::HudInput::default()
    };
    let render = |input: &yi_tui::hud::HudInput| -> Vec<String> {
        common::flat_trimmed(&yi_tui::hud::render(input, &theme()))
    };
    let shown = render(&input);
    assert_eq!(
        shown,
        [
            " Goal ship · active".to_owned(),
            format!("{}  ●◉○○○   ▶ {}", head(1, 5), STEPS[1]),
        ]
    );
    let bare = render(&yi_tui::hud::HudInput {
        todos: None,
        ..input
    });
    assert_eq!(
        bare,
        [
            " Goal ship · active".to_owned(),
            format!("   Plan 1/5 · now: {}", STEPS[1])
        ]
    );
    Ok(())
}

/// Dies with beads drawn in list order: the engine lists the row a call named first, so a
/// running row ahead of a finished one would read as work done after work in hand.
#[test]
fn beads_read_finished_first_however_the_list_orders_its_rows() -> TestResult {
    let rows = vec![
        row(STEPS[1], TodoStateName::Running)?,
        row(STEPS[0], TodoStateName::Done)?,
        row(STEPS[2], TodoStateName::Pending)?,
    ];
    let shown = panel(&list(vec![phase("Fix", rows)?]), None, 120);
    let want = format!("{}  ●◉○   ▶ {}", head(1, 3), STEPS[1]);
    assert_eq!(shown, [want]);
    Ok(())
}

/// Dies with a header of `0 of 0 done` over a plan in progress: the session recorded with the
/// real binary, once scrubbed, names a plan no row's own id reads back as.
#[test]
fn a_plan_whose_rows_name_no_readable_id_counts_every_row() -> TestResult {
    let mut steps = fix(1, TodoStateName::Running)?;
    for item in &mut steps {
        item.extra.insert("plan".to_owned(), "[MASKED]".into());
    }
    let mut mirrored = list(vec![phase("Fix", steps)?]);
    mirrored.extra.insert("plan".to_owned(), "[MASKED]".into());
    let shown = panel(&mirrored, None, 120);
    let want = format!("{}  ●◉○○○   ▶ {}", head(1, 5), STEPS[1]);
    assert_eq!(shown, [want]);
    Ok(())
}

/// Dies with a diagram's source shown as its first line alone, as if that were the whole
/// preview, or with previews gone: an option that carries one gets its own row.
#[test]
fn an_option_with_a_preview_gets_a_row_that_says_what_it_hides() -> TestResult {
    let mut list = asked()?;
    list.for_each_mut(|row| {
        if let Some(option) = row.ask.as_mut().and_then(|ask| ask.options.get_mut(1)) {
            option.preview = Some("graph TD\n  Hero-->CTA\n  CTA-->Footer".to_owned());
        }
    });
    let shown = panel(&list, None, 120);
    let options: Vec<&str> = (shown.iter().map(String::as_str))
        .filter(|row| {
            ["1 ", "2 ", "3 "]
                .iter()
                .any(|n| row.trim_start().starts_with(n))
        })
        .collect();
    assert_eq!(
        options,
        [
            "    1 Build it with these limits",
            "    2 Change the limits first · graph TD (+2 lines)",
            "    3 Hold, plan only",
        ],
        "{shown:#?}"
    );
    Ok(())
}
