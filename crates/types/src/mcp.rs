use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Session states (design §7.6): sessions are never auto-removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum McpSessionState {
    Live,
    Connecting,
    Disconnected,
    Unauthorized,
    Expired,
    /// A state a newer Yi wrote; it re-emits verbatim.
    #[serde(untagged)]
    Other(String),
}

/// How to reach an MCP server: a local stdio command or a remote HTTP URL.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum McpServerSpec {
    #[serde(rename_all = "camelCase")]
    Stdio {
        command: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
        #[serde(default, skip_serializing_if = "Map::is_empty")]
        env: Map<String, Value>,
    },
    #[serde(rename_all = "camelCase")]
    Http { url: String },
}

/// One named `@session` record in `~/.yi/mcp/sessions.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpSessionRecord {
    pub name: String,
    pub spec: McpServerSpec,
    pub state: McpSessionState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    pub created_at: u64,
    pub updated_at: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The sessions file: `{ "sessions": { name: record } }`; unknown fields
/// survive round-trips.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct McpSessionsFile {
    #[serde(default)]
    pub sessions: Map<String, Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// OAuth profile metadata for one MCP server (design D37). Stored in
/// `~/.yi/mcp/profiles.json` — metadata only, never tokens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpOauthProfile {
    pub name: String,
    pub server_url: String,
    pub issuer: String,
    pub client_id: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    /// Whether the callback must carry a matching `iss` parameter (RFC 9207).
    #[serde(default)]
    pub iss_required: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
    pub created_at: u64,
    pub updated_at: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The profiles file: `{ "profiles": { key: profile } }`, keyed
/// `<profile-name>@<server-host>`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct McpProfilesFile {
    #[serde(default)]
    pub profiles: Map<String, Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One credential set, serialized only into the token store (keychain entry
/// or a 0600 file — design D37); never into profiles or sessions files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpTokenSet {
    pub access_token: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// Absolute expiry in epoch ms; 0 = unknown (treat as non-expiring).
    #[serde(default)]
    pub expires_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Invariant: a name a person types for an MCP server or a channel is ASCII letters, digits,
/// `.`, `_` and `-`, never leading with `.` or `-`, so it is neither a hidden file nor a flag.
pub fn valid_name(name: &str) -> bool {
    !name.starts_with(['.', '-'])
        && !name.is_empty()
        && (name.chars()).all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
}

/// The default session name `yi mcp connect <server>` uses: the config entry name, else the
/// first host label, lowercased and cleaned.
pub fn default_session_name(server: &str) -> String {
    let rest = server.split_once("://").map_or(server, |(_, rest)| rest);
    let authority = rest.split('/').next().unwrap_or(rest);
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = authority
        .strip_prefix('[')
        .and_then(|inner| inner.split(']').next())
        .unwrap_or(authority);
    let cleaned: String = host
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "session".to_owned()
    } else {
        cleaned
    }
}

/// The most one text block or resource body may add to a prompt.
pub const PROMPT_PART_CAP: usize = 16 * 1024;
/// The most the joined prompt body may carry into one turn.
pub const PROMPT_BODY_CAP: usize = 64 * 1024;

fn cut(text: &str, cap: usize, what: &str) -> String {
    let total = text.chars().count();
    if total <= cap {
        return text.to_owned();
    }
    let kept: String = text.chars().take(cap).collect();
    format!("{kept} […] {cap} of {total} chars kept · {what} cap {cap} · fetch a narrower prompt")
}

/// Text of a `prompts/get` result: text blocks and text resource bodies, plus
/// the content kinds left out.
pub fn prompt_text(value: &Value) -> (String, Vec<String>) {
    let mut parts = Vec::new();
    let mut skipped = Vec::new();
    let Some(messages) = value.get("messages").and_then(Value::as_array) else {
        return (String::new(), skipped);
    };
    for message in messages {
        let items: Vec<&Value> = match message.get("content") {
            Some(Value::Array(items)) => items.iter().collect(),
            Some(item) => vec![item],
            None => continue,
        };
        for item in items {
            match item.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(text) = item.get("text").and_then(Value::as_str) {
                        parts.push(cut(text, PROMPT_PART_CAP, "part"));
                    }
                }
                Some("resource") => match item.pointer("/resource/text").and_then(Value::as_str) {
                    Some(text) => parts.push(cut(text, PROMPT_PART_CAP, "part")),
                    None => skipped.push("resource".to_owned()),
                },
                Some(kind) => skipped.push(kind.to_owned()),
                None => skipped.push("unknown".to_owned()),
            }
        }
    }
    let body = parts.join("\n\n");
    (cut(&body, PROMPT_BODY_CAP, "body"), skipped)
}

