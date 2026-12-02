use std::path::PathBuf;

use serde_json::{Map, Value, json};
use yi_types::oauth::ProfileFile;

use crate::Result;

/// Profiles live beside the token store so a catalog refresh can never rewrite
/// them: `~/.yi/oauth/<provider>.json`, the binary ships none.
pub const PROFILE_DIR: &str = "oauth";

#[derive(Debug, Clone)]
pub enum Kind {
    OauthCode(Box<OauthCode>),
    ApiKey,
    Cursor,
}

#[derive(Debug, Clone)]
pub struct OauthCode {
    pub id: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub token: String,
    pub scopes: String,
    pub json_token: bool,
    /// Sent on every streamed request for this provider. The profile's author owns
    /// these values; nothing here is compiled into the binary.
    pub stream_headers: Vec<(String, String)>,
    pub refresh_headers: Vec<(String, String)>,
    /// Kept for the Kimi provider, which sends its requests to this base, not the catalog's.
    pub api_base: Option<String>,
    pub login: Login,
}

/// How the first token is obtained; refresh is the same grant for all.
#[derive(Debug, Clone)]
pub enum Login {
    Code(CodeLogin),
    Paste(PasteLogin),
    Device { device_authorization: String },
}

/// The provider's redirect page shows the code instead of calling a loopback port.
#[derive(Debug, Clone)]
pub struct PasteLogin {
    pub authorize: String,
    pub redirect_uri: String,
}

#[derive(Debug, Clone)]
pub struct CodeLogin {
    pub authorize: String,
    pub callback_port: u16,
    pub callback_path: String,
    pub redirect_host: String,
    pub port_fallback: bool,
    pub extra_authorize: Vec<(String, String)>,
}

/// Providers whose login is a pasted key: no endpoints, no identity, nothing to supply.
pub const API_KEY_IDS: [&str; 5] = ["anthropic", "openai", "openrouter", "google", "lyber"];
/// OAuth-only providers Yi ships no client id for: a pasted key is no login for them.
pub const PROFILE_ONLY_IDS: [&str; 1] = ["kimi"];
pub const CURSOR_ID: &str = "cursor";
pub const CODEX_ID: &str = "openai-codex";

