//! The durable task board: what a session left running outside its turn — a background shell, an
//! admitted child, a question awaiting the person — as one journal its own transcript holds.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const TASK_ENTRY_TYPE: &str = "task";
pub const TASK_BOARD_FORMAT: u32 = 1;
/// Rows a board keeps; settled ones are evicted oldest first past it, open ones never.
pub const MAX_TASKS: usize = 64;

/// A board row's id, `task<n>`; minted by the store, never reused, and its own namespace so a
/// row's id is never read as the job number it cites.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TaskId(String);

impl TaskId {
    pub fn minted(number: u64) -> Self {
        Self(format!("task{number}"))
    }

    pub fn parse(token: &str) -> Option<Self> {
        let digits = token.strip_prefix("task")?;
        (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| Self(token.to_owned()))
    }

    pub fn number(&self) -> Option<u64> {
        self.0.strip_prefix("task")?.parse().ok()
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for TaskId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// One id per process, stamped on every row: job numbers restart in a new process and a child's
/// roster is empty after one, so this is what a resumed session tells its own live work by.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RunId(String);

impl RunId {
    /// The id this process stamps on the rows it opens, minted where the clock is read.
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What a row is about. A kind this build does not know re-emits verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskKind {
    Shell,
    Child,
    Ask,
    #[serde(untagged)]
    Other(String),
}

impl TaskKind {
    pub fn word(&self) -> &str {
        match self {
            Self::Shell => "shell",
            Self::Child => "child",
            Self::Ask => "ask",
            Self::Other(tag) => tag,
        }
    }
}

/// How a row ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskOutcome {
    Exited(i32),
    Killed,
    Completed,
    Failed(String),
    Answered,
    Expired,
    #[serde(untagged)]
    Other(String),
}

impl TaskOutcome {
    /// The word a row shows, and the word its notification is judged by.
    pub fn word(&self) -> String {
        match self {
            Self::Exited(code) => format!("exit {code}"),
            Self::Killed => "killed".to_owned(),
            Self::Completed => "completed".to_owned(),
            Self::Failed(cause) => format!("failed: {cause}"),
            Self::Answered => "answered".to_owned(),
            Self::Expired => "expired".to_owned(),
            Self::Other(tag) => tag.clone(),
        }
    }

    /// Invariant: a shell that exited 0 is the one quiet ending; every other failure and loss is
    /// worth an interruption, and so is a question nobody has answered.
    pub fn needs_you(&self) -> bool {
        match self {
            Self::Exited(0) => false,
            Self::Exited(_) | Self::Killed | Self::Failed(_) | Self::Expired => true,
            Self::Completed | Self::Answered | Self::Other(_) => false,
        }
    }
}

/// Where a row stands. A state this build does not know re-emits verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskState {
    Open,
    Settled(TaskOutcome),
    Dropped(String),
    Lost(String),
    #[serde(untagged)]
    Other(String),
}

impl TaskState {
    pub fn is_open(&self) -> bool {
        matches!(self, Self::Open)
    }

    /// The word a row shows: what it did, or why it is gone.
    pub fn word(&self) -> String {
        match self {
            Self::Open => "running".to_owned(),
            Self::Settled(outcome) => outcome.word(),
            Self::Dropped(why) => format!("dropped: {why}"),
            Self::Lost(why) => format!("lost: {why}"),
            Self::Other(tag) => tag.clone(),
        }
    }

    /// A row whose ending asks the person for something: a loss, or a settle worth noticing.
    pub fn needs_you(&self) -> bool {
        match self {
            Self::Open | Self::Dropped(_) | Self::Other(_) => false,
            Self::Settled(outcome) => outcome.needs_you(),
            Self::Lost(_) => true,
        }
    }
}

/// What a row cites, so the panel acts through the verb that already owns the thing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskRef {
    Shell {
        job: u64,
    },
    Child {
        id: String,
        name: String,
    },
    Ask {
        index: usize,
        tool: String,
    },
    #[serde(untagged)]
    Other(String),
}

impl TaskRef {
    /// The address a reader opens to reach the same thing, or nothing for a row with none.
    pub fn address(&self) -> Option<String> {
        match self {
            Self::Shell { job } => Some(format!("job://{job}")),
            Self::Child { name, .. } => Some(format!("agent://{name}")),
            Self::Ask { .. } | Self::Other(_) => None,
        }
    }
}

/// One row, and the `custom{task}` payload the board rides: the whole board goes in every entry,
/// so the newest entry is the state and a resume replays nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRecord {
    pub id: TaskId,
    pub kind: TaskKind,
    pub subject: String,
    pub state: TaskState,
    pub run: RunId,
    pub opened_at: u64,
    pub at: u64,
    pub reference: TaskRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl crate::entry::CustomRecord for TaskRecord {
    const TYPE: &'static str = TASK_ENTRY_TYPE;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TaskBoard {
    pub format: u32,
    pub next_id: u64,
    pub tasks: Vec<TaskRecord>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for TaskBoard {
    fn default() -> Self {
        Self {
            format: TASK_BOARD_FORMAT,
            next_id: 0,
            tasks: Vec::new(),
            extra: Map::new(),
        }
    }
}

impl TaskBoard {
    pub fn get(&self, id: &TaskId) -> Option<&TaskRecord> {
        self.tasks.iter().find(|row| row.id == *id)
    }

    pub fn open(&self) -> impl Iterator<Item = &TaskRecord> {
        self.tasks.iter().filter(|row| row.state.is_open())
    }

    /// Rows the cap evicted, kept so a view can name what it can no longer show.
    pub fn evicted(&self) -> u64 {
        self.extra
            .get(EVICTED_KEY)
            .and_then(Value::as_u64)
            .unwrap_or(0)
    }

    pub fn set_evicted(&mut self, count: u64) {
        self.extra
            .insert(EVICTED_KEY.to_owned(), Value::from(count));
    }
}

/// The key the evicted count rides under in a board's `extra`.
pub const EVICTED_KEY: &str = "evicted";

/// One row as a surface draws it: the words, the mark and the action, built once for both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardRow {
    pub id: TaskId,
    pub mark: char,
    pub kind_word: String,
    pub subject: String,
    pub state_word: String,
    pub age_ms: u64,
    pub needs_you: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    pub action: BoardAction,
}

/// What a surface does when a row is taken.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BoardAction {
    None,
    ReadJob(u64),
    OpenChild(String),
    TakeAsk(usize),
    #[serde(untagged)]
    Other(String),
}

/// The one view both surfaces draw: `kept` of `total` rows, and why when they differ.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardView {
    pub rows: Vec<BoardRow>,
    pub kept: usize,
    pub total: usize,
}

/// The `custom{task}` entry payload: the op that ran, who ran it, and the whole board after it,
/// so the newest entry is the state a resume reads and no replay is needed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskBoardRecord {
    pub op: String,
    pub actor: String,
    pub at: u64,
    pub touched: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<TaskId>,
    pub board: TaskBoard,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl crate::entry::CustomRecord for TaskBoardRecord {
    const TYPE: &'static str = TASK_ENTRY_TYPE;
}
