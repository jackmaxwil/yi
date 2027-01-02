//! Kernels sleep on their own: once idle with a whole save, or, while the host runs short of memory,
//! files, processes or threads, the longest idle first. The next cell boots one again.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::Duration;

use super::KernelService;

pub const CLEANUP_AFTER: Duration = Duration::from_secs(600);
/// Invariant: a kernel between two cells of one turn is not idle, so reclaim waits this long.
pub const RECLAIM_AFTER: Duration = Duration::from_secs(60);
pub const TICK: Duration = Duration::from_secs(15);
const MEMORY_FLOOR_PERCENT: u64 = 20;
/// Of open files, and of the processes and threads one person may have.
const CEILING_PERCENT: u64 = 75;

static KERNELS: Mutex<Vec<Weak<KernelService>>> = Mutex::new(Vec::new());
static SHORT: AtomicBool = AtomicBool::new(false);

pub(crate) fn enroll(kernel: &Arc<KernelService>) {
    let mut kernels = KERNELS.lock().unwrap_or_else(PoisonError::into_inner);
    kernels.retain(|held| held.strong_count() > 0);
    kernels.push(Arc::downgrade(kernel));
}

pub fn host_short() -> bool {
    SHORT.load(Ordering::Relaxed)
}

/// What stopping a kernel would lose, the worst first. A program its Python started, a dev server,
/// is somebody's work going on, which a save does not hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Loses {
    Programs,
    Names,
    Nothing,
}

pub fn cleanup_after() -> Duration {
    static AFTER: OnceLock<Duration> = OnceLock::new();
    *AFTER.get_or_init(|| {
        let set = std::env::var(yi_types::IDLE_UNLOAD_VAR).ok();
        set.and_then(|ms| ms.parse().ok())
            .map_or(CLEANUP_AFTER, Duration::from_millis)
    })
}

/// Which of `idle` (how long, and what is lost; `None` is busy) go this pass: each one past cleanup
/// with nothing to lose and, while short, one more, the least lost first, then the longest idle.
pub fn chosen(idle: &[Option<(Duration, Loses)>], short: bool) -> Vec<usize> {
    let idle: Vec<(usize, Duration, Loses)> = (idle.iter().enumerate())
        .filter_map(|(at, facts)| facts.map(|(idle, loses)| (at, idle, loses)))
        .collect();
    let mut picked: Vec<usize> = (idle.iter())
        .filter(|(_, idle, loses)| *loses == Loses::Nothing && *idle >= cleanup_after())
        .map(|(at, ..)| *at)
        .collect();
    let next = (idle.iter())
        .filter(|(at, idle, _)| short && *idle >= RECLAIM_AFTER && !picked.contains(at))
        .max_by_key(|(_, idle, loses)| (*loses, *idle));
    picked.extend(next.map(|(at, ..)| *at));
    picked
}

pub async fn run() {
    loop {
        tokio::time::sleep(TICK).await;
        yi_ai::request::close_idle();
        let (tell, told) = tokio::sync::oneshot::channel();
        let look = move || tell.send(short_now() && !crate::lsp_service::end_idle(RECLAIM_AFTER));
        // Invariant: tokio's own pool panics where no thread can start, which is the shortage.
        let looking = std::thread::Builder::new().spawn(look);
        let short = looking.is_err() || told.await.unwrap_or(false);
        SHORT.store(short, Ordering::Relaxed);
        pass(short).await;
    }
}

/// For a process with no [`run`]: looks on a thread of its own, and [`host_short`] tells it later.
pub fn look_soon() {
    let looking = std::thread::Builder::new()
        .spawn(|| SHORT.store(short_now(), Ordering::Relaxed))
        .is_ok();
    SHORT.fetch_or(!looking, Ordering::Relaxed);
}

/// Forgets what the last look said, which is old once nothing looks.
pub fn not_short() {
    SHORT.store(false, Ordering::Relaxed);
}

