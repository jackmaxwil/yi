use serde_json::{Map, Value, json};
use yi_types::mcp::McpServerSpec;

use crate::http::{HttpTransport, PostBody};
use crate::stdio::StdioTransport;

// Invariant: the version rmcp's client advertised before D71. A server that
// hard-rejects an unknown version must see no change across the rewrite.
const PROTOCOL_VERSION: &str = "2025-11-25";
const INITIALIZE_ID: u64 = 1;
const OP_ID: u64 = 2;
const PROMPT_GET_ID: u64 = 3;

pub enum Op {
    Discover,
    ToolsList,
    ToolsCall {
        name: String,
        arguments: Map<String, Value>,
    },
    ResourcesList,
    ResourcesRead {
        uri: String,
    },
    PromptsList,
    PromptsGet {
        name: String,
        tokens: Vec<String>,
    },
    Ping,
}

impl Op {
    fn method(&self) -> Option<&'static str> {
        match self {
            Self::Discover | Self::ToolsList => Some("tools/list"),
            Self::ToolsCall { .. } => Some("tools/call"),
            Self::ResourcesList => Some("resources/list"),
            Self::ResourcesRead { .. } => Some("resources/read"),
            Self::PromptsList => Some("prompts/list"),
            Self::PromptsGet { .. } => None,
            Self::Ping => None,
        }
    }

    fn params(self) -> Value {
        match self {
            Self::ToolsCall { name, arguments } => json!({
                "name": name,
                "arguments": Value::Object(arguments),
            }),
            Self::ResourcesRead { uri } => json!({ "uri": uri }),
            Self::Discover
            | Self::ToolsList
            | Self::ResourcesList
            | Self::PromptsList
            | Self::PromptsGet { .. }
            | Self::Ping => json!({}),
        }
    }
}

/// The two wire transports design §7.6 allows, behind one request/notify pair.
/// Both are blocking: a one-shot has no second thing to wait on.
enum Transport {
    Stdio(StdioTransport),
    Http(HttpTransport),
}

impl Transport {
    fn request(&mut self, id: u64, method: &str, params: Value) -> Result<Value, String> {
        let message = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let reply = match self {
            Self::Stdio(stdio) => stdio.round_trip(&message, id)?,
            Self::Http(http) => http.round_trip(&message, PostBody::Request(id))?,
        };
        result_of(reply, method)
    }

    fn notify(&mut self, method: &str) -> Result<(), String> {
        let message = json!({
            "jsonrpc": "2.0",
            "method": method,
        });
        match self {
            Self::Stdio(stdio) => stdio.send(&message),
            Self::Http(http) => http.round_trip(&message, PostBody::Notification).map(drop),
        }
    }

    fn close(self) {
        match self {
            Self::Stdio(stdio) => stdio.close(),
            Self::Http(http) => http.close(),
        }
    }
}

/// Unwraps a JSON-RPC envelope: `result` through, `error` rendered with the
/// method that produced it, anything else refused rather than guessed at.
fn result_of(mut reply: Value, method: &str) -> Result<Value, String> {
    if let Some(error) = reply.get_mut("error") {
        let code = error.get("code").and_then(Value::as_i64).unwrap_or(0);
        let text = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown error");
        return Err(format!("{method} failed ({code}): {text}"));
    }
    match reply.get_mut("result") {
        Some(result) => Ok(result.take()),
        None => Err(format!("{method}: reply carried neither result nor error")),
    }
}

struct Declared {
    name: String,
    required: bool,
}

