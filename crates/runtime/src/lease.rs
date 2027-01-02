//! A child's lease: drawn from its parent at spawn, revoked with a grace, and repossessed with
//! a record that lands before the child's own record is released (plan section 7.4, D215).
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use yi_types::lease::{
    Disposition, Lease, LeaseExtension, LeaseRecord, ParentClose, Repossession, Returned,
    Revocation,
};
use yi_types::mail::Kind;
use yi_types::message::AgentMessage;
use yi_types::plan::op::Choice;
use yi_types::subagent::ChildExit;

use crate::args::Args;
use crate::mail::Draft;
use crate::plan::timer::Due;
use crate::subagent::{ChildRecord, Children, PARENT_NAME, Step, SubagentHost};

pub(crate) const LEASE_ENTRY: &str = "lease";
/// What a parent keeps of its own clock to settle and record the children it outlives.
pub const CLEANUP_GRACE_MS: u64 = 30_000;
pub const MIN_INHERITED_WORK_MS: u64 = 60_000;
/// How long a stopped run may take to go idle before its repossession is left pending.
const JOIN_MS: u64 = 10_000;
/// Why [`SubagentHost::close`] revokes, which no one asked of the child itself.
const CLOSED: &str = "the parent closed";
/// Invariant: an exiting shell outwaits a full join plus its settle, or the repossession drops.
pub const SHUTDOWN_GRACE: Duration = Duration::from_millis(JOIN_MS + 5_000);

pub(crate) async fn off_executor<T: Send + 'static>(
    method: &str,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let client = crate::kernel::client::current();
    tokio::task::spawn_blocking(move || crate::kernel::client::as_client(client, work))
        .await
        .map_err(|error| format!("{method} task failed: {error}"))?
}

pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;
pub type Timer = Arc<dyn Fn(Duration) + Send + Sync>;

/// What this host itself holds, which is all its children can draw on.
#[derive(Default)]
pub(crate) struct Grant {
    pub(crate) wall: crate::wall::Wall,
    tokens: Option<u64>,
    spent: u64,
    clock: Option<Clock>,
    timer: Option<Timer>,
    /// The journal is read for revocations a restart interrupted once, on the first expiry.
    resumed: bool,
}

/// What a spawn asks of its parent's lease.
pub(crate) struct Ask {
    deadline_ms: Option<u64>,
    pub(crate) tokens: Option<u64>,
    pub(crate) parent_close: ParentClose,
}

impl Ask {
    pub(crate) fn from_kwargs(kwargs: &Map<String, Value>) -> Result<Self, String> {
        let number = |key: &str| match kwargs.get(key).filter(|value| !value.is_null()) {
            None => Ok(None),
            Some(value) => value
                .as_u64()
                .filter(|asked| *asked > 0)
                .map(Some)
                .ok_or_else(|| format!("rlm.run {key} must be a positive whole number")),
        };
        let parent_close = match kwargs.get("parent_close").filter(|value| !value.is_null()) {
            None => ParentClose::default(),
            Some(asked) => {
                let named = |name: &str| json!({"policy": name});
                let policy = asked.as_str().map_or_else(|| asked.clone(), named);
                if policy["policy"] == "abandon" {
                    return Err("parent_close \"abandon\" is refused: nothing owns an orphan's address, budget, inbox, artifacts and deadline until a supervisor exists. Use \"terminate\" or \"request_cancel\"".to_owned());
                }
                serde_json::from_value(policy)
                    .map_err(|error| format!("parent_close {asked}: {error}"))?
            }
        };
        Ok(Self {
            deadline_ms: number("deadline_s")?.map(|seconds| seconds.saturating_mul(1_000)),
            tokens: number("tokens")?,
            parent_close,
        })
    }
}