/// One config entry from what `yi mcp add` and the walkthrough take: an http(s) address, a
/// command line split on whitespace, or JSON (one entry, or a README's one-server `mcpServers`).
pub fn config_entry(text: &str) -> Result<(Option<String>, Value), String> {
    let text = text.trim();
    if text.starts_with('{') {
        let value: Value = serde_json::from_str(text)
            .map_err(|error| format!("that is not valid JSON: {error}"))?;
        let wrapped = ["mcpServers", "servers"]
            .iter()
            .find_map(|key| value.get(*key))
            .and_then(Value::as_object);
        let (name, entry) = match wrapped {
            Some(map) if map.len() == 1 => match map.iter().next() {
                Some((name, entry)) => (Some(name.clone()), entry.clone()),
                None => return Err("that snippet lists no server".to_owned()),
            },
            Some(_) => {
                return Err("paste one server at a time: that snippet lists several".to_owned());
            }
            None => (None, value),
        };
        if entry.get("url").and_then(Value::as_str).is_none()
            && entry.get("command").and_then(Value::as_str).is_none()
        {
            return Err("the JSON entry has neither \"command\" nor \"url\"".to_owned());
        }
        return Ok((name, entry));
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    match words.as_slice() {
        [] => Err("add requires a URL, a command, or a JSON entry".to_owned()),
        [url] if url.contains("://") => {
            if url.starts_with("https://") || url.starts_with("http://") {
                Ok((None, serde_json::json!({ "url": url })))
            } else {
                Err("a web address starts with https:// and has no spaces".to_owned())
            }
        }
        [command, ..] if command.contains("://") => {
            Err("a web address starts with https:// and has no spaces".to_owned())
        }
        [command] => Ok((None, serde_json::json!({ "command": command }))),
        [command, args @ ..] => Ok((
            None,
            serde_json::json!({ "command": command, "args": args }),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_text_keeps_text_and_names_other_content() {
        let value = serde_json::json!({"messages": [
            {"content": {"type": "text", "text": "one"}},
            {"content": [
                {"type": "text", "text": "two"},
                {"type": "image", "data": "", "mimeType": "image/png"}
            ]}
        ]});
        let (text, skipped) = prompt_text(&value);
        assert_eq!(text, "one\n\ntwo");
        assert_eq!(skipped, vec!["image".to_owned()]);
    }

    #[test]
    fn a_session_name_keeps_the_whole_host_and_port() {
        assert_eq!(
            default_session_name("https://mcp.alpha.com"),
            "mcp-alpha-com"
        );
        assert_eq!(default_session_name("https://mcp.beta.com"), "mcp-beta-com");
        assert_eq!(
            default_session_name("https://mcp.example.com:8080/x"),
            "mcp-example-com-8080"
        );
        assert_eq!(default_session_name("mcp.alpha"), "mcp-alpha");
    }

    #[test]
    fn a_prompt_part_over_its_cap_is_cut_and_named() {
        let text = "x".repeat(PROMPT_PART_CAP + 5);
        let value = serde_json::json!({"messages": [
            {"content": {"type": "text", "text": text}}
        ]});
        let (found, _) = prompt_text(&value);
        assert!(found.contains("part cap"), "{found}");
        assert!(
            found.contains(&format!(
                "{PROMPT_PART_CAP} of {} chars",
                PROMPT_PART_CAP + 5
            )),
            "{found}"
        );
    }

    #[test]
    fn a_prompt_body_over_its_cap_is_cut_and_named() {
        let part = "y".repeat(PROMPT_PART_CAP);
        let messages: Vec<Value> = (0..(PROMPT_BODY_CAP / PROMPT_PART_CAP + 1))
            .map(|_| serde_json::json!({"content": {"type": "text", "text": part}}))
            .collect();
        let value = serde_json::json!({"messages": messages});
        let (found, _) = prompt_text(&value);
        assert!(found.contains("body cap"), "{found}");
        assert!(found.contains(&format!("{PROMPT_BODY_CAP} of")), "{found}");
    }
}
