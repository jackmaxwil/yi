use std::io::Read;

use serde_json::{Value, json};

use crate::Result;
use crate::loopback;
use crate::pkce;
use crate::registry::{Login, OauthCode, PasteLogin};
use crate::store::{self, Credential, Kind, Store};
use crate::url::{base64url_decode, https_or_local, urlencode};

#[derive(Default)]
pub struct LoginOptions {
    pub no_browser: bool,
    pub org_uuid: Option<String>,
    pub login_hint: Option<String>,
    pub login_method: Option<String>,
}
pub(crate) fn http_agent(proxy: Option<&ureq::Proxy>) -> ureq::Agent {
    http_builder(proxy).build()
}

pub(crate) fn http_builder(proxy: Option<&ureq::Proxy>) -> ureq::AgentBuilder {
    agent_builder(proxy, Some(yi_types::USER_AGENT))
}

fn agent_builder(proxy: Option<&ureq::Proxy>, user_agent: Option<&str>) -> ureq::AgentBuilder {
    let mut builder = crate::tls::agent()
        .try_proxy_from_env(false)
        .timeout_connect(std::time::Duration::from_secs(10))
        .timeout_read(std::time::Duration::from_secs(30));
    match user_agent {
        Some(user_agent) => builder = builder.user_agent(user_agent),
        None => builder = builder.without_default_headers(),
    }
    if let Some(proxy) = proxy {
        builder = builder.proxy(proxy.clone());
    }
    builder
}

pub fn codex_user_agent(originator: &str) -> String {
    let info = os_info::get();
    let program = std::env::var("TERM_PROGRAM").unwrap_or_default();
    let version = std::env::var("TERM_PROGRAM_VERSION").unwrap_or_default();
    let terminal = if !program.is_empty() {
        if version.is_empty() {
            program
        } else {
            format!("{program}/{version}")
        }
    } else {
        std::env::var("TERM").unwrap_or_else(|_| "unknown".to_owned())
    };
    format!(
        "{originator}/{} ({} {}; {}) {terminal}",
        yi_types::CODEX_CLIENT_VERSION,
        info.os_type(),
        info.version(),
        info.architecture().unwrap_or("unknown")
    )
}
pub fn codex_client_user_agent(originator: &str) -> String {
    format!(
        "{} ({originator}; {})",
        codex_user_agent(originator),
        yi_types::CODEX_CLIENT_VERSION
    )
}

pub(crate) fn seconds(body: &Value, key: &str) -> Option<std::time::Duration> {
    body.get(key)
        .and_then(Value::as_f64)
        .and_then(|seconds| std::time::Duration::try_from_secs_f64(seconds).ok())
}

pub(crate) fn parse_tokens(body: &Value) -> Result<Credential> {
    let access = body
        .get("access_token")
        .or_else(|| body.get("key"))
        .and_then(Value::as_str)
        .ok_or("token response has no access_token")?
        .to_owned();
    let expires = seconds(body, "expires_in").and_then(|life| store::now().checked_add(life));
    Ok(Credential {
        kind: Kind::Oauth,
        access,
        refresh: body
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::to_owned),
        expires,
        account: body
            .pointer("/account/uuid")
            .or_else(|| body.pointer("/account/email_address"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        org: body
            .pointer("/organization/uuid")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| id_token_account(body)),
        project: None,
        extra: Default::default(),
    })
}

/// ChatGPT's token response carries no `/organization/uuid`; the account id is the
/// id_token JWT's `https://api.openai.com/auth` claim, the only place it appears.
fn id_token_account(body: &Value) -> Option<String> {
    chatgpt_account(body.get("id_token").and_then(Value::as_str)?)
}

