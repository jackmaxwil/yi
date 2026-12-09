use serde_json::Value;
use yi_types::task::{BoardAction, BoardRow, TaskBoard, TaskId, TaskKind, TaskRecord, TaskState};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const BOARD: &str = include_str!("fixtures/task/board-v1.json");
const RECORD: &str = include_str!("fixtures/task/task-record-v1.json");

/// Dies with a board a newer build wrote failing to read: the kind and the state this build
/// lacks are kept as written, so a row it cannot name never takes the rows it can down with it.
#[test]
fn a_task_board_round_trips_with_unknown_kinds_and_states_kept_verbatim() -> TestResult {
    let board: TaskBoard = serde_json::from_str(BOARD)?;
    assert_eq!(board.format, 1);
    assert_eq!(board.next_id, 4);
    assert_eq!(board.tasks.len(), 3);
    assert_eq!(board.evicted(), 2);
    let unknown = board.tasks.get(2).ok_or("the fixture holds three rows")?;
    assert_eq!(unknown.kind, TaskKind::Other("mcp".to_owned()));
    assert_eq!(unknown.state, TaskState::Other("draining".to_owned()));
    assert_eq!(
        unknown.extra.get("server"),
        Some(&Value::String("filesystem".to_owned()))
    );
    let written = serde_json::to_value(&board)?;
    assert_eq!(written, serde_json::from_str::<Value>(BOARD)?);
    Ok(())
}

/// Dies with a row's fields serializing in another order: the field declaration order is the byte
/// order of the entry, and the fixture is what a session file already holds.
#[test]
fn a_task_record_keeps_the_field_order_the_fixture_holds() -> TestResult {
    let record: TaskRecord = serde_json::from_str(RECORD)?;
    assert_eq!(record.id.as_str(), "task9");
    assert_eq!(record.kind, TaskKind::Ask);
    assert_eq!(record.todo.as_deref(), Some("land the branch"));
    assert!(matches!(record.state, TaskState::Lost(_)));
    assert_eq!(record.reference.address(), None);
    let written = serde_json::to_value(&record)?;
    let written = written.as_object().ok_or("a record is an object")?;
    let fixture = serde_json::from_str::<Value>(RECORD)?;
    let fixture = fixture.as_object().ok_or("the fixture is an object")?;
    let keys = |map: &serde_json::Map<String, Value>| map.keys().cloned().collect::<Vec<_>>();
    assert_eq!(keys(written), keys(fixture));
    Ok(())
}

/// Dies with a row id read as the job number beside it: both are small integers, and a panel that
/// confuses them kills the wrong thing.
#[test]
fn a_row_id_is_not_a_job_number() {
    assert_eq!(TaskId::minted(3).as_str(), "task3");
    assert_eq!(TaskId::parse("task3").and_then(|id| id.number()), Some(3));
    assert_eq!(TaskId::parse("3"), None);
}

/// Dies with the view's words drifting from the outcome: the notification rule and the row are
/// read from the same vocabulary, so a quiet exit 0 cannot become a notification.
#[test]
fn a_quiet_ending_is_the_only_one_that_does_not_need_the_person() {
    assert!(!TaskState::Open.needs_you());
    assert!(TaskState::Settled(yi_types::task::TaskOutcome::Exited(1)).needs_you());
    assert!(TaskState::Lost("the run ended".to_owned()).needs_you());
}

/// Dies with a row a surface cannot act on: the action a row carries is what the panel calls.
#[test]
fn a_row_carries_the_action_its_kind_owns() -> TestResult {
    let row = BoardRow {
        id: TaskId::minted(1),
        mark: '◷',
        kind_word: "shell".to_owned(),
        subject: "cargo build".to_owned(),
        state_word: "running".to_owned(),
        age_ms: 1200,
        needs_you: false,
        address: Some("job://7".to_owned()),
        action: BoardAction::ReadJob(7),
    };
    let written = serde_json::to_value(&row)?;
    assert_eq!(written.get("kindWord"), Some(&Value::from("shell")));
    assert_eq!(
        written.get("action"),
        Some(&serde_json::json!({"readJob": 7}))
    );
    Ok(())
}
