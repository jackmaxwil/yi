//! Kernels sleep on their own: once idle with a save that holds every name, or, while the host
//! runs short of memory or open files, the longest idle first. The next cell boots one again.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::Duration;

use super::KernelService;

pub const CLEANUP_AFTER: Duration = Duration::from_secs(600);
/// Invariant: a kernel between two cells of one turn is not idle, so reclaim waits this long.
pub const RECLAIM_AFTER: Duration = Duration::from_secs(60);
pub const TICK: Duration = Duration::from_secs(15);
const MEMORY_FLOOR_PERCENT: u64 = 20;
const FILES_CEILING_PERCENT: u64 = 75;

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

/// Which of `idle` (how long, and whether nothing is lost; `None` is busy) go this pass: each one
/// past cleanup with nothing to lose and, while short, one more, lossless first, longest idle first.
pub fn cleanup_after() -> Duration {
    static AFTER: OnceLock<Duration> = OnceLock::new();
    *AFTER.get_or_init(|| {
        let set = std::env::var(yi_types::IDLE_UNLOAD_VAR).ok();
        set.and_then(|ms| ms.parse().ok())
            .map_or(CLEANUP_AFTER, Duration::from_millis)
    })
}

pub fn chosen(idle: &[Option<(Duration, bool)>], short: bool) -> Vec<usize> {
    let idle: Vec<(usize, Duration, bool)> = (idle.iter().enumerate())
        .filter_map(|(at, facts)| facts.map(|(idle, whole)| (at, idle, whole)))
        .collect();
    let mut picked: Vec<usize> = (idle.iter())
        .filter(|(_, idle, whole)| *whole && *idle >= cleanup_after())
        .map(|(at, ..)| *at)
        .collect();
    let next = (idle.iter())
        .filter(|(at, idle, _)| short && *idle >= RECLAIM_AFTER && !picked.contains(at))
        .max_by_key(|(_, idle, whole)| (*whole, *idle));
    picked.extend(next.map(|(at, ..)| *at));
    picked
}

pub async fn run() {
    loop {
        tokio::time::sleep(TICK).await;
        let short = tokio::task::spawn_blocking(short_now)
            .await
            .unwrap_or(false);
        SHORT.store(short, Ordering::Relaxed);
        pass(short).await;
    }
}

pub(crate) async fn pass(short: bool) {
    let kernels: Vec<Arc<KernelService>> = {
        let held = KERNELS.lock().unwrap_or_else(PoisonError::into_inner);
        held.iter().filter_map(Weak::upgrade).collect()
    };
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
    let files = files_used_percent().is_none_or(|used| used > FILES_CEILING_PERCENT);
    files || memory_free_percent().is_some_and(|free| free < MEMORY_FLOOR_PERCENT)
}

/// `None` when the descriptor table cannot even be listed, which is itself the shortage.
fn files_used_percent() -> Option<u64> {
    let open = u64::try_from(std::fs::read_dir("/dev/fd").ok()?.count()).ok()?;
    let limit = rustix::process::getrlimit(rustix::process::Resource::Nofile).current;
    Some(limit.map_or(0, |limit| open.saturating_mul(100) / limit.max(1)))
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