pub fn chatgpt_account(token: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let claims: Value = serde_json::from_slice(&base64url_decode(payload)?).ok()?;
    claims
        .get("https://api.openai.com/auth")?
        .get("chatgpt_account_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn post_token(
    spec: &OauthCode,
    proxy: Option<&ureq::Proxy>,
    fields: &[(&str, &str)],
    refresh: bool,
) -> Result<Credential> {
    https_or_local(&spec.token)?;
    let codex = spec.id == crate::registry::CODEX_ID;
    let anthropic = spec.id == crate::claude::ANTHROPIC_ID;
    let agent = if codex || anthropic {
        agent_builder(proxy, None).build()
    } else {
        http_agent(proxy)
    };
    let mut request = agent.post(&spec.token);
    if refresh {
        for (name, value) in &spec.refresh_headers {
            request = request.set(name, value);
        }
    }
    let body = if spec.json_token || (codex && refresh) {
        let mut sorted = fields.to_vec();
        if codex {
            sorted.sort_by_key(|(key, _)| *key);
        }
        let mut map = serde_json::Map::new();
        for (key, value) in sorted {
            map.insert(key.to_owned(), json!(value));
        }
        request = request.set("content-type", "application/json");
        Value::Object(map).to_string()
    } else if codex {
        let mut encoded = String::new();
        for (index, (key, value)) in fields.iter().enumerate() {
            if index > 0 {
                encoded.push('&');
            }
            encoded.push_str(&urlencode(key));
            encoded.push('=');
            encoded.push_str(&urlencode(value));
        }
        request = request.set("content-type", "application/x-www-form-urlencoded");
        encoded
    } else {
        return finish_token_response(request.send_form(fields), &spec.token);
    };
    if codex {
        let rest = spec
            .token
            .split_once("://")
            .map_or(spec.token.as_str(), |(_, rest)| rest);
        let host = rest.split('/').next().unwrap_or(rest);
        if refresh {
            request = request
                .set("originator", yi_types::CODEX_ORIGINATOR)
                .set("user-agent", &codex_user_agent(yi_types::CODEX_ORIGINATOR));
        }
        request = request
            .set("accept", "*/*")
            .set("accept-encoding", "gzip")
            .set("host", host)
            .set("content-length", &body.len().to_string());
    }
    if anthropic {
        request = request
            .set("user-agent", "axios/1.15.2")
            .set("accept", "application/json, text/plain, */*")
            .set("accept-encoding", "gzip");
    }
    finish_token_response(request.send_bytes(body.as_bytes()), &spec.token)
}

fn finish_token_response(
    response: std::result::Result<ureq::Response, ureq::Error>,
    token_url: &str,
) -> Result<Credential> {
    let body = match response {
        Ok(ok) => read_body(ok)?,
        Err(ureq::Error::Status(code, resp)) => {
            let body = match read_body(resp) {
                Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                Err(error) => format!("<{error}>"),
            };
            return Err(
                format!("token request failed: {token_url}: status code {code}: {body}").into(),
            );
        }
        Err(error) => return Err(format!("token request failed: {error}").into()),
    };
    parse_tokens(
        &serde_json::from_slice(&body).map_err(|error| format!("token response: {error}"))?,
    )
}

const TOKEN_BODY_LIMIT: usize = 10 * 1_024 * 1_024;

fn read_body(response: ureq::Response) -> Result<Vec<u8>> {
    let encoding = response
        .header("content-encoding")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let mut raw = Vec::new();
    response
        .into_reader()
        .take((TOKEN_BODY_LIMIT.saturating_add(1)) as u64)
        .read_to_end(&mut raw)
        .map_err(|error| format!("token response: {error}"))?;
    if raw.len() > TOKEN_BODY_LIMIT {
        return Err(format!("token response is larger than {TOKEN_BODY_LIMIT} bytes").into());
    }
    match encoding.as_str() {
        "" | "identity" => Ok(raw),
        "gzip" | "x-gzip" => yi_compress::gunzip(&raw, TOKEN_BODY_LIMIT)
            .map_err(|error| format!("token response {error}").into()),
        other => Err(format!("token response uses unsupported content-encoding {other}").into()),
    }
}

pub fn desktop_opener() -> &'static str {
    if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    }
}

