//! When a kernel may stop, what ends with it, and who waits for a cell that still uses it.
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use yi_kernel::client::{ExecuteError, KernelEnd, KernelManager};
use yi_tools::CancelFlag;

use super::KernelService;
use super::lifecycle::Loses;

/// What a kernel's end still needs of a worker's time once its save is done: its programs ended,
/// its host side let go, and the process's own last steps.
const AFTER_SAVE: std::time::Duration = std::time::Duration::from_secs(5);
/// Esc is seen within this.
const STOP_LOOK: std::time::Duration = std::time::Duration::from_millis(100);

/// Who may stop a boot: the cell that waits for it, or whoever ends the kernel.
pub(super) struct BootStop<'a> {
    ends: &'a AtomicU64,
    began: u64,
    cancelled: Option<&'a CancelFlag>,
    /// What the boot's own waits read: a boot for nobody in particular waits for nothing.
    pub(super) no_wait: CancelFlag,
}

impl<'a> BootStop<'a> {
    pub(super) fn new(ends: &'a AtomicU64, cancelled: Option<&'a CancelFlag>) -> Self {
        Self {
            ends,
            began: ends.load(Ordering::SeqCst),
            cancelled,
            no_wait: cancelled.cloned().unwrap_or_else(|| Arc::new(|| true)),
        }
    }

    pub(super) fn ended(&self) -> bool {
        self.ends.load(Ordering::SeqCst) != self.began
    }

    pub(super) fn cancelled(&self) -> bool {
        self.cancelled.is_some_and(|cancelled| cancelled())
    }

    pub(super) async fn asked(&self) -> String {
        while !self.ended() && !self.cancelled() {
            tokio::time::sleep(STOP_LOOK).await;
        }
        "the kernel's start was stopped".to_owned()
    }
}

impl KernelService {
    /// How much the holder's mode lets a kernel reach now.
    pub(crate) fn openness(&self) -> Openness {
        use yi_permission::{NetworkPolicy, PermissionMode};
        let Some((broker, wall)) = &self.holder else {
            return Openness::default();
        };
        Openness {
            calls: match broker.mode() {
                PermissionMode::Ask => 0,
                PermissionMode::Auto => 1,
                PermissionMode::NoClip => 2,
                PermissionMode::Yolo => 3,
            },
            network: match broker.held_network(wall) {
                NetworkPolicy::Off => 0,
                NetworkPolicy::Allowlist => 1,
                NetworkPolicy::Public => 2,
                NetworkPolicy::Open => 3,
            },
            unfenced: u8::from(self.fence.is_none() || !self.fenced()),
        }
    }

    pub(super) fn fenced(&self) -> bool {
        use yi_permission::PermissionMode::{Auto, Yolo};
        (self.holder.as_ref()).is_none_or(|(broker, _)| !matches!(broker.mode(), Auto | Yolo))
    }

    /// Idle time (no cell, host request or job) and what stopping it would lose.
    fn idle_in(&self, slot: &Option<Arc<KernelManager>>) -> Option<(std::time::Duration, Loses)> {
        let cells = self.cells.load(std::sync::atomic::Ordering::SeqCst);
        if cells > 0 || self.registry.as_ref().is_some_and(|host| host.busy()) {
            return None;
        }
        let kernel = slot.as_ref()?;
        let loses = match self.registry.as_ref() {
            Some(host) if host.runs_programs() => Loses::Programs,
            _ if kernel.unsaved() => Loses::Names,
            _ => Loses::Nothing,
        };
        Some((kernel.idle_for()?, loses))
    }

    pub(crate) fn idle(&self) -> Option<(std::time::Duration, Loses)> {
        self.idle_in(&*self.manager.try_lock().ok()?)
    }

    /// Notes what the kernel's own Python has started, which its end is then sure to find.
    pub(crate) async fn look(&self) {
        let pid = (self.manager.try_lock().ok()).and_then(|slot| slot.as_ref()?.pid());
        if let (Some(pid), Some(host)) = (pid, self.registry.clone()) {
            let _looked = tokio::task::spawn_blocking(move || host.look(pid)).await;
        }
    }

