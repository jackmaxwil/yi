//! Tools a client lends its session over ACP: each call is asked of that client and its reply
//! becomes the result, after the same argument check and permission gate as any tool's.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value};
use yi_tools::{CancelFlag, Tool, ToolContext, ToolKind, ToolOutput, error_output};
use yi_types::acp::{AcpClientTool, AcpContentBlock, AcpToolCallResult};

/// Invariant: every lent tool's schema rides every model request, so a longer list is a
/// catalogue the client should split, not a toolset.
pub const CLIENT_TOOLS_MAX: usize = 32;
pub const CLIENT_TOOL_NAME_MAX: usize = 64;
pub const CLIENT_TOOL_DESCRIPTION_MAX: usize = 4096;
pub const CLIENT_TOOL_SCHEMA_MAX: usize = 16_384;
/// Invariant: a client that has not answered in this long is treated as gone, so a turn never
/// hangs on it; a slower tool says so in `timeoutMs`, up to [`CLIENT_TOOL_WAIT_MAX_MS`].
pub const CLIENT_TOOL_WAIT_MS: u64 = 60_000;
pub(crate) const CLIENT_TOOL_WAIT_MAX_MS: u64 = 600_000;
pub const CLIENT_TOOL_REPLY_MAX: usize = 65_536;
/// Invariant: every name a tool of Yi's own goes by, wired in this session or not, so a rule or
/// hook written for one never judges a lent tool; a test holds it to the tool-surface lock.
const OFFERED: [&str; 22] = [
    "advise",
    "annotate",
    "answer",
    "ask_user",
    "bash",
    "edit",
    "get_context",
    "grep",
    "ipython",
    "lsp",
    "offer",
    "plan",
    "read",
    "reload",
    "session_new",
    "session_search",
    "show",
    "spec",
    "todo",
    "wait",
    "web_search",
    "write",
];

pub struct ClientCall<'a> {
    pub stop: &'a CancelFlag,
    pub tool_call_id: &'a str,
    pub name: &'a str,
    pub arguments: &'a Map<String, Value>,
    pub wait: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ClientAnswer {
    Replied(AcpToolCallResult),
    Refused(String),
    Malformed(String),
    Gone,
    Silent,
    Cancelled,
}

impl ClientAnswer {
    pub const GONE: &'static str = "the client that lent it is gone; it may or may not have run";
    pub const ABSENT: &'static str =
        "the client that lent it is gone, so the call never reached it and did not run";
}

pub type ClientCaller = Arc<dyn Fn(&ClientCall<'_>) -> ClientAnswer + Send + Sync>;

struct ClientTool {
    lent: AcpClientTool,
    schema: crate::schema::Schema,
    wait_ms: u64,
    caller: ClientCaller,
}

fn refuse_name(name: &str) -> Option<String> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if name.len() > CLIENT_TOOL_NAME_MAX {
        return Some(format!(
            "a lent tool's name is {} bytes; CLIENT_TOOL_NAME_MAX is {CLIENT_TOOL_NAME_MAX}",
            name.len()
        ));
    }
    let why = if name.is_empty() || !name.chars().all(allowed) {
        "must be 1 to 64 of A-Z a-z 0-9 _ -"
    } else if name
        .get(..5)
        .is_some_and(|head| head.eq_ignore_ascii_case("mcp__"))
    {
        "starts with mcp__, the prefix hooks name MCP tools by; a lent tool never takes it"
    } else if OFFERED.iter().any(|own| own.eq_ignore_ascii_case(name)) {
        "is a name one of Yi's own tools goes by, in some case; a lent tool never takes one"
    } else {
        return None;
    };
    Some(format!("a lent tool's name `{name}` {why}"))
}

/// One tool's schema and wait, once it passes every check that needs no session.
fn checked(lent: &AcpClientTool) -> Result<(crate::schema::Schema, u64), String> {
    let name = &lent.name;
    if let Some(refused) = refuse_name(name) {
        return Err(refused);
    }
    let described = lent.description.len();
    if described > CLIENT_TOOL_DESCRIPTION_MAX {
        return Err(format!(
            "tool `{name}`: its description is {described} bytes; CLIENT_TOOL_DESCRIPTION_MAX is {CLIENT_TOOL_DESCRIPTION_MAX}"
        ));
    }
    let size = serde_json::to_string(&lent.input_schema).map_or(usize::MAX, |text| text.len());
    if size > CLIENT_TOOL_SCHEMA_MAX {
        return Err(format!(
            "tool `{name}`: its inputSchema is {size} bytes as JSON; CLIENT_TOOL_SCHEMA_MAX is {CLIENT_TOOL_SCHEMA_MAX}"
        ));
    }
    if lent.input_schema.get("type").and_then(Value::as_str) != Some("object") {
        return Err(format!(
            "tool `{name}`: its inputSchema must be an object schema, with \"type\": \"object\""
        ));
    }
    let schema = crate::schema::Schema::from_value(lent.input_schema.clone())
        .map_err(|error| format!("tool `{name}`: its inputSchema is malformed: {error}"))?;
    let wait_ms = lent.timeout_ms.unwrap_or(CLIENT_TOOL_WAIT_MS);
    if !(1..=CLIENT_TOOL_WAIT_MAX_MS).contains(&wait_ms) {
        return Err(format!(
            "tool `{name}`: timeoutMs is {wait_ms}; it is 1 to CLIENT_TOOL_WAIT_MAX_MS, {CLIENT_TOOL_WAIT_MAX_MS}"
        ));
    }
    Ok((schema, wait_ms))
}

