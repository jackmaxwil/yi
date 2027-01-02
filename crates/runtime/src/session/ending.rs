//! How a session ends: what others could still reach is closed before the call returns, and what
//! takes time, its kernel, boxes and helper, is let go off the caller's thread.

use std::time::Duration;

use super::AgentSession;

/// A session's last work, under way; dropped, it goes on unwatched.
pub struct Ending(tokio::sync::oneshot::Receiver<()>);

impl Ending {
    /// Whether all of it was done in `limit`.
    pub async fn within(self, limit: Duration) -> bool {
        tokio::time::timeout(limit, self.0).await.is_ok()
    }

    pub(crate) fn done(&mut self) -> bool {
        !matches!(
            self.0.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        )
    }
}

impl AgentSession {
    /// Ends the session for good: nothing it held outside memory is left.
    pub fn retire(&self) -> Ending {
        self.let_go(true)
    }

    /// Ends what the session runs, as a resume will bring it back: its boxes stop and are kept.
    pub fn unload(&self) -> Ending {
        self.let_go(false)
    }

    /// Incident: the kernel pump's monitor task owns the tokio Child, so a dropped session
    /// leaks its IPython process. Every path that retires a session calls this.
    fn let_go(&self, closed: bool) -> Ending {
        let (done, ending) = tokio::sync::oneshot::channel();
        let ending = Ending(ending);
        if self.shared.retired.send_replace(true) {
            return ending;
        }
        crate::plan::cache::let_go();
        crate::testing::retire(self.shared.job_owner);
        crate::debug::retire(self.shared.job_owner);
        for report in yi_tools::jobs::registry().retire(self.shared.job_owner) {
            let _settled_once = self.tasks().settle_job(&report);
        }
        let _the_shells_this_session_was_holding_will_never_report_their_own_end =
            self.tasks().settle_open(
                &yi_types::task::TaskKind::Shell,
                yi_types::task::TaskOutcome::Killed,
            );
        self.tasks().release();
        let id = (self.store()).map(|store| yi_session::lock_session(&store).metadata().id.clone());
        if let Some(id) = &id {
            crate::handoff::forget(id);
        }
        let parked = self
            .place
            .get()
            .map(|place| place.park(id.as_deref().filter(|_| !closed)));
        let kept = (id.as_deref().filter(|_| closed)).and_then(crate::place::forget);
        // Invariant: nothing here asks the lane, whose lock a landing holds for as long as it pushes.
        let leaving = id.as_deref().map(crate::lane::leaving::Leaving::new);
        let lane = self.lane().map(|lane| (leaving, lane));
        let (kernel, broker) = (self.kernel_service(), self.secret_broker.clone());
        let work = async move {
            // Incident: a lane handed back on the caller's thread waited there for the pool's lock,
            // which a landing held, and every session of the folder stood still meanwhile.
            let handed_back = tokio::task::spawn_blocking(move || {
                let _kept = lane.map(|(_leaving, lane)| lane.release());
            });
            if let Some(kernel) = kernel {
                kernel.dispose().await;
            }
            let blocking = tokio::task::spawn_blocking(move || {
                broker.end();
                if let Some(parked) = parked {
                    parked.rest();
                }
                drop(kept);
            });
            let _panicked = tokio::join!(blocking, handed_back);
            drop(done);
        };
        match super::run::reactor(&self.shared) {
            Some(handle) => drop(handle.spawn(work)),
            None => {
                // Incident: a session built off-runtime still owns an IPython Child; a throwaway
                // runtime disposes it so retire never skips the pump.
                let ending = std::thread::Builder::new().spawn(move || {
                    if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    {
                        runtime.block_on(work);
                    }
                });
                if let Err(error) = ending {
                    eprintln!("warning: a session's kernel was ended with no save: {error}");
                }
            }
        }
        ending
    }
}
