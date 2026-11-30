use crate::wire::{Unknown, UnknownTag};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Number, Value};

pub const ENVIRONMENT_TAG: &str = "<environment>";

/// The `raw_stop_reason` of a turn that ended on the provider's in-band error chunk, not on
/// the wire: written by the completions mapper, read by the loop's retry rule (D175).
pub const RAW_STOP_IN_BAND_ERROR: &str = "error";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self", tag = "type", rename_all = "camelCase")]
pub enum Content {
    #[serde(rename_all = "camelCase")]
    Text {
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        text_signature: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Thinking {
        thinking: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        thinking_signature: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        redacted: Option<bool>,
        #[serde(skip)]
        reasoning_field: Option<String>,
        #[serde(skip)]
        reasoning_details: Option<Value>,
    },
    #[serde(rename_all = "camelCase")]
    Image { data: String, mime_type: String },
    #[serde(rename_all = "camelCase")]
    ToolCall {
        id: String,
        name: String,
        arguments: Map<String, Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        thought_signature: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        namespace: Option<String>,
    },
    /// A block `type` this build does not know, written by a newer build or by Pi; kept as written.
    #[serde(skip)]
    Other(UnknownContent),
}

const CONTENT_TYPES: [&str; 4] = ["text", "thinking", "image", "toolCall"];

macro_rules! unread_notice {
    ($noun:literal, $field:literal) => {
        concat!(
            "[… 1 ",
            $noun,
            " left out: its ",
            $field,
            " is newer than this build, which cannot read it; the session file keeps it as written, and no call here returns it]"
        )
    };
}

/// What a reader is shown in place of an [`Content::Other`] block; never the block's own `type`,
/// which is file text a forged session could fill with anything.
pub const UNREAD_CONTENT: &str = unread_notice!("content block", "type");

/// The block's object as read; it re-emits as serde_json writes it, and nothing reads inside it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(transparent)]
pub struct UnknownContent(Map<String, Value>);

impl Serialize for Content {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Other(raw) => raw.serialize(serializer),
            known => Self::serialize(known, serializer),
        }
    }
}

/// Invariant: only a `type` outside [`CONTENT_TYPES`] is kept raw; a known one that does not
/// decode reports its own missing or mistyped field.
impl<'de> Deserialize<'de> for Content {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Map::deserialize(deserializer)?;
        match raw.get("type").and_then(Value::as_str) {
            Some(tag) if !CONTENT_TYPES.contains(&tag) => Ok(Self::Other(UnknownContent(raw))),
            _ => Self::deserialize(Value::Object(raw)).map_err(serde::de::Error::custom),
        }
    }
}

/// The `api` of an assistant message whose tool calls the provider already ran: the loop
/// executes none of them and the history transform sends none on.
pub const CURSOR_API: &str = "cursor-agent";

/// D25: who a user-role message actually came from. Absent means [`Attribution::Unproven`],
/// so older messages and host-minted ones are unresolvable by `user://`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Attribution {
    #[default]
    Unproven,
    User,
    /// The request a child or one-shot session was started with: its requester's words, read
    /// bare like the user's, but never served by `user://`.
    Task,
    /// Text the host wrote, named by its producer; the model reads it as runtime context.
    Host(HostSource),
}

/// Who in the host wrote a user-role message; the label the model reads it under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostSource {
    Notice,
    Restore,
    Job,
    Lifecycle,
    Mail,
    Landing,
    Deadline,
}

impl HostSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Notice => "notice",
            Self::Restore => "restore",
            Self::Job => "job",
            Self::Lifecycle => "lifecycle",
            Self::Mail => "mail",
            Self::Landing => "landing",
            Self::Deadline => "deadline",
        }
    }
}

/// When D25 landed (2026-09-01): no message written before it carries an attribution.
pub const ATTRIBUTED_SINCE_MS: u64 = 1_788_256_519_000;

impl Attribution {
    pub fn is_unproven(&self) -> bool {
        matches!(self, Self::Unproven)
    }

