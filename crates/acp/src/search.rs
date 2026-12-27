//! `_yi/search` and `_yi/edits`: a person's search of the session's folder and the changes they
//! make from it, each answered from a blocking task.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};

use serde_json::Value;
use yi_runtime::draft::edits::answer_saving;
use yi_runtime::timeline::record_saves;
use yi_types::edits::EditsParams;
use yi_types::search::{SearchParams, SearchResult};

use crate::{AcpState, INTERNAL_ERROR, INVALID_PARAMS};

/// The search each app has running, by the name it gave, with the flag that stops it.
static RUNNING: Mutex<Option<HashMap<String, Arc<AtomicBool>>>> = Mutex::new(None);

fn running() -> MutexGuard<'static, Option<HashMap<String, Arc<AtomicBool>>>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Stops the search `app` had running and puts `stop` in its place.
fn begin(app: &str, stop: &Arc<AtomicBool>) {
    if app.is_empty() {
        return;
    }
    let mut running = running();
    let running = running.get_or_insert_default();
    if let Some(older) = running.insert(app.to_owned(), Arc::clone(stop)) {
        older.store(true, Ordering::Relaxed);
    }
}

fn end(app: &str, stop: &Arc<AtomicBool>) {
    if let Some(running) = running().as_mut() {
        running.retain(|held, flag| held != app || !Arc::ptr_eq(flag, stop));
    }
}

/// Changes being made. A worker replaced under one leaves nobody to say what it did.
static CHANGING: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn changing() -> bool {
    CHANGING.load(Ordering::Relaxed) > 0
}

/// Held by each change whose saves are being recorded after its answer went out.
static RECORDING: RwLock<()> = RwLock::new(());

/// Waits for the saves of every change answered so far to be on their files' timelines.
pub(crate) fn recorded() {
    drop(RECORDING.write().unwrap_or_else(PoisonError::into_inner));
}

type Refused = (i64, String);

impl AcpState {
    /// The folder the session named in `params` works in.
    fn folder_of(&mut self, params: &Value) -> Result<PathBuf, Refused> {
        if let Ok(id) = Self::session_id(params) {
            self.ensure_loaded(&id);
        }
        let (handle, _) = self.session(params)?;
        Ok(crate::review::root(&handle.session, &self.cwd))
    }

    pub(crate) fn search(
        &mut self,
        request: Value,
        params: &Value,
    ) -> Option<Result<Value, Refused>> {
        let root = match self.folder_of(params) {
            Ok(root) => root,
            Err(refused) => return Some(Err(refused)),
        };
        let asked: SearchParams = match serde_json::from_value(params.clone()) {
            Ok(asked) => asked,
            Err(error) => return Some(Err((INVALID_PARAMS, error.to_string()))),
        };
        let (sink, home) = (Arc::clone(&self.sink), self.home.clone());
        let stop = Arc::new(AtomicBool::new(false));
        // Before the task, so two searches sent together stop in the order they were sent.
        begin(&asked.app, &stop);
        tokio::spawn(async move {
            let SearchParams {
                app, query, after, ..
            } = asked;
            let flag = Arc::clone(&stop);
            let done = tokio::task::spawn_blocking(move || {
                let stopped = || flag.load(Ordering::Relaxed);
                yi_runtime::find::search(&home, &root, &query, after, &stopped)
            })
            .await;
            end(&app, &stop);
            let answer: Result<SearchResult, Refused> = match done {
                Ok(found) => found.map_err(|why| (INVALID_PARAMS, why)),
                Err(error) => Err((INTERNAL_ERROR, format!("the search task failed: {error}"))),
            };
            let answer = answer.map(|page| serde_json::to_value(page).unwrap_or(Value::Null));
            crate::respond(&sink, request, answer);
        });
        None
    }

    pub(crate) fn edits(
        &mut self,
        request: Value,
        params: &Value,
    ) -> Option<Result<Value, Refused>> {
        let found = (self.folder_of(params))
            .and_then(|root| Ok((root, self.session(params)?.0.session.store())));
        let (root, store) = match found {
            Ok(found) => found,
            Err(refused) => return Some(Err(refused)),
        };
        let asked: EditsParams = match serde_json::from_value(params.clone()) {
            Ok(asked) => asked,
            Err(error) => return Some(Err((INVALID_PARAMS, error.to_string()))),
        };
        let (sink, home) = (Arc::clone(&self.sink), self.home.clone());
        CHANGING.fetch_add(1, Ordering::Relaxed);
        tokio::spawn(async move {
            let (told, id) = (Arc::clone(&sink), request.clone());
            let done = tokio::task::spawn_blocking(move || {
                let (files, ask) = (&asked.files, &asked.ask);
                let done = answer_saving(&home, &root, files, ask, &mut |_| ());
                // Invariant: held before the answer goes, so a timeline asked for after it waits.
                let _recording = RECORDING.read().unwrap_or_else(PoisonError::into_inner);
                let (result, saves) = match done {
                    Ok(done) => done,
                    Err(why) => return crate::respond(&told, id, Err((INVALID_PARAMS, why))),
                };
                let result = serde_json::to_value(result).unwrap_or(Value::Null);
                // The answer carries the undo, so it waits for no record.
                crate::respond(&told, id, Ok(result));
                if let Some(store) = &store {
                    record_saves(&home, &root, store, &saves);
                }
            })
            .await;
            if let Err(error) = done {
                let why = format!("the edits task failed: {error}");
                crate::respond(&sink, request, Err((INTERNAL_ERROR, why)));
            }
            CHANGING.fetch_sub(1, Ordering::Relaxed);
        });
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with an older search left to run on under the newer one, or another app's stopped.
    #[test]
    fn a_newer_search_stops_the_one_the_same_app_asked_before() {
        let [older, newer, last, other] = std::array::from_fn(|_| Arc::new(AtomicBool::new(false)));
        let stopped = |flag: &Arc<AtomicBool>| flag.load(Ordering::Relaxed);
        begin("mac", &older);
        begin("phone", &other);
        begin("mac", &newer);
        assert!(stopped(&older) && !stopped(&newer) && !stopped(&other));
        // The older one answers late, and the newer is still the one to stop.
        end("mac", &older);
        begin("mac", &last);
        assert!(stopped(&newer) && !stopped(&last) && !stopped(&other));
    }
}