impl SubagentHost {
    /// Walls only shrink: a child's is its own under everything this host is walled by.
    pub(crate) fn wall_for(
        &self,
        kwargs: &Map<String, Value>,
    ) -> Result<crate::wall::Wall, String> {
        let grant = self.grant.lock().map_err(|_| "lease state poisoned")?;
        let wall = crate::wall::Wall::from_kwargs(kwargs, &self.options.cwd)?;
        wall.under(&grant.wall)
            .map_err(|refused| refused.to_string())
    }

    /// Invariant: a poisoned grant still yields the wall it guards; a default would remove it.
    pub(crate) fn held_wall(&self) -> crate::wall::Wall {
        let grant = self.grant.lock();
        let grant = grant.unwrap_or_else(std::sync::PoisonError::into_inner);
        grant.wall.clone()
    }

    /// The wall and tokens this host was itself granted; a root holds neither.
    pub fn set_grant(&self, wall: crate::wall::Wall, tokens: Option<u64>) {
        if let Ok(mut grant) = self.grant.lock() {
            grant.wall = wall;
            grant.tokens = tokens;
        }
    }

    /// The lease clock in epoch milliseconds, and where a grace's due time is registered:
    /// the probe loop's `wake_at`, so an earlier due time interrupts its sleep.
    pub fn set_lease_clock(&self, clock: Option<Clock>, timer: Option<Timer>) {
        if let Ok(mut grant) = self.grant.lock() {
            grant.clock = clock.or(grant.clock.take());
            grant.timer = timer.or(grant.timer.take());
        }
    }

    pub(crate) fn lease_now(&self) -> u64 {
        let clock = self.grant.lock().ok().and_then(|grant| grant.clock.clone());
        clock.map_or_else(yi_session::now_ms, |clock| clock())
    }

    pub(crate) fn schedule_deadline(&self, deadline_ms: Option<u64>) {
        if let Some(ends) = deadline_ms {
            self.arm_timer(ends.saturating_sub(self.lease_now()));
        }
    }

    fn arm_timer(&self, ms: u64) {
        let timer = self.grant.lock().ok().and_then(|grant| grant.timer.clone());
        if let Some(timer) = timer {
            timer(Duration::from_millis(ms));
        }
    }

    pub fn set_deadline(&self, ends: Option<std::time::Instant>) {
        self.follow_deadline(Arc::new(move || ends));
    }

    pub(crate) fn follow_deadline(&self, ends: crate::session::deadline::RunEnds) {
        if let Ok(mut slot) = self.deadline.lock() {
            *slot = Some(ends);
        }
    }

    pub fn deadline(&self) -> Option<std::time::Instant> {
        let ends = self.deadline.lock().ok()?.clone()?;
        ends()
    }

    /// Invariant: a lease is drawn, never minted: an ask past what this host holds is refused
    /// with both numbers, never clamped. Runs under the roster lock, so no token is drawn twice.
    pub(crate) fn draw(&self, children: &Children, name: &str, ask: &Ask) -> Result<Lease, String> {
        let left = self.deadline().map(|ends| {
            let remaining = ends.saturating_duration_since(Instant::now()).as_millis();
            u64::try_from(remaining).unwrap_or(u64::MAX)
        });
        if left == Some(0) {
            return Err(
                "the parent's own deadline has passed, so it has no time to lease".to_owned(),
            );
        }
        let bound = left.map(|left| left.saturating_sub(CLEANUP_GRACE_MS));
        if let (Some(asked), Some(bound)) = (ask.deadline_ms, bound)
            && asked > bound
        {
            return Err(format!(
                "deadline_s asks for {asked} ms and the parent has {bound} ms to lease ({CLEANUP_GRACE_MS} ms of its clock is kept for cleanup); nothing is clamped, ask for less"
            ));
        }
        if ask.deadline_ms.is_none()
            && let Some(bound) = bound
            && bound < MIN_INHERITED_WORK_MS
        {
            return Err(format!(
                "an inherited deadline would be {bound} ms and the parent has {} ms to lease ({CLEANUP_GRACE_MS} ms of its clock is kept for cleanup, so an inherited child needs at least {MIN_INHERITED_WORK_MS} ms); pass deadline_s up to {bound} for a shorter child",
                left.unwrap_or(0)
            ));
        }
        let now = self.lease_now();
        let grant = self.grant.lock().map_err(|_| "lease state poisoned")?;
        if let (Some(asked), Some(held)) = (ask.tokens, grant.tokens) {
            let available = held
                .saturating_sub(grant.spent)
                .saturating_sub(children.reserved());
            if asked > available {
                return Err(format!(
                    "tokens asks for {asked} and the parent has {available} of its {held} unreserved; nothing is clamped, ask for less or reap a child"
                ));
            }
        }
        Ok(Lease {
            holder: name.to_owned(),
            parent: PARENT_NAME.to_owned(),
            deadline_ms: ask
                .deadline_ms
                .or(bound)
                .map(|span| now.saturating_add(span)),
            tokens: ask.tokens,
            granted_at: now,
            revoked: None,
        })
    }

