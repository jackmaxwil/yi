use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Goal status vocabulary (design §15.1). The model may report
/// `Complete`/`Blocked`; the host owns the rest (§15.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalStatus {
    Active,
    Paused,
    Blocked,
    UsageLimited,
    BudgetLimited,
    Complete,
    #[serde(untagged)]
    Other(String),
}

impl GoalStatus {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Active)
    }

    /// Terminal states free the session for a new goal (§15.1 create rule).
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::BudgetLimited | Self::Complete)
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Blocked => "blocked",
            Self::UsageLimited => "usage_limited",
            Self::BudgetLimited => "budget_limited",
            Self::Complete => "complete",
            Self::Other(other) => other.as_str(),
        }
    }
}

/// One goal per session (design §15.1), stored as a session-store fact beside the header, never
/// a transcript entry, so compaction cannot lose it. Timestamps are epoch milliseconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Goal {
    pub objective: String,
    pub status: GoalStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_budget: Option<u64>,
    pub tokens_used: u64,
    pub time_used_seconds: u64,
    pub created: u64,
    pub updated: u64,
    /// Executable completion gate: `goal.update(complete)` is rejected unless
    /// this command exits 0 (host-run; the model cannot mutate it via update).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_timeout_ms: Option<u64>,
    /// Output tail of the last failing check run — the persisted audit of a
    /// rejected completion claim, carried into the continuation prompt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_failure: Option<String>,
    /// L5 ledger: HIGH discoveries recorded against this goal. A row blocks
    /// `goal.update(complete)` until its check passes, so the reminder is a gate, not a timer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discoveries: Vec<crate::subagent::Discovery>,
    /// Set when an ACP client's `goal.create` made it; absent, the person's or the model's goal,
    /// which a client neither settles nor replaces.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_client: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
