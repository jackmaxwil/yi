//! `_yi/lsp`: one question to a file's language server, answered from a blocking task so a slow
//! server never holds the worker, and the notice that a server has something new to say.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use yi_lsp::model::Spot;
use yi_runtime::lsp_service::{LspService, Moved, Operation, Query, Refusal, typed};
use yi_runtime::lsp_tool::LspTool;
use yi_types::acp_method::{AcpLspChanged, AcpLspParams, AcpLspResult};

use crate::update::{lsp_changed, update_notification};
use crate::{AcpState, INTERNAL_ERROR, INVALID_PARAMS, LineSink};

/// How long a screen waits before it is told the server is still starting; it asks again when
/// the notice comes.
const PATIENCE: Duration = Duration::from_secs(3);
/// A rename or a fix is asked for by hand, and is worth the wait.
const PATIENCE_BY_HAND: Duration = Duration::from_secs(20);

struct Asked {
    session: String,
    ticket: Option<String>,
    cancelled: Arc<AtomicBool>,
}

static ASKED: Mutex<Vec<Asked>> = Mutex::new(Vec::new());
/// The folder of every session that asked, for the notices.
static FOLDERS: Mutex<BTreeMap<String, PathBuf>> = Mutex::new(BTreeMap::new());

fn locked<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn handles(method: &str) -> bool {
    matches!(
        method,
        yi_types::acp_method::LSP_METHOD | yi_types::acp_method::LSP_CANCEL_METHOD
    )
}

pub fn capabilities() -> [(String, Value); 2] {
    let mut meta = yi_types::acp::AcpMeta::default();
    let names = Operation::ALL.iter().map(|one| one.as_str());
    meta.yi.lsp = Some(yi_types::acp::AcpLspCapabilities {
        version: 2,
        operations: names
            .chain(["continue", "trust", "restart"])
            .map(str::to_owned)
            .collect(),
        cancellation: true,
    });
    [
        ("authMethods".to_owned(), json!([])),
        ("_meta".to_owned(), json!(meta)),
    ]
}

fn tell(sink: &LineSink, moved: &Moved) {
    for (session, _) in locked(&FOLDERS)
        .iter()
        .filter(|(_, root)| **root == moved.root)
    {
        let notice = AcpLspChanged {
            path: moved.path.clone(),
            ..AcpLspChanged::default()
        };
        sink(&update_notification(session, lsp_changed(notice)));
    }
}

impl AcpState {
    pub(crate) fn lsp(
        &mut self,
        request: Value,
        method: &str,
        params: &Value,
    ) -> Option<Result<Value, (i64, String)>> {
        if let Ok(id) = Self::session_id(params) {
            self.ensure_loaded(&id);
        }
        let handle = match self.session(params) {
            Ok((handle, _)) => handle,
            Err(error) => return Some(Err(error)),
        };
        let asked: AcpLspParams = match serde_json::from_value(params.clone()) {
            Ok(asked) => asked,
            Err(error) => return Some(Err((INVALID_PARAMS, format!("{method}: {error}")))),
        };
        let tool = handle.session.lsp_tool();
        if method == yi_types::acp_method::LSP_CANCEL_METHOD {
            cancel(&asked, tool.as_deref());
            return Some(Ok(crate::method::empty()));
        }
        let Some(tool) = tool else {
            let off = Refusal::Other("Language help is off (lsp.apps).".to_owned());
            return Some(Ok(crate::method::lsp(refused(&asked, &off))));
        };
        let root = crate::review::root(&handle.session, &self.cwd);
        let deny = handle.session.wall().deny_read;
        let cancelled: Arc<AtomicBool> = Arc::default();
        // Kept before the question is sent on, so a cancel right behind it always finds it.
        locked(&ASKED).push(Asked {
            session: asked.session_id.clone(),
            ticket: asked.ticket.clone(),
            cancelled: Arc::clone(&cancelled),
        });
        let sink = Arc::clone(&self.sink);
        let heard = Arc::clone(&self.sink);
        tool.service().listen(move |moved| tell(&heard, moved));
        tokio::spawn(async move {
            let flag = Arc::clone(&cancelled);
            let done = tokio::task::spawn_blocking(move || {
                let real = root.canonicalize().unwrap_or_else(|_| root.clone());
                locked(&FOLDERS).insert(asked.session_id.clone(), real);
                answer(&tool, &asked, &root, deny, flag)
            })
            .await;
            locked(&ASKED).retain(|one| !Arc::ptr_eq(&one.cancelled, &cancelled));
            let done = done.unwrap_or_else(|error| {
                Err((INTERNAL_ERROR, format!("the language task failed: {error}")))
            });
            crate::respond(&sink, request, done.map(crate::method::lsp));
        });
        None
    }
}