    fn journal<T: yi_types::entry::CustomRecord>(&self, record: &T) -> Result<(), String> {
        let store =
            (self.options.store)().ok_or("the parent has no transcript to journal a lease on")?;
        yi_session::lock_session(&store)
            .append_custom_record(record)
            .map(drop)
            .map_err(|error| format!("the lease journal refused the record: {error}"))
    }

    /// Invariant: the reservation comes back exactly once, as the record leaves. A turn that
    /// reported no usage is an unknown spend: the whole reservation stays spent.
    pub(crate) fn return_lease(&self, record: &ChildRecord) {
        self.journal_settled(self.settle_lease(record));
    }

    /// What of its reservation a record hands back; `None` keeps all of it.
    fn unspent(record: &ChildRecord) -> Option<u64> {
        let reserved = record.lease.tokens.filter(|tokens| *tokens > 0)?;
        let unknown = record.billable(&record.session.messages()).iter().any(
            |message| matches!(message, AgentMessage::Assistant { usage, .. } if usage.total_tokens == 0),
        );
        (!unknown).then(|| reserved.saturating_sub(record.token_count()))
    }

    /// A child's next lease in place of the one it holds. A refused ask changes nothing: the
    /// tokens it would hand back are only lent to the draw until that is made.
    pub(crate) fn redraw(
        &self,
        children: &mut Children,
        key: &str,
        ask: &Ask,
    ) -> Result<(Lease, Option<LeaseRecord>), String> {
        let gone = "the child is gone";
        let record = children.get_mut(key).ok_or(gone)?;
        let (held, name) = (record.lease.tokens, record.session_name.clone());
        let unspent = Self::unspent(record).unwrap_or(0);
        record.lease.tokens = held.map(|held| held.saturating_sub(unspent));
        let drawn = self.draw(children, &name, ask);
        let record = children.get_mut(key).ok_or(gone)?;
        record.lease.tokens = held;
        let lease = drawn?;
        let settled = self.settle_lease(record);
        record.lease = lease.clone();
        Ok((lease, settled))
    }

    /// The accounting half of [`Self::return_lease`], and all of it a caller may run under the
    /// roster lock: the line it hands back is journaled once that lock is down.
    pub(crate) fn settle_lease(&self, record: &ChildRecord) -> Option<LeaseRecord> {
        if record.lease.tokens.is_none() && record.lease.revoked.is_none() {
            return None;
        }
        let reserved = record.lease.tokens.unwrap_or(0);
        let spent = record.token_count();
        let unspent = Self::unspent(record);
        if let Ok(mut grant) = self.grant.lock() {
            grant.spent = grant
                .spent
                .saturating_add(reserved.saturating_sub(unspent.unwrap_or(0)));
        }
        // A repossession's own record already carries the lease; a second line would reopen it.
        if record.exit == Some(ChildExit::Repossessed) {
            return None;
        }
        Some(LeaseRecord::Returned(Returned {
            lease: record.lease.clone(),
            spent,
            unspent,
        }))
    }

