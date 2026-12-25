//! What a debug adapter sends, by the Debug Adapter Protocol, read loosely: only the fields the
//! debugger uses, and a body of another shape as nothing.

use serde::Deserialize;
use serde_json::Value;

/// What the adapter sent, read loosely: unknown types, events and fields are kept as they are.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Response {
        request_seq: u64,
        success: bool,
        message: Option<String>,
        body: Value,
    },
    Event {
        event: String,
        body: Value,
    },
    Request {
        seq: u64,
        command: String,
        arguments: Value,
    },
    Other,
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    seq: u64,
    #[serde(default)]
    request_seq: u64,
    #[serde(default)]
    success: bool,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    command: String,
    #[serde(default)]
    event: String,
    #[serde(default)]
    body: Value,
    #[serde(default)]
    arguments: Value,
}

/// A body that is not JSON or not an object is `None`: skipped, not fatal.
pub fn parse(bytes: &[u8]) -> Option<Message> {
    let e: Envelope = serde_json::from_slice(bytes).ok()?;
    Some(match e.kind.as_str() {
        "response" => Message::Response {
            request_seq: e.request_seq,
            success: e.success,
            message: e.message,
            body: e.body,
        },
        "event" => Message::Event {
            event: e.event,
            body: e.body,
        },
        "request" => Message::Request {
            seq: e.seq,
            command: e.command,
            arguments: e.arguments,
        },
        _ => Message::Other,
    })
}

/// A typed read of a body; a body of another shape reads as the type's default.
pub fn body<T: for<'de> Deserialize<'de> + Default>(body: &Value) -> T {
    T::deserialize(body).unwrap_or_default()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Stopped {
    pub reason: String,
    pub description: Option<String>,
    pub thread_id: Option<u64>,
    pub hit_breakpoint_ids: Vec<u64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Process {
    pub name: String,
    pub system_process_id: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Output {
    pub category: Option<String>,
    pub output: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Exited {
    pub exit_code: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Threads {
    pub threads: Vec<Thread>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Thread {
    pub id: u64,
    pub name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Stack {
    pub stack_frames: Vec<Frame>,
    pub total_frames: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Frame {
    pub id: u64,
    pub name: String,
    pub source: Option<Source>,
    pub line: u64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Source {
    pub name: Option<String>,
    pub path: Option<String>,
    /// Non-zero for text the adapter makes up, such as disassembly: there is no file.
    pub source_reference: u64,
}

impl Source {
    pub fn file(&self) -> Option<String> {
        self.path.clone().filter(|_| self.source_reference == 0)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Scopes {
    pub scopes: Vec<Scope>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Scope {
    pub name: String,
    pub presentation_hint: Option<String>,
    pub variables_reference: u64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Variables {
    pub variables: Vec<Variable>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Variable {
    pub name: String,
    pub value: String,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub variables_reference: u64,
    /// The expression that evaluates to it.
    pub evaluate_name: Option<String>,
    pub presentation_hint: Option<Presentation>,
    /// How many of its children are numbered, when the adapter says: those are asked for a page
    /// at a time.
    pub indexed_variables: Option<u64>,
    /// How many are not, which are asked for apart.
    pub named_variables: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Presentation {
    /// Asking for its child runs the program's code, as a getter does.
    pub lazy: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Evaluated {
    pub result: String,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub variables_reference: u64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Breakpoints {
    pub breakpoints: Vec<Breakpoint>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Breakpoint {
    pub id: Option<u64>,
    pub verified: bool,
    pub message: Option<String>,
    /// Where it really is, when the adapter moved it to a line that has code.
    pub line: Option<u64>,
}

/// A `breakpoint` event: an adapter that could not bind one yet says so again when it can.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct BreakpointEvent {
    pub breakpoint: Breakpoint,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Capabilities {
    pub supports_configuration_done_request: bool,
    pub supports_log_points: bool,
    pub supports_conditional_breakpoints: bool,
}

/// What an adapter asks with `startDebugging`: a session of its own for one more process.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct StartDebugging {
    pub request: String,
    pub configuration: Value,
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use serde_json::json;

    use super::*;

    #[test]
    fn unknown_events_and_fields_are_read_not_refused() -> Result<(), Box<dyn Error>> {
        let got = parse(br#"{"seq":1,"type":"event","event":"brandNew","body":{"x":[1]},"y":2}"#);
        assert_eq!(
            got,
            Some(Message::Event {
                event: "brandNew".into(),
                body: json!({"x": [1]})
            })
        );
        let stopped: Stopped =
            body(&json!({"reason": "step", "threadId": 3, "allThreadsStopped": true}));
        assert_eq!(
            (stopped.reason.as_str(), stopped.thread_id),
            ("step", Some(3))
        );
        assert_eq!(parse(b"not json"), None);
        Ok(())
    }
}
