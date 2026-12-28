use crate::flow::{self, LoginOptions};
use crate::registry;
use crate::store::{self, Store};
use yi_types::oauth::{CREDENTIAL_SCHEMA, CredentialFile};

fn env_proxy() -> Result<Option<ureq::Proxy>, String> {
    let url = ["HTTPS_PROXY", "HTTP_PROXY"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok())
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let Some(url) = url else {
        return Ok(None);
    };
    if url.starts_with("socks") {
        return Err(format!("SOCKS proxies are not supported: {url}"));
    }
    ureq::Proxy::new(&url)
        .map(Some)
        .map_err(|error| format!("invalid proxy: {error}"))
}

fn usage() -> i32 {
    eprintln!(
        "usage: yi login [--list] <provider> [--no-browser] [--key <secret>] [--refresh <seconds>] [--on <host>] [--org-uuid <uuid>] [--email <email>] [--sso]"
    );
    eprintln!("       yi logout [provider]");
    eprintln!(
        "profiles: ~/.yi/oauth/<provider>.json, only for OAuth providers (built in: cursor, openai-codex, claude, antigravity; see docs/examples/oauth-profile.json and oauth-device-profile.json). Any other id logs in with a pasted API key."
    );
    eprintln!("examples: yi login --list");
    eprintln!("          yi login openai            # paste the key at the prompt");
    eprintln!(
        "          yi login openai < ~/.key   # or pipe it: a --key value shows in ps and shell history"
    );
    eprintln!("          yi login openai-codex      # ChatGPT Plus/Pro subscription");
    eprintln!(
        "          yi login claude            # Claude Pro/Max subscription, stored as anthropic"
    );
    eprintln!(
        "          yi login claude --org-uuid <uuid> --email <email> --sso   # optional authorize parameters"
    );
    eprintln!(
        "          yi login antigravity      # Google account: Gemini on the Antigravity quota"
    );
    eprintln!("          yi login <provider-with-a-profile> --no-browser");
    eprintln!(
        "          yi login openai-codex --on forge   # log the host in over ssh; the token stays there"
    );
    2
}

fn claude_config(
    home: Option<std::ffi::OsString>,
) -> Result<Option<yi_types::config::ClaudeConfig>, String> {
    let Some(home) = home else {
        return Ok(None);
    };
    let path = std::path::PathBuf::from(home)
        .join(".yi")
        .join("config.json");
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    let (config, _) = yi_types::config::parse(&raw)
        .map_err(|error| format!("cannot parse {}: {error}", path.display()))?;
    Ok(config.claude)
}

fn print_list() -> i32 {
    for id in registry::ids() {
        println!("{id}");
    }
    0
}
fn lookup_kind(provider: &str, claude: bool) -> crate::Result<Option<registry::Kind>> {
    if claude {
        registry::claude().map(Some)
    } else {
        registry::lookup(provider)
    }
}

/// `yi login <provider> --refresh <secs>`: one token on stdout, for a caller that is not Yi.
fn refresh_only(
    kind: registry::Kind,
    lifetime: std::time::Duration,
    proxy: Option<&ureq::Proxy>,
) -> i32 {
    let spec = match kind {
        registry::Kind::OauthCode(spec) => spec,
        registry::Kind::Cursor | registry::Kind::ApiKey => {
            eprintln!("error: --refresh requires a provider with an OAuth profile");
            return 2;
        }
    };
    let result =
        flow::live_oauth_for(&spec, &Store::user(), lifetime, proxy).and_then(|credential| {
            let file = CredentialFile {
                version: CREDENTIAL_SCHEMA,
                kind: "oauth".to_owned(),
                access: credential.access,
                refresh: None,
                expires_ms: credential.expires.map(store::millis).unwrap_or(0),
                account: None,
                org: None,
                project: None,
                extra: Default::default(),
            };
            serde_json::to_string(&file).map_err(crate::Error::from)
        });
    match result {
        Ok(json) => {
            println!("{json}");
            0
        }
        Err(error) => {
            eprintln!("error: {error}");
            1
        }
    }
}

struct LoginArgs {
    no_browser: bool,
    list: bool,
    provider: Option<String>,
    claude: bool,
    key: Option<String>,
    refresh: Option<std::time::Duration>,
    on: Option<String>,
    relay: bool,
    org_uuid: Option<String>,
    email: Option<String>,
    sso: bool,
}

