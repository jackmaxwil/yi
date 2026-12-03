//! The plan as a row of phases above the agents table, and the step a table works for.
use std::error::Error;

use ratatui::style::Modifier;
use unicode_width::UnicodeWidthStr;
use yi_tui::app::App;
use yi_tui::chain;
use yi_tui::colors::{ColorTier, Theme};
use yi_types::event::AgentEvent;
use yi_types::plan::doc::{AgentId, BlockedOn, Todo, TodoLabel, TodoState};
use yi_types::todo::{PhaseName, TodoList, TodoPhase, TodoRecord};

use crate::common::{self, ListPort};
use crate::pick::working;

type TestResult = Result<(), Box<dyn Error>>;

const SIZE: (u16, u16) = (100, 40);
const LINK: &str = " ━━ ";
/// The narrowest screen the agents table itself fits.
const TABLE_FLOOR: usize = 53;

/// The list as a recorded session's `nth` todo record left it, counted from zero.
fn recorded(session: &str, nth: usize) -> Result<TodoList, Box<dyn Error>> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/sessions");
    let text = std::fs::read_to_string(format!("{dir}/{session}.jsonl"))?;
    let mut records = text.lines().filter_map(|line| {
        let entry: serde_json::Value = serde_json::from_str(line).ok()?;
        (entry["customType"] == "todo").then(|| entry["data"].clone())
    });
    let data = records.nth(nth).ok_or("the session has no such record")?;
    Ok(serde_json::from_value::<TodoRecord>(data)?.list)
}

/// Two phases, nine todos: the first phase done and the second two todos in.
fn two_phases() -> Result<TodoList, Box<dyn Error>> {
    recorded("01a0d6e4", 9)
}

fn todo(label: &str, state: TodoState) -> Result<Todo, Box<dyn Error>> {
    let mut todo = Todo::pending(TodoLabel::new(label)?);
    todo.state = state;
    Ok(todo)
}

fn done() -> TodoState {
    TodoState::Done {
        output: None,
        resolution: None,
    }
}

fn running() -> TodoState {
    TodoState::Running {
        by: AgentId::owner(),
    }
}

fn blocked() -> TodoState {
    TodoState::Blocked {
        on: BlockedOn::User,
        note: "which branch".to_owned(),
    }
}

fn failed() -> TodoState {
    TodoState::Failed {
        cause: "provider error: 429".to_owned(),
        last: None,
    }
}

fn phase(name: &str, states: Vec<TodoState>) -> Result<TodoPhase, Box<dyn Error>> {
    let item = |(at, state)| todo(&format!("{name} step {at}"), state);
    let items: Result<Vec<Todo>, _> = (1..).zip(states).map(item).collect();
    Ok(TodoPhase {
        name: PhaseName::new(name)?,
        items: items?,
        extra: serde_json::Map::new(),
    })
}

fn listed(phases: Vec<TodoPhase>) -> TodoList {
    TodoList {
        phases,
        ..TodoList::default()
    }
}

/// Five phases, fifteen todos, the third phase in hand; one name is past the eighteen cells a
/// phase's name gets.
fn five_phases() -> Result<TodoList, Box<dyn Error>> {
    Ok(listed(vec![
        phase("Ground", vec![done(), done(), done()])?,
        phase("Reduce the trail", vec![done(), done(), done()])?,
        phase(
            "Draw the agents table",
            vec![done(), done(), running(), TodoState::Pending],
        )?,
        phase("Verify", vec![TodoState::Pending; 3])?,
        phase("Land", vec![TodoState::Pending; 2])?,
    ]))
}

const FIVE: [&str; 5] = [
    "● Ground 3/3",
    "● Reduce the trail 3/3",
    "◐ Draw the agents t… 2/4",
    "○ Verify 0/3",
    "○ Land 0/2",
];

fn theme() -> Theme {
    Theme::new(ColorTier::TrueColor, true)
}

/// The row as its phases and counts, split at the links; `None` when no row is drawn.
fn parts(list: &TodoList, width: usize) -> Option<Vec<String>> {
    let line = chain::line(list, width, &theme())?;
    let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    Some(text.trim().split(LINK).map(str::to_owned).collect())
}

fn row_width(list: &TodoList, width: usize) -> usize {
    let line = chain::line(list, width, &theme());
    let spans = line.iter().flat_map(|line| &line.spans);
    spans
        .map(|s| UnicodeWidthStr::width(s.content.as_ref()))
        .sum()
}