/// Ends the questions of one ticket, or every one of the session.
fn cancel(asked: &AcpLspParams, tool: Option<&LspTool>) {
    for one in locked(&ASKED).iter() {
        let named = asked.ticket.is_none() || one.ticket == asked.ticket;
        if one.session == asked.session_id && named {
            one.cancelled.store(true, Ordering::SeqCst);
        }
    }
    if let Some(tool) = tool {
        tool.service().look();
    }
}

pub(crate) fn forget(session: &str) {
    locked(&FOLDERS).remove(session);
    for one in locked(&ASKED).iter().filter(|one| one.session == session) {
        one.cancelled.store(true, Ordering::SeqCst);
    }
}

fn refused(asked: &AcpLspParams, why: &Refusal) -> AcpLspResult {
    AcpLspResult {
        operation: asked.operation.clone(),
        state: why.state().to_owned(),
        note: Some(why.to_string()),
        ..AcpLspResult::default()
    }
}

fn answer(
    tool: &LspTool,
    asked: &AcpLspParams,
    root: &Path,
    deny: Vec<PathBuf>,
    cancelled: Arc<AtomicBool>,
) -> Result<AcpLspResult, (i64, String)> {
    let service = tool.service();
    let trust = |mut result: AcpLspResult, service: &LspService| {
        result.trust = Some(service.trust_of(root).as_str().to_owned());
        result
    };
    if asked.operation == "trust" {
        if let Some(trusted) = asked.trusted {
            let kept = service.answer_trust(root, trusted);
            kept.map_err(|why| (INTERNAL_ERROR, why))?;
        }
        let result = AcpLspResult {
            operation: asked.operation.clone(),
            state: "ready".to_owned(),
            ..AcpLspResult::default()
        };
        return Ok(trust(result, service));
    }
    if asked.operation == "restart" {
        service.restart(root, asked.query.as_deref());
    }
    if matches!(asked.operation.as_str(), "continue" | "servers" | "restart") {
        let mut input = json!(asked);
        if asked.operation == "restart" {
            input["operation"] = json!("servers");
        }
        let input = input.as_object().cloned().unwrap_or_default();
        let output = tool.query(&input, root, &deny, None);
        let mut result = AcpLspResult::default();
        tool.page_into(&output.map_err(|why| (INVALID_PARAMS, why))?, &mut result);
        if asked.operation != "continue" {
            result.items = service.listed(root);
        }
        return Ok(trust(result, service));
    }
    let operation = Operation::named(&asked.operation).ok_or_else(|| {
        (
            INVALID_PARAMS,
            format!("unsupported LSP operation: {}", asked.operation),
        )
    })?;
    let count = |n: Option<u32>| usize::try_from(n.unwrap_or(1)).unwrap_or(usize::MAX).max(1);
    let spot = Spot {
        path: asked.path.clone(),
        line: count(asked.line),
        col: count(asked.col),
    };
    let query = Query {
        end: asked
            .end_line
            .map(|line| (count(Some(line)), count(asked.end_col))),
        text: asked.new_name.clone().or_else(|| asked.query.clone()),
        id: asked.id.clone(),
        over: asked.over.clone(),
        drafts: true,
        patience: match operation {
            Operation::Rename | Operation::CodeActions | Operation::Format | Operation::Resolve => {
                PATIENCE_BY_HAND
            }
            _ => PATIENCE,
        },
        cancelled,
        deny,
        ..Query::new(operation, &spot, root)
    };
    let told = service.ask(&query).and_then(|answer| {
        let typed = typed(service, &query, &answer)?;
        Ok((answer, typed))
    });
    let (answer, typed) = match told {
        Ok(told) => told,
        Err(why) => return Ok(trust(refused(asked, &why), service)),
    };
    let mut result = AcpLspResult {
        operation: asked.operation.clone(),
        state: "ready".to_owned(),
        note: answer.confined.lacks().map(str::to_owned),
        items: typed.items,
        total: typed
            .total
            .map(|total| u64::try_from(total).unwrap_or(u64::MAX)),
        hash: Some(yi_types::draft::hash(answer.text.as_bytes())),
        server: Some(answer.server.clone()),
        ..AcpLspResult::default()
    };
    if operation.for_model() {
        let page = tool.present_answer(&query, &answer);
        tool.page_into(&page.map_err(|why| (INTERNAL_ERROR, why))?, &mut result);
    }
    Ok(trust(result, service))
}