fn parse_login_args(args: &[String]) -> Result<LoginArgs, i32> {
    let mut parsed = LoginArgs {
        no_browser: false,
        list: false,
        provider: None,
        claude: false,
        key: None,
        refresh: None,
        on: None,
        relay: false,
        org_uuid: None,
        email: None,
        sso: false,
    };
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--list" => parsed.list = true,
            "--no-browser" => parsed.no_browser = true,
            "--relay" => parsed.relay = true,
            "--on" => parsed.on = Some(rest.next().cloned().unwrap_or_default()),
            "--help" | "-h" => return Err(usage()),
            "--key" => {
                let Some(value) = rest.next() else {
                    eprintln!("error: --key needs a value");
                    return Err(usage());
                };
                parsed.key = Some(value.clone());
            }
            "--org-uuid" => {
                let Some(value) = rest.next() else {
                    eprintln!("error: --org-uuid needs a value");
                    return Err(usage());
                };
                parsed.org_uuid = Some(value.clone());
            }
            "--email" => {
                let Some(value) = rest.next() else {
                    eprintln!("error: --email needs a value");
                    return Err(usage());
                };
                parsed.email = Some(value.clone());
            }
            "--sso" => parsed.sso = true,
            "--refresh" => {
                let seconds = rest.next().and_then(|value| value.parse::<u64>().ok());
                let Some(seconds) = seconds else {
                    eprintln!("error: --refresh needs a whole number of seconds");
                    return Err(2);
                };
                parsed.refresh = Some(std::time::Duration::from_secs(seconds));
            }
            other if other.starts_with('-') => {
                if let Some(value) = other.strip_prefix("--key=") {
                    parsed.key = Some(value.to_owned());
                } else if let Some(value) = other.strip_prefix("--org-uuid=") {
                    parsed.org_uuid = Some(value.to_owned());
                } else if let Some(value) = other.strip_prefix("--email=") {
                    parsed.email = Some(value.to_owned());
                } else {
                    eprintln!("error: unknown flag {other}");
                    return Err(2);
                }
            }
            crate::claude::CLAUDE_ID => {
                parsed.claude = true;
                parsed.provider = Some(crate::claude::ANTHROPIC_ID.to_owned());
            }
            other => parsed.provider = Some(other.to_owned()),
        }
    }
    Ok(parsed)
}

fn login_options(
    no_browser: bool,
    org_uuid: Option<String>,
    email: Option<String>,
    sso: bool,
    config: Option<yi_types::config::ClaudeConfig>,
) -> LoginOptions {
    let config = config.unwrap_or_default();
    LoginOptions {
        no_browser,
        org_uuid: org_uuid.or(config.org_uuid),
        login_hint: email.or(config.login_hint),
        login_method: if sso {
            Some("sso".to_owned())
        } else {
            config.login_method
        },
    }
}

fn login(args: &[String]) -> i32 {
    let LoginArgs {
        no_browser,
        list,
        provider,
        claude,
        key,
        refresh,
        on,
        relay,
        org_uuid,
        email,
        sso,
    } = match parse_login_args(args) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    if let Some(host) = on.as_deref().filter(|host| *host != "local") {
        let word = provider
            .as_deref()
            .map(|id| if claude { crate::claude::CLAUDE_ID } else { id });
        let alone = !(list || relay || key.is_some() || refresh.is_some());
        return crate::relay::login_on(host, word, alone, no_browser);
    }
    if relay {
        crate::relay::enter();
    }
    if list {
        return print_list();
    }
    let Some(provider) = provider else {
        return usage();
    };
    if (org_uuid.is_some() || email.is_some() || sso) && !claude {
        eprintln!("error: --org-uuid, --email and --sso are only for the claude provider");
        return usage();
    }
    let kind = match lookup_kind(&provider, claude) {
        Ok(Some(kind)) => kind,
        Ok(None) if registry::PROFILE_ONLY_IDS.contains(&provider.as_str()) => {
            eprintln!(
                "error: {provider} logs in with OAuth and needs a profile. Write one at {} (see docs/examples/oauth-profile.json).",
                registry::profile_path(&provider).display()
            );
            return 2;
        }
        Ok(None) if yi_types::config::is_provider_id(&provider) => {
            eprintln!(
                "note: {provider} has no built-in login, so what you paste is stored as its API key (Ctrl-C to cancel)."
            );
            registry::Kind::ApiKey
        }
        Ok(None) => {
            eprintln!("error: {}.", yi_types::config::not_a_provider_id(&provider));
            return 2;
        }
        Err(broken) => {
            eprintln!("error: {broken}");
            return 2;
        }
    };
    let proxy = match env_proxy() {
        Ok(proxy) => proxy,
        Err(error) => {
            eprintln!("error: {error}");
            return 2;
        }
    };
    if refresh.is_some() && (list || no_browser || key.is_some()) {
        eprintln!("error: --refresh cannot be combined with --list, --no-browser or --key");
        return 2;
    }
    if key.is_some() && !matches!(kind, registry::Kind::ApiKey) {
        eprintln!("error: --key is only for pasted API keys (openai, openrouter, google)");
        return 2;
    }
    if let Some(lifetime) = refresh {
        return refresh_only(kind, lifetime, proxy.as_ref());
    }
    let config = if claude {
        match claude_config(std::env::var_os("HOME")) {
            Ok(config) => config,
            Err(error) => {
                eprintln!("error: {error}");
                return 2;
            }
        }
    } else {
        None
    };
    let options = login_options(no_browser, org_uuid, email, sso, config);
    let result = match kind {
        registry::Kind::Cursor => crate::cursor::login_ureq(no_browser, proxy.as_ref()),
        registry::Kind::OauthCode(spec) => {
            if registry::profile_path(&provider).exists() {
                eprintln!(
                    "warning: {provider} logs in with a profile you supplied ({}). Yi ships no client id or wire identity: whatever that file carries is sent as-is, and a provider's terms may forbid it. API keys remain the supported path.",
                    registry::profile_path(&provider).display()
                );
            }
            if provider == crate::antigravity::ID {
                crate::antigravity::login(&spec, no_browser, proxy.as_ref())
            } else {
                flow::login_oauth(&spec, &options, proxy.as_ref())
            }
        }
        registry::Kind::ApiKey => {
            let pasted = if let Some(key) = key {
                key
            } else {
                eprint!("API key for {provider}: ");
                let mut key = String::new();
                if std::io::stdin().read_line(&mut key).is_err() {
                    eprintln!("error: failed to read key");
                    return 2;
                }
                key
            };
            flow::login_api_key(pasted)
        }
    };
    match result.and_then(|credential| flow::save(&provider, &credential)) {
        Ok(()) => {
            println!("logged in as {provider}");
            0
        }
        Err(error) => {
            eprintln!("error: {error}");
            1
        }
    }
}

