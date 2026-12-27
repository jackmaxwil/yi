//! The durable board: a resume reads the newest entry, a row of a run that has ended reads lost,
//! and the cap evicts what settled before it touches what is still running.

use crate::scratch;
use scratch::Scratch;

use std::error::Error;
use std::sync::Arc;

use serde_json::Map;
use yi_runtime::session_store::{CreateOptions, JsonlRepo, SessionRepo, SharedSession};
use yi_runtime::task::{TaskStore, board, latest_record, view};
use yi_types::task::{
    MAX_TASKS, RunId, TaskBoard, TaskBoardRecord, TaskId, TaskKind, TaskOutcome, TaskRef, TaskState,
};

type TestResult = Result<(), Box<dyn Error>>;

fn session(name: &str) -> Result<(Scratch, SharedSession), Box<dyn Error>> {
    let root = Scratch::new(&format!("yi-task-{name}"))?;
    let mut repo = JsonlRepo::new(root.join("sessions"), root.display().to_string());
    let store = repo.create(CreateOptions {
        id: Some(name.to_owned()),
        parent_session_id: None,
        metadata: None,
    })?;
    Ok((root, store))
}

fn store_for(session: &SharedSession) -> Arc<TaskStore> {
    let session = session.clone();
    TaskStore::new(Arc::new(move || Some(session.clone())))
}

fn shell(job: u64) -> TaskRef {
    TaskRef::Shell { job }
}

/// Dies with a resume reading an older board: the whole board rides every entry, so the newest
/// one is the state, and a second store over the same file reads what the first wrote.
#[test]
fn the_newest_task_entry_is_the_board_a_resume_reads() -> TestResult {
    let (_root, session) = session("newest")?;
    let store = store_for(&session);
    let id = store.register(TaskKind::Shell, "cargo build", shell(7))?;
    let record = latest_record(&session).ok_or("a record")?;
    assert_eq!(record.op, "register");
    assert_eq!(record.id.as_ref(), Some(&id));
    assert_eq!(record.board.next_id, 1);
    assert_eq!(record.board.tasks.len(), 1);
    let resumed = store_for(&session);
    assert_eq!(resumed.list().tasks.len(), 1);
    let row = resumed.get(&id).ok_or("the row")?;
    assert_eq!(row.subject, "cargo build");
    assert_eq!(row.state, TaskState::Open);
    Ok(())
}

/// Dies with a dead job shown as running: a restart leaves the row open and the process that
/// opened it gone, and only the run stamp tells the two apart.
#[test]
fn a_row_open_under_another_run_reads_lost_and_names_the_reason() -> TestResult {
    let (_root, session) = session("lost")?;
    let mut board = TaskBoard::default();
    let id = board::register(
        &mut board,
        &RunId::new("the-run-that-ended"),
        TaskKind::Shell,
        "sleep 600",
        shell(7),
        None,
        1,
    );
    let written = TaskBoardRecord {
        op: "register".to_owned(),
        actor: "main".to_owned(),
        at: 1,
        touched: 1,
        id: Some(id.clone()),
        board,
        extra: Map::new(),
    };
    yi_session::lock_session(&session).append_custom_record(&written)?;
    let store = store_for(&session);
    let row = store.get(&id).ok_or("the row")?;
    match &row.state {
        TaskState::Lost(why) => assert!(why.contains("the-run-that-ended"), "{why}"),
        other => return Err(format!("a foreign run's row read {other:?}").into()),
    }
    let newest = latest_record(&session).ok_or("a record")?;
    assert_eq!(newest.op, "lost", "the loss is written, not only held");
    let resumed = store_for(&session);
    assert!(matches!(
        resumed.get(&id).ok_or("the row")?.state,
        TaskState::Lost(_)
    ));
    Ok(())
}

/// Dies with a live row evicted to make room for a settled one: the cap is a ceiling on what has
/// ended, and a board of running work stands at whatever size it is.
#[test]
fn a_board_past_its_cap_evicts_settled_rows_oldest_first_and_names_the_cap() -> TestResult {
    let (_root, session) = session("cap")?;
    let store = store_for(&session);
    let ids: Vec<TaskId> = (0..MAX_TASKS)
        .map(|job| {
            store.register(
                TaskKind::Shell,
                "sleep",
                shell(u64::try_from(job).unwrap_or_default()),
            )
        })
        .collect::<Result<_, _>>()?;
    let first = ids.first().ok_or("an id")?.clone();
    assert!(store.settle(&first, TaskOutcome::Exited(0)));
    let last = store.register(TaskKind::Shell, "sleep", shell(999))?;
    let board = store.list();
    assert_eq!(board.tasks.len(), MAX_TASKS);
    assert_eq!(board.evicted(), 1);
    assert!(board.get(&first).is_none(), "the settled row made room");
    assert!(board.get(&last).is_some());
    assert_eq!(board.open().count(), MAX_TASKS);
    let view = view::view(&board, view::VIEW_ROWS, 0);
    assert_eq!(view.total, MAX_TASKS.saturating_add(1));
    let row = view::cut_row(&board, &view, view::VIEW_ROWS).ok_or("a cut row")?;
    assert_eq!(
        row,
        format!(
            "[… {} of {} tasks (VIEW_ROWS {}); the rest: task op=view all=true] [1 settled rows were dropped by MAX_TASKS {MAX_TASKS}; their entries are earlier in this session's file]",
            view::VIEW_ROWS,
            MAX_TASKS.saturating_add(1),
            view::VIEW_ROWS
        )
    );
    Ok(())
}

/// Dies with an outcome lost across a reload: the row's ending is the one thing a resume reads,
/// and a board that keeps only the state word would show a failed child as merely finished.
#[test]
fn a_settled_row_keeps_its_outcome_across_a_reload() -> TestResult {
    let (_root, session) = session("reload")?;
    let store = store_for(&session);
    let id = store.register(TaskKind::Child, "sweeper", shell(3))?;
    assert!(store.settle(&id, TaskOutcome::Exited(3)));
    let resumed = store_for(&session);
    let row = resumed.get(&id).ok_or("the row")?;
    assert_eq!(row.state, TaskState::Settled(TaskOutcome::Exited(3)));
    assert_eq!(row.state.word(), "exit 3");
    assert!(row.state.needs_you());
    Ok(())
}
