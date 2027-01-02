//! The session on another host that placed this worker, when one did: its silence ends the worker.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use tokio::time::Instant;

/// A parent over ssh says it is there every few seconds. Silent this long it is gone, its link cut
/// with no goodbye; long enough that a laptop's short sleep costs a working child nothing.
const SILENT: Duration = Duration::from_secs(900);

/// One process serves one input, so it has one parent at most.
static HEARD: Mutex<Option<Instant>> = Mutex::new(None);

pub(crate) fn pinged() {
    *HEARD.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
}

/// Ends once a parent that pinged went silent; never for one that did not ping.
pub(crate) async fn gone() {
    let heard = *HEARD.lock().unwrap_or_else(PoisonError::into_inner);
    match heard.and_then(|heard| heard.checked_add(SILENT)) {
        Some(due) => tokio::time::sleep_until(due).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::timeout;

    /// Dies with a child on another host that runs on, and is billed, after its parent's link was
    /// cut with no goodbye; or with one ended under a parent still pinging or that never does.
    #[tokio::test(start_paused = true)]
    async fn a_worker_ends_once_a_parent_that_pinged_goes_silent() {
        let day = Duration::from_secs(86_400);
        assert!(timeout(day, gone()).await.is_err(), "no parent pinged");
        for _ in 0..8 {
            pinged();
            let pinging = timeout(SILENT / 2, gone()).await;
            assert!(pinging.is_err(), "ended under a parent still there");
        }
        assert_eq!(timeout(day, gone()).await, Ok(()));
    }
}
