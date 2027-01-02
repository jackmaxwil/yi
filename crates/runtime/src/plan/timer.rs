use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::Notify;
use yi_types::plan::doc::{Plan, PlanId, PlanState, TodoLabel, TodoState};

use super::ops::PlanEngine;
use crate::family::{MemberView, StuckLatch};
use crate::subagent::NoticeFn;

/// With no due time registered the loop still wakes this often, since the stuck job and the
/// dispatch backstop run on every wake.
const IDLE_POLL: Duration = Duration::from_secs(60);

pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;
pub type Children = Arc<dyn Fn() -> Vec<MemberView> + Send + Sync>;
pub type Owned = Arc<dyn Fn() -> Vec<PlanId> + Send + Sync>;
pub type Arm =
    Arc<dyn Fn(&[(PlanId, Vec<TodoLabel>)], &[crate::schedule::clock::Wait]) + Send + Sync>;

/// The plan's host timer: each wake runs the lease job, the stuck job and the dispatch backstop.
/// A blocked todo's wait is a channel subscription, never this loop's (D287).
pub struct PlanTimer {
    engine: Arc<PlanEngine>,
    clock: Clock,
    due: Arc<Due>,
    /// A backstop tick in flight; the loop never waits on it, and the tick never wakes the loop
    /// when it ends, since a stored permit would run the next tick at once: a spin.
    ticking: AtomicBool,
    children: Option<(Children, Arc<NoticeFn>)>,
    latch: Mutex<StuckLatch>,
    owned: Option<Owned>,
    arm: Option<Arm>,
}

impl PlanTimer {
    pub fn new(engine: Arc<PlanEngine>) -> Self {
        Self {
            engine,
            clock: Arc::new(Instant::now),
            due: Arc::default(),
            ticking: AtomicBool::new(false),
            children: None,
            latch: Mutex::new(StuckLatch::default()),
            owned: None,
            arm: None,
        }
    }

    pub fn with_arm(mut self, arm: Arm) -> Self {
        self.arm = Some(arm);
        self
    }

    pub fn with_owned(mut self, owned: Owned) -> Self {
        self.owned = Some(owned);
        self
    }

    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    /// The stuck job's source and its notice path: the running children as their records
    /// show them, and the host's lifecycle notice that wakes the parent.
    pub fn with_children(mut self, children: Children, notice: Arc<NoticeFn>) -> Self {
        self.children = Some((children, notice));
        self
    }

    pub fn wake_at(&self, due: Instant) {
        self.due.wake_at(due);
    }

    pub fn due_times(&self) -> usize {
        self.due.due_times()
    }

    /// The backstop: starts the ready todos of the roots this session owns, and arms their waits.
    pub fn tick(&self, now: Instant) {
        self.due.take_due(now);
        let Some(owned) = &self.owned else {
            return;
        };
        let roots = owned();
        self.engine.dispatch_ready_in(&roots);
        let Some(arm) = &self.arm else {
            return;
        };
        let store = self.engine.store();
        let active = |id: &PlanId| {
            store
                .read(id)
                .ok()
                .filter(|plan| plan.state == PlanState::Active)
        };
        let (mut waits, mut scanned) = (Vec::new(), Vec::new());
        for root in roots.iter().filter_map(active) {
            let subs: Vec<Plan> = root
                .todos
                .iter()
                .filter_map(|todo| active(todo.subplan.as_ref()?))
                .collect();
            for plan in std::iter::once(&root).chain(&subs) {
                let mut blocked = Vec::new();
                for todo in &plan.todos {
                    if let TodoState::Blocked { on, .. } = &todo.state {
                        waits.push((Some(plan.id.clone()), todo.label.clone(), on.clone()));
                        blocked.push(todo.label.clone());
                    }
                }
                scanned.push((plan.id.clone(), blocked));
            }
        }
        arm(&scanned, &waits);
    }

