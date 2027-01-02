//! What a worker keeps for its life, and how it ends: its turns stop, its jobs end, and then what takes longer, side by side.

use std::sync::Arc;
use std::time::Duration;

use crate::AcpState;

/// What the process keeps of its time once nothing here waits any more: its blocking threads, its
/// jobs looked at once more, its language servers.
const TAIL: Duration = Duration::from_secs(3);
/// A command has 2 s from SIGTERM to SIGKILL. One that takes longer is still waited for, but what
/// follows begins.
const JOBS_STEP: Duration = Duration::from_secs(4);

/// Invariant: with no thread in its pool, tokio panics where the system refuses it one, which ends
/// every session here; with this one there, what asked waits for the next look to find a thread.
pub(crate) fn hold_a_thread(runtime: &tokio::runtime::Runtime) -> std::sync::mpsc::Sender<()> {
    let (over, held) = std::sync::mpsc::channel();
    drop(runtime.spawn_blocking(move || held.recv()));
    drop(runtime.spawn(async {
        loop {
            tokio::time::sleep(yi_runtime::kernel::lifecycle::TICK).await;
            drop(tokio::task::spawn_blocking(|| ()));
        }
    }));
    over
}

fn rest() -> Duration {
    (yi_runtime::stop::left().unwrap_or(yi_runtime::stop::SETTLE)).saturating_sub(TAIL)
}

impl AcpState {
    /// Invariant: turns stop first, since one that runs could start a job after the sweep, and jobs
    /// end before a kernel is saved, since an orphan runs for ever and a lost save is told.
    pub(crate) async fn settle_all(&mut self) {
        yi_runtime::stop::worker_ends();
        // A signal ends the loop while the reader still blocks on stdin, so its asks fail here.
        if let Ok(mut map) = self.pending.lock() {
            *map = None;
        }
        for handle in self.sessions.values() {
            handle.session.stop();
            let _revoked = handle.host.close();
        }
        // A commit is ended here, not cut with the runtime: it still has the folder's lock.
        self.endings.spawn_blocking(yi_runtime::commit::wind_down);
        let jobs = tokio::task::spawn_blocking(yi_runtime::kill_running_jobs);
        let _what_is_late_ends_beside_the_rest = tokio::time::timeout(JOBS_STEP, jobs).await;
        for handle in self.sessions.values() {
            let (host, session) = (Arc::clone(&handle.host), Arc::clone(&handle.session));
            self.endings.spawn(async move {
                let kernel = session.kernel_service();
                let saved = async {
                    if let Some(kernel) = kernel {
                        kernel.dispose().await;
                    }
                };
                let _ended = tokio::join!(host.end(), saved);
                let _what_is_late_goes_on = session.retire().within(rest()).await;
            });
        }
        self.endings
            .spawn_blocking(yi_runtime::remove_resting_boxes);
        self.endings.spawn_blocking(|| {
            for why in yi_runtime::release_forks() {
                eprintln!("a forked tree was kept: {why}");
            }
        });
        let all = async { while self.endings.join_next().await.is_some() {} };
        let _what_is_late_ends_with_the_process = tokio::time::timeout(rest(), all).await;
    }
}