/// Incident: the Codex CLI's public client registers exactly `localhost:1455/auth/callback`
/// as its redirect, so the port cannot fall back to a free one.
fn codex_profile() -> Result<Kind> {
    let value = json!({
        "kind": "oauth-code",
        "client_id": "app_EMoamEEZ73f0CkXaXp7hrann",
        "token": "https://auth.openai.com/oauth/token",
        "scopes": "openid profile email offline_access",
        "authorize": "https://auth.openai.com/oauth/authorize",
        "callback_port": 1455,
        "callback_path": "/auth/callback",
        "redirect_host": "localhost",
        "port_fallback": false,
        "extra_authorize": {
            "id_token_add_organizations": "true",
            "codex_cli_simplified_flow": "true",
            "originator": "codex_cli_rs"
        }
    });
    parse(CODEX_ID, &value)
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn profile_root() -> PathBuf {
    home().join(".yi").join(PROFILE_DIR)
}

/// A provider id that names one token file: [`safe`] would otherwise fold two spellings into one.
pub fn valid_id(provider: &str) -> bool {
    !provider.is_empty() && safe(provider) == provider
}

fn safe(provider: &str) -> String {
    provider
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

pub fn profile_path(provider: &str) -> PathBuf {
    profile_root().join(format!("{}.json", safe(provider)))
}

/// Header and query maps are JSON objects so a generator can write them by name;
/// `preserve_order` keeps the author's order on the wire.
fn pairs(map: &Map<String, Value>) -> Vec<(String, String)> {
    map.iter()
        .filter_map(|(name, item)| Some((name.clone(), item.as_str()?.to_owned())))
        .collect()
}

fn oauth_code(id: &str, file: ProfileFile) -> Result<Kind> {
    let need = |field: Option<String>, key: &str| -> Result<String> {
        field.ok_or_else(|| format!("{id}: profile needs `{key}`").into())
    };
    let login = if file.kind == "device-code" {
        Login::Device {
            device_authorization: need(file.device_authorization, "device_authorization")?,
        }
    } else {
        let redirect_host = file.redirect_host.unwrap_or_else(|| "localhost".to_owned());
        if !matches!(redirect_host.as_str(), "localhost" | "127.0.0.1") {
            return Err(format!(
                "{id}: `redirect_host` must be a loopback host, not {redirect_host}"
            )
            .into());
        }
        Login::Code(CodeLogin {
            authorize: need(file.authorize, "authorize")?,
            callback_port: file
                .callback_port
                .ok_or_else(|| format!("{id}: profile needs `callback_port`"))?,
            callback_path: file.callback_path.unwrap_or_else(|| "/callback".to_owned()),
            redirect_host,
            port_fallback: file.port_fallback,
            extra_authorize: pairs(&file.extra_authorize),
        })
    };
    Ok(Kind::OauthCode(Box::new(OauthCode {
        id: id.to_owned(),
        client_id: need(file.client_id, "client_id")?,
        client_secret: file.client_secret,
        token: need(file.token, "token")?,
        scopes: file.scopes.unwrap_or_default(),
        json_token: file.json_token,
        stream_headers: pairs(&file.stream_headers),
        refresh_headers: pairs(&file.refresh_headers),
        api_base: (file.api_base)
            .map(|base| crate::url::https_or_local(&base).map(|()| base))
            .transpose()
            .map_err(|error| format!("{id}: `api_base` {error}"))?,
        login,
    })))
}

pub fn parse(id: &str, value: &Value) -> Result<Kind> {
    let file: ProfileFile = serde_json::from_value(value.clone()).map_err(|error| {
        crate::Error::from(format!("{id}: profile is not the profile shape: {error}"))
    })?;
    if !file.extra.is_empty() {
        let mut keys: Vec<&str> = file.extra.keys().map(String::as_str).collect();
        keys.sort_unstable();
        return Err(format!(
            "{id}: unknown profile key(s) {}; every key is one of {:?}",
            keys.join(", "),
            ProfileFile::KNOWN_KEYS
        )
        .into());
    }
    let unread: &[&str] = match file.kind.as_str() {
        "device-code" => &[
            "client_secret",
            "json_token",
            "authorize",
            "callback_port",
            "callback_path",
            "redirect_host",
            "port_fallback",
            "extra_authorize",
        ],
        "oauth-code" => &["device_authorization"],
        "api-key" => &["device_authorization", "api_base"],
        _ => &[],
    };
    let set: Vec<&str> = unread
        .iter()
        .copied()
        .filter(|key| value.get(key).is_some())
        .collect();
    if !set.is_empty() {
        return Err(format!(
            "{id}: a profile of kind {} reads no {}",
            file.kind,
            set.join(", ")
        )
        .into());
    }
    match file.kind.as_str() {
        "oauth-code" | "device-code" => oauth_code(id, file),
        "api-key" => Ok(Kind::ApiKey),
        other => Err(format!("{id}: unknown profile kind {other}").into()),
    }
}

/// A profile file wins over the built-in list. A file that exists but does not
/// parse is an `Err` naming why — never a silent fall through to "no profile".
pub fn lookup(provider: &str) -> Result<Option<Kind>> {
    match load(provider)? {
        Some(kind) => Ok(Some(kind)),
        None if provider == CURSOR_ID => Ok(Some(Kind::Cursor)),
        None if provider == CODEX_ID => Ok(Some(codex_profile()?)),
        None if provider == crate::antigravity::ID => Ok(Some(crate::antigravity::profile()?)),
        None => Ok(API_KEY_IDS.contains(&provider).then_some(Kind::ApiKey)),
    }
}

/// The Claude subscription login, stored under the `anthropic` credential: a profile
/// file at `anthropic` wins, else the built-in paste flow. `yi login anthropic` stays
/// the API-key path.
pub fn claude() -> Result<Kind> {
    Ok(match load(crate::claude::ANTHROPIC_ID)? {
        Some(kind @ Kind::OauthCode(_)) => kind,
        Some(_) | None => crate::claude::profile(),
    })
}

/// What refreshes a stored credential: `anthropic` holds either a key or the Claude
/// subscription token, and only the latter has a refresh grant.
pub fn refresh_kind(provider: &str, oauth_credential: bool) -> Result<Option<Kind>> {
    if provider == crate::claude::ANTHROPIC_ID && oauth_credential {
        return claude().map(Some);
    }
    lookup(provider)
}

pub fn load(provider: &str) -> Result<Option<Kind>> {
    let path = profile_path(provider);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(None);
    };
    let value: Value =
        serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    parse(provider, &value).map(Some)
}

pub fn ids() -> Vec<String> {
    let mut found: Vec<String> = (API_KEY_IDS.iter())
        .chain([
            &CURSOR_ID,
            &CODEX_ID,
            &crate::claude::CLAUDE_ID,
            &crate::antigravity::ID,
        ])
        .map(|id| (*id).to_owned())
        .collect();
    let Ok(entries) = std::fs::read_dir(profile_root()) else {
        found.sort();
        return found;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".json")) else {
            continue;
        };
        if !found.iter().any(|known| known == id) {
            found.push(id.to_owned());
        }
    }
    found.sort();
    found
}
