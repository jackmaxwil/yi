//! The session's durable task board: one journal of the work it left running outside its turn —
//! a background shell, an admitted child, a question awaiting the person.

pub mod board;
pub mod register;
pub mod view;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use serde_json::Map;
use yi_types::task::{RunId, TaskBoard, TaskBoardRecord, TaskId, TaskKind, TaskOutcome, TaskRef};

use crate::goal::StoreHandle;

#[derive(Debug, Clone, Default)]
struct State {
    board: TaskBoard,
    touched: u64,
}

/// One per session, over its own transcript: the board rides a `custom{task}` entry the way the
/// todo list rides `custom{todo}`, so the newest entry is the state a resume reads.
pub struct TaskStore {
    state: Mutex<State>,
    store: StoreHandle,
    run: RunId,
}

impl TaskStore {
    pub fn new(store: StoreHandle) -> Arc<Self> {
        let this = Arc::new(Self {
            state: Mutex::new(State::default()),
            store,
            run: minted_run(),
        });
        this.rehydrate();
        this
    }

    /// The one store for a session file in this process: the model's tool and both surfaces read
    /// the same board, and a second writer would be a second state.
    pub fn interned(session: &yi_session::SharedSession) -> Arc<Self> {
        let path = yi_session::lock_session(session).file_path().cloned();
        let Some(path) = path else {
            let session = session.clone();
            return Self::new(Arc::new(move || Some(session.clone())));
        };
        let mut map = interned_map()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(store) = map.get(&path).and_then(Weak::upgrade) {
            return store;
        }
        map.retain(|_, store| store.strong_count() > 0);
        let held = session.clone();
        let store = Self::new(Arc::new(move || Some(held.clone())));
        map.insert(path, Arc::downgrade(&store));
        store
    }

