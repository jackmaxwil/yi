use super::{
    DeliveryMode, HeartbeatService, JobSpec, JobStatus, new_job, next_run_at_for_schedule,
    normalize_heartbeat_schedule, parse_schedule,
};
use crate::args::Args;
use yi_types::plan::doc::{PlanId, TodoLabel};
use yi_types::schedule::{CatchUp, Job, Overlap};

fn parse_delivery(
    payload: &serde_json::Map<String, serde_json::Value>,
    absent: Option<DeliveryMode>,
    what: &str,
) -> Result<Option<DeliveryMode>, String> {
    match payload.str_of("deliveryMode") {
        None => Ok(absent),
        Some("steer") => Ok(Some(DeliveryMode::Steer)),
        Some("follow_up") => Ok(Some(DeliveryMode::FollowUp)),
        Some(_) => Err(format!(
            "{what} delivery mode must be \"steer\" or \"follow_up\""
        )),
    }
}

fn duration_of(
    payload: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    ms_key: &str,
) -> Result<Option<u64>, String> {
    match payload.str_of(key) {
        Some(text) => super::watcher::parse_duration_ms(text).map(Some),
        None => Ok(payload.u64_of(ms_key)),
    }
}

fn policy(
    job: &mut Job,
    payload: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), String> {
    let word = |key: &str| payload.str_of(key);
    let overlap = match word("overlap") {
        None => None,
        Some("skip") => Some(Overlap::Skip),
        Some("buffer_one") => Some(Overlap::BufferOne),
        Some("allow") => Some(Overlap::Allow),
        Some(other) => {
            return Err(format!(
                "overlap {other:?} is not skip, buffer_one or allow"
            ));
        }
    };
    let catch_up = match word("catchUp") {
        None => None,
        Some("once") => Some(CatchUp::Once),
        Some("skip") => Some(CatchUp::Skip),
        Some("all") => Some(CatchUp::All),
        Some(other) => return Err(format!("catchUp {other:?} is not once, skip or all")),
    };
    if let Some(value) = payload.get("intent") {
        job.intent = serde_json::from_value(value.clone())
            .map_err(|error| format!("intent must be a list of user://<n> addresses: {error}"))?;
    }
    job.overlap = overlap;
    job.catch_up = catch_up;
    Ok(())
}

fn subscription(
    address: &str,
    payload: &serde_json::Map<String, serde_json::Value>,
    label: Option<String>,
    prompt: &str,
) -> Result<super::channel::Subscribe, String> {
    let ms = |key: &str| payload.u64_of(key);
    let retention = payload
        .get("retention")
        .map(|value| serde_json::from_value(value.clone()))
        .transpose()
        .map_err(|error| format!("retention must be {{count, ageMs}}: {error}"))?;
    Ok(super::channel::Subscribe {
        address: address.to_owned(),
        filter: payload.str_of("filter").map(str::to_owned),
        batch: ms("batch").and_then(|size| u32::try_from(size).ok()),
        cadence_ms: ms("minIntervalMs").max(ms("windowMs")),
        retention,
        label,
        prompt: prompt.to_owned(),
        from_start: false,
    })
}

/// Invariant: live watchers and subscriptions a session may hold when a client arms one; the
/// per-client cap on open waits, since each is a wait that outlives its client and wakes a turn.
pub const STANDING_PER_SESSION: usize = 8;
/// Invariant: a client's watcher or subscription ticks no oftener than once a minute, since each
/// one a program leaves behind can wake a paid turn; a cell keeps the 10 s and 1 s floors.
pub const CLIENT_FLOOR_MS: u64 = 60_000;

fn floor_refusal(what: &str, every: u64) -> String {
    format!(
        "{what} runs every {every} ms; work a client arms runs at most once per CLIENT_FLOOR_MS, {CLIENT_FLOOR_MS} ms"
    )
}

fn stopped(job: &Job) -> Option<String> {
    match &job.status {
        JobStatus::Active | JobStatus::Paused => None,
        JobStatus::Cancelled => Some("cancelled".to_owned()),
        JobStatus::Completed => Some("completed".to_owned()),
        JobStatus::Other(word) => Some(word.clone()),
    }
}

fn stopped_refusal(id: &str, word: &str) -> String {
    format!("heartbeat job {id} is {word}: a stopped job is not paused or resumed")
}

