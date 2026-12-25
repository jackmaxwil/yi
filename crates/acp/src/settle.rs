//! `_yi/settle`, `_yi/bring` and `_yi/merge`: a file's clashes settled, main brought into a
//! session's branch and that branch into the project. Each waits on git away from the loop.

use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use serde_json::Value;
use yi_runtime::timeline::record_merge;
use yi_types::lane::{MERGE_METHOD, MergeParams};
use yi_types::settle::{BRING_METHOD, BringAsk, BringParams, SETTLE_METHOD, SettleParams};

use crate::draft::{look, tell};
use crate::{AcpState, INTERNAL_ERROR, INVALID_PARAMS};

/// Held by each change whose records are being made after its answer went out.
static RECORDING: RwLock<()> = RwLock::new(());

/// Waits for what every change answered so far did to be on its files' timelines.
pub(crate) fn recorded() {
    drop(RECORDING.write().unwrap_or_else(PoisonError::into_inner));
}

type Answer = Option<Result<Value, (i64, String)>>;

fn refused(method: &str, error: &serde_json::Error) -> Answer {
    Some(Err((INVALID_PARAMS, format!("{method}: {error}"))))
}

pub(crate) fn json(answer: Result<Value, serde_json::Error>) -> Value {
    answer.unwrap_or(Value::Null)
}

impl AcpState {
    /// The folder the session named in `params` works in.
    pub(crate) fn folder(&mut self, params: &Value) -> Result<PathBuf, (i64, String)> {
        if let Ok(id) = Self::session_id(params) {
            self.ensure_loaded(&id);
        }
        let (handle, _) = self.session(params)?;
        Ok(crate::review::root(&handle.session, &self.cwd))
    }

    /// The folder `path` is read under: a session in its own checkout still shows the project
    /// folder's files, by whole path, and `true` says this is one.
    pub(crate) fn folder_of(
        &mut self,
        params: &Value,
        path: &str,
    ) -> Result<(PathBuf, bool), (i64, String)> {
        let root = self.folder(params)?;
        let whole = Path::new(path);
        let project = !whole.starts_with(&root) && whole.starts_with(&self.cwd);
        Ok((if project { self.cwd.clone() } else { root }, project))
    }

    /// Answers `request` with what `work` returns, then runs `after` with what it kept, or with
    /// none when it failed. `writes`, where given, holds this worker in place until both are done.
    pub(crate) fn away<T>(
        &self,
        request: Value,
        writes: Option<&Arc<()>>,
        work: impl FnOnce() -> Result<(Value, T), String> + Send + 'static,
        after: impl FnOnce(Option<T>) + Send + 'static,
    ) {
        let (sink, writes) = (Arc::clone(&self.sink), writes.map(Arc::clone));
        tokio::spawn(async move {
            let (told, id, records) = (Arc::clone(&sink), request.clone(), writes.is_some());
            let done = tokio::task::spawn_blocking(move || {
                let done = work();
                // Invariant: held before the answer goes, so a timeline asked for after it waits.
                let _recording =
                    records.then(|| RECORDING.read().unwrap_or_else(PoisonError::into_inner));
                let (answer, kept) = match done {
                    Ok((answer, kept)) => (Ok(answer), Some(kept)),
                    Err(why) => (Err((INVALID_PARAMS, why)), None),
                };
                crate::respond(&told, id, answer);
                after(kept);
            });
            if let Err(error) = done.await {
                let why = format!("the task failed: {error}");
                crate::respond(&sink, request, Err((INTERNAL_ERROR, why)));
            }
            drop(writes);
        });
    }

    pub(crate) fn settle_file(&mut self, request: Value, params: &Value) -> Answer {
        let asked = match serde_json::from_value::<SettleParams>(params.clone()) {
            Ok(asked) => asked,
            Err(error) => return refused(SETTLE_METHOD, &error),
        };
        let (root, project) = match self.folder_of(params, &asked.path) {
            Ok(found) => found,
            Err(error) => return Some(Err(error)),
        };
        let (home, sink) = (self.home.clone(), Arc::clone(&self.sink));
        let work = move || {
            let (mut result, notice) =
                yi_runtime::draft::settle(&home, &root, &asked.path, asked.ask)?;
            if let Some(notice) = notice {
                let root = root.canonicalize().unwrap_or(root);
                tell(&sink, &root.join(&result.path), &notice);
            }
            if project {
                result.path = asked.path;
            }
            Ok((json(serde_json::to_value(result)), ()))
        };
        self.away(request, None, work, |_| ());
        None
    }

    pub(crate) fn bring(&mut self, request: Value, params: &Value) -> Answer {
        let found = (self.folder(params)).and_then(|root| {
            let session = &self.session(params)?.0.session;
            Ok((root, session.store(), session.lsp_tool()))
        });
        let (root, store, lsp) = match found {
            Ok(found) => found,
            Err(error) => return Some(Err(error)),
        };
        let asked = match serde_json::from_value::<BringParams>(params.clone()) {
            Ok(asked) => asked,
            Err(error) => return refused(BRING_METHOD, &error),
        };
        let (home, sink) = (self.home.clone(), Arc::clone(&self.sink));
        let (at, writes) = (home.clone(), asked.ask != BringAsk::Look);
        let folder = root.clone();
        let work = move || {
            let (done, landed) = yi_runtime::draft::bring_telling(&at, &root, asked.ask)?;
            Ok((json(serde_json::to_value(done)), landed))
        };
        let merging = writes.then_some(&self.merging);
        self.away(request, merging, work, move |landed| {
            if let Some(landed) = landed.flatten() {
                if let Some(store) = &store {
                    record_merge(store, &landed);
                }
                if let Some(lsp) = lsp {
                    lsp.service().changed(&folder);
                }
            }
            look(&home, &sink);
        });
        None
    }

    pub(crate) fn merge(&mut self, request: Value, params: &Value) -> Answer {
        let root = match self.folder(params) {
            Ok(root) => root,
            Err(error) => return Some(Err(error)),
        };
        let asked = match serde_json::from_value::<MergeParams>(params.clone()) {
            Ok(asked) => asked,
            Err(error) => return refused(MERGE_METHOD, &error),
        };
        let (home, writes) = (self.home.clone(), !asked.dry);
        let lsp = (self.session(params).ok()).and_then(|(handle, _)| handle.session.lsp_tool());
        let project = self.cwd.clone();
        let work = move || {
            let done = yi_runtime::environment::merge(&home, &root, &asked);
            Ok((json(serde_json::to_value(done)), ()))
        };
        let merging = writes.then_some(&self.merging);
        self.away(request, merging, work, move |_| {
            if let Some(lsp) = lsp.filter(|_| writes) {
                lsp.service().changed(&project);
            }
        });
        None
    }
}
