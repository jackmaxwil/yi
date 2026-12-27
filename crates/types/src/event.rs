use serde::{Deserialize, Serialize};

use serde_json::Value;

use crate::message::{AgentMessage, Content, StopReason};
use crate::wire::{Unknown, UnknownTag};

/// The tools that may change a workspace's files; any tool whose result counts `applied` edits does too.
pub const WRITING_TOOLS: [&str; 4] = ["bash", "edit", "write", "ipython"];

/// Whether a call of `tool` whose result carried `details` may have changed the workspace's files.
pub fn writes(tool: &str, details: &Value) -> bool {
    WRITING_TOOLS.contains(&tool) || details.get("applied").and_then(Value::as_u64) > Some(0)
}

/// A delta is a delta (D145): only `Start` carries the message; every other
/// event carries its own bytes, and [`apply`] folds them into one accumulator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AssistantMessageEvent {
    Start {
        partial: AgentMessage,
    },
    TextStart {
        #[serde(rename = "contentIndex")]
        content_index: usize,
    },
    TextDelta {
        #[serde(rename = "contentIndex")]
        content_index: usize,
        delta: String,
    },
    TextEnd {
        #[serde(rename = "contentIndex")]
        content_index: usize,
        content: String,
    },
    ThinkingStart {
        #[serde(rename = "contentIndex")]
        content_index: usize,
    },
    ThinkingDelta {
        #[serde(rename = "contentIndex")]
        content_index: usize,
        delta: String,
    },
    ThinkingEnd {
        #[serde(rename = "contentIndex")]
        content_index: usize,
        content: String,
    },
    #[serde(rename = "toolcall_start")]
    ToolCallStart {
        #[serde(rename = "contentIndex")]
        content_index: usize,
        /// The tool's name when the provider sends it with the block's start, so a surface can
        /// draw the call while its arguments stream.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    #[serde(rename = "toolcall_delta")]
    ToolCallDelta {
        #[serde(rename = "contentIndex")]
        content_index: usize,
        delta: String,
    },
    #[serde(rename = "toolcall_end")]
    ToolCallEnd {
        #[serde(rename = "contentIndex")]
        content_index: usize,
        #[serde(rename = "toolCall")]
        tool_call: Content,
    },
    /// The request has not reached the model yet: the provider asked it to wait.
    Waiting {
        wait: Wait,
    },
    Done {
        reason: StopReason,
        message: AgentMessage,
    },
    Error {
        reason: StopReason,
        error: AgentMessage,
    },
}

/// Folds one event into the message in place: `*Start` pushes a block, deltas grow it,
/// `*End` settles it, and a whole message (`Start`, `Done`, `Error`) replaces it.
pub fn apply(message: &mut AgentMessage, event: &AssistantMessageEvent) {
    let content = match message {
        AgentMessage::Assistant { content, .. } => content,
        _ => match event {
            AssistantMessageEvent::Start { partial } => {
                *message = partial.clone();
                return;
            }
            _ => return,
        },
    };
    match event {
        AssistantMessageEvent::Start { partial } => *message = partial.clone(),
        AssistantMessageEvent::Done { message: done, .. } => *message = done.clone(),
        AssistantMessageEvent::Error { error, .. } => *message = error.clone(),
        AssistantMessageEvent::TextStart { content_index } => place(
            content,
            *content_index,
            Content::Text {
                text: String::new(),
                text_signature: None,
            },
        ),
        AssistantMessageEvent::ThinkingStart { content_index } => place(
            content,
            *content_index,
            Content::Thinking {
                thinking: String::new(),
                thinking_signature: None,
                redacted: None,
                reasoning_field: None,
                reasoning_details: None,
            },
        ),
        AssistantMessageEvent::ToolCallStart {
            content_index,
            name,
        } => place(
            content,
            *content_index,
            Content::ToolCall {
                id: String::new(),
                name: name.clone().unwrap_or_default(),
                arguments: serde_json::Map::new(),
                thought_signature: None,
                namespace: None,
            },
        ),
        AssistantMessageEvent::TextDelta {
            content_index,
            delta,
        } => {
            if let Some(Content::Text { text, .. }) = content.get_mut(*content_index) {
                text.push_str(delta);
            }
        }
        AssistantMessageEvent::ThinkingDelta {
            content_index,
            delta,
        } => {
            if let Some(Content::Thinking { thinking, .. }) = content.get_mut(*content_index) {
                thinking.push_str(delta);
            }
        }
        AssistantMessageEvent::TextEnd {
            content_index,
            content: full,
        } => {
            if let Some(Content::Text { text, .. }) = content.get_mut(*content_index) {
                *text = full.clone();
            }
        }
        AssistantMessageEvent::ThinkingEnd {
            content_index,
            content: full,
        } => {
            if let Some(Content::Thinking { thinking, .. }) = content.get_mut(*content_index) {
                *thinking = full.clone();
            }
        }
        AssistantMessageEvent::ToolCallEnd {
            content_index,
            tool_call,
        } => place(content, *content_index, tool_call.clone()),
        AssistantMessageEvent::ToolCallDelta { .. } | AssistantMessageEvent::Waiting { .. } => {}
    }
}

