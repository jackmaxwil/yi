//! Incident: a worker dropped a session only on `session/close`, which no client sends, so a
//! daemon kept every session it ever opened, with its store, kernel and tools, for its life.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::Value;
use tokio::sync::mpsc::WeakUnboundedSender;
use yi_types::acp_method::{LSP_METHOD, LSP_PERMIT_METHOD};
use yi_types::commit::{COMMIT_MESSAGE_METHOD, COMMIT_METHOD, PUSH_METHOD};
use yi_types::debug::DEBUG_METHOD;
use yi_types::draft::DRAFT_METHOD;
use yi_types::edits::EDITS_METHOD;
use yi_types::history::HISTORY_METHOD;
use yi_types::lane::{MERGE_METHOD, REVERT_HUNK_METHOD};
use yi_types::search::SEARCH_METHOD;
use yi_types::settle::{BRING_METHOD, SETTLE_METHOD};
use yi_types::subagent::ChildStatus;
use yi_types::testing::TESTS_METHOD;

use crate::attach::Incoming;
use crate::update::{PendingPrompts, prompt_dropped_update, update_notification};
use crate::{AcpState, LineSink, SessionHandle, respond};

const RELOAD_RETRY_MS: u64 = 30_000;
const SETTLE_BOUND: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Away {
    Evicted,
    WakePending,
    Loading,
    Failed { retry_at: u64 },
}

fn due(state: Away, now: u64) -> bool {
    match state {
        Away::Evicted => true,
        Away::WakePending | Away::Loading => false,
        Away::Failed { retry_at } => retry_at <= now,
    }
}

/// Sessions this worker unloaded while idle, absent once one is loaded again.
static AWAY: Mutex<BTreeMap<String, Away>> = Mutex::new(BTreeMap::new());

fn away() -> MutexGuard<'static, BTreeMap<String, Away>> {
    AWAY.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Gives up on a load that failed, so a due job is skipped instead of deferred for good.
pub(crate) fn forget(id: &str) {
    away().remove(id);
}

/// A job came due for `id`: true while it is unloaded or loading again. A failed load
/// retries on the scheduler's cadence, not on every request that names the session.
fn owed(id: &str, wake: &WeakUnboundedSender<Incoming>) -> bool {
    let mut states = away();
    let Some(state) = states.get_mut(id) else {
        return false;
    };
    if due(*state, crate::daemon::now_ms()) {
        *state = Away::WakePending;
        if let Some(wake) = wake.upgrade() {
            let _worker_gone = wake.send(Incoming::Built(id.to_owned()));
        }
    }
    true
}

/// Whether a person asks this as they work. What an app may ask by itself, on a clock or after a
/// change, in the same words is not theirs: it would keep a chat that only shows loaded for good.
pub(crate) fn by_hand(method: &str, params: &Value) -> bool {
    let word = |key: &str| params.get(key).and_then(Value::as_str).unwrap_or_default();
    match method {
        DRAFT_METHOD => match word("do") {
            "peek" => false,
            "open" => !crate::draft::watched(word("sessionId"), word("path")),
            _ => true,
        },
        HISTORY_METHOD => match word("do") {
            "list" => params.get("after").is_some_and(Value::is_string),
            "compare" => !word("now").starts_with("local://"),
            _ => true,
        },
        SETTLE_METHOD => word("do") != "start" || params.get("again") == Some(&Value::Bool(true)),
        TESTS_METHOD => word("do") != "open",
        DEBUG_METHOD | BRING_METHOD => word("do") != "look",
        LSP_METHOD => !matches!(word("operation"), "diagnostics" | "hints" | "servers"),
        EDITS_METHOD
        | SEARCH_METHOD
        | LSP_PERMIT_METHOD
        | MERGE_METHOD
        | COMMIT_METHOD
        | COMMIT_MESSAGE_METHOD
        | PUSH_METHOD
        | REVERT_HUNK_METHOD => true,
        _ => false,
    }
}

