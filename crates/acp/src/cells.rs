//! Cells the console runs on a session's kernel: what the queue admits, what a close
//! takes down.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};
use tokio::task::JoinHandle;
use yi_runtime::AgentSession;
use yi_types::acp_method::AcpKernelExecuteParams;
use yi_types::event::AgentEvent;

pub const MAX_CELL_BYTES: usize = 64 * 1024;
pub const MAX_QUEUED_CELLS: usize = 8;
pub const MAX_TOKEN_BYTES: usize = 128;
const INVALID_PARAMS: i64 = -32602;
const BUSY: i64 = -32000;

pub struct UserCell {
    pub id: String,
    pub cancelled: Arc<AtomicBool>,
    pub task: JoinHandle<()>,
}

/// Invariant: a cell is tracked only while it can still be cancelled, so a full queue is
/// eight cells genuinely still running.
#[derive(Default)]
pub struct UserCells {
    by_session: HashMap<String, Vec<UserCell>>,
    serial: u64,
}

impl UserCells {
    /// Retire finished cells, then mint the next call id or refuse a full queue.
    pub fn admit(&mut self, session: &str) -> Result<String, (i64, String)> {
        let cells = self.by_session.entry(session.to_owned()).or_default();
        cells.retain(|cell| !cell.task.is_finished());
        if cells.len() >= MAX_QUEUED_CELLS {
            return Err((
                BUSY,
                format!("kernel busy: {MAX_QUEUED_CELLS} user cells are queued"),
            ));
        }
        self.serial = self.serial.saturating_add(1);
        Ok(format!("user-{}", self.serial))
    }

    pub fn track(&mut self, session: &str, cell: UserCell) {
        self.by_session
            .entry(session.to_owned())
            .or_default()
            .push(cell);
    }

    /// A cancel stops each cell, its open ask withdrawn, and lets it end as cancelled.
    pub fn cancel(&self, session: &str) {
        for cell in self.by_session.get(session).into_iter().flatten() {
            cell.cancelled.store(true, Ordering::SeqCst);
        }
    }

    /// The flag first, so a cell past its abort point still stops; then the handle, so
    /// none is left detached.
    pub fn close(&mut self, session: &str) {
        for cell in self.by_session.remove(session).unwrap_or_default() {
            cell.cancelled.store(true, Ordering::SeqCst);
            cell.task.abort();
            drop_token(&cell.id);
        }
    }

    pub fn queued(&self, session: &str) -> usize {
        self.by_session.get(session).map_or(0, Vec::len)
    }
}

/// Refused past [`MAX_CELL_BYTES`] or [`MAX_TOKEN_BYTES`] before anything spawns: the payload
/// is peer-controlled.
pub fn cell_code(params: &Value) -> Result<(String, Option<String>), (i64, String)> {
    let asked = crate::method::parse::<AcpKernelExecuteParams>(params);
    if asked.code.len() > MAX_CELL_BYTES {
        return Err((
            INVALID_PARAMS,
            format!("a cell is at most {} KB", MAX_CELL_BYTES / 1024),
        ));
    }
    if asked
        .token
        .as_ref()
        .is_some_and(|token| token.len() > MAX_TOKEN_BYTES)
    {
        return Err((
            INVALID_PARAMS,
            format!("a cell's token is at most {MAX_TOKEN_BYTES} bytes"),
        ));
    }
    Ok((asked.code, asked.token))
}

/// Invariant: a call id is minted once per process, so the token it maps to is that cell's.
static TOKENS: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

fn tokens() -> std::sync::MutexGuard<'static, BTreeMap<String, String>> {
    TOKENS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Held from the cell's start to its end, so an ask about it names the client's token.
pub fn hold_token(call_id: &str, token: String) {
    tokens().insert(call_id.to_owned(), token);
}

pub fn drop_token(call_id: &str) {
    tokens().remove(call_id);
}

pub fn token_of(call_id: &str) -> Option<String> {
    tokens().get(call_id).cloned()
}

impl crate::AcpState {
    /// A cancel stops the run, its check loop, the client's cells and its host waits; with
    /// `_meta.yi.sendQueued` the run's end starts the steers queued behind it.
    pub(crate) fn cancel(&mut self, params: &Value) -> Result<Value, (i64, String)> {
        let asked: yi_types::acp_method::AcpSessionParams = crate::method::parse(params);
        self.unqueue(params, None)?;
        let (handle, id) = self.session(params)?;
        handle.checks.halt(None);
        match asked.meta.yi.send_queued {
            true => handle.session.interrupt_to_send(),
            false => handle.session.abort(),
        }
        self.user_cells.cancel(&id);
        crate::method::lsp::cancel(&handle.session);
        self.host_requests.cancel(&id, &self.sink);
        Ok(json!({}))
    }

    pub(crate) fn spawn_user_cell(
        &mut self,
        session_id: String,
        session: Arc<AgentSession>,
        (code, token): (String, Option<String>),
    ) -> Result<Value, (i64, String)> {
        let events = session.events_sender();
        let call_id = self.user_cells.admit(&session_id)?;
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag: Arc<dyn Fn() -> bool + Send + Sync> = {
            let cancelled = Arc::clone(&cancelled);
            Arc::new(move || cancelled.load(std::sync::atomic::Ordering::SeqCst))
        };
        let start = AgentEvent::ToolExecutionStart {
            tool_call_id: call_id.clone(),
            tool_name: "ipython".to_owned(),
            args: json!({ "code": code }),
        };
        if events.send(start).is_err() {
            return Err((crate::INTERNAL_ERROR, "the session is closed".to_owned()));
        }
        if let Some(token) = token {
            hold_token(&call_id, token);
        }
        let id = call_id.clone();
        let task = tokio::spawn(async move {
            let output = session.client_cell(&id, &code, flag).await;
            drop_token(&id);
            let end = AgentEvent::ToolExecutionEnd {
                tool_call_id: id.clone(),
                tool_name: "ipython".to_owned(),
                result: output.result,
                is_error: output.is_error,
            };
            if events.send(end).is_err() {
                eprintln!("user cell {id}: the session closed before its output");
            }
        });
        self.user_cells.track(
            &session_id,
            UserCell {
                id: call_id.clone(),
                cancelled,
                task,
            },
        );
        Ok(crate::method::kernel_execute(call_id))
    }
}
