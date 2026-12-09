//! The store's own contract: one entry per op, the newest holding the whole board, and a reload
//! reading what the last write left.

use crate::scratch;
use scratch::Scratch;

use std::error::Error;
use std::sync::Arc;

use yi_runtime::session_store::{CreateOptions, JsonlRepo, SessionRepo, SharedSession};
use yi_runtime::task::{TaskStore, latest_record};
use yi_types::task::{TaskBoardRecord, TaskKind, TaskOutcome, TaskRef, TaskState};

type TestResult = Result<(), Box<dyn Error>>;

fn session(name: &str) -> Result<(Scratch, SharedSession), Box<dyn Error>> {
    let root = Scratch::new(&format!("yi-task-store-{name}"))?;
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

fn entries(session: &SharedSession) -> Vec<TaskBoardRecord> {
    yi_session::lock_session(session).custom_records(yi_session::EntryOrder::OldestFirst, None)
}

/// Dies with an op that wrote no entry, or one that wrote the board it did not have: the board
/// is durable only if every move lands in the session file, and the newest entry is what a
/// resume reads.
#[test]
fn a_register_settle_drop_sequence_leaves_the_newest_entry_holding_the_board() -> TestResult {
    let (_root, session) = session("sequence")?;
    let store = store_for(&session);
    let built = store.register(TaskKind::Shell, "cargo build", TaskRef::Shell { job: 7 })?;
    let asked = store.register(
        TaskKind::Ask,
        "which base branch",
        TaskRef::Ask {
            index: 1,
            tool: "offer".to_owned(),
        },
    )?;
    assert!(store.settle(&built, TaskOutcome::Exited(0)));
    assert!(store.drop_row(&asked, "answered in the next message"));
    assert!(
        !store.settle(&built, TaskOutcome::Killed),
        "one settle a row"
    );

    let written = entries(&session);
    assert_eq!(written.len(), 4, "register, register, settle, drop");
    assert_eq!(store.touched(), 4);
    let newest = latest_record(&session).ok_or("a record")?;
    assert_eq!(newest.op, "drop");
    assert_eq!(newest.touched, 4);
    assert_eq!(newest.board.tasks.len(), 2);
    assert_eq!(
        newest.board.get(&built).ok_or("the row")?.state,
        TaskState::Settled(TaskOutcome::Exited(0))
    );
    assert_eq!(
        newest.board.get(&asked).ok_or("the row")?.state,
        TaskState::Dropped("answered in the next message".to_owned())
    );

    let resumed = store_for(&session);
    assert_eq!(resumed.list(), newest.board);
    assert_eq!(resumed.touched(), 4);
    Ok(())
}

/// Dies with a session that ends leaving its running shells reading as running: nothing will ever
/// report their completion, so the session's end is the only settle they get.
#[test]
fn the_end_of_a_session_settles_the_shells_it_was_holding() -> TestResult {
    let (_root, session) = session("retire")?;
    let store = store_for(&session);
    let running = store.register(TaskKind::Shell, "sleep 600", TaskRef::Shell { job: 7 })?;
    let other = store.register(
        TaskKind::Child,
        "sweeper",
        TaskRef::Child {
            id: "c1".to_owned(),
            name: "sweeper".to_owned(),
        },
    )?;
    assert_eq!(store.settle_open(&TaskKind::Shell, TaskOutcome::Killed), 1);
    let board = store.list();
    assert_eq!(
        board.get(&running).ok_or("the row")?.state,
        TaskState::Settled(TaskOutcome::Killed)
    );
    assert!(board.get(&other).ok_or("the row")?.state.is_open());
    assert_eq!(store.open_shell(7), None, "the row no longer waits");
    Ok(())
}

#[test]
fn failed_appends_leave_the_board_at_its_last_written_state() -> TestResult {
    let (root, session) = session("append-failure")?;
    let store = store_for(&session);
    let id = store.register(TaskKind::Shell, "sleep", TaskRef::Shell { job: 7 })?;
    let before = store.list();
    let touched = store.touched();
    let path = yi_session::lock_session(&session)
        .file_path()
        .cloned()
        .ok_or("session path")?;
    let held = root.join("held-session");
    std::fs::rename(&path, &held)?;

    assert!(
        store
            .register(TaskKind::Shell, "other", TaskRef::Shell { job: 8 })
            .is_err()
    );
    assert_eq!(store.list(), before, "failed register changed the board");
    assert_eq!(store.touched(), touched);
    assert!(
        !store.settle(&id, TaskOutcome::Exited(0)),
        "failed settle reported success"
    );
    assert_eq!(store.list(), before, "failed settle changed the board");
    assert!(!store.drop_row(&id, "gone"), "failed drop reported success");
    assert_eq!(store.list(), before, "failed drop changed the board");
    assert_eq!(store.touched(), touched);

    std::fs::rename(&held, &path)?;
    assert_eq!(store_for(&session).list(), before);
    assert!(store.settle(&id, TaskOutcome::Exited(0)));
    assert_eq!(store_for(&session).list(), store.list());
    Ok(())
}

#[test]
fn a_failed_lost_row_append_keeps_the_recorded_board() -> TestResult {
    let (root, session) = session("lost-append-failure")?;
    let mut board = yi_types::task::TaskBoard::default();
    let id = yi_runtime::task::board::register(
        &mut board,
        &yi_types::task::RunId::new("old-run"),
        TaskKind::Shell,
        "sleep",
        TaskRef::Shell { job: 7 },
        None,
        1,
    );
    let record = TaskBoardRecord {
        op: "register".to_owned(),
        actor: "main".to_owned(),
        at: 1,
        touched: 1,
        id: Some(id),
        board: board.clone(),
        extra: serde_json::Map::new(),
    };
    yi_session::lock_session(&session).append_custom_record(&record)?;
    let path = yi_session::lock_session(&session)
        .file_path()
        .cloned()
        .ok_or("session path")?;
    let held = root.join("held-session");
    std::fs::rename(&path, &held)?;
    let store = store_for(&session);
    assert_eq!(store.list(), board, "failed lost append changed the board");
    assert_eq!(store.touched(), 1);
    std::fs::rename(&held, &path)?;
    store.rehydrate();
    assert!(matches!(
        store.list().tasks.first().map(|row| &row.state),
        Some(TaskState::Lost(_))
    ));
    Ok(())
}