/// A refused job's subscription, taken back from the channel it named.
fn withdrawn(job: &Job) {
    if let Some(sub) = &job.channel {
        super::channel::Channel::at(&sub.path).withdraw(&job.id);
    }
}

/// A client stops a todo's wait through the todo, so the plan and the store never disagree.
fn a_todos_wait(jobs: &[Job], id: &str, owner: &str) -> Result<(), String> {
    let held = jobs
        .iter()
        .find(|job| job.id == id && job.session_id == owner);
    let client = crate::kernel::client::from_client();
    match held
        .and_then(|job| job.unblocks.as_ref())
        .filter(|_| client)
    {
        Some(label) => Err(format!(
            "{id} is the wait of todo {label}: a client stops it by unblocking or dropping that todo with plan.op, which frees its slot"
        )),
        None => Ok(()),
    }
}

fn standing_full(held: usize) -> String {
    format!(
        "standing work: this session holds {held} live watchers, subscriptions and waits, at the STANDING_PER_SESSION cap of {STANDING_PER_SESSION} for work a client arms; a slot frees when one stops: rlm_watch.cancel or rlm_heartbeat.delete one that rlm_watch.list or rlm_heartbeat.list shows, or unblock or drop the todo a wait holds"
    )
}

impl HeartbeatService {
    pub(crate) fn gate(&self) -> Option<std::sync::Arc<super::GateFn>> {
        self.gate.clone()
    }

    /// The session's live watchers, subscriptions and todo waits: each polls or wakes it later.
    fn standing(&self, jobs: &[Job]) -> usize {
        let owner = self.session_id();
        let subscribed = Some(yi_types::schedule::JobSource::RlmHeartbeat);
        let waits = |job: &&Job| job.watcher.is_some() || job.unblocks.is_some();
        (jobs.iter())
            .filter(|job| job.session_id == owner)
            .filter(|job| matches!(job.status, JobStatus::Active | JobStatus::Paused))
            .filter(|job| waits(job) || job.source == subscribed)
            .count()
    }

    /// Refuses a client's create once the session holds [`STANDING_PER_SESSION`] live jobs,
    /// before its command is judged, so a full session asks the person nothing.
    fn standing_room(&self) -> Result<(), String> {
        let held = self.standing(&self.store().snapshot().jobs);
        match crate::kernel::client::from_client() && held >= STANDING_PER_SESSION {
            true => Err(standing_full(held)),
            false => Ok(()),
        }
    }

    /// Stores a job; a client's is counted against the fuse in the same write, so two clients
    /// racing for the last slot cannot both take it.
    fn store_counted(&self, job: Job) -> Result<Job, String> {
        let client = crate::kernel::client::from_client();
        self.store().mutate(|state| {
            let held = self.standing(&state.jobs);
            if client && held >= STANDING_PER_SESSION {
                return Err(standing_full(held));
            }
            state.jobs.push(job.clone());
            Ok(job)
        })
    }

    /// What a client's subscription to `address` runs on each tick: a channel already made keeps
    /// its own source, which must be the address's (a `channel://` name takes it as found).
    fn client_source(&self, address: &str) -> Result<String, String> {
        let made = (self.channels.as_ref()).and_then(|home| {
            super::channel::Channel::named(home, address)
                .ok()?
                .meta()
                .ok()
        });
        let source = match made.map(|meta| meta.source) {
            Some(source) if address.starts_with(super::channel::CHANNEL_SCHEME) => source,
            Some(source) if source != address => {
                return Err(format!(
                    "{address} names a channel already fed by {source}, which is what its ticks run, so a client does not subscribe to it"
                ));
            }
            _ => address.to_owned(),
        };
        self.client_runnable(&source)?;
        Ok(source)
    }