/// The phases drawn in bold: a phase's words carry its count, its mark does not.
fn lit(list: &TodoList, width: usize) -> Vec<String> {
    let line = chain::line(list, width, &theme());
    let spans = line.iter().flat_map(|line| &line.spans);
    let bold = spans.filter(|s| s.style.add_modifier.contains(Modifier::BOLD));
    let words = bold.filter(|s| s.content.contains('/'));
    words.map(|s| s.content.to_string()).collect()
}

/// Dies with a plan row that misreads the plan: a phase out of order, a count that is not its
/// todos done over its todos, or the phase in hand drawn as quietly as the ones waiting.
#[test]
fn a_recorded_plan_reads_as_its_phases_in_order_with_the_running_one_lit() -> TestResult {
    let said = |parts: &[&str]| Some(parts.iter().map(|part| (*part).to_owned()).collect());
    for (nth, row, bold) in [
        (0, ["◐ record 0/4", "○ dimensions 0/5"], vec!["record 0/4"]),
        (
            9,
            ["● record 4/4", "◐ dimensions 2/5"],
            vec!["dimensions 2/5"],
        ),
        (12, ["● record 4/4", "● dimensions 5/5"], vec![]),
    ] {
        let list = recorded("01a0d6e4", nth)?;
        assert_eq!(parts(&list, 100), said(&row), "record {nth}");
        assert_eq!(lit(&list, 100), bold, "record {nth}");
    }
    Ok(())
}

/// Dies with a phase marked done over a todo that failed, or waiting over one that is blocked
/// on the reader: done is every todo done or abandoned, running is one running or blocked.
#[test]
fn a_phase_reads_done_running_or_waiting_from_its_todos() -> TestResult {
    let cases = [
        (vec![done(), TodoState::Abandoned], "● Fix 2/2"),
        (vec![done(), blocked()], "◐ Fix 1/2"),
        (vec![TodoState::Pending, running()], "◐ Fix 0/2"),
        (vec![done(), TodoState::Pending], "○ Fix 1/2"),
        (vec![done(), failed()], "○ Fix 1/2"),
        (vec![], "○ Fix 0/0"),
    ];
    for (states, said) in cases {
        let list = listed(vec![
            phase("Fix", states.clone())?,
            phase("Land", vec![TodoState::Pending])?,
        ]);
        let row = parts(&list, 100).ok_or("no row")?;
        assert_eq!(row, [said, "○ Land 0/1"], "{states:?}");
    }
    Ok(())
}

/// Dies with a row of one phase, which says nothing the todo list above it does not.
#[test]
fn a_list_of_one_phase_draws_no_row() -> TestResult {
    let tasks = recorded("01a2388e", 4)?;
    assert_eq!(tasks.phases.len(), 1, "the recorded list has one phase");
    assert_eq!(parts(&tasks, 100), None);
    assert_eq!(parts(&TodoList::default(), 100), None, "nor does no phase");
    Ok(())
}

/// The first width at which the whole of `list` is drawn with its two-cell margins.
fn whole_width(list: &TodoList) -> usize {
    row_width(list, 400).saturating_add(2)
}

/// Dies with a phase dropped from a screen that had room for it, or kept on one that had not:
/// at the last width the whole plan fits it is all there, and one cell under it a count stands in.
#[test]
fn a_phase_is_left_out_only_under_the_width_the_whole_plan_fits() -> TestResult {
    let list = five_phases()?;
    let fits = whole_width(&list);
    assert_eq!(
        parts(&list, 400).as_deref(),
        Some(FIVE.map(str::to_owned).as_slice())
    );
    assert_eq!(parts(&list, fits), parts(&list, 400), "at {fits} cells");
    let under = fits.saturating_sub(1);
    let row = parts(&list, under).ok_or("no row")?;
    let counts = row.iter().filter(|part| part.starts_with('+')).count();
    assert!(counts > 0 && row.len() < 6, "at {under} cells: {row:?}");
    assert!(row_width(&list, under) <= under, "{row:?}");
    Ok(())
}

/// What a narrow row shows: how many phases are left out before, the phases drawn, how many after.
fn windowed(row: &[String]) -> (usize, Vec<&str>, usize) {
    let count = |part: Option<&String>| part.and_then(|part| part.strip_prefix('+')?.parse().ok());
    let before = count(row.first());
    let after = count(row.last()).filter(|_| row.len() > 1);
    let from = usize::from(before.is_some());
    let to = row.len().saturating_sub(usize::from(after.is_some()));
    let shown = row.get(from..to).unwrap_or_default();
    (
        before.unwrap_or(0),
        shown.iter().map(String::as_str).collect(),
        after.unwrap_or(0),
    )
}

