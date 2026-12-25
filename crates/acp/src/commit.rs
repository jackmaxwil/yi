//! `_yi/changes`, `_yi/commit`, `_yi/push`, their drafted message and their Stop, each answered
//! from its own task: a hook runs for as long as it runs, and the worker keeps serving.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use yi_runtime::commit as work;
use yi_runtime::timeline::record_save;
use yi_types::commit::{
    CHANGES_METHOD, COMMIT_MESSAGE_METHOD, COMMIT_METHOD, COMMIT_STOP_METHOD, ChangesParams,
    CommitParams, CommitResult, CommitRun, Doing, PUSH_METHOD, PushParams,
};
use yi_types::lane::{REVERT_HUNK_METHOD, RevertHunkParams};
use yi_types::subagent::ChildStatus;

use crate::update::{commit_changed, update_notification};
use crate::{AcpState, INTERNAL_ERROR, INVALID_PARAMS, LineSink};

type Answer = Result<Value, (i64, String)>;

fn answered(encoded: serde_json::Result<Value>) -> Answer {
    encoded.map_err(|error| (INTERNAL_ERROR, error.to_string()))
}

/// Tells every session of the folder how its commit or push stands, so each app shows the hook's
/// words and offers Stop, whichever one asked for it.
fn tell(sink: &LineSink, sessions: &[String], run: CommitRun) {
    let update = commit_changed(run);
    for session in sessions {
        sink(&update_notification(session, update.clone()));
    }
}

/// One commit or push, told as it goes and once more when it is over.
async fn told(
    sink: LineSink,
    sessions: Vec<String>,
    (home, root): (PathBuf, PathBuf),
    doing: Doing,
    work: impl FnOnce(&Path, &work::Guard) -> CommitResult + Send + 'static,
) -> Answer {
    let failed = |error: tokio::task::JoinError| (INTERNAL_ERROR, format!("it failed: {error}"));
    let (begun, began) = tokio::sync::oneshot::channel();
    let what = doing.clone();
    let mut task = tokio::task::spawn_blocking(move || {
        let began = |run| {
            let _nobody_asks_now = begun.send(run);
        };
        match work::begin(&home, &root, what, began) {
            Ok(held) => work(&root, &held),
            Err(why) => CommitResult {
                refused: Some(why),
                ..CommitResult::default()
            },
        }
    });
    // Refused before it was one, so no app was told that it runs.
    let Ok(run) = began.await else {
        return answered(serde_json::to_value(task.await.map_err(failed)?));
    };
    let mut every = tokio::time::interval(work::TOLD_EVERY);
    let mut last = None;
    let done = loop {
        tokio::select! {
            done = &mut task => break done,
            _ = every.tick() => {
                let now = run.shown();
                if last.as_ref() != Some(&now) {
                    tell(&sink, &sessions, now.clone());
                    last = Some(now);
                }
            }
        }
    };
    let result = done.map_err(failed)?;
    tell(
        &sink,
        &sessions,
        CommitRun {
            doing,
            running: false,
            output: result.output.clone(),
            ..CommitRun::default()
        },
    );
    answered(serde_json::to_value(result))
}