    /// A source a client may leave ticking: an adapter runs on the host outside the sandbox,
    /// a file is read only inside the checkout, a source's own cadence keeps the client floor.
    fn client_runnable(&self, source: &str) -> Result<(), String> {
        match super::adapter::scheme(source) {
            Some("exec" | "channel" | "clock") | None => {}
            Some("file") => {
                let written = super::adapter::file_path(source).unwrap_or_default();
                let cwd = std::path::Path::new(&self.cwd);
                if !super::adapter::named_inside(cwd, &written) {
                    return Err(format!(
                        "{source} reads a path outside this session's checkout, so a client does not subscribe to it"
                    ));
                }
                if super::adapter::real_inside(cwd, &written).is_err() {
                    return Err(format!(
                        "{source} reads a path outside this session's checkout or not there yet, so a client does not subscribe to it: a link made later could lead out"
                    ));
                }
            }
            Some(_) => {
                return Err(format!(
                    "{source} is an installed adapter, which runs on the host outside the sandbox, so a client does not subscribe to it"
                ));
            }
        }
        match super::adapter::every(source) {
            Some(every) if every < CLIENT_FLOOR_MS => Err(floor_refusal(source, every)),
            _ => Ok(()),
        }
    }

    /// A client's resume runs the job's source again, which a cell may have armed unjudged for
    /// any client: a stopped job is refused unasked, then the floor, an adapter, the command.
    fn resumable(&self, id: &str, owner: &str) -> Result<(), String> {
        let jobs = self.store().snapshot().jobs;
        let Some(job) = jobs
            .iter()
            .find(|job| job.id == id && job.session_id == owner)
        else {
            return Ok(());
        };
        if let Some(word) = stopped(job) {
            return Err(stopped_refusal(id, &word));
        }
        Self::client_floor(job)?;
        let Some(sub) = job.channel.as_ref() else {
            return Ok(());
        };
        let meta = super::channel::Channel::at(&sub.path).meta()?;
        self.client_runnable(&meta.source)?;
        let command = super::adapter::exec_command(&meta.source);
        match command.and_then(|command| self.gate.as_ref()?(&command)) {
            Some(refused) => Err(refused),
            None => Ok(()),
        }
    }

    /// Invariant: a client runs a watcher's probe by hand at most once per [`CLIENT_FLOOR_MS`],
    /// so asking cannot outpace the cadence the floor holds its own watchers to.
    fn client_check(id: &str, now: u64) -> Result<(), String> {
        static CHECKED: std::sync::OnceLock<
            std::sync::Mutex<std::collections::HashMap<String, u64>>,
        > = std::sync::OnceLock::new();
        let mut checked = (CHECKED.get_or_init(Default::default).lock())
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let next = (checked.get(id)).map_or(0, |at| at.saturating_add(CLIENT_FLOOR_MS));
        if now < next {
            return Err(format!(
                "watcher {id} was checked by a client {} ms ago; a client checks a watcher at most once per CLIENT_FLOOR_MS, {CLIENT_FLOOR_MS} ms, so the next check is allowed at {next} ms since the epoch, or its own ticks report sooner",
                now.saturating_sub(next.saturating_sub(CLIENT_FLOOR_MS))
            ));
        }
        checked.insert(id.to_owned(), now);
        Ok(())
    }

    /// A client's job runs no oftener than [`CLIENT_FLOOR_MS`].
    fn client_floor(job: &Job) -> Result<(), String> {
        match job.schedule.interval_ms {
            Some(every) if every < CLIENT_FLOOR_MS => {
                Err(floor_refusal(&job.schedule.expression, every))
            }
            _ => Ok(()),
        }
    }

    /// A client's todo wait, armed in its `block` request, counted and floored as a create is,
    /// so the timer that arms every blocked todo later finds it armed.
    pub(crate) fn arm_client(
        &self,
        plan: &yi_types::plan::doc::PlanId,
        label: &yi_types::plan::doc::TodoLabel,
        on: &yi_types::plan::doc::BlockedOn,
    ) -> Result<String, String> {
        self.standing_room()?;
        let (session, now) = (self.bound_session_id()?, yi_session::now_ms());
        let job = match (on, super::clock::wait_of(on)) {
            (yi_types::plan::doc::BlockedOn::Watch(spec), _) => {
                self.watcher_job(&session, label, spec, now)
            }
            (_, Some((address, filter))) => {
                let source = self.client_source(&address)?;
                let command = super::adapter::exec_command(&source).filter(|_| source != address);
                if let Some(refused) = command.and_then(|command| self.gate.as_ref()?(&command)) {
                    return Err(refused);
                }
                self.wait_job(&session, label, &address, &filter, now)
            }
            (_, None) => None,
        };
        let mut job = job.ok_or_else(|| format!("the wait of {label} could not be armed"))?;
        job.plan = Some(plan.clone());
        match Self::client_floor(&job).and_then(|()| self.store_counted(job.clone())) {
            Ok(job) => Ok(job.id),
            Err(refused) => {
                withdrawn(&job);
                Err(refused)
            }
        }
    }