/// `own` names the session's own tools, which a lent one never shadows.
fn lendable(
    lent: &[AcpClientTool],
    own: &[String],
) -> Result<Vec<(crate::schema::Schema, u64)>, String> {
    if lent.len() > CLIENT_TOOLS_MAX {
        return Err(format!(
            "_meta.yi.tools lends {} tools; CLIENT_TOOLS_MAX is {CLIENT_TOOLS_MAX}",
            lent.len()
        ));
    }
    let mut tools = Vec::new();
    for (at, tool) in lent.iter().enumerate() {
        let checked = checked(tool)?;
        let name = &tool.name;
        if own.iter().any(|own| own.eq_ignore_ascii_case(name)) {
            return Err(format!(
                "tool `{name}` is one of the session's own tools; a lent tool never shadows one"
            ));
        }
        if let Some(seen) = (lent.iter().take(at)).find(|seen| seen.name.eq_ignore_ascii_case(name))
        {
            let first = &seen.name;
            return Err(format!(
                "tool `{name}` is lent twice, first as `{first}`; lent names differ ignoring case"
            ));
        }
        tools.push(checked);
    }
    Ok(tools)
}

/// The checks that need no session, so a bad declaration is refused before one is made.
pub fn check_lent(lent: &[AcpClientTool]) -> Result<(), String> {
    lendable(lent, &[]).map(drop)
}

/// Any block but text is a malformed reply, never a part dropped silently.
fn replied(name: &str, reply: AcpToolCallResult) -> ToolOutput {
    let mut texts = Vec::new();
    for block in reply.content {
        match block {
            AcpContentBlock::Text { text } => texts.push(text),
            AcpContentBlock::Other(other) => {
                let kind = other.block_type;
                return malformed(name, format!("it holds a `{kind}` block"));
            }
        }
    }
    let mut output = yi_tools::text_output(capped(name, texts.join("\n")));
    output.is_error = reply.is_error;
    output
}

/// The one cut every byte a client sends passes before the model reads it, a result or not.
fn capped(name: &str, text: String) -> String {
    let total = text.len();
    if total <= CLIENT_TOOL_REPLY_MAX {
        return text;
    }
    let cut = text.floor_char_boundary(CLIENT_TOOL_REPLY_MAX);
    format!(
        "{}\n[… kept {cut} of {total} bytes of the client's reply: CLIENT_TOOL_REPLY_MAX is {CLIENT_TOOL_REPLY_MAX}. Call `{name}` again asking for less to read the rest.]",
        text.get(..cut).unwrap_or_default()
    )
}

fn malformed(name: &str, why: String) -> ToolOutput {
    error_output(format!(
        "The client's reply to `{name}` is not a tool result ({}); it must be {{\"content\": [text blocks], \"isError\"?: bool}}. Do not assume the call ran.",
        capped(name, why)
    ))
}

impl ClientTool {
    fn said(&self, answer: ClientAnswer) -> ToolOutput {
        let name = &self.lent.name;
        let ms = self.wait_ms;
        match answer {
            ClientAnswer::Replied(reply) => replied(name, reply),
            ClientAnswer::Malformed(why) => malformed(name, why),
            ClientAnswer::Refused(why) => error_output(format!(
                "The call to `{name}` got no result: {}",
                capped(name, why)
            )),
            ClientAnswer::Gone => self.said(ClientAnswer::Refused(ClientAnswer::GONE.to_owned())),
            ClientAnswer::Silent => error_output(format!(
                "The client did not answer `{name}` within {ms} ms (its timeoutMs; CLIENT_TOOL_WAIT_MAX_MS is {CLIENT_TOOL_WAIT_MAX_MS}), so the call was abandoned. It may or may not have run."
            )),
            ClientAnswer::Cancelled => error_output(format!(
                "The call to `{name}` was cancelled before the client answered. It may or may not have run."
            )),
        }
    }
}

impl Tool for ClientTool {
    fn name(&self) -> &str {
        &self.lent.name
    }

    fn description(&self) -> &str {
        &self.lent.description
    }

    fn schema(&self) -> Value {
        self.lent.input_schema.clone()
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Exec
    }

    fn lent(&self) -> bool {
        true
    }

    fn validate(&self, input: &Map<String, Value>) -> Result<(), String> {
        self.schema.validate(&Value::Object(input.clone()))
    }

    fn execute(&self, input: Map<String, Value>, context: &ToolContext) -> ToolOutput {
        if let Err(refused) = self.validate(&input) {
            return error_output(refused);
        }
        let call = ClientCall {
            stop: &context.cancelled,
            tool_call_id: &context.call_id,
            name: &self.lent.name,
            arguments: &input,
            wait: Duration::from_millis(self.wait_ms),
        };
        self.said((self.caller)(&call))
    }
}

impl crate::session::AgentSession {
    /// Puts `lent` after the session's own tools, in place of what was lent before, from the
    /// next run on: appended, the cached prefix of the tool list stays the session's own.
    pub fn lend_tools(&self, lent: &[AcpClientTool], caller: &ClientCaller) -> Result<(), String> {
        let mut names = self.front.lent.lock().map_err(|error| error.to_string())?;
        let mut tools = self.tools();
        tools.retain(|tool| !names.contains(&tool.name().into_owned()));
        let own: Vec<String> = tools.iter().map(|tool| tool.name().into_owned()).collect();
        let checked = lendable(lent, &own)?;
        *names = lent.iter().map(|tool| tool.name.clone()).collect();
        let lent = lent.iter().zip(checked).map(|(lent, (schema, wait_ms))| {
            let caller = Arc::clone(caller);
            let tool = ClientTool {
                lent: lent.clone(),
                schema,
                wait_ms,
                caller,
            };
            Arc::new(tool) as Arc<dyn Tool>
        });
        tools.extend(self.adapters(lent.collect(), None));
        self.set_tools(tools);
        Ok(())
    }
}
