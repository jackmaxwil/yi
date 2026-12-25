//! `_yi/settle`, `_yi/bring` and `_yi/merge`: a file's clashes settled, main brought into a
//! session's branch and that branch into the project. Each waits on git away from the loop.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use yi_types::lane::{MERGE_METHOD, MergeParams};
use yi_types::settle::{BRING_METHOD, BringAsk, BringParams, SETTLE_METHOD, SettleParams};

use crate::draft::{look, tell};
use crate::{AcpState, INTERNAL_ERROR, INVALID_PARAMS};

type Answer = Option<Result<Value, (i64, String)>>;

fn refused(method: &str, error: &serde_json::Error) -> Answer {
    Some(Err((INVALID_PARAMS, format!("{method}: {error}"))))
}

fn json(answer: Result<Value, serde_json::Error>) -> Value {
    answer.unwrap_or(Value::Null)
}

impl AcpState {
    fn folder(&mut self, params: &Value) -> Result<PathBuf, (i64, String)> {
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

    /// Answers `request` with what `work` returns, then runs `after` on its own thread's time.
    /// This worker is not replaced while `writes` is unanswered.
    fn away(
        &self,
        request: Value,
        writes: bool,
        work: impl FnOnce() -> Result<Value, String> + Send + 'static,
        after: impl FnOnce() + Send + 'static,
    ) {
        let sink = Arc::clone(&self.sink);
        let merging = writes.then(|| Arc::clone(&self.merging));
        tokio::spawn(async move {
            let answer = match tokio::task::spawn_blocking(work).await {
                Ok(Ok(done)) => Ok(done),
                Ok(Err(why)) => Err((INVALID_PARAMS, why)),
                Err(error) => Err((INTERNAL_ERROR, format!("the task failed: {error}"))),
            };
            crate::respond(&sink, request, answer);
            drop(merging);
            let _told_again_in_a_second = tokio::task::spawn_blocking(after).await;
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
            Ok(json(serde_json::to_value(result)))
        };
        self.away(request, false, work, || ());
        None
    }

    pub(crate) fn bring(&mut self, request: Value, params: &Value) -> Answer {
        let root = match self.folder(params) {
            Ok(root) => root,
            Err(error) => return Some(Err(error)),
        };
        let asked = match serde_json::from_value::<BringParams>(params.clone()) {
            Ok(asked) => asked,
            Err(error) => return refused(BRING_METHOD, &error),
        };
        let (home, sink) = (self.home.clone(), Arc::clone(&self.sink));
        let (at, writes) = (home.clone(), asked.ask != BringAsk::Look);
        let work = move || {
            let done = yi_runtime::draft::bring(&at, &root, asked.ask)?;
            Ok(json(serde_json::to_value(done)))
        };
        self.away(request, writes, work, move || look(&home, &sink));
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
        let work = move || {
            let done = yi_runtime::environment::merge(&home, &root, &asked);
            Ok(json(serde_json::to_value(done)))
        };
        self.away(request, writes, work, || ());
        None
    }
}
