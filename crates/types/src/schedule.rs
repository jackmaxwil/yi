use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::plan::doc::TodoLabel;
use crate::url::Url;

/// Job lifecycle (design §15.2); each status serializes as its lowercase wire string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobStatus {
    Active,
    Paused,
    Completed,
    Cancelled,
    /// A state a newer Yi wrote; it re-emits verbatim.
    #[serde(untagged)]
    Other(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobSource {
    Cron,
    Heartbeat,
    RlmHeartbeat,
}

/// How a due prompt reaches a busy session (design §15.2): `Steer` interrupts
/// the current turn at the next boundary, `FollowUp` waits for idle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryMode {
    Steer,
    FollowUp,
}

/// Schedule shape (design §15.2). `expression` keeps the user's original text;
/// `interval_ms` is set only for `Interval`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScheduleKind {
    Once,
    Cron,
    Interval,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CronSchedule {
    pub kind: ScheduleKind,
    pub expression: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interval_ms: Option<u64>,
}

/// What a tick does while an earlier tick's todo is open: `skip` creates none, `buffer_one`
/// keeps at most one more waiting behind it, `allow` always creates. Absent is `skip`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Overlap {
    Skip,
    BufferOne,
    Allow,
    #[serde(untagged)]
    Other(String),
}

/// Ticks that came due while the host slept or was down: `once` creates one todo whose note
/// counts them, `skip` creates none, `all` creates one per tick. Absent is `once`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatchUp {
    Once,
    Skip,
    All,
    #[serde(untagged)]
    Other(String),
}

/// A clock subscription `clock://<schedule>` (§15.2, D39: epoch ms, Yi's own format): a tick
/// makes a todo of `label`, `prompt` (its note) and `intent`, or unblocks `unblocks`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub status: JobStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<JobSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery_mode: Option<DeliveryMode>,
    pub session_id: String,
    pub cwd: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub prompt: String,
    pub schedule: CronSchedule,
    pub created_at: u64,
    pub updated_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_skipped_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub run_count: u64,
    /// The addresses of the user's words that set the subscription up.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub intent: Vec<Url>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlap: Option<Overlap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catch_up: Option<CatchUp>,
    /// A durable timer: the session todo blocked on this job's `clock://` address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unblocks: Option<TodoLabel>,
    /// Held by the kill switch, apart from `status`, until `/heartbeat resume`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub halted: bool,
    /// A channel subscription: each tick reads the buffer past its ack instead of the clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<crate::channel::ChannelSub>,
    /// The plan owning the todo `unblocks` names, which unblocks through that plan's engine
    /// whether or not the session's list shows the row: a sub-plan's is never shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<crate::plan::doc::PlanId>,
    /// A durable job watcher polling until success, failure, or stall fires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watcher: Option<WatcherJob>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Terminal trigger that woke a session from a durable watcher.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WatcherTrigger {
    Succeeded,
    Failed,
    Stalled,
    /// The watch's own limit passed with none of the others reached.
    #[serde(rename = "timed_out")]
    TimedOut,
    #[serde(untagged)]
    Other(String),
}

impl WatcherTrigger {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Stalled => "stalled",
            Self::TimedOut => "timed_out",
            Self::Other(tag) => tag.as_str(),
        }
    }

    /// The mark and the word every surface shows for how a watch ended.
    pub fn shown(&self) -> (char, &str) {
        match self {
            Self::Succeeded => ('●', "met"),
            Self::Failed => ('✕', "failed"),
            Self::Stalled => ('▲', "stalled"),
            Self::TimedOut => ('▲', "ran out"),
            Self::Other(tag) => ('◷', tag.as_str()),
        }
    }
}

/// Specification for a durable multi-hour watcher attached to a blocked todo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatcherSpec {
    pub probe: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub success: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail_probe: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stall_ms: Option<u64>,
    #[serde(default, flatten)]
    pub extra: Map<String, Value>,
}

impl WatcherSpec {
    pub fn commands(&self) -> Vec<String> {
        let mut cmds = vec![self.probe.clone()];
        if let Some(fail_probe) = &self.fail_probe {
            cmds.push(fail_probe.clone());
        }
        if let Some(progress) = &self.progress {
            cmds.push(progress.clone());
        }
        cmds
    }
}

/// Durable runtime state for an active or completed watcher job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatcherJob {
    pub spec: WatcherSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_probe_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_progress: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_progress_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default)]
    pub probe_count: u64,
    #[serde(default)]
    pub transient_errors: u64,
    /// Probes in a row that exited non-zero with the same words on stderr, which a watch for a
    /// file or a command that does not exist repeats until its limit.
    #[serde(default, skip_serializing_if = "none")]
    pub repeat_failures: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triggered: Option<WatcherTrigger>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_reason: Option<String>,
    /// Each time what the probe saw changed, oldest first; past a cap the oldest are let go.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<WatcherChange>,
    /// How many changes there have been in all, which `changes` may hold fewer of.
    #[serde(default, skip_serializing_if = "none")]
    pub changed: u64,
    /// The longest the watch runs and when it began, in milliseconds, written together: a
    /// watch with no limit, as a todo arms, carries neither.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_ms: Option<u64>,
    #[serde(default, flatten)]
    pub extra: Map<String, Value>,
}

fn none(count: &u64) -> bool {
    *count == 0
}

/// One change in what a watcher's probe saw: when, on the scheduler's clock, and the line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatcherChange {
    pub at: u64,
    pub saw: String,
    #[serde(default, flatten)]
    pub extra: Map<String, Value>,
}

impl WatcherJob {
    pub fn new(spec: WatcherSpec, now_ms: u64) -> Self {
        Self {
            spec,
            last_probe_at: None,
            last_progress: None,
            last_progress_at: Some(now_ms),
            last_output: None,
            last_error: None,
            probe_count: 0,
            transient_errors: 0,
            repeat_failures: 0,
            triggered: None,
            trigger_reason: None,
            changes: Vec::new(),
            changed: 0,
            started_at: None,
            limit_ms: None,
            extra: Map::new(),
        }
    }

    pub fn limited(mut self, limit_ms: Option<u64>, now_ms: u64) -> Self {
        self.started_at = limit_ms.map(|_| now_ms);
        self.limit_ms = limit_ms;
        self
    }
}

/// The key a tick's stamp rides under in the todo it creates.
pub const CLOCK_KEY: &str = "clock";

/// A tick's stamp on its todo: the job that ticked, the tick's time, and how many ticks the
/// todo stands for, more than one when ticks were missed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClockStamp {
    pub job: String,
    pub at: u64,
    pub ticks: u64,
}

pub const HALT_ENTRY_TYPE: &str = "halt";

/// The `custom{halt}` entry: the kill switch (`halted`) or its undo, with the clock jobs it held
/// or released and the sessions whose running turn it interrupted or whose hold it lifted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HaltRecord {
    pub halted: bool,
    pub at: u64,
    pub jobs: u64,
    pub sessions: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A claimed-but-unresolved delivery (design §15.2): persisted before the prompt
/// is delivered so a crash between claim and delivery is recoverable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchRecord {
    pub id: String,
    pub job_id: String,
    pub claimed_at: u64,
    pub scheduled_for: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The `scheduled-jobs.json` disk shape.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleState {
    #[serde(default)]
    pub jobs: Vec<Job>,
    #[serde(default)]
    pub dispatches: Vec<DispatchRecord>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl crate::entry::CustomRecord for HaltRecord {
    const TYPE: &'static str = HALT_ENTRY_TYPE;
}
