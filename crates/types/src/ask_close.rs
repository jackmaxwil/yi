//! The lines `yi ask --json` closes a run with, after its event stream.

use serde::{Deserialize, Serialize};

use crate::present;
use serde_json::{Map, Value};

use crate::event::RunEnd;
use crate::message::{StopReason, Usage};
use crate::wire::{SessionId, Unknown, UnknownTag};

/// One closing line, named by its `type`; `final` is always the last line a run prints. A
/// `type` a newer Yi writes decodes to `Other` and re-emits verbatim.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AskLine {
    Final(FinalLine),
    Check(CheckLine),
    Denied(DeniedLine),
    Leftovers(LeftoversLine),
    NoAnswer(NoAnswerLine),
    #[serde(untagged)]
    Other(Unknown<AskTag>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AskTag;

impl UnknownTag for AskTag {
    const TAG: &'static str = "type";
    const KNOWN: &'static [&'static str] = &["final", "check", "denied", "leftovers", "no_answer"];
}

/// Why the run stopped, in the one vocabulary a driver branches on; a kind a newer Yi writes
/// decodes to `Other` and re-emits verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FinalKind {
    Stop,
    Error,
    Quota,
    Timeout,
    Deadline,
    NoAnswer,
    #[serde(untagged)]
    Other(String),
}

impl FinalKind {
    pub fn wire_name(&self) -> String {
        serde_json::to_string(self)
            .unwrap_or_default()
            .trim_matches('"')
            .to_owned()
    }
}

/// The `final` line. `class` and `message` ride an error, quota or timeout; `window` and
/// `reset` ride a quota line only, `null` when the provider's text named none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FinalLine {
    pub kind: FinalKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub window: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub reset: Option<Option<String>>,
    /// This run's own usage, billed rows on its lanes included; the session's total is in its
    /// stats. A float cost is an f64 sum and may differ from its parts in the last digit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    #[serde(rename = "sessionId", default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl FinalLine {
    pub fn new(kind: FinalKind) -> Self {
        Self {
            kind,
            class: None,
            message: None,
            window: None,
            reset: None,
            usage: None,
            session_id: None,
            extra: Map::new(),
        }
    }
}

/// How a `--check` chase was released.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckKind {
    Green,
    Cap,
    Deadline,
    Ended,
    Spawn,
    Timeout,
    #[serde(untagged)]
    Other(String),
}

/// The `check` line: `evidence` is the first line of the last failure (in an ACP record, its
/// first lines up to the record's `cut`), the last red's evidence when green.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckLine {
    pub kind: CheckKind,
    pub commands: Vec<String>,
    pub reds: u32,
    pub reprompts: u32,
    pub evidence: String,
    /// The re-prompt cap the loop ran under; `yi ask`'s own line leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap: Option<u32>,
    /// A `[…]` row when `evidence` kept the first line of a longer failure, naming the rerun.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The `denied` line: the refused call a headless run ended on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeniedLine {
    pub tool: String,
    pub args: Value,
    pub reason: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LeftoverChild {
    pub name: String,
    pub state: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenRequest {
    pub id: String,
    pub from: String,
    pub to: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The `leftovers` line: what the run leaves live; it ends with the run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LeftoversLine {
    pub children: Vec<LeftoverChild>,
    pub services: Vec<String>,
    pub requests: Vec<OpenRequest>,
    pub undelivered: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The `no_answer` line: an eval run that ended without a final answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoAnswerLine {
    pub last_stop: Option<StopReason>,
    pub reason: RunEnd,
    pub said_anything: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
