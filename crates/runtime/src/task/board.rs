//! The board's ops, as functions over the durable shape: the store holds the lock, these decide
//! what a register, a settle and a resume do to it.

use serde_json::Map;
use yi_types::task::{
    MAX_TASKS, RunId, TaskBoard, TaskId, TaskKind, TaskOutcome, TaskRecord, TaskRef, TaskState,
};

/// A row registered now: the id is the next number, never reused, and a settled row past the cap
/// is evicted to make room.
pub fn register(
    board: &mut TaskBoard,
    run: &RunId,
    kind: TaskKind,
    subject: &str,
    reference: TaskRef,
    todo: Option<String>,
    at: u64,
) -> TaskId {
    let number = board.next_id.saturating_add(1);
    board.next_id = number;
    let id = TaskId::minted(number);
    board.tasks.push(TaskRecord {
        id: id.clone(),
        kind,
        subject: subject.to_owned(),
        state: TaskState::Open,
        run: run.clone(),
        opened_at: at,
        at,
        reference,
        todo,
        extra: Map::new(),
    });
    evict(board);
    id
}

/// Whether the row settled here: a row that already settled is left as it stands, so a second
/// killer cannot rewrite an outcome the first one recorded.
pub fn settle(board: &mut TaskBoard, id: &TaskId, outcome: TaskOutcome, at: u64) -> bool {
    let Some(row) = board.tasks.iter_mut().find(|row| row.id == *id) else {
        return false;
    };
    if !row.state.is_open() {
        return false;
    }
    row.state = TaskState::Settled(outcome);
    row.at = at;
    true
}

pub fn drop_row(board: &mut TaskBoard, id: &TaskId, reason: &str, at: u64) -> bool {
    let Some(row) = board.tasks.iter_mut().find(|row| row.id == *id) else {
        return false;
    };
    if !row.state.is_open() {
        return false;
    }
    row.state = TaskState::Dropped(reason.to_owned());
    row.at = at;
    true
}

/// Invariant: a row open under another run was left by a process that has ended. Job numbers
/// restart in a new process and a child's roster is empty after one, so nothing else tells.
pub fn opened(mut board: TaskBoard, run: &RunId, at: u64) -> (TaskBoard, bool) {
    let mut changed = false;
    for row in &mut board.tasks {
        if row.state.is_open() && row.run != *run {
            row.state = TaskState::Lost(format!(
                "the process that opened it ended (run {})",
                row.run.as_str()
            ));
            row.at = at;
            changed = true;
        }
    }
    (board, changed)
}

/// Rows past [`MAX_TASKS`], settled ones oldest first; an open row is never evicted, and the
/// count of what went rides the board so a view can say the cap dropped it.
pub fn evict(board: &mut TaskBoard) -> usize {
    let mut evicted: usize = 0;
    while board.tasks.len() > MAX_TASKS {
        let Some(at) = board.tasks.iter().position(|row| !row.state.is_open()) else {
            break;
        };
        board.tasks.remove(at);
        evicted = evicted.saturating_add(1);
    }
    if evicted > 0 {
        let total = board
            .evicted()
            .saturating_add(u64::try_from(evicted).unwrap_or(u64::MAX));
        board.set_evicted(total);
    }
    evicted
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(job: u64) -> TaskRef {
        TaskRef::Shell { job }
    }

    fn shell_row(board: &mut TaskBoard, run: &RunId, job: u64) -> TaskId {
        register(board, run, TaskKind::Shell, "sleep", shell(job), None, 1)
    }

    /// Dies with a settled row evicted while a live one stays: the cap is a ceiling on what has
    /// ended, never a reason to forget work still running.
    #[test]
    fn the_cap_evicts_settled_rows_oldest_first_and_never_an_open_one() {
        let run = RunId::new("cap");
        let mut board = TaskBoard::default();
        let ids: Vec<TaskId> = (0..MAX_TASKS)
            .map(|job| shell_row(&mut board, &run, u64::try_from(job).unwrap_or_default()))
            .collect();
        assert_eq!(board.tasks.len(), MAX_TASKS);
        assert_eq!(evict(&mut board), 0, "open rows are not evictable");
        assert!(settle(
            &mut board,
            ids.first().expect("an id"),
            TaskOutcome::Exited(0),
            2
        ));
        assert!(settle(
            &mut board,
            ids.get(1).expect("an id"),
            TaskOutcome::Killed,
            2
        ));
        shell_row(&mut board, &run, 99);
        assert_eq!(board.tasks.len(), MAX_TASKS);
        assert_eq!(board.evicted(), 1);
        assert!(board.get(ids.first().expect("an id")).is_none());
        assert!(board.get(ids.get(1).expect("an id")).is_some());
        assert_eq!(board.open().count(), MAX_TASKS.saturating_sub(1));
    }

    /// Dies with a row of a run that ended still reading as running: a resume would show a dead
    /// job as live, and the panel's stop would call a killer for a process that is gone.
    #[test]
    fn a_row_open_under_another_run_reads_lost_and_names_the_reason()
    -> Result<(), Box<dyn std::error::Error>> {
        let run = RunId::new("first-run");
        let mut board = TaskBoard::default();
        let id = shell_row(&mut board, &run, 7);
        let (same, changed) = opened(board.clone(), &run, 2);
        assert!(!changed, "a row of this run is not lost");
        assert_eq!(same.tasks.len(), 1);
        let (resumed, changed) = opened(board, &RunId::new("second-run"), 2);
        assert!(changed);
        let row = resumed.get(&id).ok_or("the row").expect("row");
        let TaskState::Lost(why) = &row.state else {
            return Err(format!("a foreign run's row read {:?}", row.state).into());
        };
        assert!(why.contains("first-run"), "{why}");
        assert_eq!(row.at, 2, "the loss is stamped when it was read");
        Ok(())
    }

    /// Dies with a second settle rewriting the first: a row's outcome is the one thing a resume
    /// reads, and two killers racing must leave one of them.
    #[test]
    fn a_row_settles_once() {
        let run = RunId::new("once");
        let mut board = TaskBoard::default();
        let id = shell_row(&mut board, &run, 1);
        assert!(settle(&mut board, &id, TaskOutcome::Exited(0), 2));
        assert!(!settle(&mut board, &id, TaskOutcome::Killed, 3));
        assert!(!drop_row(&mut board, &id, "gone", 4));
        let row = board.get(&id).ok_or("the row").expect("row");
        assert_eq!(row.state, TaskState::Settled(TaskOutcome::Exited(0)));
        assert_eq!(row.at, 2);
    }
}