fn logout(args: &[String]) -> i32 {
    if args.is_empty() {
        // The token directory, not the profile registry: a provider whose profile was
        // deleted still has its token removed.
        let mut failed = false;
        for id in Store::user().list() {
            if let Err(error) = flow::logout(&id) {
                eprintln!("error: {error}");
                failed = true;
            }
        }
        return i32::from(failed);
    }
    if args.len() != 1 {
        return usage();
    }
    let id = match args[0].as_str() {
        crate::claude::CLAUDE_ID => crate::claude::ANTHROPIC_ID,
        other => other,
    };
    match flow::logout(id) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("error: {error}");
            1
        }
    }
}

pub fn run(verb: &str, args: &[String]) -> i32 {
    match verb {
        "login" => login(args),
        "logout" => logout(args),
        _ => usage(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claude_url(options: &LoginOptions) -> Result<String, Box<dyn std::error::Error>> {
        let registry::Kind::OauthCode(spec) = crate::claude::profile() else {
            return Err("claude is not an OAuth profile".into());
        };
        let registry::Login::Paste(login) = &spec.login else {
            return Err("claude is not a paste login".into());
        };
        let pkce = crate::pkce::generate_anthropic()?;
        Ok(flow::authorize_url(
            &spec,
            &login.authorize,
            &login.redirect_uri,
            &pkce,
            options,
        ))
    }

    #[test]
    fn flags_reach_the_authorize_url_in_claude_code_order() -> Result<(), Box<dyn std::error::Error>>
    {
        let args: Vec<String> = [
            "claude",
            "--org-uuid",
            "org-1",
            "--email",
            "user@example.com",
            "--sso",
        ]
        .map(str::to_owned)
        .to_vec();
        let Ok(parsed) = parse_login_args(&args) else {
            return Err("claude flags did not parse".into());
        };
        let options = login_options(true, parsed.org_uuid, parsed.email, parsed.sso, None);
        let url = claude_url(&options)?;
        assert!(
            url.contains("&orgUUID=org-1&login_hint=user%40example.com&login_method=sso"),
            "{url}"
        );
        Ok(())
    }

    #[test]
    fn config_fills_what_the_flags_leave_out_and_a_flag_wins()
    -> Result<(), Box<dyn std::error::Error>> {
        let config = yi_types::config::ClaudeConfig {
            org_uuid: Some("org-2".to_owned()),
            login_hint: Some("cfg@example.com".to_owned()),
            login_method: Some("sso".to_owned()),
        };
        let options = login_options(true, Some("org-1".to_owned()), None, false, Some(config));
        let url = claude_url(&options)?;
        assert!(
            url.contains("&orgUUID=org-1&login_hint=cfg%40example.com&login_method=sso"),
            "{url}"
        );
        Ok(())
    }

    #[test]
    fn no_flags_and_no_config_send_no_optional_parameters() -> Result<(), Box<dyn std::error::Error>>
    {
        let url = claude_url(&login_options(true, None, None, false, None))?;
        assert!(
            !url.contains("orgUUID=")
                && !url.contains("login_hint=")
                && !url.contains("login_method="),
            "{url}"
        );
        Ok(())
    }

    #[test]
    fn a_malformed_or_unreadable_config_is_an_error() -> Result<(), Box<dyn std::error::Error>> {
        let home = std::env::temp_dir().join(format!("yi-claude-config-{}", std::process::id()));
        std::fs::create_dir_all(home.join(".yi"))?;
        std::fs::write(home.join(".yi").join("config.json"), "{\"claude\": ")?;
        let malformed = claude_config(Some(home.clone().into_os_string()));
        std::fs::remove_file(home.join(".yi").join("config.json"))?;
        std::fs::create_dir(home.join(".yi").join("config.json"))?;
        let unreadable = claude_config(Some(home.clone().into_os_string()));
        std::fs::remove_dir_all(&home)?;
        assert!(malformed.is_err(), "{malformed:?}");
        assert!(unreadable.is_err(), "{unreadable:?}");
        Ok(())
    }
}