    /// Every end of a kernel but its own: what waits on its behalf is answered, it is saved and
    /// stopped, and then what it held on the host is let go.
    pub(super) async fn end(&self, kernel: Option<Arc<KernelManager>>, end: KernelEnd) {
        if let (KernelEnd::Stopped(why), Ok(mut slot)) = (&end, self.why.lock()) {
            *slot = Some(why.clone());
        }
        let host = Arc::clone(&self.options.host);
        host.closing(&end);
        if let Some(kernel) = kernel {
            let save = crate::stop::left().map_or(yi_kernel::SAVE_LIMIT, |left| {
                left.saturating_sub(AFTER_SAVE).min(yi_kernel::SAVE_LIMIT)
            });
            kernel.dispose_within(save).await;
            if let (Some(why), Some(save)) = (kernel.save_fault(), kernel.snapshot_path()) {
                crate::kernel_bootstrap::leave_unsaved(save, &why);
            }
        }
        let _let_go = tokio::task::spawn_blocking(move || host.retire(&end)).await;
    }

    /// Saves then stops the kernel if still idle `min`, with a whole save unless `lossy`.
    pub async fn sleep_if(&self, min: std::time::Duration, lossy: bool) -> bool {
        let mut slot = self.manager.lock().await;
        let due = self.idle_in(&slot);
        if !due.is_some_and(|(idle, loses)| idle >= min && (loses == Loses::Nothing || lossy)) {
            return false;
        }
        // Invariant: disposed under the slot's lock, so a cell waiting to boot restores from the
        // finished save rather than from one still being written.
        let why = "it had been idle and went to sleep".to_owned();
        self.end(slot.take(), KernelEnd::Stopped(why)).await;
        drop(slot);
        // Incident: a worker ran out of open files; a sleeping kernel's state lock was one.
        if let Ok(mut held) = self.snapshot_lock.lock() {
            *held = None;
        }
        true
    }

    /// The slot, once no cell holds a kernel this boot would replace: a cell that runs when the
    /// mode or a grant loosens finishes in the kernel it has.
    pub(super) async fn free_slot(
        &self,
        wrap: Option<&(String, Vec<String>)>,
        cancelled: &CancelFlag,
    ) -> Result<tokio::sync::MutexGuard<'_, Option<Arc<KernelManager>>>, String> {
        let mut in_use = self.in_use.subscribe();
        loop {
            let slot = self.manager.lock().await;
            let replaces =
                (slot.as_ref()).is_some_and(|kernel| kernel.is_running() && kernel.wrap() != wrap);
            if !replaces || *in_use.borrow_and_update() == 0 {
                return Ok(slot);
            }
            drop(slot);
            if cancelled() {
                return Err(ExecuteError::BusyAfterInterrupt.to_string());
            }
            let look_again = std::time::Duration::from_millis(100);
            let _changed = tokio::time::timeout(look_again, in_use.changed()).await;
        }
    }

    /// Saves and stops the kernel at once, a cell in it too; `why` is what that cell is told.
    pub async fn kill(&self, why: &str) {
        self.ends.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut restarted) = self.restarted.lock() {
            *restarted = None;
        }
        let kernel = self.manager.lock().await.take();
        self.end(kernel, KernelEnd::Stopped(why.to_owned())).await;
    }
}

/// What a mode lets a kernel reach, each part higher the more it does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Openness {
    calls: u8,
    network: u8,
    unfenced: u8,
}

impl Openness {
    /// A mode that judges fewer calls is the looser one, though its kernel has a fence: noclip
    /// after auto.
    pub(crate) fn stricter_than(self, was: Self) -> bool {
        self.calls < was.calls
            || self.network < was.network
            || (self.unfenced < was.unfenced && self.calls == was.calls)
    }
}

/// One cell's hold on the live kernel.
pub(super) struct InUse(Arc<tokio::sync::watch::Sender<usize>>);

impl InUse {
    pub(super) fn new(count: &Arc<tokio::sync::watch::Sender<usize>>) -> Self {
        count.send_modify(|held| *held = held.saturating_add(1));
        Self(Arc::clone(count))
    }
}

impl Drop for InUse {
    fn drop(&mut self) {
        self.0.send_modify(|held| *held = held.saturating_sub(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with the running cell and its jobs killed by a mode that lets more through, noclip
    /// after auto, as its kernel has a fence; or left running by one that takes something away.
    #[test]
    fn a_mode_that_lets_more_calls_through_is_looser_though_it_fences() {
        let mode = |calls, network, unfenced| Openness {
            calls,
            network,
            unfenced,
        };
        let (auto, noclip, yolo) = (mode(1, 2, 1), mode(2, 3, 0), mode(3, 3, 1));
        assert!(!noclip.stricter_than(auto));
        assert!(auto.stricter_than(noclip) && noclip.stricter_than(yolo));
        assert!(mode(2, 0, 0).stricter_than(auto), "its network was taken");
        assert!(mode(1, 2, 0).stricter_than(auto), "its paths were taken");
    }
}