/// Dies with a narrow row that loses the phase in hand, shows phases from the wrong end of the
/// plan, or miscounts what it left out: the counts and the phases shown are always the plan.
#[test]
fn a_narrow_row_keeps_the_phases_round_the_running_one_and_counts_the_rest() -> TestResult {
    let list = five_phases()?;
    assert_eq!(
        parts(&list, 53).ok_or("no row")?,
        ["+2", "◐ Draw the agents t… 2/4", "+2"]
    );
    assert_eq!(
        parts(&list, 76).ok_or("no row")?,
        [
            "+2",
            "◐ Draw the agents t… 2/4",
            "○ Verify 0/3",
            "○ Land 0/2"
        ]
    );
    for width in TABLE_FLOOR..whole_width(&list) {
        let row = parts(&list, width).ok_or("no row")?;
        let (before, shown, after) = windowed(&row);
        let plan = FIVE.get(before..FIVE.len().saturating_sub(after));
        assert_eq!(Some(shown.as_slice()), plan, "at {width} cells: {row:?}");
        assert!(
            shown.contains(&"◐ Draw the agents t… 2/4"),
            "{width}: {row:?}"
        );
        assert!(row_width(&list, width) <= width, "{width}: {row:?}");
    }
    Ok(())
}

/// Dies with the plan row cut by the screen's edge in a pane narrower than the table's floor:
/// the phase in hand alone, with its two counts, is wider than the pane and nothing shortens it.
#[test]
fn the_row_never_exceeds_a_width_under_the_tables_floor() -> TestResult {
    let list = five_phases()?;
    let over = |width: &usize| row_width(&list, *width) > *width;
    let wide: Vec<usize> = (24..TABLE_FLOOR).filter(over).collect();
    assert_eq!(wide, Vec::<usize>::new(), "widths the row overflows");
    Ok(())
}

/// Dies with a narrow row centred on the plan's end when nothing runs: between two todos the
/// phase to look at is the first one still waiting, and a finished plan shows its last phase.
#[test]
fn with_no_phase_running_the_row_centres_on_the_first_waiting_one() -> TestResult {
    let between = listed(vec![
        phase("Ground", vec![done(), done(), done()])?,
        phase("Reduce the trail", vec![done(), done(), done()])?,
        phase("Draw the agents table", vec![TodoState::Pending; 4])?,
        phase("Verify", vec![TodoState::Pending; 3])?,
        phase("Land", vec![TodoState::Pending; 2])?,
    ]);
    let row = parts(&between, 53).ok_or("no row")?;
    assert_eq!(row, ["+2", "○ Draw the agents t… 0/4", "+2"]);
    assert_eq!(lit(&between, 53), Vec::<String>::new(), "nothing runs");
    let finished = listed(vec![
        phase("Ground", vec![done(), done(), done()])?,
        phase("Reduce the trail", vec![done(), done(), done()])?,
        phase("Draw the agents table", vec![done(); 4])?,
        phase("Verify", vec![done(); 3])?,
        phase("Land", vec![done(); 2])?,
    ]);
    let row = parts(&finished, 40).ok_or("no row")?;
    assert_eq!(row, ["+4", "● Land 2/2"]);
    Ok(())
}

fn app() -> App {
    let mut app = App::new(
        common::options(),
        theme(),
        yi_tui::keymap::default_keymap(),
        usize::from(SIZE.0),
    );
    app.set_rows(usize::from(SIZE.1));
    app
}

/// The frame's rows for a session holding `list`.
fn frame(app: &mut App, list: &TodoList) -> Result<Vec<String>, Box<dyn Error>> {
    let port = ListPort {
        todos: Some(list.clone()),
        ..ListPort::default()
    };
    Ok(common::screen(app, Some(&port), SIZE)?.0)
}

/// The plan row a frame draws, and the rows from it down to the table's headline.
fn plan_rows(rows: &[String]) -> Vec<&str> {
    let from = rows.iter().position(|row| row.contains(LINK));
    let rows = from.and_then(|from| rows.get(from..)).unwrap_or_default();
    rows.iter().take(3).map(|row| row.trim()).collect()
}

