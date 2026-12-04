use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use yi_session::{SessionError, SessionStore};

use super::Shared;

/// Invariant: a failed save stops the run, so no request goes out with an entry still held
/// behind it; the store keeps that entry and writes it first at the next save.
pub(super) fn save(
    shared: &Shared,
    write: impl FnOnce(&mut SessionStore) -> Result<(), SessionError>,
) -> bool {
    let store = (shared.store.lock()).map_or(None, |slot| slot.clone());
    let Some(store) = store else {
        return true;
    };
    let mut session = yi_session::lock_session(&store);
    let written = write(&mut session);
    let mut notes = Vec::new();
    if let Some(lines) = session.take_torn_lines() {
        notes.push(lines.torn_note());
    }
    if session.take_unlocked() {
        notes.push("This session's file system has no file locks, so Yi saves it without one, as before locks; two Yi processes writing it at once can still interleave.".to_owned());
    }
    drop(session);
    notes.into_iter().for_each(|note| tell(shared, note));
    let Err(error) = written else {
        return true;
    };
    let run = shared.runs.load(Ordering::SeqCst);
    if shared.store_told.swap(run, Ordering::SeqCst) != run {
        let said = match error {
            SessionError::Storage(_) => format!(
                "Yi could not save this session: {error}. What is unsaved waits in order; the run stops here, and the next save writes it first."
            ),
            _ => format!("Yi could not save this session: {error}."),
        };
        tell(shared, said);
    }
    shared.signal.fire();
    false
}

pub(super) fn unsaved_compaction(shared: &Shared, error: &SessionError) {
    let said = format!(
        "Yi could not save this session's compaction: {error}; the history is left uncompacted."
    );
    tell(shared, said);
}

pub(super) fn tell(shared: &Shared, said: String) {
    (shared.store_notices.lock())
        .unwrap_or_else(PoisonError::into_inner)
        .push(said);
}