/// Puts `block` at `index`, growing the vector so an out-of-order start
/// (a provider that numbers blocks past the ones it sent) still lands.
fn place(content: &mut Vec<Content>, index: usize, block: Content) {
    if index < content.len() {
        if let Some(slot) = content.get_mut(index) {
            *slot = block;
        }
        return;
    }
    while content.len() < index {
        content.push(Content::Text {
            text: String::new(),
            text_signature: None,
        });
    }
    content.push(block);
}

/// The closed failure taxonomy in a tool result's `details.errorKind`, which
/// `yi stats` aggregates; the wire name is the variant in lower snake case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolErrorKind {
    Denied,
    NotFound,
    InvalidArgs,
    Aborted,
    StaleTag,
    NoopLoop,
    /// The call named state the world no longer holds: a plan already closed, a label gone.
    Stale,
    /// The tool understood the call and the rules said no: a cycle, a failing check, a cap.
    Verdict,
    ToolError,
    /// Left unrun: an earlier write or command in the same message failed.
    NotRun,
}

/// What a person is shown: a call that ran and fell short (a non-zero exit, a rule's verdict in
/// `details.errorKind`) reads as failed, though `is_error` tells the model the call ran.
pub fn shown_failed(is_error: bool, details: &serde_json::Value) -> bool {
    is_error
        || details
            .get("exitCode")
            .and_then(serde_json::Value::as_i64)
            .is_some_and(|code| code != 0)
        || ToolErrorKind::from_details(details) == Some(ToolErrorKind::Verdict.as_str())
}

