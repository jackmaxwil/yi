//! `_yi/draft`: a person's edits to a file in the session's folder, and the notice that tells
//! every session with that file open when its draft or the file itself moved.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::Value;
use yi_runtime::draft::{Stamps, answer, changed, stamps};
use yi_types::draft::{AcpDraftChanged, DraftAsk, DraftParams};

use crate::update::{draft_changed, update_notification};
use crate::{AcpState, INTERNAL_ERROR, INVALID_PARAMS, LineSink};

/// Open files one worker watches; one more drops the file asked about longest ago.
const WATCHED: usize = 64;
const EVERY: Duration = Duration::from_secs(1);

struct Watch {
    session: String,
    root: PathBuf,
    path: String,
    file: PathBuf,
    seen: Stamps,
}

/// The files this worker's sessions have open, the one asked about last at the back.
static OPEN: Mutex<VecDeque<Watch>> = Mutex::new(VecDeque::new());

fn open() -> MutexGuard<'static, VecDeque<Watch>> {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Puts `watch` last; true when nothing was watched before it.
fn watch(watch: Watch) -> bool {
    let mut open = open();
    let first = open.is_empty();
    open.retain(|held| (&held.session, &held.file) != (&watch.session, &watch.file));
    open.push_back(watch);
    while open.len() > WATCHED {
        open.pop_front();
    }
    first
}

/// Tells every session with `file` open, each by the path it knows the file by.
fn tell(sink: &LineSink, file: &Path, notice: &AcpDraftChanged) {
    let open = open();
    for held in open.iter().filter(|held| held.file == file) {
        let notice = AcpDraftChanged {
            path: held.path.clone(),
            ..notice.clone()
        };
        sink(&update_notification(&held.session, draft_changed(notice)));
    }
}

/// One pass over the open files: what moved since the last is read once and told.
fn look(home: &Path, sink: &LineSink) {
    let mut moved: Vec<(PathBuf, String, PathBuf)> = Vec::new();
    for held in open().iter_mut() {
        let now = stamps(home, &held.file);
        if now != held.seen {
            held.seen = now;
            moved.push((held.root.clone(), held.path.clone(), held.file.clone()));
        }
    }
    moved.sort_by(|a, b| a.2.cmp(&b.2));
    moved.dedup_by(|a, b| a.2 == b.2);
    for (root, path, file) in moved {
        if let Ok(standing) = answer(home, &root, &path, DraftAsk::Open) {
            tell(sink, &file, &changed(&standing));
        }
    }
}

impl AcpState {
    /// Answered from a blocking task, since a draft waits on its lock and on the disk.
    pub(crate) fn draft(
        &mut self,
        request: Value,
        params: &Value,
    ) -> Option<Result<Value, (i64, String)>> {
        if let Ok(id) = Self::session_id(params) {
            self.ensure_loaded(&id);
        }
        let (root, lsp) = match self.session(params) {
            Ok((handle, _)) => (
                crate::review::root(&handle.session, &self.cwd),
                handle.session.lsp_tool(),
            ),
            Err(error) => return Some(Err(error)),
        };
        let asked = match serde_json::from_value::<DraftParams>(params.clone()) {
            Ok(asked) => asked,
            Err(error) => return Some(Err((INVALID_PARAMS, format!("_yi/draft: {error}")))),
        };
        // A session in its own checkout still shows the project folder's files, by whole path.
        let whole = Path::new(&asked.path);
        let project = !whole.starts_with(&root) && whole.starts_with(&self.cwd);
        let root = if project { self.cwd.clone() } else { root };
        let (sink, home) = (Arc::clone(&self.sink), self.home.clone());
        tokio::spawn(async move {
            let peeks = asked.ask == DraftAsk::Peek;
            let lsp = lsp.filter(|_| matches!(asked.ask, DraftAsk::Save { .. }));
            let reads = asked.ask == DraftAsk::Open;
            let (at, from) = (home.clone(), root.clone());
            let done = tokio::task::spawn_blocking(move || {
                // Read before the answer, so a write as it is made is still told.
                let named = from.join(&asked.path).canonicalize().ok();
                let before = named.map(|file| (stamps(&at, &file), file));
                let mut result = answer(&at, &from, &asked.path, asked.ask)?;
                let file = from.canonicalize().unwrap_or_else(|_| from.clone());
                let file = file.join(&result.path);
                if project {
                    result.path = asked.path;
                }
                let before = before.filter(|(_, named)| reads && *named == file);
                let seen = before.map_or_else(|| stamps(&at, &file), |(seen, _)| seen);
                Ok::<_, String>((result, file, seen))
            })
            .await;
            let (result, file, seen) = match done {
                Ok(Ok(done)) => done,
                Ok(Err(why)) => return crate::respond(&sink, request, Err((INVALID_PARAMS, why))),
                Err(error) => {
                    let why = format!("the draft task failed: {error}");
                    return crate::respond(&sink, request, Err((INTERNAL_ERROR, why)));
                }
            };
            if peeks {
                let answer = serde_json::to_value(result).unwrap_or(Value::Null);
                return crate::respond(&sink, request, Ok(answer));
            }
            if let Some(lsp) = lsp.filter(|_| !result.stale) {
                lsp.service().saved(&file);
            }
            let first = watch(Watch {
                session: asked.session_id,
                root,
                path: result.path.clone(),
                file: file.clone(),
                seen,
            });
            let notice = (!reads && !result.stale).then(|| changed(&result));
            let answer = serde_json::to_value(result).unwrap_or(Value::Null);
            crate::respond(&sink, request, Ok(answer));
            if let Some(notice) = notice {
                tell(&sink, &file, &notice);
            }
            if first {
                watching(home, sink).await;
            }
        });
        None
    }
}

/// Runs for the worker's life once a file is open: the list never empties again.
async fn watching(home: PathBuf, sink: LineSink) {
    let mut every = tokio::time::interval(EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        let (home, sink) = (home.clone(), Arc::clone(&sink));
        let _panicked_pass_is_the_next_ones = tokio::task::spawn_blocking(move || {
            look(&home, &sink);
        })
        .await;
    }
}
