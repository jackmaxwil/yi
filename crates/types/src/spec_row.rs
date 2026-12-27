//! What one `spec` call showed, as its result's details carry it under [`KEY`]: a row a
//! requirement. The runtime writes it; the terminal UI and the desktop draw from it.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::spec::{ReqId, Status};

/// The details key a `spec` result carries its [`SpecCall`] under.
pub const KEY: &str = "spec";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpecCall {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<SpecRow>,
    /// The call made the spec or asked for it, so the whole table is worth a look.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub listed: bool,
    /// Files changed since the check last read the rows; a screen sets it too as later calls write.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stale: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<ReqId>,
    /// Why the spec was turned down or its check did not run, a sentence each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trouble: Vec<String>,
    /// What the check printed that counts for nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpecRow {
    pub id: ReqId,
    pub text: String,
    /// What the check says it looks at, or for a red row what it found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    /// Absent until a run after the spec was made reads the row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    /// A number to improve, which neither passes nor fails.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub metric: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// How a row reads, by its mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Passed,
    Failed,
    /// It passed, and the files changed since.
    Stale,
    Unchecked,
    Metric,
}

impl SpecRow {
    pub fn mark(&self, stale: bool) -> Mark {
        match (self.metric, self.status) {
            (true, _) => Mark::Metric,
            (false, Some(Status::Green)) if stale => Mark::Stale,
            (false, Some(Status::Green)) => Mark::Passed,
            (false, Some(Status::Red | Status::Missing)) => Mark::Failed,
            (false, None) => Mark::Unchecked,
        }
    }
}

impl SpecCall {
    pub fn mark(&self, row: &SpecRow) -> Mark {
        row.mark(self.stale)
    }

    /// Reads a tool result's details; `None` for a result that carries no spec record.
    pub fn read(details: &Value) -> Option<Self> {
        serde_json::from_value(details.get(KEY)?.clone()).ok()
    }

    /// Rows that pass, of those that can.
    pub fn count(&self) -> (usize, usize) {
        let judged = self.rows.iter().filter(|row| !row.metric);
        let passed = judged
            .clone()
            .filter(|row| row.status == Some(Status::Green));
        (passed.count(), judged.count())
    }

    /// Every row that can pass does, on the files as they are.
    pub fn whole(&self) -> bool {
        let (passed, total) = self.count();
        !self.stale && total > 0 && passed == total
    }

    /// The row to look at first: the first that fails, else the first not read yet.
    pub fn first(&self) -> Option<&SpecRow> {
        let of = |mark: Mark| self.rows.iter().find(|row| self.mark(row) == mark);
        of(Mark::Failed).or_else(|| of(Mark::Unchecked))
    }
}