    pub(crate) fn journal_settled(&self, settled: Option<LeaseRecord>) {
        if let Some(record) = settled {
            let _a_failed_write_never_blocks_a_reap = self.journal(&record);
        }
    }

    /// `rlm.revoke`: the revocation is journaled, then a `cancel` reaches the child, then the
    /// grace's due time is registered. The child that stops inside the grace keeps its record.
    pub fn revoke(
        &self,
        target: &str,
        grace_ms: u64,
        reason: &str,
    ) -> Result<Map<String, Value>, String> {
        let mut lease = {
            let children = self
                .children
                .lock()
                .map_err(|_| "subagent state poisoned")?;
            let key = Self::key_of(&children, target)?;
            let record = children.get(&key).ok_or("the child is gone")?;
            if record.exit.is_some() {
                return Err(format!(
                    "child \"{target}\" has already ended; reap it instead"
                ));
            }
            record.lease.clone()
        };
        lease.revoked = Some(Revocation {
            at: self.lease_now(),
            grace_ms,
            reason: reason.to_owned(),
        });
        self.journal(&LeaseRecord::Revoked(lease.clone()))?;
        let name = lease.holder.clone();
        if let Ok(mut children) = self.children.lock()
            && let Ok(key) = Self::key_of(&children, &name)
            && let Some(record) = children.get_mut(&key)
        {
            record.lease = lease;
            record.standing.stop();
            children.touch(&key, crate::family::Cause::Revoked);
        }
        let cancel = Draft::of(Kind::Cancel, reason);
        let mut reply = self.route_mail(PARENT_NAME, &name, &cancel)?;
        self.arm_timer(grace_ms);
        reply.insert("revoked".to_owned(), Value::String(name));
        reply.insert("grace_ms".to_owned(), Value::from(grace_ms));
        Ok(reply)
    }

    pub fn extend(&self, target: &str, by_ms: u64) -> Result<Map<String, Value>, String> {
        if by_ms == 0 {
            return Err("rlm.extend requires a positive by_s".to_owned());
        }
        let now = self.lease_now();
        let (key, previous, session) = {
            let children = self
                .children
                .lock()
                .map_err(|_| "subagent state poisoned")?;
            let key = Self::key_of(&children, target)?;
            let record = children.get(&key).ok_or("the child is gone")?;
            if record.exit.is_some() {
                return Err(format!(
                    "child \"{target}\" has already ended; reap it instead"
                ));
            }
            if record.remote {
                return Err(format!(
                    "child \"{target}\" runs on a remote host; rlm.extend is local only"
                ));
            }
            if record.lease.revoked.is_some() {
                return Err(format!(
                    "child \"{target}\" is revoked and cannot be extended"
                ));
            }
            if record.deadline_hit {
                return Err(format!(
                    "child \"{target}\" has already reached its deadline"
                ));
            }
            if record.session.past_last_word() {
                return Err(format!(
                    "child \"{target}\" is writing its final answer and cannot be extended"
                ));
            }
            let Some(previous) = record.lease.deadline_ms else {
                return Err(format!("child \"{target}\" has no deadline to extend"));
            };
            if previous <= now {
                return Err(format!(
                    "child \"{target}\" has already reached its deadline"
                ));
            }
            (key, previous, Arc::clone(&record.session))
        };
        let new_end = previous.saturating_add(by_ms);
        if let Some(ends) = self.deadline() {
            let left = ends.saturating_duration_since(Instant::now()).as_millis();
            let left = u64::try_from(left).unwrap_or(u64::MAX);
            let bound = now.saturating_add(left.saturating_sub(CLEANUP_GRACE_MS));
            if new_end > bound {
                return Err(format!(
                    "rlm.extend asks for deadline {new_end} ms and the parent's bound is {bound} ms ({CLEANUP_GRACE_MS} ms of its clock is kept for cleanup); nothing is clamped, ask for less"
                ));
            }
        }
        let mut lease = {
            let children = self
                .children
                .lock()
                .map_err(|_| "subagent state poisoned")?;
            children.get(&key).ok_or("the child is gone")?.lease.clone()
        };
        lease.deadline_ms = Some(new_end);
        let extension = LeaseExtension {
            lease: lease.clone(),
            at: now,
            previous_deadline_ms: previous,
            deadline_ms: new_end,
            by_ms,
        };
        self.journal(&extension)?;
        session.extend_deadline(Duration::from_millis(by_ms))?;
        if let Ok(mut children) = self.children.lock()
            && let Some(record) = children.get_mut(&key)
        {
            record.lease = lease.clone();
            children.touch(&key, crate::family::Cause::Held);
        }
        self.schedule_deadline(Some(new_end));
        let mut reply = Map::new();
        reply.insert("extended".to_owned(), Value::String(key));
        reply.insert("previous_deadline_ms".to_owned(), Value::from(previous));
        reply.insert("deadline_ms".to_owned(), Value::from(new_end));
        reply.insert("by_ms".to_owned(), Value::from(by_ms));
        Ok(reply)
    }