fn declared_of(prompt: &Value) -> Vec<Declared> {
    prompt
        .get("arguments")
        .and_then(Value::as_array)
        .map(|arguments| {
            arguments
                .iter()
                .filter_map(|argument| {
                    let name = argument.get("name")?.as_str()?;
                    Some(Declared {
                        name: name.to_owned(),
                        required: argument
                            .get("required")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `key=value` names an argument; positionals fill the declared arguments in
/// order, skipping names already given. A named key wins over a positional.
fn map_tokens(declared: &[Declared], tokens: &[String]) -> Result<Map<String, Value>, String> {
    let mut named: Vec<(String, String)> = Vec::new();
    let mut positional = Vec::new();
    for token in tokens {
        if let Some((key, value)) = token.split_once('=')
            && !key.is_empty()
        {
            named.push((key.to_owned(), value.to_owned()));
            continue;
        }
        if !token.is_empty() {
            positional.push(token.clone());
        }
    }
    let mut slot = 0;
    for value in positional {
        while slot < declared.len() && named.iter().any(|(key, _)| key == &declared[slot].name) {
            slot += 1;
        }
        if slot >= declared.len() {
            break;
        }
        named.push((declared[slot].name.clone(), value));
        slot += 1;
    }
    for argument in declared {
        if argument.required && !named.iter().any(|(key, _)| key == &argument.name) {
            return Err(format!("missing {}", argument.name));
        }
    }
    let mut mapped = Map::new();
    for (key, value) in named {
        mapped.insert(key, Value::String(value));
    }
    Ok(mapped)
}

fn fetch_prompt(transport: &mut Transport, name: &str, tokens: &[String]) -> Result<Value, String> {
    let listing = transport.request(OP_ID, "prompts/list", json!({}))?;
    let prompts = listing
        .get("prompts")
        .and_then(Value::as_array)
        .ok_or_else(|| "prompts/list: no prompts array".to_owned())?;
    let prompt = prompts
        .iter()
        .find(|prompt| prompt.get("name").and_then(Value::as_str) == Some(name))
        .ok_or_else(|| format!("prompt {name} not found"))?;
    let arguments = map_tokens(&declared_of(prompt), tokens)?;
    transport.request(
        PROMPT_GET_ID,
        "prompts/get",
        json!({ "name": name, "arguments": Value::Object(arguments) }),
    )
}

fn initialize_params(version: &str) -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": {},
        "clientInfo": {
            "name": "yi",
            "version": version,
        },
    })
}

/// One-shot execution (design §7.6): connect, negotiate, run the op, exit.
/// No resident process, no sockets held after return.
pub fn one_shot(spec: &McpServerSpec, op: Op, version: &str) -> Result<Value, String> {
    one_shot_with_auth(spec, op, None, version)
}

/// Same, with a Bearer token attached to every HTTP request (stdio ignores it).
pub fn one_shot_with_auth(
    spec: &McpServerSpec,
    op: Op,
    auth_token: Option<String>,
    version: &str,
) -> Result<Value, String> {
    let mut transport = match spec {
        McpServerSpec::Stdio { command, args, env } => {
            Transport::Stdio(StdioTransport::spawn(command, args, env)?)
        }
        McpServerSpec::Http { url } => Transport::Http(HttpTransport::new(url, auth_token)),
    };
    let outcome = negotiate_and_run(&mut transport, op, version);
    transport.close();
    outcome
}

fn negotiate_and_run(transport: &mut Transport, op: Op, version: &str) -> Result<Value, String> {
    let info = transport.request(INITIALIZE_ID, "initialize", initialize_params(version))?;
    transport.notify("notifications/initialized")?;
    match op {
        Op::Ping => Ok(json!({
            "ok": true,
            "protocolVersion": info.get("protocolVersion").cloned().unwrap_or(Value::Null),
        })),
        Op::Discover => {
            let tools = transport
                .request(OP_ID, "tools/list", json!({}))
                .ok()
                .and_then(|mut listing| listing.get_mut("tools").map(Value::take))
                .unwrap_or_else(|| Value::Array(Vec::new()));
            Ok(json!({
                "protocolVersion": info.get("protocolVersion").cloned().unwrap_or(Value::Null),
                "serverInfo": info.get("serverInfo").cloned().unwrap_or(Value::Null),
                "capabilities": info.get("capabilities").cloned().unwrap_or(Value::Null),
                "instructions": info.get("instructions").cloned().unwrap_or(Value::Null),
                "tools": tools,
            }))
        }
        Op::PromptsGet { name, tokens } => fetch_prompt(transport, &name, &tokens),
        other => {
            let Some(method) = other.method() else {
                return Err("op has no method".to_owned());
            };
            transport.request(OP_ID, method, other.params())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_envelope_names_the_method_and_code() {
        let reply = json!({"jsonrpc": "2.0", "id": 2, "error": {"code": -32601, "message": "no such tool"}});
        let outcome = result_of(reply, "tools/call");
        assert_eq!(
            outcome,
            Err("tools/call failed (-32601): no such tool".to_owned())
        );
    }

    #[test]
    fn a_reply_with_neither_arm_is_refused() {
        let reply = json!({"jsonrpc": "2.0", "id": 2});
        assert!(result_of(reply, "tools/list").is_err());
    }

    #[test]
    fn initialize_advertises_the_carried_version_and_names_yi() {
        let params = initialize_params("9.9.9");
        assert_eq!(
            params.pointer("/protocolVersion").and_then(Value::as_str),
            Some("2025-11-25")
        );
        assert_eq!(
            params.pointer("/clientInfo/name").and_then(Value::as_str),
            Some("yi")
        );
    }

    #[test]
    fn positionals_fill_declared_arguments_in_order() {
        let declared = vec![
            Declared {
                name: "path".to_owned(),
                required: true,
            },
            Declared {
                name: "focus".to_owned(),
                required: false,
            },
        ];
        let mapped =
            map_tokens(&declared, &["src/app.ts".to_owned(), "errors".to_owned()]).expect("mapped");
        assert_eq!(
            mapped.get("path").and_then(Value::as_str),
            Some("src/app.ts")
        );
        assert_eq!(mapped.get("focus").and_then(Value::as_str), Some("errors"));
    }

    #[test]
    fn a_named_argument_wins_and_a_missing_required_one_is_an_error() {
        let declared = vec![Declared {
            name: "path".to_owned(),
            required: true,
        }];
        let mapped =
            map_tokens(&declared, &["path=named".to_owned(), "ignored".to_owned()]).expect("named");
        assert_eq!(mapped.get("path").and_then(Value::as_str), Some("named"));
        assert_eq!(map_tokens(&declared, &[]), Err("missing path".to_owned()));
    }

    #[test]
    fn result_passes_through_unknown_fields() {
        let reply = json!({"result": {"tools": [], "somethingNew": 7}});
        let outcome = result_of(reply, "tools/list");
        assert_eq!(outcome, Ok(json!({"tools": [], "somethingNew": 7})));
    }
}