/// Whether dropping the session would stop or lose something, so it stays loaded however idle.
pub(crate) fn pinned(handle: &SessionHandle) -> bool {
    let session = &handle.session;
    session.status() == yi_runtime::Status::Running
        || session.settling()
        || handle.checks.is_open()
        || std::sync::Arc::strong_count(&handle.drafting) > 1
        || !crate::update::queued(&handle.prompts).is_empty()
        || session.pending_count() > 0
        || handle
            .host
            .children_view()
            .iter()
            .any(|child| child.update.status == ChildStatus::Running)
        || kernel_pins(session.kernel_service().as_deref())
        || handle.host.family_awake()
        || yi_runtime::testing::live(session.job_owner())
        || yi_runtime::debug::live(session.job_owner())
}

/// Invariant: an awake kernel keeps its session; the kernel lifecycle saves it before it sleeps.
pub(crate) fn kernel_pins(kernel: Option<&yi_runtime::KernelService>) -> bool {
    kernel.is_some_and(yi_runtime::KernelService::awake)
}

pub(crate) fn refuse_requests(sink: &LineSink, prompts: &PendingPrompts, code: i64, why: &str) {
    crate::update::queued(prompts).retain_mut(|prompt| match prompt.request.take() {
        Some(request) => {
            respond(sink, request, Err((code, why.to_owned())));
            false
        }
        None => true,
    });
}

pub(crate) fn refuse(
    sink: &LineSink,
    session_id: &str,
    prompts: &PendingPrompts,
    code: i64,
    why: &str,
) {
    let waiting = std::mem::take(&mut *crate::update::queued(prompts));
    tell(sink, session_id, waiting, code, why);
}

/// Each prompt answered `why`, or, already answered, told by name that it was dropped.
pub(crate) fn tell(
    sink: &LineSink,
    session_id: &str,
    waiting: Vec<crate::update::PendingPrompt>,
    code: i64,
    why: &str,
) {
    for prompt in waiting {
        match prompt.request {
            Some(request) => respond(sink, request, Err((code, why.to_owned()))),
            None => {
                let dropped = prompt_dropped_update(prompt.message_id, why.to_owned());
                sink(&update_notification(session_id, dropped));
            }
        }
    }
}
pub(crate) fn lifecycle() -> tokio::time::Interval {
    drop(tokio::spawn(yi_runtime::kernel::lifecycle::run()));
    tokio::time::interval(yi_runtime::kernel::lifecycle::TICK)
}

impl AcpState {
    pub(crate) async fn next(
        &mut self,
        frames: &mut tokio::sync::mpsc::UnboundedReceiver<Incoming>,
        stop: &mut crate::stop::Stop,
        tick: &mut tokio::time::Interval,
    ) -> Option<Incoming> {
        loop {
            tokio::select! {
                incoming = frames.recv() => return incoming,
                _ = stop.next() => return None,
                _ = tick.tick() => self.evict_idle(""),
            }
        }
    }

    /// A session closed or deleted without a loaded lane: its parked schedule timer
    /// would otherwise be held forever by the eviction that unloaded it.
    pub(crate) fn release_parked(&self, id: &str) {
        yi_runtime::schedule::release_unloaded(&self.schedules_root, id);
    }

    /// Incident: only a turn counted as use, so a chat being edited in was unloaded under a person.
    /// A draft's ask counts once answered: an app sends a refused edit again every two seconds.
    pub(crate) fn used(&self, method: &str, params: &Value) {
        let id = params.get("sessionId").and_then(Value::as_str);
        let handle = id.and_then(|id| self.sessions.get(id));
        if let Some(handle) = handle.filter(|_| method != DRAFT_METHOD && by_hand(method, params)) {
            (handle.last_active).store(crate::daemon::now_ms(), Ordering::Relaxed);
        }
    }

    /// A request that replays a store, retires one, or loads one and so may unload another.
    pub(crate) fn reads_settled(&self, method: &str, params: &Value) -> bool {
        let id = params.get("sessionId").and_then(Value::as_str);
        matches!(method, "session/new" | "session/resume" | "session/close")
            || id.is_some_and(|id| !self.sessions.contains_key(id))
    }