/// Dies with the plan row over a lone child, where no table is drawn for it to head; or missing
/// over a fan-out, the one place the reader cannot see which phase the children belong to.
#[test]
fn the_plan_row_heads_a_table_of_two_children_and_never_a_lone_child() -> TestResult {
    let list = two_phases()?;
    let mut lone = app();
    lone.adopt(&working("scout"), None, None);
    let rows = frame(&mut lone, &list)?;
    assert_eq!(plan_rows(&rows), Vec::<&str>::new(), "{rows:#?}");

    let mut two = app();
    for name in ["scout", "writer"] {
        two.adopt(&working(name), None, None);
    }
    let rows = frame(&mut two, &list)?;
    let [plan, gap, headline] = plan_rows(&rows)[..] else {
        return Err(format!("the plan row, a blank and the headline: {rows:#?}").into());
    };
    assert_eq!(plan, "● record 4/4 ━━ ◐ dimensions 2/5", "{rows:#?}");
    assert_eq!(gap, "", "{rows:#?}");
    assert!(headline.starts_with("2 Agents"), "{rows:#?}");

    let rows = frame(&mut two, &recorded("01a2388e", 4)?)?;
    assert_eq!(plan_rows(&rows), Vec::<&str>::new(), "one phase: {rows:#?}");
    Ok(())
}

/// A kernel cell starting, with the todo its call names.
fn cell(app: &mut App, call: &str, todo: Option<&str>) {
    let mut args = serde_json::json!({"code": "hs = await gather(*[rlm.run(t) for t in tasks])"});
    if let (Some(todo), Some(args)) = (todo, args.as_object_mut()) {
        args.insert("todo".to_owned(), serde_json::json!(todo));
    }
    app.reduce_agent(AgentEvent::ToolExecutionStart {
        tool_call_id: call.to_owned(),
        tool_name: "ipython".to_owned(),
        args,
    });
}

/// The recorded list with its first todo dropped, so a todo's number is not its id's digits.
fn renumbered() -> Result<TodoList, Box<dyn Error>> {
    let mut list = two_phases()?;
    let first = list.phases.first_mut().ok_or("no phase")?;
    first.items.remove(0);
    Ok(list)
}

fn headline(rows: &[String]) -> Result<Vec<&str>, String> {
    let top = rows
        .iter()
        .position(|row| row.trim_start().starts_with('┌'));
    let row = top.and_then(|top| rows.get(top.checked_sub(1)?));
    let row = row.ok_or_else(|| format!("no table: {rows:#?}"))?;
    Ok(row.split_whitespace().collect())
}

/// Dies with a fan-out for one todo headed `2 Agents`: the call that spawned the children
/// named the todo they work for, and the table never said which.
#[test]
fn a_table_whose_children_work_one_todo_is_headed_by_its_number_and_label() -> TestResult {
    let list = renumbered()?;
    let eighth = list.items().nth(7).ok_or("the list has eight todos")?;
    assert_eq!(eighth.id.as_ref().map(|id| id.as_str()), Some("t9"));
    let mut said = vec!["8"];
    said.extend(eighth.label.as_str().split_whitespace());
    for named in ["t9", "t9 done"] {
        let mut app = app();
        cell(&mut app, "cell-1", Some(named));
        for name in ["scout", "writer"] {
            app.adopt(&working(name), None, Some("cell-1"));
        }
        let rows = frame(&mut app, &list)?;
        let headline = headline(&rows)?;
        assert_eq!(
            headline.get(..said.len()),
            Some(said.as_slice()),
            "{named}: {rows:#?}"
        );
        assert!(!headline.contains(&"Agents"), "{named}: {headline:?}");
    }
    Ok(())
}

/// Dies with a table headed by one todo while its children work two, or none: the headline
/// would name a step half the rows under it do not belong to.
#[test]
fn children_of_two_todos_or_of_none_keep_the_count_of_agents() -> TestResult {
    let list = renumbered()?;
    for (first, second) in [(Some("t8"), Some("t9")), (Some("t9"), None), (None, None)] {
        let mut app = app();
        cell(&mut app, "cell-1", first);
        app.adopt(&working("scout"), None, Some("cell-1"));
        cell(&mut app, "cell-2", second);
        app.adopt(&working("writer"), None, Some("cell-2"));
        let rows = frame(&mut app, &list)?;
        let headline = headline(&rows)?;
        assert_eq!(
            headline.get(..2),
            Some(["2", "Agents"].as_slice()),
            "{rows:#?}"
        );
    }
    Ok(())
}
