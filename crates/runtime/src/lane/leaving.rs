//! What the pool does beside a session: the lanes on their way back to it, and its own fetch.

use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

static LEAVING: (Mutex<Vec<String>>, Condvar) = (Mutex::new(Vec::new()), Condvar::new());
/// As long as the slowest git of a hand-back may take; past it the claim takes another slot.
const WAIT: Duration = Duration::from_millis(super::GIT_TIMEOUT_MS);

/// Said before a release that runs on another thread, so that a claim made meanwhile waits.
pub(crate) struct Leaving(String);

impl Leaving {
    pub(crate) fn new(session: &str) -> Self {
        let mut leaving = LEAVING.0.lock().unwrap_or_else(PoisonError::into_inner);
        leaving.push(session.to_owned());
        Self(session.to_owned())
    }
}

impl Drop for Leaving {
    fn drop(&mut self) {
        let mut leaving = LEAVING.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(at) = leaving.iter().position(|session| *session == self.0) {
            leaving.swap_remove(at);
        }
        LEAVING.1.notify_all();
    }
}

/// Invariant: a session asked for again at once gets the slot it is leaving, which holds its work.
pub(super) fn wait(session: &str) {
    let leaving = LEAVING.0.lock().unwrap_or_else(PoisonError::into_inner);
    let _past_it_another_slot_does = LEAVING.1.wait_timeout_while(leaving, WAIT, |leaving| {
        leaving.iter().any(|one| one == session)
    });
}

impl super::Pool {
    /// A claim starts from the `origin/main` last fetched and refreshes it beside the session.
    pub(super) fn refresh_in_background(&self) {
        static FETCHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        use std::sync::atomic::Ordering::SeqCst;
        if self.fetch_fresh() || FETCHING.swap(true, SeqCst) {
            return;
        }
        let pool = self.clone();
        let fetching = std::thread::Builder::new().spawn(move || {
            pool.fetch_if_stale();
            FETCHING.store(false, SeqCst);
        });
        if fetching.is_err() {
            FETCHING.store(false, SeqCst);
        }
    }
}
