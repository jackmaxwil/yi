use std::sync::OnceLock;

use serde_json::{Value, json};
use sha2::Digest;

use crate::claude::ANTHROPIC_ID;
use crate::pkce::hex;
use crate::store::Store;

static SPEC: OnceLock<Value> = OnceLock::new();

fn spec() -> &'static Value {
    SPEC.get_or_init(|| {
        serde_json::from_str(include_str!("../data/clients.json")).unwrap_or(Value::Null)
    })
}

fn field(client: &str, key: &str) -> &'static str {
    spec()
        .get(client)
        .and_then(|found| found.get(key))
        .and_then(Value::as_str)
        .unwrap_or_default()
}

pub fn antigravity_user_agent() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "amd64",
        other => other,
    };
    format!(
        "antigravity/cli/{} (aidev_client; os_type={os}; arch={arch}; cl={}; auth_method={})",
        field("antigravity", "version"),
        field("antigravity", "cl"),
        field("antigravity", "auth_method")
    )
}

pub fn antigravity_headers(token: &str) -> Vec<(&'static str, String)> {
    vec![
        ("User-Agent", antigravity_user_agent()),
        ("Authorization", format!("Bearer {token}")),
        ("Content-Type", "application/json".to_owned()),
    ]
}

pub fn claude_code_version() -> &'static str {
    field("claude_code", "version")
}

pub fn claude_code_user_agent() -> String {
    format!(
        "claude-cli/{} (external, {})",
        claude_code_version(),
        field("claude_code", "entrypoint")
    )
}

pub fn claude_code_service_user_agent() -> String {
    format!("claude-code/{}", claude_code_version())
}

pub fn random_uuid(seed: &str) -> String {
    match crate::pkce::random_bytes(16) {
        Ok(bytes) => uuid_from(&bytes),
        Err(_) => uuid_of(seed),
    }
}

pub fn claude_code_betas(first_party: bool) -> String {
    let list = if first_party {
        "betas"
    } else {
        "betas_gateway"
    };
    spec()
        .get("claude_code")
        .and_then(|found| found.get(list))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(",")
}

pub fn claude_code_fingerprint(first_user_text: &str) -> String {
    let units: Vec<u16> = first_user_text.encode_utf16().collect();
    let sampled: String = [4_usize, 7, 20]
        .iter()
        .map(|at| {
            units.get(*at).map_or('0', |unit| {
                char::from_u32(u32::from(*unit)).unwrap_or('\u{fffd}')
            })
        })
        .collect();
    let digest = sha2::Sha256::digest(format!(
        "{}{sampled}{}",
        field("claude_code", "fingerprint_salt"),
        claude_code_version()
    ));
    hex(&digest).chars().take(3).collect()
}

pub fn claude_code_billing_block(
    first_user_text: &str,
    prompt: Option<&str>,
    prompt_index: u32,
    turn_index: u32,
) -> String {
    let extras = prompt.map_or_else(String::new, |id| {
        format!(
            " cc_prompt_id={id}; cc_turn_origin={}; cc_prompt_index={prompt_index}; cc_turn_index={turn_index};",
            field("claude_code", "turn_origin")
        )
    });
    format!(
        "x-anthropic-billing-header: cc_version={}.{}; cc_entrypoint={}; cch=00000;{extras}",
        claude_code_version(),
        claude_code_fingerprint(first_user_text),
        field("claude_code", "entrypoint")
    )
}

pub fn uuid_from(bytes: &[u8]) -> String {
    let mut raw = [0_u8; 16];
    for (slot, byte) in raw.iter_mut().zip(bytes) {
        *slot = *byte;
    }
    if let Some(version) = raw.get_mut(6) {
        *version = (*version & 0x0f) | 0x40;
    }
    if let Some(variant) = raw.get_mut(8) {
        *variant = (*variant & 0x3f) | 0x80;
    }
    let text = hex(&raw);
    let part = |from: usize, to: usize| text.get(from..to).unwrap_or_default();
    format!(
        "{}-{}-{}-{}-{}",
        part(0, 8),
        part(8, 12),
        part(12, 16),
        part(16, 20),
        part(20, 32)
    )
}

pub fn uuid_of(seed: &str) -> String {
    uuid_from(&sha2::Sha256::digest(seed.as_bytes()))
}