    /// A session that ended gives up its name here, so its resume reads the board anew and numbers
    /// on from it. Incident: it was handed the old store, whose every write was refused.
    pub(crate) fn release(self: &Arc<Self>) {
        let ended = Arc::downgrade(self);
        let mut map = (interned_map().lock()).unwrap_or_else(PoisonError::into_inner);
        map.retain(|_, held| held.strong_count() > 0 && !held.ptr_eq(&ended));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn list(&self) -> TaskBoard {
        self.lock().board.clone()
    }

    pub fn touched(&self) -> u64 {
        self.lock().touched
    }

    pub fn get(&self, id: &TaskId) -> Option<yi_types::task::TaskRecord> {
        self.lock().board.get(id).cloned()
    }

    /// Invariant: the board is the attached file's latest record, and every row a process that
    /// has ended left open reads lost; a live row of this run is never lost.
    pub fn rehydrate(&self) {
        let mut state = self.lock();
        let record = (self.store)().and_then(|session| latest_record(&session));
        let (board, touched) = record.map_or_else(
            || (TaskBoard::default(), 0),
            |record| (record.board, record.touched),
        );
        let (opened, changed) = board::opened(board.clone(), &self.run, yi_session::now_ms());
        *state = State { board, touched };
        if changed {
            let next = State {
                board: opened,
                touched,
            };
            if let Err(error) = self.publish(&mut state, next, "lost", None) {
                eprintln!("task board lost: {error}");
            }
        }
    }

    pub fn register(
        &self,
        kind: TaskKind,
        subject: &str,
        reference: TaskRef,
    ) -> Result<TaskId, yi_session::SessionError> {
        let mut state = self.lock();
        let mut next = state.clone();
        let id = board::register(
            &mut next.board,
            &self.run,
            kind,
            subject,
            reference,
            None,
            yi_session::now_ms(),
        );
        next.touched = next.touched.saturating_add(1);
        self.publish(&mut state, next, "register", Some(id.clone()))?;
        Ok(id)
    }

    pub fn settle(&self, id: &TaskId, outcome: TaskOutcome) -> bool {
        let mut state = self.lock();
        let mut next = state.clone();
        if !board::settle(&mut next.board, id, outcome, yi_session::now_ms()) {
            return false;
        }
        next.touched = next.touched.saturating_add(1);
        match self.publish(&mut state, next, "settle", Some(id.clone())) {
            Ok(()) => true,
            Err(error) => {
                eprintln!("task board settle: {error}");
                false
            }
        }
    }

    pub fn drop_row(&self, id: &TaskId, reason: &str) -> bool {
        let mut state = self.lock();
        let mut next = state.clone();
        if !board::drop_row(&mut next.board, id, reason, yi_session::now_ms()) {
            return false;
        }
        next.touched = next.touched.saturating_add(1);
        match self.publish(&mut state, next, "drop", Some(id.clone())) {
            Ok(()) => true,
            Err(error) => {
                eprintln!("task board drop: {error}");
                false
            }
        }
    }

    /// A finished job settles the row its call registered, with the ending the report carries: the
    /// wake and the board read one report, so they cannot disagree about how a shell ended.
    pub fn settle_job(&self, report: &yi_tools::JobReport) -> bool {
        let outcome = match report.state {
            yi_tools::jobs::JobState::Settled(yi_tools::jobs::Outcome::Exited { code }) => {
                TaskOutcome::Exited(code.unwrap_or(-1))
            }
            yi_tools::jobs::JobState::Settled(yi_tools::jobs::Outcome::Killed) => {
                TaskOutcome::Killed
            }
            yi_tools::jobs::JobState::Running => return false,
        };
        self.open_shell(report.id.0)
            .is_some_and(|id| self.settle(&id, outcome))
    }

    /// Every open row of `kind`, settled as `outcome`: what a session's end does to the shells it
    /// was holding, which no completion wake will ever report.
    pub fn settle_open(&self, kind: &TaskKind, outcome: TaskOutcome) -> usize {
        let ids: Vec<TaskId> = {
            let state = self.lock();
            state
                .board
                .open()
                .filter(|row| row.kind == *kind)
                .map(|row| row.id.clone())
                .collect()
        };
        ids.iter()
            .filter(|id| self.settle(id, outcome.clone()))
            .count()
    }

    /// The open row citing this job, so the completion that already names the job settles the row
    /// its call registered.
    pub fn open_shell(&self, job: u64) -> Option<TaskId> {
        self.lock()
            .board
            .open()
            .find(|row| matches!(row.reference, TaskRef::Shell { job: cited } if cited == job))
            .map(|row| row.id.clone())
    }

    fn publish(
        &self,
        state: &mut State,
        next: State,
        op: &str,
        id: Option<TaskId>,
    ) -> Result<(), yi_session::SessionError> {
        if let Some(session) = (self.store)() {
            let record = TaskBoardRecord {
                op: op.to_owned(),
                actor: "main".to_owned(),
                at: yi_session::now_ms(),
                touched: next.touched,
                id,
                board: next.board.clone(),
                extra: Map::new(),
            };
            yi_session::lock_session(&session).append_custom_record(&record)?;
        }
        *state = next;
        Ok(())
    }
}

pub fn latest_record(session: &yi_session::SharedSession) -> Option<TaskBoardRecord> {
    yi_session::lock_session(session)
        .custom_records(yi_session::EntryOrder::NewestFirst, Some(1))
        .pop()
}

fn interned_map() -> &'static Mutex<HashMap<PathBuf, Weak<TaskStore>>> {
    static MAP: OnceLock<Mutex<HashMap<PathBuf, Weak<TaskStore>>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// One id per process, stamped on every row it opens: job numbers restart in a new process, so
/// nothing else tells a resumed session's live work from the work of the process that ended.
fn minted_run() -> RunId {
    static RUN: OnceLock<RunId> = OnceLock::new();
    RUN.get_or_init(|| RunId::new(format!("{}-{}", std::process::id(), yi_session::now_ms())))
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with a closed session's board, and through it the session's whole transcript, kept in
    /// this map for the life of the process.
    #[test]
    fn fifty_sessions_closed_leave_no_board_behind() -> Result<(), Box<dyn std::error::Error>> {
        use yi_session::SessionRepo as _;
        let root = crate::scratch::Scratch::new("yi-boards")?;
        let mut repo = yi_session::JsonlRepo::new(root.join("sessions"), "/wörk".to_owned());
        for _ in 0..50 {
            let session = crate::AgentSession::new(
                crate::SessionConfig {
                    system_prompt: String::new(),
                    model: yi_ai::faux::faux_model(),
                    thinking_level: None,
                    tool_execution: yi_loop::ExecutionMode::Sequential,
                },
                Arc::new(crate::ProviderStream::new(None)),
            );
            session.attach_store(repo.create(yi_session::CreateOptions::default())?)?;
            assert!(session.tasks().list().tasks.is_empty());
            session.retire();
        }
        let left = interned_map().lock().map_err(|_| "poisoned")?.len();
        assert_eq!(left, 0);
        Ok(())
    }
}
