use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// A parent's word to its child's worker on another host that it is there; it takes no params.
pub const PING_METHOD: &str = "_yi/ping";

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ChildId(pub String);

impl ChildId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChildStatus {
    Running,
    Completed,
    Error,
    /// A state a newer Yi wrote; it re-emits verbatim.
    #[serde(untagged)]
    Other(String),
}

impl ChildStatus {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Error => "error",
            Self::Other(status) => status,
        }
    }
}

/// Why a run failed, as a closed set a client can branch on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailClass {
    RefusedSpawn,
    Provider,
    KernelDeath,
    RedCheck,
    Deadline,
    /// The run stopped because it spent the token lease its parent drew for it.
    LeaseSpent,
    /// The loop gave the run up after its replies kept being cut at the output limit.
    OutputLimit,
    /// The child's transcript stopped taking entries, which stops the run and every later one.
    Unsaved,
    /// A class a newer host named; the ending it rides on still reads as a failure.
    #[serde(other)]
    Other,
}

/// How a child's run ended. The wire status, the member state and the parent's notice are
/// all read from this one value, so no two surfaces tell different stories of one exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChildExit {
    Completed,
    Failed {
        class: FailClass,
    },
    Interrupted,
    Reaped,
    Repossessed,
    /// A kind a newer host named, decoded rather than failing the update that carries it.
    #[serde(other)]
    Other,
}

/// The loop's own word that it re-drove a run, carried as `signal` beside a record's data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopSignal {
    RepeatBreak,
    LengthRedrive,
    LetGo,
}

/// What the child is doing right now, as opposed to how its run ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChildActivity {
    Waiting,
    Writing,
    Executing,
    /// An activity this build does not know, written by a newer build; kept as written.
    #[serde(untagged)]
    Other(String),
}

/// A finding the child made outside its own task. `violates_check_of` names an ancestor task
/// whose check the runtime re-runs, so a child cannot declare its own finding critical.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Discovery {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub violates_check_of: Option<crate::plan::TaskId>,
    pub fingerprint: String,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// The answer a checked child owes its parent. `discoveries` is required and may be empty:
/// an absent field does not decode, keeping a malformed result fatal instead of a null.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChildResult {
    pub value: serde_json::Value,
    pub discoveries: Vec<Discovery>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// Design §11: the one typed status surface for a running child, so a client reads counts and
/// activity instead of re-deriving them from the child's event stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChildUpdate {
    pub id: ChildId,
    pub name: String,
    pub status: ChildStatus,
    pub activity: ChildActivity,
    pub tool_use_count: u64,
    /// This incarnation's fresh spend: the cache-excluded fold of its replies, so a cached
    /// prefix is not charged to the child again on every turn.
    pub token_count: u64,
    /// Dollars this incarnation's replies were billed; absent before its first priced reply, and from a host older than the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<serde_json::Number>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_preview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Absent while the child runs, and from a host older than the typed exit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<ChildExit>,
    /// Absent unless a live child waits on its parent or has stalled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flag: Option<ChildFlag>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
}

/// The family state a live child's status alone does not say. `note` is `rlm.status`'s own:
/// `asks <request id>: <question>` for a question, the stall's reason for `stuck`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ChildFlag {
    NeedsYou {
        note: String,
    },
    Stuck {
        note: String,
    },
    /// A state a newer host named, decoded rather than failing the update that carries it.
    #[serde(other)]
    Other,
}

/// The custom entry type of a parent's child trail.
pub const CHILD_ENTRY: &str = "child";

/// One line of the trail a parent keeps on its own transcript: where each child's transcript
/// lives and how its run ended. `path` is relative to the directory of the parent's file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ChildTrail {
    Spawned(ChildSpawned),
    Ended(ChildEnded),
    /// A line a newer host wrote; the scan that finds older children reads past it.
    #[serde(other)]
    Other,
}

/// `brief` is the SHA-256 of the prompt the child was spawned with, hex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChildSpawned {
    pub name: String,
    pub id: ChildId,
    pub session: String,
    pub path: String,
    pub brief: String,
    /// The tool call id of the kernel cell running when the host admitted the child; absent
    /// outside a cell, and from a host older than the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawned_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// Absent from a host older than the field; such a child cannot be built again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract: Option<ChildContract>,
}

/// What a child was admitted with. `kwargs` are `rlm.run`'s, less the context values its first
/// message carries; `model` and `thinking` are what they resolved to, `cwd` the parent's own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChildContract {
    pub kwargs: Map<String, Value>,
    pub model: String,
    pub thinking: String,
    pub cwd: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChildEnded {
    pub name: String,
    pub id: ChildId,
    pub exit: ChildExit,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<serde_json::Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<BriefReport>,
}

/// What a finished child's own calls say about the brief it was sent. Sizes are bytes; `looked_up` holds at most the rows a notice shows, `looked_up_total` every file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BriefReport {
    pub brief_bytes: u64,
    pub result_bytes: u64,
    /// Cut rows the brief itself carried: entries or lines its size cap dropped.
    pub cut_rows: u32,
    pub looked_up_total: u32,
    pub looked_up: Vec<LookedUp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_cut: Option<String>,
}

/// `held` is the line range (`L10-40`, `whole`) the parent's transcript already carried when it
/// spawned the child; `children` counts the parent's children that looked the file up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LookedUp {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
    pub children: u32,
}
