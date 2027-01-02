//! `_yi/draft`: a person's edits to a file in the session's folder, and the notice that tells
//! every session with that file open when its draft or the file itself moved.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::Value;
use yi_runtime::draft::{Saved, Stamps, answer, answer_telling, changed, stamps};
use yi_runtime::timeline::record_save;
use yi_types::draft::{AcpDraftChanged, DRAFT_METHOD, DraftAsk, DraftParams};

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

/// Whether [`watching`] runs. Invariant: read and written only under [`OPEN`]'s lock, so the pass
/// that ends it and the file that starts it again never miss each other.
static WATCHING: AtomicBool = AtomicBool::new(false);

fn open() -> MutexGuard<'static, VecDeque<Watch>> {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether `session` has the file open already, by its path here or in the session's folder.
pub(crate) fn watched(session: &str, path: &str) -> bool {
    let named = |held: &Watch| Path::new(path).ends_with(&held.path);
    open()
        .iter()
        .any(|held| held.session == session && named(held))
}

/// Forgets the files a session had open as it leaves this worker.
pub(crate) fn forget(session: &str) {
    open().retain(|held| held.session != session);
}

/// Puts `watch` last; true when nobody looks at the files yet.
fn watch(watch: Watch) -> bool {
    let mut open = open();
    open.retain(|held| (&held.session, &held.file) != (&watch.session, &watch.file));
    open.push_back(watch);
    while open.len() > WATCHED {
        open.pop_front();
    }
    !WATCHING.swap(true, Ordering::Relaxed)
}

/// Tells every session with `file` open, each by the path it knows the file by.
pub(crate) fn tell(sink: &LineSink, file: &Path, notice: &AcpDraftChanged) {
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
pub(crate) fn look(home: &Path, sink: &LineSink) {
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
        let asked = match serde_json::from_value::<DraftParams>(params.clone()) {
            Ok(asked) => asked,
            Err(error) => return Some(Err((INVALID_PARAMS, format!("_yi/draft: {error}")))),
        };
        let (root, project) = match self.folder_of(params, &asked.path) {
            Ok(found) => found,
            Err(error) => return Some(Err(error)),
        };
        let by_hand = crate::resident::by_hand(DRAFT_METHOD, params);
        let (store, lsp, used, asking) = match self.session(params) {
            Ok((handle, _)) => (
                handle.session.store(),
                handle.session.lsp_tool(),
                by_hand.then(|| Arc::clone(&handle.last_active)),
                Arc::clone(&handle.drafting),
            ),
            Err(error) => return Some(Err(error)),
        };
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
                let mut wrote = |saved: &Saved| {
                    if let Some(store) = &store {
                        // The file is saved by now, so a record that fails is only not listed.
                        let _unlisted = record_save(&at, &from, store, &asked.path, saved);
                    }
                };
                let mut result = answer_telling(&at, &from, &asked.path, asked.ask, &mut wrote)?;
                let file = from.canonicalize().unwrap_or_else(|_| from.clone());
                let file = file.join(&result.path);
                if project {
                    result.path = asked.path;
                }
                let seen = match before.filter(|(_, named)| *named == file) {
                    Some((before, _)) if reads => before,
                    Some((before, _)) => stamps(&at, &file).since(before),
                    None => stamps(&at, &file),
                };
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
            if let Some(used) = used {
                used.store(crate::daemon::now_ms(), Ordering::Relaxed);
            }
            // Not at the end: the first file's task goes on to watch.
            drop(asking);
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

/// Whether the pass that asks has nothing left to look at, and is the last.
fn unwatched() -> bool {
    let open = open();
    if open.is_empty() {
        WATCHING.store(false, Ordering::Relaxed);
    }
    open.is_empty()
}

/// Looks until no file is open.
async fn watching(home: PathBuf, sink: LineSink) {
    let mut every = tokio::time::interval(EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        if unwatched() {
            return;
        }
        let (home, sink) = (home.clone(), Arc::clone(&sink));
        let _panicked_pass_is_the_next_ones = tokio::task::spawn_blocking(move || {
            look(&home, &sink);
        })
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with the files of a closed chat looked at every tick for the life of the worker, or
    /// with a file opened after that never looked at again.
    #[tokio::test]
    async fn the_look_at_open_files_ends_with_the_last_chat_and_starts_with_the_next()
    -> Result<(), Box<dyn std::error::Error>> {
        let file = |session: &str| Watch {
            session: session.to_owned(),
            root: PathBuf::from("/nowhere"),
            path: "größe.txt".to_owned(),
            file: PathBuf::from("/nowhere/größe.txt"),
            seen: stamps(Path::new("/nowhere"), Path::new("/nowhere/größe.txt")),
        };
        assert!(watch(file("a")), "the first file starts the look");
        assert!(!watch(file("b")), "a second look was started");
        forget("a");
        assert!(watched("b", "größe.txt") && !watched("a", "größe.txt"));
        forget("b");
        let look = watching(PathBuf::from("/nowhere"), Arc::new(|_| {}));
        tokio::time::timeout(Duration::from_secs(20), look).await?;
        assert!(watch(file("c")), "a later file is not looked at");
        Ok(())
    }
}