impl ToolErrorKind {
    pub fn from_details(details: &Value) -> Option<&str> {
        details.get("errorKind").and_then(Value::as_str)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Denied => "denied",
            Self::NotFound => "not_found",
            Self::InvalidArgs => "invalid_args",
            Self::Aborted => "aborted",
            Self::StaleTag => "stale_tag",
            Self::NoopLoop => "noop_loop",
            Self::Stale => "stale",
            Self::Verdict => "verdict",
            Self::ToolError => "tool_error",
            Self::NotRun => "not_run",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolResult {
    pub content: Vec<Content>,
    pub details: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<crate::message::Usage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added_tool_names: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminate: Option<bool>,
}

/// `{"type":"event_gap","dropped":N}`: a reader fell behind the event broadcast and lost `dropped`
/// events. It rides the event streams as a line of its own; a Pi client skips a type it does not know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename = "event_gap")]
pub struct EventGap {
    pub dropped: u64,
}

/// Why a run ended, carried on its `agent_end` event. A reason a newer Yi writes decodes to
/// `Other` and re-emits verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunEnd {
    /// The model stopped with nothing left to run.
    Stop,
    /// The provider failed the request and the loop did not retry past it.
    Error,
    /// An interrupt, or the deadline cutting a reply mid-stream.
    Aborted,
    /// The length or cut strikes reached their cap.
    Length,
    /// The repeat guard stopped a run that kept sending one tool batch.
    Guard,
    /// The host asked the loop to stop after a turn: a wind-down, a last word or a turn cap.
    Drained,
    #[serde(untagged)]
    Other(String),
}

impl RunEnd {
    /// The end a run reaches when it stops on this reply's own stop reason.
    pub fn of(stop: &StopReason) -> Self {
        match stop {
            StopReason::Length => Self::Length,
            StopReason::Error => Self::Error,
            StopReason::Aborted => Self::Aborted,
            StopReason::Stop
            | StopReason::ToolUse
            | StopReason::Pending
            | StopReason::Deferred
            | StopReason::Other(_) => Self::Stop,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    AgentStart,
    AgentEnd {
        messages: Vec<AgentMessage>,
        /// Why the run ended; absent from producers that predate it and from synthetic ends.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<RunEnd>,
    },
    TurnStart,
    TurnEnd {
        message: AgentMessage,
        #[serde(rename = "toolResults")]
        tool_results: Vec<AgentMessage>,
    },
    MessageStart {
        message: AgentMessage,
    },
    MessageUpdate {
        #[serde(rename = "assistantMessageEvent")]
        assistant_message_event: AssistantMessageEvent,
    },
    MessageEnd {
        message: AgentMessage,
    },
    ToolExecutionStart {
        #[serde(rename = "toolCallId")]
        tool_call_id: String,
        #[serde(rename = "toolName")]
        tool_name: String,
        args: Value,
    },
    ToolExecutionUpdate {
        #[serde(rename = "toolCallId")]
        tool_call_id: String,
        #[serde(rename = "toolName")]
        tool_name: String,
        args: Value,
        #[serde(rename = "partialResult")]
        partial_result: ToolResult,
    },
    ToolExecutionEnd {
        #[serde(rename = "toolCallId")]
        tool_call_id: String,
        #[serde(rename = "toolName")]
        tool_name: String,
        result: ToolResult,
        #[serde(rename = "isError")]
        is_error: bool,
    },
    PermissionRequested {
        #[serde(rename = "toolCallId")]
        tool_call_id: String,
        title: String,
        description: String,
    },
    PermissionResolved {
        #[serde(rename = "toolCallId")]
        tool_call_id: String,
        allowed: bool,
    },
    ChildUpdate {
        update: crate::subagent::ChildUpdate,
    },
    LandingState {
        landing: crate::lane::Landing,
    },
    /// The agent is held up by something other than the model's reply or a tool; `None`
    /// when that hold is over.
    Wait {
        wait: Option<Wait>,
    },
    /// An event `type` this build does not know, written by a newer build; kept as written.
    #[serde(untagged)]
    Other(UnknownEvent),
}

/// The event object as read; it re-emits as serde_json writes it, and nothing reads inside it.
pub type UnknownEvent = Unknown<EventTag>;

#[derive(Debug, Clone, PartialEq)]
pub struct EventTag;

impl UnknownTag for EventTag {
    const TAG: &'static str = "type";
    const KNOWN: &'static [&'static str] = &[
        "agent_start",
        "agent_end",
        "turn_start",
        "turn_end",
        "message_start",
        "message_update",
        "message_end",
        "tool_execution_start",
        "tool_execution_update",
        "tool_execution_end",
        "permission_requested",
        "permission_resolved",
        "child_update",
        "landing_state",
        "wait",
    ];
}

/// A stretch the agent spends on neither the model's reply nor a tool's work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Wait {
    /// The provider refused or dropped the request; attempt `attempt` of `of` goes out after
    /// `delay_ms`.
    Retry {
        attempt: u32,
        of: u32,
        #[serde(rename = "delayMs")]
        delay_ms: u64,
        cause: String,
    },
    /// The context is being summarized down from `tokens`.
    Compaction { tokens: u64 },
    /// The Python kernel is starting; `step` is its latest progress line.
    KernelBoot { step: String },
}

impl Wait {
    /// A boot line a person must act on (a skill or package that failed to install): it
    /// outlives the wait that carried it, so a surface keeps it where the wait row is gone.
    pub fn warning(&self) -> Option<&str> {
        match self {
            Self::KernelBoot { step } if step.starts_with("Warning:") => Some(step),
            Self::Retry { .. } | Self::Compaction { .. } | Self::KernelBoot { .. } => None,
        }
    }
}