    /// Whether a user-role message stored at `stored_ms` is its requester's words, for the model
    /// and every surface alike; a host message stamps 0, so only a dated one predates attribution.
    pub fn reads_as_typed(self, stored_ms: u64) -> bool {
        match self {
            Self::User | Self::Task => true,
            Self::Unproven => stored_ms != 0 && stored_ms < ATTRIBUTED_SINCE_MS,
            Self::Host(_) => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UserContent {
    Text(String),
    Blocks(Vec<Content>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase")]
pub enum StopReason {
    Pending,
    Stop,
    Length,
    ToolUse,
    Error,
    Aborted,
    Deferred,
    /// A reason a newer build or Pi wrote; kept as written, and read as a turn that ended.
    #[serde(skip)]
    Other(String),
}

impl Serialize for StopReason {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Other(raw) => raw.serialize(serializer),
            known => Self::serialize(known, serializer),
        }
    }
}

/// Invariant: a string that names no variant is kept raw; anything but a string is refused.
impl<'de> Deserialize<'de> for StopReason {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::IntoDeserializer;
        let raw = String::deserialize(deserializer)?;
        let known: Result<Self, serde::de::value::Error> =
            Self::deserialize(raw.as_str().into_deserializer());
        Ok(known.unwrap_or(Self::Other(raw)))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cost {
    pub input: Number,
    pub output: Number,
    pub cache_read: Number,
    pub cache_write: Number,
    pub total: Number,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub input: i64,
    pub output: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_write1h: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<i64>,
    // Pi v4 session files carry negative token deltas in usage adjustment records; unsigned fields
    // would fail to load those session files.
    pub total_tokens: i64,
    pub cost: Cost,
    // A provider that reported no usage object at all, as opposed to one reporting zeros.
    // Absent means known, so files written before the field re-serialize byte-identically.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unknown: bool,
}

impl Usage {
    pub fn zero() -> Self {
        let zero = || serde_json::Number::from(0u64);
        Self {
            input: 0,
            output: 0,
            cache_read: 0,
            cache_write: 0,
            cache_write1h: None,
            reasoning: None,
            total_tokens: 0,
            cost: Cost {
                input: zero(),
                output: zero(),
                cache_read: zero(),
                cache_write: zero(),
                total: zero(),
            },
            unknown: false,
        }
    }

    pub fn unknown() -> Self {
        Self {
            unknown: true,
            ..Self::zero()
        }
    }

    /// What the reply newly cost; stream mappers report `input` net of cache reads, so none is subtracted.
    pub fn fresh(&self) -> u64 {
        clamped_sum([self.input, self.cache_write, self.output])
    }

    /// What the request held, read from cache or not; the reply is not in it.
    pub fn context(&self) -> u64 {
        clamped_sum([self.input, self.cache_read, self.cache_write])
    }

    /// Adds `other` in; integer costs stay integers, so a sum of zeros still writes `0`.
    pub fn absorb(&mut self, other: &Usage) {
        let add = |mine: &mut i64, theirs: i64| *mine = mine.saturating_add(theirs);
        add(&mut self.input, other.input);
        add(&mut self.output, other.output);
        add(&mut self.cache_read, other.cache_read);
        add(&mut self.cache_write, other.cache_write);
        add(&mut self.total_tokens, other.total_tokens);
        for (mine, theirs) in [
            (&mut self.cache_write1h, other.cache_write1h),
            (&mut self.reasoning, other.reasoning),
        ] {
            if let Some(theirs) = theirs {
                add(mine.get_or_insert(0), theirs);
            }
        }
        let cost = &mut self.cost;
        for (mine, theirs) in [
            (&mut cost.input, &other.cost.input),
            (&mut cost.output, &other.cost.output),
            (&mut cost.cache_read, &other.cost.cache_read),
            (&mut cost.cache_write, &other.cost.cache_write),
            (&mut cost.total, &other.cost.total),
        ] {
            let whole = mine.as_i64().zip(theirs.as_i64());
            let sum = whole.and_then(|(a, b)| a.checked_add(b)).map(Number::from);
            let float = || Number::from_f64(mine.as_f64()? + theirs.as_f64()?);
            if let Some(sum) = sum.or_else(float) {
                *mine = sum;
            }
        }
        self.unknown |= other.unknown;
    }
}

fn clamped_sum(parts: [i64; 3]) -> u64 {
    parts
        .into_iter()
        .map(|part| u64::try_from(part).unwrap_or(0))
        .fold(0, u64::saturating_add)
}

/// yi's one spelling of money: 3 decimals under $1, 2 above. `lower_bound`: a reply in the sum
/// came back without usage, so its cost is missing, not zero (`≥$0.450`, or `$?` alone).
pub fn fmt_cost(total: f64, lower_bound: bool) -> String {
    let mark = if lower_bound { "≥" } else { "" };
    if lower_bound && total <= 0.0 {
        "$?".to_owned()
    } else if total > 0.0 && total < 0.0005 {
        format!("{mark}<$0.001")
    } else if total < 0.9995 {
        format!("{mark}${total:.3}")
    } else {
        format!("{mark}${total:.2}")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagnosticErrorInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stack: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssistantMessageDiagnostic {
    #[serde(rename = "type")]
    pub diagnostic_type: String,
    pub timestamp: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<DiagnosticErrorInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeferredHandle {
    pub provider: String,
    pub model_id: String,
    pub api: String,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poll_after_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[expect(
    clippy::large_enum_variant,
    reason = "wire DTOs mirror the JSON; variants are parse-then-drop, boxing buys nothing"
)]
#[serde(tag = "role", rename_all = "camelCase")]
pub enum AgentMessage {
    #[serde(rename_all = "camelCase")]
    User {
        content: UserContent,
        timestamp: u64,
        #[serde(default, skip_serializing_if = "Attribution::is_unproven")]
        attribution: Attribution,
    },
    #[serde(rename_all = "camelCase")]
    Assistant {
        content: Vec<Content>,
        api: String,
        provider: String,
        model: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        response_model: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        response_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        diagnostics: Option<Vec<AssistantMessageDiagnostic>>,
        usage: Usage,
        stop_reason: StopReason,
        #[serde(skip_serializing_if = "Option::is_none")]
        deferred: Option<DeferredHandle>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error_message: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        raw_stop_reason: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        end_turn: Option<bool>,
        timestamp: u64,
    },
    #[serde(rename_all = "camelCase")]
    ToolResult {
        tool_call_id: String,
        tool_name: String,
        content: Vec<Content>,
        #[serde(skip_serializing_if = "Option::is_none")]
        details: Option<Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        usage: Option<Usage>,
        #[serde(skip_serializing_if = "Option::is_none")]
        added_tool_names: Option<Vec<String>>,
        is_error: bool,
        timestamp: u64,
    },
    #[serde(rename_all = "camelCase")]
    BashExecution {
        command: String,
        output: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        exit_code: Option<i64>,
        cancelled: bool,
        truncated: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        full_output_path: Option<String>,
        timestamp: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        exclude_from_context: Option<bool>,
    },
    #[serde(rename_all = "camelCase")]
    Custom {
        custom_type: String,
        content: UserContent,
        display: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        details: Option<Value>,
        timestamp: u64,
    },
    #[serde(rename_all = "camelCase")]
    BranchSummary {
        summary: String,
        from_id: String,
        timestamp: u64,
    },
    #[serde(rename_all = "camelCase")]
    CompactionSummary {
        summary: String,
        tokens_before: u64,
        timestamp: u64,
    },
    /// A `role` this build does not know, written by a newer build; kept as written.
    #[serde(untagged)]
    Other(UnknownMessage),
}

/// What a reader is shown in place of an [`AgentMessage::Other`]; never its `role`, which is
/// file text a forged session could fill with anything.
pub const UNREAD_MESSAGE: &str = unread_notice!("message", "role");

/// The message object as read; it re-emits as serde_json writes it, and nothing reads inside it.
pub type UnknownMessage = Unknown<MessageTag>;

#[derive(Debug, Clone, PartialEq)]
pub struct MessageTag;

impl UnknownTag for MessageTag {
    const TAG: &'static str = "role";
    const KNOWN: &'static [&'static str] = &[
        "user",
        "assistant",
        "toolResult",
        "bashExecution",
        "custom",
        "branchSummary",
        "compactionSummary",
    ];
}

impl UnknownMessage {
    pub fn timestamp(&self) -> u64 {
        self.u64_field("timestamp").unwrap_or_default()
    }
}

/// The text blocks of `blocks` joined by `sep`; every other kind of block is skipped.
pub fn join_text(blocks: &[Content], sep: &str) -> String {
    blocks
        .iter()
        .filter_map(|block| match block {
            Content::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(sep)
}

/// A block's words for a reader who should know it is there: a text block's own text, and
/// [`UNREAD_CONTENT`] for a block this build cannot read; every other kind is not text.
pub fn shown_text(block: &Content) -> Option<&str> {
    match block {
        Content::Text { text, .. } => Some(text),
        Content::Other(_) => Some(UNREAD_CONTENT),
        Content::Thinking { .. } | Content::Image { .. } | Content::ToolCall { .. } => None,
    }
}

/// Whether any text block carries a non-empty answer; tool calls and thinking are not text.
pub fn has_text(blocks: &[Content]) -> bool {
    blocks
        .iter()
        .any(|block| matches!(block, Content::Text { text, .. } if !text.trim().is_empty()))
}

pub fn has_image(blocks: &[Content]) -> bool {
    blocks
        .iter()
        .any(|block| matches!(block, Content::Image { .. }))
}

impl AgentMessage {
    /// Host text in the user role, named by its producer; the model reads it as runtime context.
    pub fn host_text(source: HostSource, text: &str, timestamp: u64) -> Self {
        Self::User {
            content: UserContent::Text(text.to_owned()),
            timestamp,
            attribution: Attribution::Host(source),
        }
    }

    /// The request a child or one-shot session runs on, read bare and never served by `user://`.
    pub fn task(text: &str, timestamp: u64) -> Self {
        Self::User {
            content: UserContent::Text(text.to_owned()),
            timestamp,
            attribution: Attribution::Task,
        }
    }

    /// Host text shown in the transcript as a `custom_type` note, with no details attached.
    pub fn host_note(custom_type: &str, text: String, timestamp: u64) -> Self {
        Self::Custom {
            custom_type: custom_type.to_owned(),
            content: UserContent::Text(text),
            display: true,
            details: None,
            timestamp,
        }
    }

    /// Input that crossed the process boundary from the user, the only kind
    /// `user://` serves.
    pub fn user_input(content: UserContent, timestamp: u64) -> Self {
        Self::User {
            content,
            timestamp,
            attribution: Attribution::User,
        }
    }

    pub fn user_input_with_images(
        text: &str,
        images: impl IntoIterator<Item = (String, String)>,
    ) -> Self {
        let mut blocks = vec![Content::Text {
            text: text.to_owned(),
            text_signature: None,
        }];
        blocks.extend(
            images
                .into_iter()
                .map(|(mime_type, data)| Content::Image { data, mime_type }),
        );
        let content = match blocks.len() {
            1 => UserContent::Text(text.to_owned()),
            _ => UserContent::Blocks(blocks),
        };
        Self::user_input(content, 0)
    }

    /// Every text this message carries, for search and for a brief line: assistant tool calls
    /// read `name {args}`, bash reads `command\noutput`, thinking is excluded.
    pub fn plain_text(&self) -> String {
        match self {
            Self::User { content, .. } | Self::Custom { content, .. } => match content {
                UserContent::Text(text) => text.clone(),
                UserContent::Blocks(blocks) => join_text(blocks, "\n"),
            },
            Self::Assistant { content, .. } => content
                .iter()
                .filter_map(|block| match block {
                    Content::Text { text, .. } => Some(text.clone()),
                    Content::ToolCall {
                        name, arguments, ..
                    } => Some(format!(
                        "{name} {}",
                        serde_json::Value::Object(arguments.clone())
                    )),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
            Self::ToolResult { content, .. } => join_text(content, "\n"),
            Self::BashExecution {
                command, output, ..
            } => format!("{command}\n{output}"),
            Self::BranchSummary { summary, .. } | Self::CompactionSummary { summary, .. } => {
                summary.clone()
            }
            Self::Other(_) => String::new(),
        }
    }

    pub fn attribution(&self) -> Attribution {
        match self {
            Self::User { attribution, .. } => *attribution,
            Self::Assistant { .. }
            | Self::ToolResult { .. }
            | Self::BashExecution { .. }
            | Self::Custom { .. }
            | Self::BranchSummary { .. }
            | Self::CompactionSummary { .. }
            | Self::Other(_) => Attribution::Unproven,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AgentMessage, Attribution, UserContent};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn an_absent_field_reads_as_unproven_and_writes_nothing_back() -> TestResult {
        let wire = r#"{"role":"user","content":"hi","timestamp":7}"#;
        let message: AgentMessage = serde_json::from_str(wire)?;
        assert_eq!(message.attribution(), Attribution::Unproven);
        assert_eq!(serde_json::to_string(&message)?, wire);
        Ok(())
    }

    #[test]
    fn only_the_user_input_mint_carries_the_users_authority() -> TestResult {
        let host = AgentMessage::host_text(super::HostSource::Notice, "hi", 7);
        assert_eq!(
            host.attribution(),
            Attribution::Host(super::HostSource::Notice)
        );
        assert!(!host.attribution().reads_as_typed(7));
        let typed = AgentMessage::user_input(UserContent::Text("hi".to_owned()), 7);
        assert_eq!(typed.attribution(), Attribution::User);
        let wire = serde_json::to_string(&typed)?;
        assert!(wire.contains(r#""attribution":"user""#), "{wire}");
        assert_eq!(
            serde_json::from_str::<AgentMessage>(&wire)?.attribution(),
            Attribution::User
        );
        Ok(())
    }
}