    /// The stuck job: one `[child <name> stuck: <note>]` per episode, from the records the
    /// loop already writes (D165). Returns the notices it sent.
    pub fn watch(&self) -> Vec<String> {
        let Some((children, notice)) = &self.children else {
            return Vec::new();
        };
        let views = children();
        let Ok(mut latch) = self.latch.lock() else {
            return Vec::new();
        };
        let notices = latch.notices(&views);
        drop(latch);
        for text in &notices {
            notice(text, None);
        }
        notices
    }

    /// One wake: the stuck job and the backstop each on a blocking thread the loop does not
    /// wait for, so a slow tick never delays a stuck check and neither stalls the reactor.
    fn wake_once(self: &Arc<Self>) {
        let now = (self.clock)();
        let watching = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            watching.watch();
        });
        if self.ticking.swap(true, Ordering::SeqCst) {
            // The due times stay armed for the tick that follows the one in flight.
            return;
        }
        // Taken on the loop's thread before the tick is spawned, so the next sleep never
        // reads a due time the tick has not cleared yet.
        self.due.take_due(now);
        let ticking = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            ticking.tick(now);
            ticking.ticking.store(false, Ordering::SeqCst);
        });
    }
}

/// Runs until `gone`, its session's end: what it reads holds the session's whole family.
pub fn spawn(timer: Arc<PlanTimer>, gone: impl Future<Output = ()> + Send + 'static) {
    let (due, clock) = (Arc::clone(&timer.due), Arc::clone(&timer.clock));
    let pump = due.pump(clock, move || {
        timer.wake_once();
        true
    });
    tokio::spawn(async move {
        tokio::select! {
            () = pump => {}
            () = gone => {}
        }
    });
}

/// A due-time pump: the times registered from outside and the loop that runs its caller's job
/// after each of them, or after [`IDLE_POLL`] with none registered.
#[derive(Default)]
pub struct Due {
    /// Every due time registered from outside, each cleared once its job has run: an earlier
    /// registration never forgets a later one.
    due_at: Mutex<BTreeSet<Instant>>,
    /// Stores one permit, so a `notify_one` before the loop parks is not lost.
    wake: Notify,
}

impl Due {
    /// Registers a due time; one earlier than every other registered interrupts the loop's
    /// sleep. Later ones are kept for their own turn.
    pub fn wake_at(&self, due: Instant) {
        let earliest = match self.due_at.lock() {
            Ok(mut dues) => {
                let earliest = dues.first().is_none_or(|first| due < *first);
                dues.insert(due);
                earliest
            }
            Err(_) => false,
        };
        if earliest {
            self.wake.notify_one();
        }
    }

    /// The registered due times still to come.
    pub fn due_times(&self) -> usize {
        self.due_at.lock().map(|dues| dues.len()).unwrap_or(0)
    }

    /// The registered due times that have come are taken by the job that serves them; a wake
    /// that finds a job still in flight leaves them armed for the next one.
    pub(crate) fn take_due(&self, now: Instant) {
        if let Ok(mut dues) = self.due_at.lock() {
            dues.retain(|due| *due > now);
        }
    }

    fn next_wake(&self, now: Instant) -> Duration {
        self.due_at
            .lock()
            .ok()
            .and_then(|dues| dues.first().copied())
            .map_or(IDLE_POLL, |due| {
                due.saturating_duration_since(now).min(IDLE_POLL)
            })
    }

    /// The loop runs off the wall clock, not off turns; the sleep is raced against the `Notify`,
    /// so an earlier due time registered mid-sleep runs at its own time (section 7.4). It ends
    /// the first time `job` answers false.
    pub async fn pump(self: Arc<Self>, clock: Clock, mut job: impl FnMut() -> bool) {
        loop {
            let wake = self.next_wake(clock()).max(Duration::from_secs(1));
            tokio::select! {
                () = tokio::time::sleep(wake) => {}
                () = self.wake.notified() => {}
            }
            if !job() {
                return;
            }
        }
    }
}
