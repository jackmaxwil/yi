use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};

/// Invariant: variant order is the ladder — [`Ord`], [`Effort::ALL`] and every
/// clamp read it, and no second ordered list of levels exists anywhere.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Off,
    Minimal,
    Low,
    #[default]
    #[serde(alias = "med")]
    Medium,
    High,
    XHigh,
    Max,
    Ultra,
    Persistent,
}

/// A `--thinking`, config, or wire value that names no [`Effort`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownEffort(pub String);

impl std::fmt::Display for UnknownEffort {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "unknown thinking level {}", self.0)
    }
}

impl std::error::Error for UnknownEffort {}

impl Effort {
    pub const ALL: [Self; 9] = [
        Self::Off,
        Self::Minimal,
        Self::Low,
        Self::Medium,
        Self::High,
        Self::XHigh,
        Self::Max,
        Self::Ultra,
        Self::Persistent,
    ];

    /// Tiers a cycle shortcut refuses to enter; the picker gates them.
    pub fn is_advanced(self) -> bool {
        matches!(
            self,
            Self::XHigh | Self::Max | Self::Ultra | Self::Persistent
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
            Self::Ultra => "ultra",
            Self::Persistent => "persistent",
        }
    }

    pub fn level_map<'a>(levels: impl IntoIterator<Item = (Self, Option<&'a str>)>) -> Value {
        Value::Object(
            levels
                .into_iter()
                .map(|(effort, level)| {
                    (
                        effort.as_str().to_owned(),
                        level.map_or(Value::Null, |level| Value::String(level.to_owned())),
                    )
                })
                .collect(),
        )
    }
}

impl std::fmt::Display for Effort {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl std::str::FromStr for Effort {
    type Err = UnknownEffort;

    /// Invariant: every `#[serde(alias)]` spelling on [`Effort`] is accepted here too; the
    /// parsers are separate, and a split means a file that loads but a flag that errors.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value == "med" {
            return Ok(Self::Medium);
        }
        if value == "none" {
            return Ok(Self::Off);
        }
        Self::ALL
            .into_iter()
            .find(|effort| effort.as_str() == value)
            .ok_or_else(|| UnknownEffort(value.to_owned()))
    }
}

impl Model {
    /// Invariant: the advertised levels, low to high, never empty — an all-`null` model falls
    /// back to [`Effort::Off`], so callers take `.first()`/`.last()` with no empty case.
    pub fn supported_efforts(&self) -> Vec<Effort> {
        if let Some(levels) = self
            .codex_meta()
            .and_then(|meta| meta.get("supportedReasoningLevels"))
            .and_then(Value::as_array)
        {
            let mut supported: Vec<Effort> = Vec::new();
            for level in levels {
                let name = level
                    .get("effort")
                    .and_then(Value::as_str)
                    .or_else(|| level.as_str())
                    .unwrap_or("");
                if let Ok(effort) = name.parse::<Effort>()
                    && !supported.contains(&effort)
                {
                    supported.push(effort);
                }
            }
            supported.sort();
            if !supported.is_empty() {
                return supported;
            }
        }
        if !self.reasoning {
            return vec![Effort::Off];
        }
        let map = self.thinking_level_map.as_ref();
        let supported: Vec<Effort> = Effort::ALL
            .into_iter()
            .filter(
                |effort| match map.and_then(|map| map.get(effort.as_str())) {
                    Some(Value::Null) => false,
                    None => !effort.is_advanced(),
                    Some(_) => true,
                },
            )
            .collect();
        if supported.is_empty() {
            vec![Effort::Off]
        } else {
            supported
        }
    }

    pub fn codex_meta(&self) -> Option<&Value> {
        self.compat.as_ref()?.get("codex")
    }

    pub fn show_in_picker(&self) -> bool {
        self.codex_meta().is_none_or(|meta| {
            meta.get("visibility").and_then(Value::as_str) != Some("hide")
                && meta.get("supportedInApi").and_then(Value::as_bool) != Some(false)
        })
    }