    /// Completes the cancelled waits (with `live`, every wait) of the listed plans' todos no longer
    /// blocked: an unblocked, dropped, settled or superseded todo frees its slot and arms afresh.
    pub(crate) fn release_waits(&self, plans: &[(PlanId, Vec<TodoLabel>)], live: bool) {
        let owner = self.session_id();
        let done = self.store().mutate(|state| {
            let live = |job: &&mut Job| {
                let blocked = plans
                    .iter()
                    .find(|(plan, _)| job.plan.as_ref() == Some(plan));
                job.session_id == owner
                    && (job.status == JobStatus::Cancelled
                        || (live && matches!(job.status, JobStatus::Active | JobStatus::Paused)))
                    && blocked.is_some_and(|(_, blocked)| {
                        job.unblocks
                            .as_ref()
                            .is_some_and(|label| !blocked.contains(label))
                    })
            };
            let mut done = Vec::new();
            for job in state.jobs.iter_mut().filter(live) {
                job.status = JobStatus::Completed;
                job.next_run_at = None;
                done.push(job.clone());
            }
            done
        });
        done.iter().for_each(withdrawn);
    }

    /// Takes back a wait [`HeartbeatService::arm_client`] armed for an op the plan then refused.
    pub(crate) fn unarm(&self, id: &str) {
        let owner = self.session_id();
        let taken = self.store().mutate(|state| {
            let ours = |job: &Job| job.id == id && job.session_id == owner;
            let taken = state.jobs.iter().find(|job| ours(job)).cloned();
            state.jobs.retain(|job| !ours(job));
            taken
        });
        taken.iter().for_each(withdrawn);
    }