pub fn open_url(url: &str, no_browser: bool) {
    if crate::relay::active() {
        crate::relay::send(crate::relay::OPEN, url);
        return;
    }
    if no_browser {
        println!("Open this URL to authorize: {url}");
        return;
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "launching the user's browser for the interactive login is this fn's job"
    )]
    if std::process::Command::new(desktop_opener())
        .arg(url)
        .spawn()
        .is_err()
    {
        println!("Open this URL to authorize: {url}");
    }
}

pub fn login_oauth(
    spec: &OauthCode,
    options: &LoginOptions,
    proxy: Option<&ureq::Proxy>,
) -> Result<Credential> {
    let login = match &spec.login {
        Login::Code(login) => login,
        Login::Paste(login) => {
            return login_paste(
                spec,
                login,
                options,
                proxy,
                &mut std::io::BufReader::new(std::io::stdin()),
            );
        }
        Login::Device {
            device_authorization,
        } => {
            return crate::device::login(
                spec,
                device_authorization,
                options.no_browser,
                proxy,
                std::thread::sleep,
            );
        }
    };
    let (listener, redirect) = if crate::relay::active() {
        (None, crate::relay::redirect(login)?)
    } else {
        let listener = loopback::bind(login.callback_port, login.port_fallback)?;
        let redirect =
            loopback::redirect_uri(&listener, &login.redirect_host, &login.callback_path)?;
        (Some(listener), redirect)
    };
    let pkce = pkce::pkce_for(spec)?;
    let mut auth_url = authorize_url(spec, &login.authorize, &redirect, &pkce, options);
    for (key, value) in &login.extra_authorize {
        auth_url.push_str(&format!("&{key}={}", urlencode(value)));
    }
    open_url(&auth_url, options.no_browser);
    let callback = match &listener {
        Some(listener) => loopback::wait_for_callback(listener, &login.callback_path)?,
        None => crate::relay::read_callback(&mut std::io::stdin().lock(), &login.callback_path)?,
    };
    if callback.state != pkce.state {
        return Err("state mismatch in OAuth callback (possible CSRF); aborting".into());
    }
    exchange_code(
        spec,
        proxy,
        &callback.code,
        &callback.state,
        &redirect,
        &pkce,
    )
}

pub fn authorize_url(
    spec: &OauthCode,
    authorize: &str,
    redirect: &str,
    pkce: &pkce::Pkce,
    options: &LoginOptions,
) -> String {
    let mut url = format!(
        "{authorize}?code=true&client_id={}&response_type=code&redirect_uri={}&scope={}&code_challenge={}&code_challenge_method=S256&state={}",
        search_encode(&spec.client_id),
        search_encode(redirect),
        search_encode(&spec.scopes),
        search_encode(&pkce.challenge),
        search_encode(&pkce.state),
    );
    for (key, value) in [
        ("orgUUID", options.org_uuid.as_deref()),
        ("login_hint", options.login_hint.as_deref()),
        ("login_method", options.login_method.as_deref()),
    ] {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            url.push('&');
            url.push_str(key);
            url.push('=');
            url.push_str(&search_encode(value));
        }
    }
    url
}