pub(crate) async fn pass(short: bool) {
    let kernels: Vec<Arc<KernelService>> = {
        let held = KERNELS.lock().unwrap_or_else(PoisonError::into_inner);
        held.iter().filter_map(Weak::upgrade).collect()
    };
    for kernel in &kernels {
        kernel.look().await;
    }
    let idle: Vec<_> = kernels.iter().map(|kernel| kernel.idle()).collect();
    for at in chosen(&idle, short) {
        if let Some(kernel) = kernels.get(at) {
            let _a_cell_that_came_first_keeps_it = kernel.sleep_if(RECLAIM_AFTER, short).await;
        }
    }
}

impl crate::subagent::SubagentHost {
    /// A finished child's kernel counts: dropping the family's sessions would stop it unsaved.
    pub fn family_awake(&self) -> bool {
        let kernels = self.options.family_live.lock();
        kernels
            .values()
            .filter_map(Weak::upgrade)
            .any(|kernel| kernel.awake())
    }
}

fn short_now() -> bool {
    [files_used_percent(), tasks_used_percent()]
        .iter()
        .any(|used| used.is_none_or(|used| used > CEILING_PERCENT))
        || memory_free_percent().is_some_and(|free| free < MEMORY_FLOOR_PERCENT)
}

/// `None` when the descriptor table cannot even be listed, which is itself the shortage.
fn files_used_percent() -> Option<u64> {
    let open = u64::try_from(std::fs::read_dir("/dev/fd").ok()?.count()).ok()?;
    let limit = rustix::process::getrlimit(rustix::process::Resource::Nofile).current;
    Some(limit.map_or(0, |limit| open.saturating_mul(100) / limit.max(1)))
}

/// This person's processes, on Linux each with its threads, and what the container allows; `None`
/// when they cannot even be listed.
fn tasks_used_percent() -> Option<u64> {
    let me = rustix::process::geteuid().as_raw();
    let limit = rustix::process::getrlimit(rustix::process::Resource::Nproc).current;
    let used = if cfg!(target_os = "linux") {
        use std::os::unix::fs::MetadataExt as _;
        let mine = (std::fs::read_dir("/proc").ok()?.flatten())
            .filter(|entry| entry.metadata().is_ok_and(|entry| entry.uid() == me))
            .filter_map(|entry| std::fs::read_dir(entry.path().join("task")).ok());
        mine.map(Iterator::count).sum()
    } else {
        let mut count = yi_tools::keyless_command("sh");
        count.args(["-c", &format!("ps -U {me} -o pid= | wc -l")]);
        // Only a listing that cannot start is the shortage; a slow one says nothing.
        let listed = yi_tools::run_captured_until(count, None, None, TICK, 1024).ok()?;
        listed.stdout.trim().parse().unwrap_or(0)
    };
    let percent = |used: u64, limit: u64| used.saturating_mul(100) / limit.max(1);
    let pids = |file: &str| -> Option<u64> {
        let text = std::fs::read_to_string(format!("/sys/fs/cgroup/pids.{file}")).ok()?;
        text.trim().parse().ok()
    };
    let boxed = (pids("current").zip(pids("max"))).map_or(0, |(used, max)| percent(used, max));
    let used = u64::try_from(used).ok()?;
    Some(limit.map_or(0, |limit| percent(used, limit)).max(boxed))
}

fn memory_free_percent() -> Option<u64> {
    if let Ok(text) = std::fs::read_to_string("/proc/meminfo") {
        let kib = |key: &str| -> Option<u64> {
            let line = text.lines().find_map(|line| line.strip_prefix(key))?;
            line.trim().trim_end_matches("kB").trim().parse().ok()
        };
        let total = kib("MemTotal:")?.max(1);
        return Some(kib("MemAvailable:")?.saturating_mul(100) / total);
    }
    let level = crate::node::run("sysctl", &["-n", "kern.memorystatus_level"], TICK).ok()?;
    level.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    /// Dies with a count that never reads, which calls every host short and puts each idle kernel
    /// to sleep.
    #[test]
    fn the_processes_of_this_host_are_counted() {
        assert!(super::tasks_used_percent().is_some());
    }
}