    /// Invariant: a resume replays, and an unload retires, only a store its last run finished.
    pub(crate) async fn writes_settled(&self) {
        let settling: Vec<_> = (self.sessions.values())
            .filter(|handle| handle.session.settling())
            .map(|handle| std::sync::Arc::clone(&handle.session))
            .collect();
        let all = async {
            for session in settling {
                session.wait_settled().await;
            }
        };
        let _a_hung_capture_still_lets_it_answer = tokio::time::timeout(SETTLE_BOUND, all).await;
    }

    pub(crate) fn drop_session(&mut self, session_id: &str) {
        if let Some(handle) = self.sessions.remove(session_id) {
            crate::method::lsp::forget(session_id);
            // Incident: the turn and its queued follow-ups ran on after a close told the client
            // they were cancelled.
            handle.session.stop();
            // Incident: a title that landed after eviction appended through this handle with
            // sequence numbers the reload had taken, and the next load refused the session.
            if let Some(store) = handle.session.store() {
                yi_runtime::session_store::lock_session(&store).retire();
            }
            if let Some(lane) = handle.session.lane() {
                lane.teardown();
            }
            let closed = "the session closed before this prompt was inserted";
            refuse(
                &self.sink,
                session_id,
                &handle.prompts,
                crate::REQUEST_CANCELLED,
                closed,
            );
        }
    }

    pub(crate) fn session_id(params: &Value) -> Result<String, (i64, String)> {
        params
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or((crate::INVALID_PARAMS, "missing sessionId".to_owned()))
    }

    /// Unloads the unpinned sessions the kernel lifecycle would clean up or reclaim, never `kept`.
    pub(crate) fn evict_idle(&mut self, kept: &str) {
        let back = away().remove(kept).and_then(|_| self.sessions.get(kept));
        if let Some(heartbeats) = back.and_then(|handle| handle.session.heartbeat_service()) {
            heartbeats.rearm_channels();
        }
        let now = crate::daemon::now_ms();
        let (ids, idle): (Vec<&String>, Vec<_>) = (self.sessions.iter())
            .map(|(id, handle)| {
                let since = now.saturating_sub(handle.last_active.load(Ordering::Relaxed));
                let idle = std::time::Duration::from_millis(since);
                (
                    id,
                    (id.as_str() != kept && !pinned(handle)).then_some((idle, true)),
                )
            })
            .unzip();
        let short = yi_runtime::kernel::lifecycle::host_short();
        let chosen = yi_runtime::kernel::lifecycle::chosen(&idle, short);
        let gone: Vec<String> = chosen
            .iter()
            .filter_map(|at| ids.get(*at))
            .map(|id| (*id).clone())
            .collect();
        for id in gone {
            let handle = self.sessions.get(&id);
            if let Some(heartbeats) = handle.and_then(|handle| handle.session.heartbeat_service()) {
                let wake = self.wake.clone();
                heartbeats.hold_unloaded(move |id| owed(id, &wake));
            }
            self.user_cells.close(&id);
            self.drop_session(&id);
            away().insert(id, Away::Evicted);
        }
    }