    /// The two ways a parent stops a child: at once, or with a grace and its work kept.
    pub(crate) fn register_stops(self: &Arc<Self>, registry: &mut crate::kernel::HostRegistry) {
        let host = Arc::clone(self);
        registry.register("rlm.interrupt", move |payload| {
            let target = payload.str_of("target").map(str::to_owned);
            let host = Arc::clone(&host);
            Box::pin(async move {
                let target = target.ok_or("rlm.interrupt requires a target")?;
                host.interrupt(&target)
            })
        });
        let host = Arc::clone(self);
        registry.register("rlm.revoke", move |payload| {
            let text = |key: &str| payload.str_of(key).map(str::to_owned);
            let (target, reason) = (text("target"), text("reason").unwrap_or_default());
            let grace = payload.u64_of("grace_ms");
            let host = Arc::clone(&host);
            Box::pin(async move {
                let target = target.ok_or("rlm.revoke requires a target")?;
                host.revoke(
                    &target,
                    grace.unwrap_or(yi_types::lease::DEFAULT_GRACE_MS),
                    &reason,
                )
            })
        });
        let host = Arc::clone(self);
        registry.register("rlm.extend", move |payload| {
            let target = payload.str_of("target").map(str::to_owned);
            let by_ms = payload.u64_of("by_ms");
            let host = Arc::clone(&host);
            Box::pin(async move {
                let target = target.ok_or("rlm.extend requires a target")?;
                let by_ms = by_ms.ok_or("rlm.extend requires by_s")?;
                host.extend(&target, by_ms)
            })
        });
    }

    /// The parent is closing: every live child is revoked under its own `parent_close`.
    pub fn close(&self) -> Vec<String> {
        self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
        let live: Vec<(String, u64)> = self
            .children
            .lock()
            .map(|mut children| {
                // An idle service has no run to revoke; the close still ends it for good.
                children.values_mut().for_each(|record| {
                    record.standing.stop();
                    if record.exit.is_none() {
                        record.error = Some(super::subagent::PARENT_CLOSED.to_owned());
                    }
                });
                children
                    .values()
                    .filter(|record| record.exit.is_none() && record.lease.revoked.is_none())
                    .map(|record| (record.session_name.clone(), record.parent_close.grace_ms()))
                    .collect()
            })
            .unwrap_or_default();
        live.into_iter()
            .filter_map(|(name, grace)| {
                self.revoke(&name, grace, CLOSED).ok()?;
                if grace == 0 {
                    let at = self.lease_now();
                    self.settle_repossessed(&name, at).ok()?;
                }
                Some(name)
            })
            .collect()
    }

    /// The timer's job, run on every wake of the probe loop: each revoked child whose grace is
    /// over and whose run has not ended is repossessed. A pending one is tried again.
    pub async fn expire(self: &Arc<Self>) -> Vec<String> {
        let now = self.lease_now();
        self.expire_by(now, false).await
    }

