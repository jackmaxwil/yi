use crate::registry::{Kind, Login, OauthCode, PasteLogin};

pub const CLAUDE_ID: &str = "claude";
pub const ANTHROPIC_ID: &str = "anthropic";
pub const BETA_HEADER: (&str, &str) = ("anthropic-beta", "oauth-2025-04-20");
pub const IDENTITY_LINE: &str = "You are Claude Code, Anthropic's official CLI for Claude.";
pub const TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
pub const AUTHORIZE_URL: &str = "https://claude.com/cai/oauth/authorize";
pub const REDIRECT_URI: &str = "https://platform.claude.com/oauth/code/callback";
pub const PLUGINS_SCOPE_REGISTERED: bool = true;
pub const PRIVACY_CONSENTS_SCOPE_REGISTERED: bool = true;

pub fn scopes() -> String {
    let mut list = vec![
        "org:create_api_key",
        "user:profile",
        "user:inference",
        "user:sessions:claude_code",
        "user:mcp_servers",
        "user:file_upload",
    ];
    if PLUGINS_SCOPE_REGISTERED {
        list.push("user:plugins");
    }
    if PRIVACY_CONSENTS_SCOPE_REGISTERED {
        list.push("user:privacy_consents:write");
    }
    list.join(" ")
}

pub fn refresh_scopes() -> String {
    let mut list = vec![
        "user:profile",
        "user:inference",
        "user:sessions:claude_code",
        "user:mcp_servers",
        "user:file_upload",
    ];
    if PLUGINS_SCOPE_REGISTERED {
        list.push("user:plugins");
    }
    list.join(" ")
}

/// Incident: the Claude subscription's public client registers only the console's own
/// code page as its redirect, so the user pastes `code#state` back instead of a loopback hop.
pub fn profile() -> Kind {
    Kind::OauthCode(Box::new(OauthCode {
        id: ANTHROPIC_ID.to_owned(),
        client_id: "9d1c250a-e61b-44d9-88ed-5944d1962f5e".to_owned(),
        client_secret: None,
        token: TOKEN_URL.to_owned(),
        scopes: scopes(),
        json_token: true,
        stream_headers: vec![(BETA_HEADER.0.to_owned(), BETA_HEADER.1.to_owned())],
        refresh_headers: Vec::new(),
        api_base: None,
        login: Login::Paste(PasteLogin {
            authorize: AUTHORIZE_URL.to_owned(),
            redirect_uri: REDIRECT_URI.to_owned(),
        }),
    }))
}