pub fn claude_code_user_id(session: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let device = hex(&sha2::Sha256::digest(format!("yi-claude-device:{home}")));
    let account = Store::user()
        .load(ANTHROPIC_ID)
        .and_then(|held| held.account)
        .filter(|id| id.len() == 36 && id.matches('-').count() == 4)
        .unwrap_or_default();
    json!({"device_id": device, "account_uuid": account, "session_id": session}).to_string()
}

pub struct ClaudeCodeRequest<'a> {
    pub token: &'a str,
    pub host: &'a str,
    pub first_party: bool,
    pub session: &'a str,
    pub prompt: &'a str,
    pub request: &'a str,
}

pub fn claude_code_headers(request: &ClaudeCodeRequest<'_>) -> Vec<(String, String)> {
    let os = match std::env::consts::OS {
        "macos" => "MacOS",
        "linux" => "Linux",
        "windows" => "Windows",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => other,
    };
    let mut headers: Vec<(&str, String)> = vec![
        ("Accept", "application/json".to_owned()),
        ("Authorization", format!("Bearer {}", request.token)),
        ("Content-Type", "application/json".to_owned()),
        ("User-Agent", claude_code_user_agent()),
        ("X-Claude-Code-Session-Id", request.session.to_owned()),
        ("X-Stainless-Arch", arch.to_owned()),
        ("X-Stainless-Lang", "js".to_owned()),
        ("X-Stainless-OS", os.to_owned()),
        (
            "X-Stainless-Package-Version",
            field("claude_code", "stainless_package").to_owned(),
        ),
        ("X-Stainless-Retry-Count", "0".to_owned()),
        ("X-Stainless-Runtime", "node".to_owned()),
        (
            "X-Stainless-Runtime-Version",
            field("claude_code", "stainless_runtime_version").to_owned(),
        ),
        ("X-Stainless-Timeout", "600".to_owned()),
        ("anthropic-beta", claude_code_betas(request.first_party)),
        (
            "anthropic-dangerous-direct-browser-access",
            "true".to_owned(),
        ),
        (
            "anthropic-version",
            field("claude_code", "anthropic_version").to_owned(),
        ),
        ("x-app", "cli".to_owned()),
    ];
    if request.first_party {
        let at = headers
            .iter()
            .position(|(name, _)| *name == "anthropic-version")
            .unwrap_or(headers.len());
        headers.insert(
            at,
            (
                "anthropic-dispatch-id",
                field("claude_code", "dispatch_id").to_owned(),
            ),
        );
        headers.extend([
            ("x-claude-1p-request-class", "main".to_owned()),
            ("x-claude-code-prompt-id", request.prompt.to_owned()),
            ("x-claude-code-request-class", "main".to_owned()),
            ("x-claude-code-sandy-plover", "[]".to_owned()),
            ("x-client-request-id", request.request.to_owned()),
        ]);
    }
    headers.push(("Connection", "keep-alive".to_owned()));
    headers.push(("Host", request.host.to_owned()));
    headers
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    type Res = Result<(), Box<dyn std::error::Error>>;

    fn fixture() -> Result<Value, Box<dyn std::error::Error>> {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/clients/claude_code_2.1.337.json"
        );
        Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
    }

    #[test]
    fn the_data_file_names_every_field_the_builders_read() {
        for key in [
            "version",
            "entrypoint",
            "anthropic_version",
            "stainless_package",
            "stainless_runtime_version",
            "fingerprint_salt",
        ] {
            assert!(!field("claude_code", key).is_empty(), "{key}");
        }
        assert!(claude_code_betas(true).contains("oauth-2025-04-20"));
        assert!(claude_code_betas(false).contains("oauth-2025-04-20"));
        assert!(!field("antigravity", "version").is_empty());
    }

    #[test]
    fn the_fingerprint_matches_the_one_the_real_client_sent() {
        assert_eq!(
            claude_code_fingerprint("Reply with the single word: ok"),
            "36b"
        );
        assert_eq!(claude_code_fingerprint(""), claude_code_fingerprint(""));
    }

    #[test]
    fn the_billing_block_is_the_one_the_real_client_writes() {
        assert_eq!(
            claude_code_billing_block("Reply with the single word: ok", None, 0, 1),
            "x-anthropic-billing-header: cc_version=2.1.337.36b; cc_entrypoint=sdk-cli; cch=00000;"
        );
        assert_eq!(
            claude_code_billing_block("Reply with the single word: ok", Some("p"), 0, 1),
            "x-anthropic-billing-header: cc_version=2.1.337.36b; cc_entrypoint=sdk-cli; cch=00000; cc_prompt_id=p; cc_turn_origin=sdk; cc_prompt_index=0; cc_turn_index=1;"
        );
    }

    #[test]
    fn a_first_party_request_carries_the_recorded_headers_in_the_recorded_order() -> Res {
        let recorded = fixture()?;
        let mut names: Vec<String> = recorded["headers"]
            .as_array()
            .ok_or("headers")?
            .iter()
            .filter_map(|pair| pair[0].as_str().map(str::to_owned))
            .filter(|name| name != "Accept-Encoding" && name != "Content-Length")
            .collect();
        // Invariant: the recorder runs against a mock base URL, which never receives the
        // first-party dispatch header, so the recording cannot carry it.
        let at = names
            .iter()
            .position(|name| name == "anthropic-version")
            .unwrap_or(names.len());
        names.insert(at, "anthropic-dispatch-id".to_owned());
        let sent = claude_code_headers(&ClaudeCodeRequest {
            token: "tok",
            host: "api.anthropic.com",
            first_party: true,
            session: "s",
            prompt: "p",
            request: "r",
        });
        let sent: Vec<&str> = sent.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(sent, names);
        Ok(())
    }

    #[test]
    fn a_gateway_request_does_not_carry_the_first_party_dispatch_id() {
        let sent = claude_code_headers(&ClaudeCodeRequest {
            token: "tok",
            host: "gateway.example",
            first_party: false,
            session: "s",
            prompt: "p",
            request: "r",
        });
        assert!(sent.iter().all(|(name, _)| name != "anthropic-dispatch-id"));
    }

    #[test]
    fn the_recorded_beta_list_and_user_agent_are_what_the_data_file_names() -> Res {
        let recorded = fixture()?;
        let value = |name: &str| {
            recorded["headers"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|pair| pair[0] == name)
                .and_then(|pair| pair[1].as_str().map(str::to_owned))
        };
        assert_eq!(value("anthropic-beta"), Some(claude_code_betas(true)));
        let gateway = claude_code_betas(false);
        let first = claude_code_betas(true);
        let in_order = |wanted: &str| {
            let mut rest = first.split(',');
            wanted.split(',').all(|beta| rest.any(|held| held == beta))
        };
        assert!(in_order(&gateway), "{gateway}");
        assert_eq!(value("User-Agent"), Some(claude_code_user_agent()));
        assert_eq!(
            value("X-Stainless-Package-Version").as_deref(),
            Some(field("claude_code", "stainless_package"))
        );
        Ok(())
    }

    #[test]
    fn the_antigravity_user_agent_is_the_recorded_template_with_its_build() -> Res {
        let recorded: Value = serde_json::from_str(&std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/clients/antigravity_1.5.25.json"
        ))?)?;
        let seen = recorded["requests"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|request| {
                request["headers"]
                    .as_array()?
                    .iter()
                    .find(|pair| pair[0] == "User-Agent")
                    .and_then(|pair| pair[1].as_str().map(str::to_owned))
                    .filter(|agent| agent.starts_with("antigravity/cli/"))
            })
            .next()
            .ok_or("no antigravity user agent recorded")?;
        let ours = antigravity_user_agent();
        let shape = |agent: &str| {
            let (head, rest) = agent.split_once(" (").unwrap_or((agent, ""));
            let keys: Vec<&str> = rest
                .trim_end_matches(')')
                .split("; ")
                .filter_map(|part| {
                    part.split_once('=')
                        .map_or(Some(part), |(key, _)| Some(key))
                })
                .collect();
            (
                head.split('/').take(2).collect::<Vec<_>>().join("/"),
                keys.join(","),
            )
        };
        assert_eq!(shape(&ours), shape(&seen));
        let field = |agent: &str, key: &str| {
            agent
                .split([';', '(', ')'])
                .map(str::trim)
                .find_map(|part| {
                    part.strip_prefix(key)
                        .and_then(|rest| rest.strip_prefix('='))
                })
                .map(str::to_owned)
        };
        assert_eq!(field(&ours, "cl"), field(&seen, "cl"));
        assert_eq!(
            ours.split(' ').next(),
            seen.split(' ').next(),
            "version differs from the recording"
        );
        Ok(())
    }

    #[test]
    fn a_uuid_is_version_four_and_stable_per_seed() {
        let id = uuid_of("session-1");
        assert_eq!(id.len(), 36);
        assert_eq!(id.chars().nth(14), Some('4'));
        assert_eq!(id, uuid_of("session-1"));
        assert_ne!(id, uuid_of("session-2"));
    }
}