    /// The process is exiting: every live child ends now, since no one serves a grace after it. One
    /// that was not revoked before was only interrupted, and runs on at a plain follow-up.
    pub async fn end(self: &Arc<Self>) -> Vec<String> {
        let _revoked = self.close();
        let ended = self.expire_by(u64::MAX, true).await;
        self.let_go().await;
        ended
    }

    /// [`Self::end`] as one family of several; named, as it ends its own children the same way.
    fn ended(self: Arc<Self>) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move { drop(self.end().await) })
    }

    /// What a closed parent still owes: each live child its grace, then the end of all its
    /// children held. Holds this host until then, since the grace's timer does not.
    pub async fn finish(self: Arc<Self>) {
        let now = self.lease_now();
        let live = |children: &Children| -> Option<u64> {
            let live = children.values().filter(|record| record.exit.is_none());
            live.map(|record| record.lease.revoked.as_ref().map_or(now, Revocation::due))
                .max()
        };
        let longest = self
            .children
            .lock()
            .ok()
            .and_then(|children| live(&children));
        if let Some(longest) = longest {
            let grace = Duration::from_millis(longest.saturating_sub(now));
            let limit = grace.saturating_add(SHUTDOWN_GRACE);
            let _one_that_will_not_stop_is_let_go = tokio::time::timeout(limit, async {
                while self
                    .children
                    .lock()
                    .is_ok_and(|children| live(&children).is_some())
                {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            })
            .await;
        }
        self.let_go().await;
    }

    /// Ends what every child left: its session, its container and its own children. Invariant: the
    /// records go too, since a child may hold this host and a tree goes back as its record drops.
    async fn let_go(&self) {
        let left: Vec<super::subagent::ChildRecord> = (self.children.lock())
            .map(|mut children| children.drain().map(|(_, record)| record).collect())
            .unwrap_or_default();
        for record in &left {
            self.retire_child(&record.session);
        }
        let mut families = tokio::task::JoinSet::new();
        for record in &left {
            let family = record.family.as_ref().and_then(std::sync::Weak::upgrade);
            family.map(|family| families.spawn(family.ended()));
        }
        while families.join_next().await.is_some() {}
        let dropped = tokio::task::spawn_blocking(move || drop(left));
        let _panicked = dropped.await;
        let endings = self
            .endings
            .lock()
            .map(|mut held| std::mem::take(&mut *held));
        for ending in endings.unwrap_or_default() {
            let _what_is_late_goes_on = ending.within(SHUTDOWN_GRACE).await;
        }
    }

    async fn expire_by(self: &Arc<Self>, now: u64, together: bool) -> Vec<String> {
        let first = self
            .grant
            .lock()
            .is_ok_and(|mut grant| !std::mem::replace(&mut grant.resumed, true));
        if first && let Err(reason) = self.resume_revocations() {
            (self.options.notice)(&format!("[lease resume refused: {reason}]"), None);
        }
        let (due, deadline_due): (Vec<(String, ChildExit)>, Vec<String>) = self
            .children
            .lock()
            .map(|children| {
                let mut due = Vec::new();
                let mut deadlines = Vec::new();
                for (key, record) in children.iter() {
                    if record.exit.is_some() {
                        continue;
                    }
                    if let Some(revoked) = record.lease.revoked.as_ref() {
                        if revoked.due() <= now {
                            let exit = match together && revoked.reason == CLOSED {
                                true => ChildExit::Interrupted,
                                false => ChildExit::Repossessed,
                            };
                            due.push((key.clone(), exit));
                        }
                        continue;
                    }
                    if record.deadline_hit {
                        continue;
                    }
                    if record.lease.deadline_ms.is_some_and(|ends| ends <= now) {
                        deadlines.push(key.clone());
                    }
                }
                (due, deadlines)
            })
            .unwrap_or_default();
        let mut outcomes = Vec::new();
        if together {
            let mut joins = tokio::task::JoinSet::new();
            for (key, exit) in due {
                let host = Arc::clone(self);
                joins.spawn(async move {
                    let outcome = host.repossess(&key, exit).await;
                    (key, outcome)
                });
            }
            while let Some(joined) = joins.join_next().await {
                outcomes.extend(joined.ok());
            }
        } else {
            for (key, exit) in due {
                let outcome = self.repossess(&key, exit).await;
                outcomes.push((key, outcome));
            }
        }
        let mut repossessed = Vec::new();
        for (key, outcome) in outcomes {
            match outcome {
                Ok(Some(name)) => repossessed.push(name),
                Ok(None) => {}
                Err(reason) => self.leave_pending(&key, &reason),
            }
        }
        for key in deadline_due {
            self.hit_deadline(&key);
        }
        repossessed
    }

    fn hit_deadline(&self, key: &str) {
        if let Ok(mut children) = self.children.lock()
            && let Some(record) = children.get_mut(key)
            && record.exit.is_none()
            && record.lease.revoked.is_none()
            && !record.deadline_hit
            && record
                .lease
                .deadline_ms
                .is_some_and(|ends| ends <= self.lease_now())
        {
            record.deadline_hit = true;
            record.session.stop();
            children.touch(key, crate::family::Cause::Held);
        }
    }

    /// Invariant: a stop, a settle or a record that failed leaves the child visible as
    /// `repossession_pending` with everything it held still on its record, never a clean end.
    fn leave_pending(&self, key: &str, reason: &str) {
        if let Ok(mut children) = self.children.lock()
            && let Some(record) = children.get_mut(key)
        {
            record.step(Step::Pending(format!("repossession pending: {reason}")));
            children.touch(key, crate::family::Cause::Revoked);
        }
    }

    /// Invariant: nothing below the join runs while the run can still write, and the record
    /// with the kept references is journaled before the child's own record is released.
    async fn repossess(
        self: &Arc<Self>,
        key: &str,
        exit: ChildExit,
    ) -> Result<Option<String>, String> {
        let session = {
            let mut children = self
                .children
                .lock()
                .map_err(|_| "subagent state poisoned")?;
            let record = children.get_mut(key).ok_or("the child is gone")?;
            if record.exit.is_some() {
                return Ok(None);
            }
            record.step(Step::Repossess);
            record.disposition.get_or_insert(Choice::Retained);
            Arc::clone(&record.session)
        };
        session.abort();
        let joined = tokio::time::timeout(Duration::from_millis(JOIN_MS), session.wait_idle());
        if joined.await.is_err() {
            return Err(format!("its run did not stop within {JOIN_MS} ms"));
        }
        let (host, key, at) = (Arc::clone(self), key.to_owned(), self.lease_now());
        off_executor("lease expiry", move || match exit {
            ChildExit::Interrupted => host.settle_interrupted(&key),
            _ => host.settle_repossessed(&key, at),
        })
        .await
    }

    /// Its lease is returned as any other child's, which closes the revocation a load would finish.
    fn settle_interrupted(&self, key: &str) -> Result<Option<String>, String> {
        let (_, record, _) = self.retire_as(key, ChildExit::Interrupted, &|_, _| Ok(()))?;
        if let Some(store) = record.session.store() {
            self.reaped.keep(record.session_name.clone(), store);
        }
        Ok(Some(record.session_name))
    }

    fn settle_repossessed(&self, key: &str, at: u64) -> Result<Option<String>, String> {
        let (_, record, _) =
            self.retire_as(key, ChildExit::Repossessed, &|record, candidate| {
                let kept = [
                    Some(format!("history://{}", record.session_name)),
                    candidate.map(|candidate| format!("branch://{}", candidate.branch.as_str())),
                ];
                let journaled = self.journal(&LeaseRecord::Repossessed(Repossession {
                    lease: record.lease.clone(),
                    at,
                    kept: kept
                        .into_iter()
                        .flatten()
                        .filter_map(|url| url.parse().ok())
                        .collect(),
                    disposition: Disposition::Settled,
                }));
                // A closed session's store takes no more, and the next load completes the line.
                let closed = self.closed.load(std::sync::atomic::Ordering::SeqCst);
                journaled.or_else(|refused| closed.then_some(()).ok_or(refused))
            })?;
        if let Some(store) = record.session.store() {
            self.reaped.keep(record.session_name.clone(), store);
        }
        let reason = record
            .lease
            .revoked
            .map(|revoked| revoked.reason)
            .unwrap_or_default();
        let text = format!(
            "repossessed after its grace: {reason}. Its transcript is history://{}",
            record.session_name
        );
        let failure = Draft::of(Kind::Failure, &text);
        let _the_record_is_already_journaled =
            self.route_mail(&record.session_name, "parent", &failure);
        Ok(Some(record.session_name))
    }

    /// After a restart during a grace: every journaled revocation with no repossession after
    /// it is completed from the journal alone, since the child it named died with the host.
    pub fn resume_revocations(&self) -> Result<Vec<String>, String> {
        let Some(store) = (self.options.store)() else {
            return Ok(Vec::new());
        };
        let entries = yi_session::lock_session(&store)
            .find_entries(&yi_session::EntryQuery {
                custom_type: Some(LEASE_ENTRY.to_owned()),
                order: yi_session::EntryOrder::OldestFirst,
                ..yi_session::EntryQuery::default()
            })
            .map_err(|error| error.to_string())?;
        let mut open: Vec<Lease> = Vec::new();
        for entry in entries {
            let yi_types::entry::Entry::Custom {
                data: Some(data), ..
            } = entry
            else {
                continue;
            };
            match serde_json::from_value::<LeaseRecord>(data) {
                Ok(LeaseRecord::Revoked(lease)) => open.push(lease),
                Ok(LeaseRecord::Repossessed(done)) => {
                    open.retain(|lease| lease.holder != done.lease.holder)
                }
                Ok(LeaseRecord::Returned(done)) => {
                    open.retain(|lease| lease.holder != done.lease.holder)
                }
                Err(error) => {
                    return Err(format!(
                        "a lease record this build cannot read ({error}) may have closed an open lease, so none was completed past it"
                    ));
                }
            }
        }
        open.retain(|lease| !self.holds(&lease.holder));
        for lease in &open {
            let kept = format!("history://{}", lease.holder).parse().ok();
            self.journal(&LeaseRecord::Repossessed(Repossession {
                lease: lease.clone(),
                at: self.lease_now(),
                kept: kept.into_iter().collect(),
                // Nothing settled here: the host that held the lane died with the child.
                disposition: Disposition::Pending {
                    reason:
                        "the host restarted inside the grace; a worktree it held is an orphan lane"
                            .to_owned(),
                },
            }))?;
            (self.options.notice)(
                &format!(
                    "[child {} repossessed: its revocation was completed after a restart; any worktree it held is an orphan lane]",
                    lease.holder
                ),
                None,
            );
        }
        Ok(open.into_iter().map(|lease| lease.holder).collect())
    }
}

/// Invariant: expiry runs off the wall clock on its own task at every session depth, so a slow
/// repossession never holds the next grace back; the pump ends once its host is gone.
pub fn spawn_expiry(host: &Arc<SubagentHost>) {
    let due = Arc::new(Due::default());
    let (taken, weak) = (Arc::clone(&due), Arc::downgrade(host));
    tokio::spawn(Arc::clone(&due).pump(Arc::new(Instant::now), move || {
        taken.take_due(Instant::now());
        let Some(host) = weak.upgrade() else {
            return false;
        };
        tokio::spawn(async move { host.expire().await });
        true
    }));
    host.set_lease_clock(
        None,
        Some(Arc::new(move |grace| {
            let now = Instant::now();
            due.wake_at(now.checked_add(grace).unwrap_or(now));
        })),
    );
}