    /// Starts loading `id` again if this worker evicted it; a no-op for any other session.
    pub(crate) fn reload(&mut self, id: &str) {
        if self.store_of(id).is_some() {
            return;
        }
        let mut states = away();
        let Some(state) = states.get_mut(id) else {
            return;
        };
        let due = matches!(*state, Away::WakePending) || due(*state, crate::daemon::now_ms());
        if !due {
            return;
        }
        *state = Away::Loading;
        drop(states);
        if self.open_later(id).is_err() {
            away().insert(
                id.to_owned(),
                Away::Failed {
                    retry_at: crate::daemon::now_ms().saturating_add(RELOAD_RETRY_MS),
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use yi_types::debug::DebugAsk;
    use yi_types::draft::DraftAsk;
    use yi_types::history::HistoryAsk;
    use yi_types::settle::BringAsk;
    use yi_types::testing::TestsAsk;

    /// Dies with a chat dropped while a person works in its files, or with one that is only shown
    /// kept for good by what an app asks on its own.
    #[test]
    fn a_persons_asks_are_use_and_an_apps_own_are_not() -> Result<(), serde_json::Error> {
        let hash = || "é".to_owned();
        let lsp = |operation: &str| json!({"operation": operation});
        let theirs = [
            (DRAFT_METHOD, serde_json::to_value(DraftAsk::Open)?),
            (
                DRAFT_METHOD,
                serde_json::to_value(DraftAsk::Save { hash: hash() })?,
            ),
            (EDITS_METHOD, json!({"do": "apply"})),
            (SEARCH_METHOD, json!({"query": "é"})),
            (
                HISTORY_METHOD,
                serde_json::to_value(HistoryAsk::Text { version: hash() })?,
            ),
            (
                HISTORY_METHOD,
                json!({"do": "compare", "was": null, "now": "git://é/a"}),
            ),
            (SETTLE_METHOD, json!({"do": "start", "again": true})),
            (SETTLE_METHOD, json!({"do": "pick"})),
            (TESTS_METHOD, serde_json::to_value(TestsAsk::List)?),
            (COMMIT_METHOD, json!({})),
            (LSP_METHOD, lsp("hover")),
            (LSP_METHOD, lsp("rename")),
        ];
        for (method, params) in theirs {
            assert!(by_hand(method, &params), "{method} {params}");
        }
        let apps = [
            (DRAFT_METHOD, serde_json::to_value(DraftAsk::Peek)?),
            (
                HISTORY_METHOD,
                serde_json::to_value(HistoryAsk::List { after: None })?,
            ),
            (TESTS_METHOD, serde_json::to_value(TestsAsk::Open)?),
            (DEBUG_METHOD, serde_json::to_value(DebugAsk::Look)?),
            (BRING_METHOD, serde_json::to_value(BringAsk::Look)?),
            (
                HISTORY_METHOD,
                json!({"do": "compare", "was": null, "now": "local://é"}),
            ),
            (SETTLE_METHOD, json!({"do": "start"})),
            (LSP_METHOD, lsp("diagnostics")),
            (LSP_METHOD, lsp("servers")),
            (yi_types::commit::CHANGES_METHOD, json!({"seen": "é"})),
            (yi_types::acp::JOB_OUTPUT_METHOD, json!({"job": 1})),
            ("session/list", json!({})),
        ];
        for (method, params) in apps {
            assert!(!by_hand(method, &params), "{method} {params}");
        }
        Ok(())
    }

    #[test]
    fn a_lag_refuses_only_unanswered_prompts() -> Result<(), Box<dyn std::error::Error>> {
        let prompts: PendingPrompts = std::sync::Arc::new(Mutex::new(vec![
            crate::update::PendingPrompt {
                text: "pending".to_owned(),
                message_id: "pending-id".to_owned(),
                request: Some(json!({"id": "pending"})),
                schema: None,
                queued: false,
                request_id: None,
            },
            crate::update::PendingPrompt {
                text: "acknowledged".to_owned(),
                message_id: "acknowledged-id".to_owned(),
                request: None,
                schema: None,
                queued: false,
                request_id: None,
            },
        ]));
        let sink: LineSink = std::sync::Arc::new(|_| {});

        refuse_requests(&sink, &prompts, -32603, "lagged");

        let waiting = crate::update::queued(&prompts);
        let prompt = waiting.first().ok_or("acknowledged prompt missing")?;
        assert_eq!(waiting.len(), 1);
        assert_eq!(prompt.message_id, "acknowledged-id");
        assert!(prompt.request.is_none());
        Ok(())
    }

    #[test]
    fn two_jobs_due_together_for_an_unloaded_session_send_one_wake()
    -> Result<(), Box<dyn std::error::Error>> {
        let (sender, mut wakes) = tokio::sync::mpsc::unbounded_channel();
        let weak = sender.downgrade();
        away().insert("two-due".to_owned(), Away::Evicted);

        assert!(owed("two-due", &weak) && owed("two-due", &weak));

        let first = wakes.try_recv();
        assert!(matches!(first, Ok(Incoming::Built(ref id)) if id == "two-due"));
        assert!(
            wakes.try_recv().is_err(),
            "the second due job queued a wake that blocks the request loop"
        );
        assert!(!owed("never-evicted", &weak));
        forget("two-due");
        Ok(())
    }

    #[test]
    fn a_scheduler_wake_starts_loading_the_evicted_session()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::collections::HashMap;
        use std::sync::Arc;
        use yi_runtime::session_store::{CreateOptions, JsonlRepo, SessionRepo};

        let root = std::env::temp_dir().join(format!(
            "yi-acp-wake-{}-{}",
            std::process::id(),
            crate::daemon::now_ms()
        ));
        let sessions = root.join("sessions");
        std::fs::create_dir_all(&sessions)?;
        let mut repo = JsonlRepo::new(sessions, root.display().to_string());
        drop(repo.create(CreateOptions {
            id: Some("wake-reload".to_owned()),
            ..CreateOptions::default()
        })?);
        let (sender, mut wakes) = tokio::sync::mpsc::unbounded_channel();
        let mut state = AcpState {
            user_cells: crate::cells::UserCells::default(),
            host_requests: crate::host::HostRequests::default(),
            repo,
            schedules_root: root.join("schedules"),
            sessions: HashMap::new(),
            building: HashMap::new(),
            failed: HashMap::new(),
            closed: std::collections::HashSet::new(),
            reloaded: HashMap::new(),
            shows: std::collections::HashSet::new(),
            opened: crate::turn::Opened::default(),
            lent: HashMap::new(),
            wake: sender.downgrade(),
            defaults: Arc::new(|| Ok(None)),
            notice: Arc::new(|| None),
            build: Arc::new(|_, _, _, _| Err("not built".to_owned())),
            admit: Arc::new(|_| Ok(crate::Admitted::default())),
            launched: HashMap::new(),
            replay_to: None,
            sink: Arc::new(|_| {}),
            pending: Arc::new(Mutex::new(Some(HashMap::new()))),
            agent_version: String::new(),
            name: None,
            initialized: true,
            cwd: root.clone(),
            home: root.join("home"),
            sessions_dir: root.join("sessions"),
            prompt_serial: 0,
            merging: Arc::default(),
            changing: Arc::default(),
        };
        away().insert("wake-reload".to_owned(), Away::Evicted);

        assert!(owed("wake-reload", &state.wake));
        assert!(matches!(
            wakes.try_recv()?,
            Incoming::Built(id) if id == "wake-reload"
        ));
        state.reload("wake-reload");
        assert!(
            state.building.contains_key("wake-reload"),
            "the scheduler wake did not start loading the evicted session"
        );
        forget("wake-reload");
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn a_failed_reload_waits_for_its_retry_instead_of_waking_on_every_job() {
        let (sender, mut wakes) = tokio::sync::mpsc::unbounded_channel();
        let weak = sender.downgrade();
        away().insert("retry".to_owned(), Away::Failed { retry_at: u64::MAX });

        assert!(owed("retry", &weak));
        assert!(wakes.try_recv().is_err(), "a failed load retried at once");
        away().insert("retry".to_owned(), Away::Failed { retry_at: 0 });
        assert!(owed("retry", &weak) && owed("retry", &weak));
        assert!(wakes.try_recv().is_ok(), "the due retry sent no wake");
        assert!(wakes.try_recv().is_err(), "one retry sent two wakes");
        forget("retry");
    }

    #[tokio::test]
    async fn an_awake_kernel_pins_its_session_until_it_sleeps() {
        use std::path::PathBuf;
        use std::sync::Arc;
        use yi_runtime::{HostRegistry, KernelService, KernelServiceOptions};

        let registry = HostRegistry::default();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let service = KernelService::new(KernelServiceOptions {
            cwd: std::env::temp_dir(),
            home: home.unwrap_or_default(),
            session_dir: None,
            family_dir: None,
            host: Arc::new(registry),
            on_restore: None,
            on_boot: None,
            sandbox: None,
            snapshot_key: None,
            per_session_state: false,
            cell_ceiling: None,
        });
        assert!(!kernel_pins(Some(&service)), "an idle kernel pins nothing");
        type Cancel = Arc<dyn Fn() -> bool + Send + Sync>;
        let cancelled: Cancel = Arc::new(|| false);
        service
            .execute_user_cell("unsaved_pin_probe = 1", &cancelled)
            .await;
        assert!(
            kernel_pins(Some(&service)),
            "an awake kernel let its session unload"
        );
        service.kill().await;
        assert!(
            !kernel_pins(Some(&service)),
            "a sleeping kernel still pins its session"
        );
    }
}