impl AcpState {
    pub(crate) fn commit_verb(
        &mut self,
        request: Value,
        method: &str,
        params: &Value,
    ) -> Option<Answer> {
        if let Ok(id) = Self::session_id(params) {
            self.ensure_loaded(&id);
        }
        let (session, host) = match self.session(params) {
            Ok((handle, _)) => (Arc::clone(&handle.session), Arc::clone(&handle.host)),
            Err(error) => return Some(Err(error)),
        };
        let root = crate::review::root(&session, &self.cwd);
        let here = |handle: &&crate::SessionHandle| {
            crate::review::root(&handle.session, &self.cwd) == root
        };
        let beside: Vec<_> = (self.sessions.values())
            .filter(here)
            .map(|handle| Arc::clone(&handle.session))
            .collect();
        let sessions = (self.sessions.iter())
            .filter(|(_, handle)| here(handle))
            .map(|(id, _)| id.clone())
            .collect();
        let (sink, home) = (Arc::clone(&self.sink), self.home.clone());
        let blocking = |work: Box<dyn FnOnce() -> Answer + Send>| async move {
            let failed = |error| Err((INTERNAL_ERROR, format!("it failed: {error}")));
            tokio::task::spawn_blocking(work)
                .await
                .unwrap_or_else(failed)
        };
        let respond = {
            let sink = Arc::clone(&sink);
            move |answer| crate::respond(&sink, request, answer)
        };
        match method {
            CHANGES_METHOD => {
                let asked: ChangesParams = crate::method::parse(params);
                tokio::spawn(async move {
                    let work = move || {
                        let running = |child: &yi_runtime::subagent::ChildView| {
                            child.update.status == ChildStatus::Running
                        };
                        let children = host.children_view().into_iter().filter(running);
                        let writing = (beside.iter())
                            .flat_map(|session| work::editing(session, &root))
                            .chain(children.flat_map(|child| child.session.editing(&root)));
                        let writing: Vec<PathBuf> = writing.collect();
                        let seen = asked.seen.as_deref();
                        answered(serde_json::to_value(work::changes(
                            &home, &root, &writing, seen,
                        )))
                    };
                    respond(blocking(Box::new(work)).await);
                });
            }
            PUSH_METHOD => {
                let asked: PushParams = crate::method::parse(params);
                let work =
                    move |root: &Path, held: &work::Guard| work::push(root, &asked, &held.run);
                tokio::spawn(async move {
                    respond(told(sink, sessions, (home, root), Doing::Push, work).await);
                });
            }
            COMMIT_METHOD => {
                let asked: CommitParams = match serde_json::from_value(params.clone()) {
                    Ok(asked) => asked,
                    Err(error) => {
                        return Some(Err((INVALID_PARAMS, format!("{COMMIT_METHOD}: {error}"))));
                    }
                };
                let lsp = session.lsp_tool();
                let work = move |root: &Path, held: &work::Guard| {
                    let done = work::commit(root, &asked, &held.run);
                    // A hook may have written files anew.
                    if let Some(lsp) = lsp {
                        lsp.service().changed(root);
                    }
                    done
                };
                tokio::spawn(async move {
                    respond(told(sink, sessions, (home, root), Doing::Commit, work).await);
                });
            }
            COMMIT_MESSAGE_METHOD => {
                let asked: CommitParams = crate::method::parse(params);
                tokio::spawn(async move {
                    let drafted = work::draft_message(&session, &root, asked.pieces).await;
                    respond(Ok(crate::method::suggest(drafted.map(Some))));
                });
            }
            COMMIT_STOP_METHOD => {
                tokio::spawn(async move {
                    let work = move || {
                        work::stop(&root);
                        Ok(crate::method::empty())
                    };
                    respond(blocking(Box::new(work)).await);
                });
            }
            REVERT_HUNK_METHOD => {
                let asked: RevertHunkParams = crate::method::parse(params);
                let (store, lsp) = (session.store(), session.lsp_tool());
                let work = move || {
                    let id = asked.id.as_deref().unwrap_or_default();
                    let done = work::put_back(&home, &root, &asked.path, id);
                    let done = done.map_err(|why| (INVALID_PARAMS, why))?;
                    if let Some(lsp) = lsp {
                        lsp.service().changed(&root);
                    }
                    if let Some((store, (file, saved))) = store.zip(done) {
                        // The piece is back by now, so a record that fails is only not listed.
                        let _unlisted =
                            record_save(&home, &root, &store, &file.to_string_lossy(), &saved);
                    }
                    Ok(crate::method::empty())
                };
                tokio::spawn(async move { respond(blocking(Box::new(work)).await) });
            }
            _ => return Some(Err((INVALID_PARAMS, format!("no such method {method}")))),
        }
        None
    }
}
