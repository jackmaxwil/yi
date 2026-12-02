use super::{
    DeliveryMode, HeartbeatService, JobSpec, JobStatus, new_job, next_run_at_for_schedule,
    normalize_heartbeat_schedule, parse_schedule,
};
use crate::args::Args;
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

impl HeartbeatService {
    pub(crate) fn gate(&self) -> Option<std::sync::Arc<super::GateFn>> {
        self.gate.clone()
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
                let command = super::adapter::exec_command(address);
                if let Some(refused) = command.and_then(|command| self.gate.as_ref()?(&command)) {
                    return Err(refused);
                }
                let spec = subscription(address, payload, label, prompt)?;
                let mut job = self.channel_job(&self.bound_session_id()?, spec, None, now)?;
                job.delivery_mode = delivery;
                job
            }
            (None, None) => {
                return Err("rlm_heartbeat.create requires a schedule or an address".to_owned());
            }
        };
        policy(&mut job, payload)?;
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
        job.source = None;
        job.unblocks = unblocks;
        let mut watch = yi_types::schedule::WatcherJob::new(spec, now);
        watch.limit_ms = duration_of(payload, "limit", "limitMs")?;
        job.watcher = Some(watch);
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
            Box::pin(async move {
                tokio::task::spawn_blocking(move || {
                    let job = create.create_job(&payload)?;
                    create.store().mutate(|state| state.jobs.push(job.clone()));
                    serde_json::json!({"job": job})
                        .as_object()
                        .cloned()
                        .ok_or_else(|| "serialization failed".to_owned())
                })
                .await
                .map_err(|error| error.to_string())?
            })
        });
        let update = std::sync::Arc::clone(self);
        registry.register("rlm_heartbeat.update", move |payload| {
            let result = (|| {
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
                // Incident: a pause found a deleted job by id and marked it paused, and the next
                // resume set it ticking again; an update reaches only the jobs the list shows, live.
                let ended = |job: &yi_types::schedule::Job| match &job.status {
                    JobStatus::Active | JobStatus::Paused => None,
                    JobStatus::Cancelled => Some("cancelled".to_owned()),
                    JobStatus::Completed => Some("completed".to_owned()),
                    JobStatus::Other(word) => Some(word.clone()),
                };
                let updated = update.store().mutate(|state| {
                    let found = state.jobs.iter_mut().find(|job| {
                        job.id == id
                            && job.session_id == owner
                            && job.source == Some(yi_types::schedule::JobSource::RlmHeartbeat)
                    });
                    found.map(|job| {
                        if let Some(word) = ended(job) {
                            return Err(format!(
                                "heartbeat job {id} is {word}: a stopped job is not paused or resumed"
                            ));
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
            })();
            Box::pin(async move { result })
        });
        let delete = std::sync::Arc::clone(self);
        registry.register("rlm_heartbeat.delete", move |payload| {
            let result = (|| {
                let id = payload
                    .str_of("id")
                    .ok_or("rlm_heartbeat.delete requires an id")?
                    .to_owned();
                let now = yi_session::now_ms();
                let owner = delete.bound_session_id()?;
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
            })();
            Box::pin(async move { result })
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
            Box::pin(async move {
                tokio::task::spawn_blocking(move || {
                    let job = w_create.create_watcher_job(&payload)?;
                    w_create
                        .store()
                        .mutate(|state| state.jobs.push(job.clone()));
                    serde_json::json!({"watcher": job})
                        .as_object()
                        .cloned()
                        .ok_or_else(|| "serialization failed".to_owned())
                })
                .await
                .map_err(|error| error.to_string())?
            })
        });
        let w_check = std::sync::Arc::clone(self);
        registry.register("rlm_watch.check", move |payload| {
            let w_check = std::sync::Arc::clone(&w_check);
            Box::pin(async move {
                let id = payload
                    .str_of("id")
                    .ok_or("rlm_watch.check requires an id")?
                    .to_owned();
                tokio::task::spawn_blocking(move || {
                    let now = yi_session::now_ms();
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
            let result = (|| {
                let id = payload
                    .str_of("id")
                    .ok_or("rlm_watch.cancel requires an id")?
                    .to_owned();
                let now = yi_session::now_ms();
                w_cancel.cancel_watcher(&id, now)?;
                serde_json::json!({"cancelled": true, "id": id})
                    .as_object()
                    .cloned()
                    .ok_or_else(|| "serialization failed".to_owned())
            })();
            Box::pin(async move { result })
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
}
