//! The one view both surfaces draw, built from the durable board: the words, the mark and the
//! action, so a row cannot read one way in the terminal and another in the console.

use yi_types::task::{
    BoardAction, BoardRow, BoardView, TaskBoard, TaskOutcome, TaskRecord, TaskRef, TaskState,
};

/// Rows a view shows before it cuts, with the row that names the cut.
pub const VIEW_ROWS: usize = 12;

pub fn view(board: &TaskBoard, limit: usize, now: u64) -> BoardView {
    let rows: Vec<BoardRow> = ordered(board).iter().map(|row| row_of(row, now)).collect();
    let total = rows
        .len()
        .saturating_add(usize::try_from(board.evicted()).unwrap_or(usize::MAX));
    BoardView {
        kept: rows.len().min(limit),
        total,
        rows: rows.into_iter().take(limit).collect(),
    }
}

/// The loud row a cut owes the model: kept of total, the cap that cut it, and the call that gets
/// the rest.
pub fn cut_row(board: &TaskBoard, view: &BoardView, limit: usize) -> Option<String> {
    let dropped = board.evicted();
    let mut row = if view.kept < view.total {
        yi_tools::cut_row(
            view.kept,
            view.total,
            "tasks",
            "VIEW_ROWS",
            limit,
            "task op=view all=true",
        )
    } else {
        return None;
    };
    if dropped > 0 {
        row.push_str(&format!(
            " [{dropped} settled rows were dropped by MAX_TASKS {}; their entries are earlier in this session's file]",
            yi_types::task::MAX_TASKS
        ));
    }
    Some(row)
}

/// Open work first, in the order it was opened, then what has ended, newest first: a panel that
/// reshuffles itself as rows settle is one nobody can read.
pub fn ordered(board: &TaskBoard) -> Vec<&TaskRecord> {
    let (open, settled): (Vec<&TaskRecord>, Vec<&TaskRecord>) =
        board.tasks.iter().partition(|row| row.state.is_open());
    let mut settled = settled;
    settled.sort_by_key(|row| std::cmp::Reverse(row.at));
    open.into_iter().chain(settled).collect()
}

fn row_of(row: &TaskRecord, now: u64) -> BoardRow {
    let needs_you = row.state.needs_you();
    BoardRow {
        id: row.id.clone(),
        mark: if needs_you { '!' } else { mark(&row.state) },
        kind_word: row.kind.word().to_owned(),
        subject: row.subject.clone(),
        state_word: row.state.word(),
        age_ms: now.saturating_sub(row.opened_at),
        needs_you,
        address: row.reference.address(),
        action: action(&row.reference),
    }
}

fn mark(state: &TaskState) -> char {
    match state {
        TaskState::Open => '◷',
        TaskState::Settled(TaskOutcome::Exited(0)) => '●',
        TaskState::Settled(_) | TaskState::Lost(_) => '✕',
        TaskState::Dropped(_) => '·',
        TaskState::Other(_) => '?',
    }
}

fn action(reference: &TaskRef) -> BoardAction {
    match reference {
        TaskRef::Shell { job } => BoardAction::ReadJob(*job),
        TaskRef::Child { name, .. } => BoardAction::OpenChild(name.clone()),
        TaskRef::Ask { index, .. } => BoardAction::TakeAsk(*index),
        TaskRef::Other(_) => BoardAction::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yi_types::task::{RunId, TaskKind};

    fn board() -> TaskBoard {
        let run = RunId::new("view");
        let mut board = TaskBoard::default();
        crate::task::board::register(
            &mut board,
            &run,
            TaskKind::Shell,
            "cargo build",
            TaskRef::Shell { job: 7 },
            None,
            1_000,
        );
        let id = crate::task::board::register(
            &mut board,
            &run,
            TaskKind::Child,
            "sweeper",
            TaskRef::Child {
                id: "c1".to_owned(),
                name: "sweeper".to_owned(),
            },
            None,
            1_000,
        );
        crate::task::board::settle(
            &mut board,
            &id,
            TaskOutcome::Failed("red".to_owned()),
            2_000,
        );
        board
    }

    /// Dies with a settled row drawn above a running one: the panel is read for what is still
    /// running, and a row that ended pushes the live work off the screen.
    #[test]
    fn open_work_is_drawn_first_and_a_row_that_needs_the_person_carries_its_own_mark() {
        let view = view(&board(), VIEW_ROWS, 3_000);
        let first = view.rows.first().expect("a row");
        assert_eq!(first.kind_word, "shell");
        assert_eq!(first.mark, '◷');
        assert!(!first.needs_you);
        let second = view.rows.get(1).expect("a row");
        assert_eq!(second.mark, '!', "a failed child needs the person");
        assert!(second.needs_you);
        assert_eq!(second.state_word, "failed: red");
        assert_eq!(second.action, BoardAction::OpenChild("sweeper".to_owned()));
        assert_eq!(second.age_ms, 2_000);
    }

    /// Dies with a cut that says nothing: a board of sixty rows would show twelve with no word on
    /// where the other forty-eight went.
    #[test]
    fn a_view_past_its_cap_names_kept_of_total_and_the_call_that_gets_the_rest() {
        let mut board = board();
        let run = RunId::new("view");
        for job in 0..VIEW_ROWS.saturating_add(3) {
            crate::task::board::register(
                &mut board,
                &run,
                TaskKind::Shell,
                "sleep",
                TaskRef::Shell {
                    job: u64::try_from(job).unwrap_or_default(),
                },
                None,
                1_000,
            );
        }
        let shown = view(&board, VIEW_ROWS, 3_000);
        assert_eq!(shown.kept, VIEW_ROWS);
        assert_eq!(shown.total, VIEW_ROWS.saturating_add(5));
        let row = cut_row(&board, &shown, VIEW_ROWS).expect("a cut row");
        assert_eq!(
            row,
            format!(
                "[… {} of {} tasks (VIEW_ROWS {VIEW_ROWS}); the rest: task op=view all=true]",
                VIEW_ROWS,
                VIEW_ROWS.saturating_add(5)
            )
        );
        let whole = view(&board, usize::MAX, 3_000);
        assert!(cut_row(&board, &whole, usize::MAX).is_none());
        assert_eq!(whole.rows.len(), whole.total);
    }
}