    pub fn priority(&self) -> i64 {
        self.codex_meta()
            .and_then(|meta| meta.get("priority"))
            .and_then(Value::as_i64)
            .unwrap_or(0)
    }

    pub fn default_effort(&self) -> Option<Effort> {
        self.codex_meta()?
            .get("defaultReasoningLevel")?
            .as_str()?
            .parse()
            .ok()
    }

    pub fn supports_reasoning_summary_parameter(&self) -> bool {
        self.codex_meta()
            .and_then(|meta| meta.get("supportsReasoningSummaryParameter"))
            .and_then(Value::as_bool)
            .unwrap_or(true)
    }

    pub fn default_reasoning_summary(&self) -> Option<&str> {
        self.codex_meta()?.get("defaultReasoningSummary")?.as_str()
    }

    pub fn supports_verbosity(&self) -> bool {
        self.codex_meta()
            .and_then(|meta| meta.get("supportVerbosity"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub fn default_verbosity(&self) -> Option<&str> {
        self.codex_meta()?.get("defaultVerbosity")?.as_str()
    }

    pub fn use_responses_lite(&self) -> bool {
        self.codex_meta()
            .and_then(|meta| meta.get("useResponsesLite"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub fn max_context_window(&self) -> u64 {
        self.codex_meta()
            .and_then(|meta| meta.get("maxContextWindow"))
            .and_then(Value::as_u64)
            .unwrap_or(self.context_window)
    }

    pub fn effective_context_window_percent(&self) -> u64 {
        self.codex_meta()
            .and_then(|meta| meta.get("effectiveContextWindowPercent"))
            .and_then(Value::as_u64)
            .unwrap_or(100)
    }

    pub fn usable_context_window(&self) -> u64 {
        self.context_window
            .saturating_mul(self.effective_context_window_percent())
            / 100
    }

    pub fn auto_compact_token_limit(&self) -> u64 {
        self.codex_meta()
            .and_then(|meta| meta.get("autoCompactTokenLimit"))
            .and_then(Value::as_u64)
            .unwrap_or_else(|| self.context_window.saturating_mul(90) / 100)
    }

    pub fn clamp_effort(&self, effort: Effort) -> Effort {
        let supported = self.supported_efforts();
        if supported.contains(&effort) {
            return effort;
        }
        if self.codex_meta().is_some() {
            if matches!(effort, Effort::Ultra | Effort::Persistent)
                && let Some(default) = self.default_effort()
                && supported.contains(&default)
            {
                return default;
            }
            if let Some(default) = self.default_effort()
                && supported.contains(&default)
                && matches!(effort, Effort::Ultra | Effort::Persistent)
            {
                return default;
            }
            let rank = |candidate: Effort| match candidate {
                Effort::Off => Some(0),
                Effort::Minimal => Some(1),
                Effort::Low => Some(2),
                Effort::Medium => Some(3),
                Effort::High => Some(4),
                Effort::XHigh => Some(5),
                Effort::Max => Some(6),
                Effort::Ultra | Effort::Persistent => None,
            };
            let wanted = rank(effort);
            let fallback = wanted.and_then(|wanted| {
                supported
                    .iter()
                    .copied()
                    .filter_map(|candidate| Some((rank(candidate)?, candidate)))
                    .filter(|(candidate_rank, _)| *candidate_rank <= wanted)
                    .max_by_key(|(candidate_rank, _)| *candidate_rank)
                    .map(|(_, candidate)| candidate)
            });
            if let Some(fallback) = fallback {
                return fallback;
            }
            if let Some(default) = self.default_effort()
                && supported.contains(&default)
            {
                return default;
            }
            return supported
                .iter()
                .copied()
                .rev()
                .find(|candidate| !candidate.is_advanced())
                .or_else(|| supported.last().copied())
                .unwrap_or(Effort::Off);
        }
        supported
            .iter()
            .find(|candidate| **candidate > effort)
            .or_else(|| {
                supported
                    .iter()
                    .rev()
                    .find(|candidate| **candidate < effort)
            })
            .copied()
            .unwrap_or(Effort::Off)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostTier {
    pub input_tokens_above: u64,
    pub input: Number,
    pub output: Number,
    pub cache_read: Number,
    pub cache_write: Number,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCost {
    pub input: Number,
    pub output: Number,
    pub cache_read: Number,
    pub cache_write: Number,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tiers: Option<Vec<CostTier>>,
}

impl ModelCost {
    pub fn free() -> Self {
        let zero = || Number::from(0u64);
        Self {
            input: zero(),
            output: zero(),
            cache_read: zero(),
            cache_write: zero(),
            tiers: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    pub name: String,
    pub api: String,
    pub provider: String,
    pub base_url: String,
    pub reasoning: bool,
    pub input: Vec<String>,
    pub cost: ModelCost,
    pub context_window: u64,
    pub max_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compat: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_level_map: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<Value>,
    /// Incident: a fixed 60 s read deadline killed four runs on a gateway silent past it, and
    /// nothing in the catalog or the error said what to change.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_timeout_secs: Option<u64>,
}

/// One read's deadline for a model without `readTimeoutSecs`: 900 s, so a slow first token or a
/// thinking model's gap does not end a live stream.
pub const DEFAULT_READ_TIMEOUT_SECS: u64 = 900;

/// A child's one-read deadline when its entry names no `readTimeoutSecs`: the same 900 s as a root,
/// because a child writes whole documents in one response.
pub const CHILD_READ_TIMEOUT_SECS: u64 = 900;

impl Model {
    pub fn read_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.read_timeout_secs.unwrap_or(DEFAULT_READ_TIMEOUT_SECS))
    }

    pub fn route(&self) -> String {
        format!("{}/{}", self.provider, self.id)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
    /// C8: set when the tool's input is one raw text argument under a grammar.
    /// openai-responses sends it as a custom tool; every other adapter keeps the JSON schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freeform: Option<FreeformFormat>,
}

/// A freeform tool's wire grammar. The dialect is Lark, the one syntax the
/// adapters emit, so the definition travels alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreeformFormat {
    pub definition: String,
}

/// Splits [`LlmContext::system_prompt`] into independently cacheable blocks.
/// A control character: prompt assembly strips it from environment text.
pub const SYSTEM_BLOCK_SEPARATOR: &str = "\u{1d}";

/// Schema fact: every provider validates a tool name against
/// `^[a-zA-Z0-9_-]{1,128}$`, so a name outside it is a wire rejection.
pub const TOOL_NAME_MAX: usize = 128;

/// The tool a turn is forced onto. Checked at construction, so no adapter can
/// be handed a name it is unable to put on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ForcedTool(String);

impl ForcedTool {
    pub fn new(name: &str) -> Result<Self, ToolChoiceError> {
        let Some(offending) = name.chars().find(|character| {
            !character.is_ascii_alphanumeric() && *character != '_' && *character != '-'
        }) else {
            return match name.len() {
                0 => Err(ToolChoiceError::EmptyName),
                length if length > TOOL_NAME_MAX => Err(ToolChoiceError::NameTooLong {
                    name: name.to_owned(),
                    length,
                    max: TOOL_NAME_MAX,
                }),
                _ => Ok(Self(name.to_owned())),
            };
        };
        Err(ToolChoiceError::NameCharacter {
            name: name.to_owned(),
            offending,
        })
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ForcedTool {
    type Error = ToolChoiceError;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        Self::new(&name)
    }
}

impl From<ForcedTool> for String {
    fn from(tool: ForcedTool) -> Self {
        tool.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolChoiceError {
    EmptyName,
    NameTooLong {
        name: String,
        length: usize,
        max: usize,
    },
    NameCharacter {
        name: String,
        offending: char,
    },
}

impl std::fmt::Display for ToolChoiceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyName => write!(formatter, "forced tool name is empty"),
            Self::NameTooLong { name, length, max } => write!(
                formatter,
                "forced tool name {name:?} is {length} characters, over the {max} cap"
            ),
            Self::NameCharacter { name, offending } => write!(
                formatter,
                "forced tool name {name:?} carries {offending:?}, outside [A-Za-z0-9_-]"
            ),
        }
    }
}

impl std::error::Error for ToolChoiceError {}

/// A turn's tool posture. The three provider adapters spell these same three
/// intents in three different wire shapes, so the choice travels typed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolChoice {
    Auto,
    None,
    Tool(ForcedTool),
}

/// Whether a later request reads this request's tail, said by the caller (D295). A missing
/// value means `Loop`, the side whose failure is one spare write rather than a total miss.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reuse {
    /// The next request continues this conversation: its tail is read again.
    #[default]
    Loop,
    /// A single call (a title, a branch summary): the tail is never read again.
    OneShot,
    /// The conversation's last turn (`tool_choice: none`): nothing follows it.
    LastTurn,
    /// The conversation's own request shape, sent once and then left (a compaction on the
    /// session's model): the previous tail is read, and no tail of its own is written.
    ReadOnly,
}

impl Reuse {
    pub fn is_loop(&self) -> bool {
        *self == Self::Loop
    }
}

/// How long a prompt-cache entry lives once written. Along the prompt a longer TTL comes first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Ttl {
    #[default]
    #[serde(rename = "5m")]
    Min5,
    #[serde(rename = "1h")]
    Hour1,
}

impl Ttl {
    pub fn is_min5(&self) -> bool {
        *self == Self::Min5
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Min5 => "5m",
            Self::Hour1 => "1h",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmContext {
    pub system_prompt: String,
    pub messages: Vec<crate::message::AgentMessage>,
    /// Set by the caller, never inferred from the request's shape.
    #[serde(default, skip_serializing_if = "Reuse::is_loop")]
    pub reuse: Reuse,
    /// Per-request facts (the environment block), rendered after every cache mark and
    /// never carrying one: such an entry is written every request and read by none (D295).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transient: Vec<crate::message::AgentMessage>,
    /// A structured-output schema. Providers render it ahead of tools and system, so a
    /// prefix key hashes it first; read by structured outputs, unread by the adapters yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<serde_json::Value>,
    /// The last message index siblings share byte for byte, set when a sibling sent the same
    /// run within the cache's life (D309) or a fan-out shares it; both encoders mark it (D314).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_through: Option<usize>,
    /// The TTL of the history breakpoints, chosen by the caller: the session ledger's cheapest
    /// for a loop request (D315), five minutes for anything else.
    #[serde(default, skip_serializing_if = "Ttl::is_min5")]
    pub cache_ttl: Ttl,
    /// Whether the history's moving tail carries a mark: a route that wrote and read nothing
    /// back stops writing it until the fold re-probes it (D315).
    #[serde(default = "marked", skip_serializing_if = "is_marked")]
    pub cache_tail: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<ToolDef>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<ToolChoice>,
}

fn marked() -> bool {
    true
}

fn is_marked(value: &bool) -> bool {
    *value
}

struct Hashing(sha2::Sha256);

impl std::io::Write for Hashing {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        sha2::Digest::update(&mut self.0, bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The assistant diagnostic that records [`LlmContext::stable_key`] per request (C5).
pub const CACHE_DIAGNOSTIC: &str = "cache";

impl LlmContext {
    /// A hash of the inputs every request of a conversation shares: schema, tools, system.
    /// A change between two requests is a miss yi caused (design §7, invariant 3).
    pub fn stable_key(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Hashing(Sha256::new());
        let parts = (&self.schema, &self.tools, &self.system_prompt);
        // A tuple writes the bytes `json!([..]).to_string()` did, with no tree or string between.
        let _infallible = serde_json::to_writer(&mut hasher, &parts);
        let digest = hasher.0.finalize();
        crate::pairing::hex(digest.get(..8).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::{Effort, ForcedTool, LlmContext, TOOL_NAME_MAX, ToolChoiceError};
    use std::str::FromStr;

    #[test]
    fn a_forced_tool_name_is_checked_against_the_provider_pattern() {
        assert_eq!(ForcedTool::new(""), Err(ToolChoiceError::EmptyName));
        assert!(matches!(
            ForcedTool::new("plan op"),
            Err(ToolChoiceError::NameCharacter { offending: ' ', .. })
        ));
        assert!(matches!(
            ForcedTool::new(&"p".repeat(TOOL_NAME_MAX + 1)),
            Err(ToolChoiceError::NameTooLong {
                length: 129,
                max: 128,
                ..
            })
        ));
        assert_eq!(
            ForcedTool::new("plan_op-1").map(|tool| tool.as_str().to_owned()),
            Ok("plan_op-1".to_owned())
        );
    }

    #[test]
    fn a_context_without_a_choice_keeps_its_bytes() -> Result<(), Box<dyn std::error::Error>> {
        let wire = r#"{"systemPrompt":"s","messages":[]}"#;
        let context: LlmContext = serde_json::from_str(wire)?;
        assert_eq!(context.tool_choice, None);
        assert_eq!(serde_json::to_string(&context)?, wire);
        Ok(())
    }

    #[test]
    fn transient_and_schema_ride_only_when_set() -> Result<(), Box<dyn std::error::Error>> {
        let context = LlmContext {
            cache_ttl: super::Ttl::Min5,
            cache_tail: true,
            system_prompt: "s".to_owned(),
            messages: Vec::new(),
            transient: vec![crate::message::AgentMessage::user_input(
                crate::message::UserContent::Text("<environment>".to_owned()),
                0,
            )],
            schema: Some(serde_json::json!({"type": "object"})),
            shared_through: None,
            reuse: super::Reuse::OneShot,
            tools: None,
            tool_choice: None,
        };
        let wire = serde_json::to_string(&context)?;
        assert!(wire.contains(r#""transient":[{"#), "{wire}");
        assert!(wire.contains(r#""schema":{"type":"object"}"#), "{wire}");
        assert!(wire.contains(r#""reuse":"one_shot""#), "{wire}");
        assert_eq!(serde_json::from_str::<LlmContext>(&wire)?, context);
        let older: LlmContext = serde_json::from_str(r#"{"systemPrompt":"s","messages":[]}"#)?;
        assert_eq!(
            older.reuse,
            super::Reuse::Loop,
            "a missing value is the loop"
        );
        Ok(())
    }

    #[test]
    fn med_parses_on_both_paths_and_never_serializes() -> Result<(), Box<dyn std::error::Error>> {
        for spelling in ["med", "medium"] {
            assert_eq!(Effort::from_str(spelling), Ok(Effort::Medium));
            let wire: Effort = serde_json::from_str(&format!("\"{spelling}\""))?;
            assert_eq!(wire, Effort::Medium);
        }
        assert_eq!(serde_json::to_string(&Effort::Medium)?, "\"medium\"");
        Ok(())
    }

    /// The key moves with each input it covers, and not with the history or the tail.
    #[test]
    fn the_stable_key_moves_with_schema_tools_and_system_only() {
        let base = LlmContext {
            cache_ttl: super::Ttl::Min5,
            cache_tail: true,
            system_prompt: "s".to_owned(),
            messages: Vec::new(),
            transient: Vec::new(),
            schema: None,
            shared_through: None,
            reuse: super::Reuse::Loop,
            tools: Some(vec![super::ToolDef {
                name: "read".to_owned(),
                description: "d".to_owned(),
                parameters: serde_json::json!({}),
                freeform: None,
            }]),
            tool_choice: None,
        };
        let key = base.stable_key();
        let mut system = base.clone();
        system.system_prompt.push('!');
        let mut tools = base.clone();
        if let Some(tool) = tools.tools.iter_mut().flatten().next() {
            tool.description.push('!');
        }
        let mut schema = base.clone();
        schema.schema = Some(serde_json::json!({"type": "object"}));
        for moved in [system, tools, schema] {
            assert_ne!(moved.stable_key(), key);
        }
        let mut history = base.clone();
        history
            .transient
            .push(crate::message::AgentMessage::user_input(
                crate::message::UserContent::Text("<environment>".to_owned()),
                0,
            ));
        assert_eq!(history.stable_key(), key);
    }
}