fn search_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                out.push(byte as char);
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// Anthropic's code page shows `code#state`; a bare code or numeric login code is refused before the exchange.
pub fn parse_pasted_code(pasted: &str) -> Result<(String, String)> {
    const LOCAL_ADDRESS: &str = "That address only works in a browser on this machine. Open the sign-in address shown above instead, and paste the code its last page shows.";
    const WEB_ADDRESS: &str = "That's a web address, not the code. If it's a sign-in link, open it in your browser. If the last page shows a code, paste it here.";
    const VERIFICATION_CODE: &str = "That looks like a verification code. Enter it in your browser, on the page that asks for it. If a page then shows a longer code, paste it here.";
    const INCOMPLETE: &str =
        "That doesn't look like the full code. Copy all of it, including the # in the middle.";
    let lower = pasted.to_ascii_lowercase();
    let after_scheme = lower
        .strip_prefix("http://")
        .or_else(|| lower.strip_prefix("https://"));
    if let Some(rest) = after_scheme
        && ["localhost", "127.0.0.1", "[::1]"].iter().any(|host| {
            rest.strip_prefix(host)
                .is_some_and(|tail| tail.starts_with(':') || tail.starts_with('/'))
        })
    {
        return Err(LOCAL_ADDRESS.into());
    }
    if lower.contains("http://") || lower.contains("https://") || lower.contains("/magic-link#") {
        return Err(WEB_ADDRESS.into());
    }
    let compact: String = pasted
        .chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '-')
        .collect();
    if (4..=10).contains(&compact.len()) && compact.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(VERIFICATION_CODE.into());
    }
    let Some((code, state)) = pasted.split_once('#') else {
        return Err(INCOMPLETE.into());
    };
    if code.is_empty() || state.is_empty() {
        return Err(INCOMPLETE.into());
    }
    Ok((code.to_owned(), state.to_owned()))
}

fn exchange_code(
    spec: &OauthCode,
    proxy: Option<&ureq::Proxy>,
    code: &str,
    state: &str,
    redirect: &str,
    pkce: &pkce::Pkce,
) -> Result<Credential> {
    let codex = spec.id == crate::registry::CODEX_ID;
    let mut fields = if codex {
        vec![
            ("grant_type", "authorization_code"),
            ("client_id", spec.client_id.as_str()),
            ("code", code),
            ("redirect_uri", redirect),
            ("code_verifier", pkce.verifier.as_str()),
        ]
    } else if spec.id == crate::claude::ANTHROPIC_ID {
        vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect),
            ("client_id", spec.client_id.as_str()),
            ("code_verifier", pkce.verifier.as_str()),
            ("state", state),
        ]
    } else {
        vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("state", state),
            ("redirect_uri", redirect),
            ("client_id", spec.client_id.as_str()),
            ("code_verifier", pkce.verifier.as_str()),
        ]
    };
    if !codex && let Some(secret) = spec.client_secret.as_deref() {
        fields.push(("client_secret", secret));
    }
    post_token(spec, proxy, &fields, false)
}

/// The provider's own page shows the code; the user pastes `code#state` back here.
pub fn login_paste(
    spec: &OauthCode,
    login: &PasteLogin,
    options: &LoginOptions,
    proxy: Option<&ureq::Proxy>,
    input: &mut impl std::io::BufRead,
) -> Result<Credential> {
    let pkce = pkce::pkce_for(spec)?;
    login_paste_with_pkce(spec, login, options, proxy, input, &pkce)
}

pub fn login_paste_with_pkce(
    spec: &OauthCode,
    login: &PasteLogin,
    options: &LoginOptions,
    proxy: Option<&ureq::Proxy>,
    input: &mut impl std::io::BufRead,
    pkce: &pkce::Pkce,
) -> Result<Credential> {
    let auth_url = authorize_url(spec, &login.authorize, &login.redirect_uri, pkce, options);
    open_url(&auth_url, options.no_browser);
    let mut line = String::new();
    loop {
        eprint!("Paste code here if prompted > ");
        line.clear();
        if input
            .read_line(&mut line)
            .map_err(|error| format!("failed to read the pasted code: {error}"))?
            == 0
        {
            return Err("no code pasted".into());
        }
        let pasted = line.trim();
        if pasted.is_empty() {
            continue;
        }
        match parse_pasted_code(pasted) {
            Ok((code, _pasted_state)) => {
                return exchange_code(spec, proxy, &code, &pkce.state, &login.redirect_uri, pkce);
            }
            Err(error) => eprintln!("{error}"),
        }
    }
}