    /// A clock job from `schedule` or a `clock://` address, or a channel subscription from any
    /// other address, with its policy and the words that set it up.
    fn create_job(
        &self,
        payload: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<Job, String> {
        let address = payload.str_of("address");
        let schedule_text = address
            .and_then(|address| address.strip_prefix(super::clock::CLOCK_SCHEME))
            .or_else(|| payload.str_of("schedule"));
        let prompt = payload
            .str_of("prompt")
            .ok_or("rlm_heartbeat.create requires a prompt")?;
        let label = payload.str_of("label").map(str::to_owned);
        let delivery = parse_delivery(payload, None, "Heartbeat")?;
        let now = yi_session::now_ms();
        let mut job = match (schedule_text, address) {
            (Some(schedule_text), _) => {
                let (parsed, next_run_at) =
                    parse_schedule(&normalize_heartbeat_schedule(Some(schedule_text)), now)?;
                new_job(JobSpec {
                    id: format!("rhb-{}", crate::subagent::random_suffix()?),
                    session_id: self.bound_session_id()?,
                    cwd: self.cwd.clone(),
                    source: yi_types::schedule::JobSource::RlmHeartbeat,
                    delivery_mode: delivery,
                    label,
                    prompt: prompt.to_owned(),
                    schedule: parsed,
                    next_run_at,
                    now_ms: now,
                })
            }
            (None, Some(address)) => {
                let source = match crate::kernel::client::from_client() {
                    true => self.client_source(address)?,
                    false => address.to_owned(),
                };
                let command = super::adapter::exec_command(&source);
                if let Some(refused) = command.and_then(|command| self.gate.as_ref()?(&command)) {
                    return Err(refused);
                }
                let spec = subscription(address, payload, label, prompt)?;
                let every = spec.cadence_ms.or_else(|| super::adapter::every(address));
                match every.filter(|every| *every < CLIENT_FLOOR_MS) {
                    Some(every) if crate::kernel::client::from_client() => {
                        return Err(floor_refusal(address, every));
                    }
                    _ => {}
                }
                let mut job = self.channel_job(&self.bound_session_id()?, spec, None, now)?;
                job.delivery_mode = delivery;
                job
            }
            (None, None) => {
                return Err("rlm_heartbeat.create requires a schedule or an address".to_owned());
            }
        };
        let checked =
            policy(&mut job, payload).and_then(|()| match crate::kernel::client::from_client() {
                true => Self::client_floor(&job),
                false => Ok(()),
            });
        if let Err(refused) = checked {
            withdrawn(&job);
            return Err(refused);
        }
        if job.intent.is_empty() {
            job.intent = self.latest_words();
        }
        Ok(job)
    }

    /// `limit`, the longest the watch runs, comes from the `wait` tool's `for`; `rlm.watch` and a
    /// todo's `watch` set none.
    pub(crate) fn create_watcher_job(
        &self,
        payload: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<Job, String> {
        let probe = payload
            .str_of("probe")
            .ok_or("rlm_watch.create requires a probe command")?
            .to_owned();
        let spec = yi_types::schedule::WatcherSpec {
            probe,
            every_ms: duration_of(payload, "every", "everyMs")?,
            timeout_ms: duration_of(payload, "timeout", "timeoutMs")?,
            success: payload.str_of("success").map(str::to_owned),
            fail: payload.str_of("fail").map(str::to_owned),
            fail_probe: payload.str_of("failProbe").map(str::to_owned),
            progress: payload.str_of("progress").map(str::to_owned),
            stall_ms: duration_of(payload, "stall", "stallMs")?,
            extra: serde_json::Map::new(),
        };
        super::watcher::validate_spec(&spec)?;
        if let Some(gate) = self.gate.as_ref() {
            for cmd in spec.commands() {
                if let Some(refused) = gate(&cmd) {
                    return Err(refused);
                }
            }
        }
        let now = yi_session::now_ms();
        let interval_ms = spec
            .every_ms
            .unwrap_or(super::watcher::DEFAULT_INTERVAL_MS)
            .max(super::watcher::MIN_INTERVAL_MS);
        let unblocks = payload
            .str_of("todo")
            .map(|text| {
                yi_types::plan::doc::TodoLabel::new(text).map_err(|error| error.to_string())
            })
            .transpose()?;
        let delivery = parse_delivery(payload, Some(DeliveryMode::FollowUp), "Watcher")?;
        let prompt = payload
            .str_of("label")
            .map(str::to_owned)
            .or_else(|| unblocks.as_ref().map(|label| format!("watch {label}")))
            .unwrap_or_else(|| "watch job".to_owned());
        let mut job = new_job(JobSpec {
            id: format!("watch-{}", crate::subagent::random_suffix()?),
            session_id: self.bound_session_id()?,
            cwd: self.cwd.clone(),
            source: yi_types::schedule::JobSource::Heartbeat,
            delivery_mode: delivery,
            label: Some("watch".to_owned()),
            prompt,
            schedule: yi_types::schedule::CronSchedule {
                kind: yi_types::schedule::ScheduleKind::Interval,
                expression: format!("every {}", super::watcher::format_duration_ms(interval_ms)),
                interval_ms: Some(interval_ms),
            },
            next_run_at: now,
            now_ms: now,
        });
        if crate::kernel::client::from_client() {
            Self::client_floor(&job)?;
        }
        job.source = None;
        job.unblocks = unblocks;
        let limit = duration_of(payload, "limit", "limitMs")?;
        let watch = yi_types::schedule::WatcherJob::new(spec, now);
        job.watcher = Some(watch.limited(limit, now));
        if job.intent.is_empty() {
            job.intent = self.latest_words();
        }
        Ok(job)
    }

    /// Registers the kernel-side vocabulary (design §15.2): list, create,
    /// update (pause/resume), delete.
    pub fn register(self: &std::sync::Arc<Self>, registry: &mut crate::kernel::HostRegistry) {
        let list = std::sync::Arc::clone(self);
        registry.register("rlm_heartbeat.list", move |_payload| {
            let state = list.store().snapshot();
            let jobs: Vec<_> = state
                .jobs
                .iter()
                .filter(|job| {
                    job.source == Some(yi_types::schedule::JobSource::RlmHeartbeat)
                        && list.owns(job)
                })
                .collect();
            let reply = serde_json::json!({"jobs": jobs})
                .as_object()
                .cloned()
                .unwrap_or_default();
            Box::pin(async move { Ok(reply) })
        });
        let create = std::sync::Arc::clone(self);
        registry.register("rlm_heartbeat.create", move |payload| {
            let create = std::sync::Arc::clone(&create);
            // Off the reactor: an exec:// address may wait on the user's permission answer.
            Box::pin(crate::lease::off_executor(
                "rlm_heartbeat.create",
                move || {
                    create.standing_room()?;
                    let job = create.create_job(&payload)?;
                    let job = create
                        .store_counted(job.clone())
                        .inspect_err(|_| withdrawn(&job))?;
                    serde_json::json!({"job": job})
                        .as_object()
                        .cloned()
                        .ok_or_else(|| "serialization failed".to_owned())
                },
            ))
        });
        let update = std::sync::Arc::clone(self);
        registry.register("rlm_heartbeat.update", move |payload| {
            let update = std::sync::Arc::clone(&update);
            // Off the executor: judging a client's resume may wait on the person's answer.
            Box::pin(crate::lease::off_executor(
                "rlm_heartbeat.update",
                move || {
                    let id = payload
                        .str_of("id")
                        .ok_or("rlm_heartbeat.update requires an id")?
                        .to_owned();
                    let target = match payload.str_of("status") {
                        Some("pause") => JobStatus::Paused,
                        Some("resume") => JobStatus::Active,
                        _ => {
                            return Err(
                                "rlm_heartbeat.update status must be \"pause\" or \"resume\""
                                    .to_owned(),
                            );
                        }
                    };
                    let now = yi_session::now_ms();
                    let owner = update.bound_session_id()?;
                    if target == JobStatus::Active && crate::kernel::client::from_client() {
                        update.resumable(&id, &owner)?;
                    }
                    // Incident: a pause found a deleted job by id and marked it paused, and the next
                    // resume set it ticking again; an update reaches only the jobs the list shows, live.
                    let updated = update.store().mutate(|state| {
                        let found = state.jobs.iter_mut().find(|job| {
                            job.id == id
                                && job.session_id == owner
                                && job.source == Some(yi_types::schedule::JobSource::RlmHeartbeat)
                        });
                        found.map(|job| {
                            if let Some(word) = stopped(job) {
                                return Err(stopped_refusal(&id, &word));
                            }
                            job.status = target.clone();
                            if let (JobStatus::Active, Some(sub)) = (&target, &job.channel) {
                                super::adapter::revive(std::path::Path::new(&sub.path));
                            }
                            if target == JobStatus::Active && job.next_run_at.is_none() {
                                job.next_run_at =
                                    next_run_at_for_schedule(&job.schedule, now).ok().flatten();
                            }
                            job.updated_at = now;
                            Ok(job.clone())
                        })
                    });
                    let job = updated.ok_or(format!("unknown heartbeat job: {id}"))??;
                    serde_json::json!({"job": job})
                        .as_object()
                        .cloned()
                        .ok_or_else(|| "serialization failed".to_owned())
                },
            ))
        });
        let delete = std::sync::Arc::clone(self);
        registry.register("rlm_heartbeat.delete", move |payload| {
            let delete = std::sync::Arc::clone(&delete);
            Box::pin(async move {
                let id = payload
                    .str_of("id")
                    .ok_or("rlm_heartbeat.delete requires an id")?
                    .to_owned();
                let now = yi_session::now_ms();
                let owner = delete.bound_session_id()?;
                a_todos_wait(&delete.store().snapshot().jobs, &id, &owner)?;
                let found = delete.store().mutate(|state| {
                    let target = state
                        .jobs
                        .iter_mut()
                        .find(|job| job.id == id && job.session_id == owner);
                    target.map(|job| {
                        job.status = JobStatus::Cancelled;
                        job.next_run_at = None;
                        job.updated_at = now;
                    })
                });
                if found.is_none() {
                    return Err(format!("unknown heartbeat job: {id}"));
                }
                serde_json::json!({"deleted": true})
                    .as_object()
                    .cloned()
                    .ok_or_else(|| "serialization failed".to_owned())
            })
        });
        self.register_watchers(registry);
    }

    fn register_watchers(self: &std::sync::Arc<Self>, registry: &mut crate::kernel::HostRegistry) {
        let w_list = std::sync::Arc::clone(self);
        registry.register("rlm_watch.list", move |_payload| {
            let watchers = w_list.watch_jobs();
            let reply = serde_json::json!({"watchers": watchers})
                .as_object()
                .cloned()
                .unwrap_or_default();
            Box::pin(async move { Ok(reply) })
        });
        let w_show = std::sync::Arc::clone(self);
        registry.register("rlm_watch.show", move |payload| {
            let result = (|| {
                let id = payload
                    .str_of("id")
                    .ok_or("rlm_watch.show requires an id")?;
                let job = w_show
                    .watch_jobs()
                    .into_iter()
                    .find(|job| job.id == id)
                    .ok_or_else(|| format!("unknown watcher: {id}"))?;
                serde_json::json!({"watcher": job})
                    .as_object()
                    .cloned()
                    .ok_or_else(|| "serialization failed".to_owned())
            })();
            Box::pin(async move { result })
        });
        let w_create = std::sync::Arc::clone(self);
        registry.register("rlm_watch.create", move |payload| {
            let w_create = std::sync::Arc::clone(&w_create);
            Box::pin(crate::lease::off_executor("rlm_watch.create", move || {
                w_create.standing_room()?;
                let job = w_create.store_counted(w_create.create_watcher_job(&payload)?)?;
                serde_json::json!({"watcher": job})
                    .as_object()
                    .cloned()
                    .ok_or_else(|| "serialization failed".to_owned())
            }))
        });
        let w_check = std::sync::Arc::clone(self);
        registry.register("rlm_watch.check", move |payload| {
            let w_check = std::sync::Arc::clone(&w_check);
            Box::pin(async move {
                let id = payload
                    .str_of("id")
                    .ok_or("rlm_watch.check requires an id")?
                    .to_owned();
                let client = crate::kernel::client::from_client();
                tokio::task::spawn_blocking(move || {
                    let now = yi_session::now_ms();
                    let live = |job: &Job| job.id == id && stopped(job).is_none();
                    if client && w_check.watch_jobs().iter().any(live) {
                        Self::client_check(&id, now)?;
                    }
                    let summary = w_check.check_watcher_now(&id, None, &w_check.checker, now)?;
                    let job = w_check
                        .watch_jobs()
                        .into_iter()
                        .find(|job| job.id == id)
                        .ok_or_else(|| format!("unknown watcher: {id}"))?;
                    serde_json::json!({"watcher": job, "summary": summary})
                        .as_object()
                        .cloned()
                        .ok_or_else(|| "serialization failed".to_owned())
                })
                .await
                .map_err(|error| error.to_string())?
            })
        });
        let w_cancel = std::sync::Arc::clone(self);
        registry.register("rlm_watch.cancel", move |payload| {
            let w_cancel = std::sync::Arc::clone(&w_cancel);
            Box::pin(async move {
                let id = payload
                    .str_of("id")
                    .ok_or("rlm_watch.cancel requires an id")?
                    .to_owned();
                let now = yi_session::now_ms();
                let jobs = w_cancel.store().snapshot().jobs;
                a_todos_wait(&jobs, &id, &w_cancel.session_id())?;
                w_cancel.cancel_watcher(&id, now)?;
                serde_json::json!({"cancelled": true, "id": id})
                    .as_object()
                    .cloned()
                    .ok_or_else(|| "serialization failed".to_owned())
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::{Map, Value, json};

    use yi_kernel::client::HostHandlers;

    use super::super::{HeartbeatService, JobStore};
    use crate::scratch::Scratch;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    async fn send(
        registry: &crate::kernel::HostRegistry,
        verb: &str,
        payload: Value,
    ) -> Result<Map<String, Value>, String> {
        let payload = payload.as_object().cloned().unwrap_or_default();
        let future = registry.dispatch(verb, payload).ok_or("no handler")?;
        future.await
    }

    /// Dies with a wait naming a call that does not stop it: the watch probes on, or the timer
    /// still wakes the session. These are the handlers behind the two calls a wait's text names.
    #[tokio::test]
    async fn a_wait_is_stopped_by_the_call_its_text_names() -> TestResult {
        let dir = Scratch::new("wait-stop")?;
        let store = Arc::new(JobStore::open(dir.join("scheduled-jobs.json")));
        let service = Arc::new(HeartbeatService::new(
            Arc::clone(&store),
            dir.to_string_lossy().into_owned(),
        ));
        service.bind_session("sess-stop".to_owned());
        let mut registry = crate::kernel::HostRegistry::default();
        service.register(&mut registry);
        let timer = service.wait_until("clock://in 10m")?;
        send(&registry, "rlm_heartbeat.delete", json!({"id": timer.id})).await?;
        let Value::Object(probe) = json!({"probe": "false", "label": "wait"}) else {
            return Err("not an object".into());
        };
        let watch = service.create_watcher_job(&probe)?;
        store.mutate(|state| state.jobs.push(watch.clone()));
        send(&registry, "rlm_watch.cancel", json!({"id": watch.id})).await?;
        let jobs = store.snapshot().jobs;
        let stopped = |job: &yi_types::schedule::Job| {
            job.status == yi_types::schedule::JobStatus::Cancelled && job.next_run_at.is_none()
        };
        assert!(jobs.len() == 2 && jobs.iter().all(stopped), "{jobs:#?}");
        Ok(())
    }

    /// Dies with a pause bringing a deleted subscription back as paused, which the next resume
    /// sets ticking, or with `rlm_heartbeat.update` reaching a watcher the heartbeat list hides.
    #[tokio::test]
    async fn an_update_reaches_only_a_live_job_the_heartbeat_list_shows() -> TestResult {
        let dir = Scratch::new("heartbeat-update-live")?;
        let store = Arc::new(JobStore::open(dir.join("scheduled-jobs.json")));
        let service = Arc::new(HeartbeatService::new(
            Arc::clone(&store),
            dir.to_string_lossy().into_owned(),
        ));
        service.bind_session("sess-update".to_owned());
        let mut registry = crate::kernel::HostRegistry::default();
        service.register(&mut registry);
        let tick = json!({"address": "clock://every 1h", "prompt": "tick"});
        let made = send(&registry, "rlm_heartbeat.create", tick).await?;
        let id = made["job"]["id"].as_str().ok_or("a job id")?.to_owned();
        send(&registry, "rlm_heartbeat.delete", json!({"id": id})).await?;
        for status in ["pause", "resume"] {
            let refused = send(
                &registry,
                "rlm_heartbeat.update",
                json!({"id": id, "status": status}),
            )
            .await
            .err();
            let want =
                format!("heartbeat job {id} is cancelled: a stopped job is not paused or resumed");
            assert_eq!(refused.as_deref(), Some(want.as_str()), "{status}");
        }
        let stored = store.snapshot().jobs.into_iter().find(|job| job.id == id);
        let status = stored.map(|job| job.status);
        assert_eq!(status, Some(yi_types::schedule::JobStatus::Cancelled));
        let watch = json!({"probe": "exit 1", "every": "1h"});
        let made = send(&registry, "rlm_watch.create", watch).await?;
        let watcher = made["watcher"]["id"]
            .as_str()
            .ok_or("a watcher id")?
            .to_owned();
        let pause = json!({"id": watcher, "status": "pause"});
        let refused = send(&registry, "rlm_heartbeat.update", pause).await.err();
        let want = format!("unknown heartbeat job: {watcher}");
        assert_eq!(refused.as_deref(), Some(want.as_str()));
        Ok(())
    }

    /// Dies with a watcher's check running the probe of a watcher already stopped, which a cell
    /// or a client could then run as often as it asks.
    #[tokio::test]
    async fn a_check_runs_only_a_live_watchers_probe() -> TestResult {
        let dir = Scratch::new("watch-check-live")?;
        let store = Arc::new(JobStore::open(dir.join("scheduled-jobs.json")));
        let service = Arc::new(HeartbeatService::new(
            Arc::clone(&store),
            dir.to_string_lossy().into_owned(),
        ));
        service.bind_session("sess-check".to_owned());
        let mut registry = crate::kernel::HostRegistry::default();
        service.register(&mut registry);
        let marker = dir.join("probed");
        let probe = format!("touch '{}'; false", marker.display());
        let made = send(
            &registry,
            "rlm_watch.create",
            json!({"probe": probe, "every": "1h"}),
        )
        .await?;
        let id = made["watcher"]["id"]
            .as_str()
            .ok_or("a watcher id")?
            .to_owned();
        send(&registry, "rlm_watch.cancel", json!({"id": id})).await?;
        let _ = std::fs::remove_file(&marker);
        let refused = send(&registry, "rlm_watch.check", json!({"id": id}))
            .await
            .err();
        let want = format!("watcher {id} is cancelled: a stopped watcher's probe is not run");
        assert_eq!(refused.as_deref(), Some(want.as_str()));
        assert!(!marker.exists(), "a stopped watcher's probe ran");
        Ok(())
    }
}