pub fn login_api_key(key: String) -> Result<Credential> {
    let key = key.trim().to_owned();
    if key.is_empty() {
        return Err("empty API key".into());
    }
    Ok(Credential {
        kind: Kind::Key,
        access: key,
        refresh: None,
        expires: None,
        account: None,
        org: None,
        project: None,
        extra: Default::default(),
    })
}

pub fn refresh(
    spec: &OauthCode,
    stored: &Credential,
    proxy: Option<&ureq::Proxy>,
) -> Result<Credential> {
    let refresh_token = stored
        .refresh
        .as_deref()
        .ok_or_else(|| format!("token expired; run: yi login {}", spec.id))?;
    let refresh_scopes =
        (spec.id == crate::claude::ANTHROPIC_ID).then(crate::claude::refresh_scopes);
    let mut fields = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", spec.client_id.as_str()),
    ];
    if let Some(scopes) = refresh_scopes.as_deref() {
        fields.push(("scope", scopes));
    }
    if spec.id == crate::registry::CODEX_ID {
        fields.push(("refresh_reason", "proactive_expiry"));
    }
    if let Some(secret) = spec.client_secret.as_deref() {
        fields.push(("client_secret", secret));
    }
    let mut next = post_token(spec, proxy, &fields, true)?;
    if next.refresh.is_none() {
        next.refresh = stored.refresh.clone();
    }
    next.account = next.account.or_else(|| stored.account.clone());
    next.org = next.org.or_else(|| stored.org.clone());
    next.project = next.project.or_else(|| stored.project.clone());
    next.extra = stored.extra.clone();
    Ok(next)
}

pub fn live_oauth(
    spec: &OauthCode,
    store: &Store,
    proxy: Option<&ureq::Proxy>,
) -> Result<Credential> {
    live_oauth_for(spec, store, std::time::Duration::ZERO, proxy)
}

pub fn live_oauth_for(
    spec: &OauthCode,
    store: &Store,
    lifetime: std::time::Duration,
    proxy: Option<&ureq::Proxy>,
) -> Result<Credential> {
    let current = store
        .load(&spec.id)
        .ok_or_else(|| format!("no stored tokens; run: yi login {}", spec.id))?;
    let current = refresh_locked_for(store, &spec.id, current, lifetime, |current| {
        refresh(spec, current, proxy)
    })?;
    if Store::valid_for(&current, lifetime) {
        Ok(current)
    } else {
        let left = current
            .expires
            .and_then(|at| at.duration_since(store::now()).ok());
        Err(format!(
            "{} access token does not live {} s ({} s left)",
            spec.id,
            lifetime.as_secs(),
            left.map_or(0, |left| left.as_secs())
        )
        .into())
    }
}

pub fn refresh_locked(
    store: &Store,
    provider: &str,
    current: Credential,
    refresh: impl FnOnce(&Credential) -> Result<Credential>,
) -> Result<Credential> {
    refresh_locked_for(store, provider, current, std::time::Duration::ZERO, refresh)
}

fn refresh_locked_for(
    store: &Store,
    provider: &str,
    current: Credential,
    lifetime: std::time::Duration,
    refresh: impl FnOnce(&Credential) -> Result<Credential>,
) -> Result<Credential> {
    if Store::valid_for(&current, lifetime) {
        return Ok(current);
    }
    store.with_refresh_lock(provider, || {
        let current = store.load(provider).unwrap_or(current.clone());
        if Store::valid_for(&current, lifetime) {
            return Ok(current);
        }
        let refreshed = refresh(&current)?;
        store.save(provider, &refreshed)?;
        Ok(refreshed)
    })
}

pub fn save(provider: &str, credential: &Credential) -> Result<()> {
    Store::user().save(provider, credential)
}

pub fn logout(provider: &str) -> Result<()> {
    Store::user().delete(provider)
}
