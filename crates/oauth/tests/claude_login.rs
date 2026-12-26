//! The Claude subscription login: a pasted `code#state` exchanged as a JSON token body,
//! the built-in profile a file at the same id replaces, and every observable wire detail
//! pinned to the Claude Code 2.1.336 fixture.

use serde_json::Value;
use yi_oauth::cli;
use yi_oauth::flow::{self, LoginOptions};
use yi_oauth::pkce;
use yi_oauth::registry::{self, Kind, Login};
use yi_oauth::store::{self, Credential};

mod common;
use common::{Res, Seen, claude_fixture, json_body};

fn local_spec(port: u16) -> Res<registry::OauthCode> {
    let Kind::OauthCode(mut spec) = yi_oauth::claude::profile() else {
        return Err("claude profile is not an oauth-code profile".into());
    };
    spec.token = format!("http://127.0.0.1:{port}/v1/oauth/token");
    Ok(*spec)
}

fn fixed_pkce() -> pkce::Pkce {
    pkce::Pkce {
        verifier: "v".repeat(43),
        challenge: "challenge".to_owned(),
        state: "our-state".to_owned(),
    }
}

fn no_browser() -> LoginOptions {
    LoginOptions {
        no_browser: true,
        ..Default::default()
    }
}

fn paste_with_pkce(
    spec: &registry::OauthCode,
    input: &str,
    pkce_value: &pkce::Pkce,
) -> yi_oauth::Result<Credential> {
    let Login::Paste(login) = &spec.login else {
        return Err("not a paste login".into());
    };
    flow::login_paste_with_pkce(
        spec,
        login,
        &no_browser(),
        None,
        &mut std::io::Cursor::new(input.to_owned()),
        pkce_value,
    )
}

fn text<'a>(fixture: &'a Value, pointer: &str) -> Res<&'a str> {
    fixture
        .pointer(pointer)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("fixture pointer {pointer} is not a string").into())
}

fn order(fixture: &Value, key: &str) -> Res<Vec<String>> {
    fixture["flow"][key]
        .as_array()
        .ok_or_else(|| format!("fixture flow.{key} array"))?
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("fixture flow.{key} entry").into())
        })
        .collect()
}

struct RequestParts<'a> {
    request_line: &'a str,
    headers: Vec<(&'a str, &'a str)>,
    body: String,
}

fn request_parts(raw: &str) -> Res<RequestParts<'_>> {
    let (head, body) = if let Some((head, body)) = raw.split_once("\r\n\r\n") {
        (head, body.to_owned())
    } else if let Some((head, rest)) = raw.split_once("\r\n{") {
        (head, format!("{{{rest}"))
    } else {
        return Err("request head/body split".into());
    };
    let mut lines = head.split("\r\n");
    let request_line = lines.next().ok_or("empty request")?;
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim(), value.trim()))
        .collect();
    Ok(RequestParts {
        request_line,
        headers,
        body,
    })
}

fn ordered_json(order: &[String], values: &[(&str, &str)]) -> Res<String> {
    let mut out = String::from("{");
    for (index, key) in order.iter().enumerate() {
        let value = values
            .iter()
            .find(|(name, _)| name == key)
            .ok_or_else(|| format!("no value for field {key}"))?
            .1;
        if index > 0 {
            out.push(',');
        }
        out.push_str(&serde_json::to_string(key)?);
        out.push(':');
        out.push_str(&serde_json::to_string(value)?);
    }
    out.push('}');
    Ok(out)
}

fn assert_anthropic_headers(raw: &str, fixture: &Value) -> Res {
    let RequestParts { headers, .. } = request_parts(raw)?;
    let fixture_headers = fixture
        .pointer("/flow/token_headers")
        .and_then(Value::as_array)
        .ok_or("fixture flow.token_headers")?;
    let waiver = text(fixture, "/deliberate/accept_encoding_waiver")?;
    let mut expected: Vec<(String, String)> = Vec::new();
    for pair in fixture_headers {
        let name = pair
            .get(0)
            .and_then(Value::as_str)
            .ok_or("fixture header name")?
            .to_ascii_lowercase();
        let value = pair
            .get(1)
            .and_then(Value::as_str)
            .ok_or("fixture header value")?;
        let value = if name == "accept-encoding" {
            waiver
        } else {
            value
        };
        expected.push((name, value.to_owned()));
    }
    let explicit: Vec<(String, String)> = headers
        .iter()
        .filter(|(name, _)| {
            !name.eq_ignore_ascii_case("host") && !name.eq_ignore_ascii_case("content-length")
        })
        .map(|(name, value)| (name.to_ascii_lowercase(), (*value).to_owned()))
        .collect();
    assert_eq!(explicit, expected);
    let encoding = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("accept-encoding"))
        .map(|(_, value)| *value)
        .ok_or("no accept-encoding header")?;
    assert!(
        !encoding.contains("br") && !encoding.contains("deflate"),
        "accept-encoding must stay the gzip-only waiver, got {encoding}"
    );
    Ok(())
}

fn count(seen: &Seen) -> Res<usize> {
    Ok(seen.lock().map_err(|_| "poisoned")?.len())
}

fn first_request(seen: &Seen) -> Res<String> {
    seen.lock()
        .map_err(|_| "poisoned")?
        .first()
        .cloned()
        .ok_or_else(|| "no request sent".into())
}
fn assert_success_fields(credential: &Credential, fixture: &serde_json::Value) -> Res {
    assert_eq!(
        credential.access,
        text(fixture, "/responses/success/access_token")?
    );
    assert_eq!(
        credential.refresh.as_deref(),
        Some(text(fixture, "/responses/success/refresh_token")?)
    );
    assert_eq!(
        credential.account.as_deref(),
        Some(text(fixture, "/responses/success/account/uuid")?)
    );
    assert_eq!(
        credential.org.as_deref(),
        Some(text(fixture, "/responses/success/organization/uuid")?)
    );
    assert_eq!(credential.kind, store::Kind::Oauth);
    Ok(())
}

#[test]
fn exchange_matches_fixture_body_and_response_fields() -> Res {
    let fixture = claude_fixture()?;
    let pkce_value = fixed_pkce();
    let (port, seen) = common::serve(vec![(200, fixture["responses"]["success"].clone())])?;
    let spec = local_spec(port)?;
    let credential = paste_with_pkce(&spec, "the-code#foreign-state\n", &pkce_value)?;

    assert_success_fields(&credential, &fixture)?;
    let expires = credential.expires.ok_or("credential has no expiry")?;
    let left = expires
        .duration_since(store::now())
        .map_err(|_| "expiry is in the past")?;
    let expires_in = fixture["responses"]["success"]["expires_in"]
        .as_u64()
        .ok_or("fixture expires_in")?;
    assert!(
        left.as_secs() <= expires_in && left.as_secs() > expires_in - 120,
        "{left:?}"
    );

    assert_eq!(count(&seen)?, 1);
    let raw = first_request(&seen)?;
    let RequestParts {
        request_line, body, ..
    } = request_parts(&raw)?;
    assert_eq!(request_line, "POST /v1/oauth/token HTTP/1.1");
    let expected = ordered_json(
        &order(&fixture, "exchange_body_order")?,
        &[
            ("grant_type", "authorization_code"),
            ("code", "the-code"),
            ("redirect_uri", text(&fixture, "/flow/redirect_uri")?),
            ("client_id", text(&fixture, "/flow/client_id")?),
            ("code_verifier", &pkce_value.verifier),
            ("state", &pkce_value.state),
        ],
    )?;
    assert_eq!(body, expected);
    Ok(())
}

#[test]
fn exchange_request_head_matches_fixture_headers_and_order() -> Res {
    let fixture = claude_fixture()?;
    let pkce_value = fixed_pkce();
    let (port, seen) = common::serve(vec![(200, fixture["responses"]["success"].clone())])?;
    let spec = local_spec(port)?;
    paste_with_pkce(&spec, "the-code#state\n", &pkce_value)?;

    let raw = first_request(&seen)?;
    assert_anthropic_headers(&raw, &fixture)?;
    let RequestParts { headers, .. } = request_parts(&raw)?;
    let header = |name: &str| -> Res<&str> {
        headers
            .iter()
            .find(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
            .map(|(_, value)| *value)
            .ok_or_else(|| format!("missing header {name}").into())
    };
    assert_eq!(header("user-agent")?, "axios/1.15.2");
    assert_eq!(header("accept")?, "application/json, text/plain, */*");
    assert_eq!(header("content-type")?, "application/json");
    assert_eq!(
        header("accept-encoding")?,
        text(&fixture, "/deliberate/accept_encoding_waiver")?
    );
    Ok(())
}

#[test]
fn exchange_reports_the_fixture_error_status_and_description() -> Res {
    let fixture = claude_fixture()?;
    let status = fixture["responses"]["error"]["status"]
        .as_u64()
        .and_then(|value| u16::try_from(value).ok())
        .ok_or("fixture error status")?;
    let (port, _) = common::serve(vec![(
        status,
        fixture["responses"]["error"]["body"].clone(),
    )])?;
    let spec = local_spec(port)?;
    let error = paste_with_pkce(&spec, "the-code#state\n", &fixed_pkce())
        .err()
        .ok_or("a 400 token response must fail")?;
    let message = error.to_string();
    assert!(message.contains("status code 400"), "{message}");
    assert!(message.contains("Invalid 'code' in request."), "{message}");
    Ok(())
}

#[test]
fn refresh_matches_fixture_body_headers_and_response() -> Res {
    let fixture = claude_fixture()?;
    let (port, seen) = common::serve(vec![(200, fixture["responses"]["success"].clone())])?;
    let spec = local_spec(port)?;
    let stored = Credential {
        kind: store::Kind::Oauth,
        access: "old-access".to_owned(),
        refresh: Some(text(&fixture, "/responses/success/refresh_token")?.to_owned()),
        expires: None,
        account: Some("acct-1".to_owned()),
        org: Some("org-1".to_owned()),
        project: None,
        extra: Default::default(),
    };
    let credential = flow::refresh(&spec, &stored, None)?;

    assert_success_fields(&credential, &fixture)?;

    let raw = first_request(&seen)?;
    assert_anthropic_headers(&raw, &fixture)?;
    let RequestParts { body, .. } = request_parts(&raw)?;
    let expected = ordered_json(
        &order(&fixture, "refresh_body_order")?,
        &[
            ("grant_type", "refresh_token"),
            (
                "refresh_token",
                text(&fixture, "/responses/success/refresh_token")?,
            ),
            ("client_id", text(&fixture, "/flow/client_id")?),
            ("scope", text(&fixture, "/flow/refresh_scopes")?),
        ],
    )?;
    assert_eq!(body, expected);
    let sent = json_body(&raw)?;
    assert_eq!(sent["scope"], text(&fixture, "/flow/refresh_scopes")?);
    Ok(())
}

#[test]
fn parse_pasted_code_refuses_every_fixture_branch_with_exact_string() -> Res {
    let fixture = claude_fixture()?;
    let refusal = |key: &str| -> Res<&str> { text(&fixture, &format!("/prompts/refusals/{key}")) };
    let cases = [
        ("local_address", "http://localhost:54545/callback"),
        ("local_address", "http://127.0.0.1:8080/callback"),
        ("web_address", text(&fixture, "/flow/redirect_uri")?),
        (
            "web_address",
            "https://claude.ai/oauth/authorize#/magic-link#abc",
        ),
        ("verification_code", "336939"),
        ("verification_code", "336-939"),
        ("incomplete", "the-code"),
        ("incomplete", "the-code#"),
        ("incomplete", "#state"),
    ];
    for (key, input) in cases {
        let error = flow::parse_pasted_code(input)
            .err()
            .ok_or_else(|| format!("{input} must be refused"))?;
        assert_eq!(error.to_string(), refusal(key)?, "input: {input}");
    }
    Ok(())
}

#[test]
fn parse_pasted_code_accepts_code_hash_state() -> Res {
    let (code, state) = flow::parse_pasted_code("the-code#state")?;
    assert_eq!(code, "the-code");
    assert_eq!(state, "state");
    Ok(())
}

#[test]
fn paste_loop_reprompts_on_invalid_lines_then_exchanges_generated_state() -> Res {
    let fixture = claude_fixture()?;
    let pkce_value = fixed_pkce();
    let (port, seen) = common::serve(vec![(200, fixture["responses"]["success"].clone())])?;
    let spec = local_spec(port)?;
    let input = concat!(
        "336939\n",
        "\n",
        "https://platform.claude.com/oauth/code/callback\n",
        "the-code\n",
        "the-code#someone-elses-state\n"
    );
    paste_with_pkce(&spec, input, &pkce_value)?;

    assert_eq!(count(&seen)?, 1);
    let raw = first_request(&seen)?;
    let sent = json_body(&raw)?;
    assert_eq!(sent["code"], "the-code");
    assert_eq!(sent["state"], pkce_value.state);
    assert_ne!(sent["state"], "someone-elses-state");
    assert_eq!(sent["code_verifier"], pkce_value.verifier);
    Ok(())
}

#[test]
fn paste_loop_returns_no_code_pasted_at_eof_with_no_request() -> Res {
    let fixture = claude_fixture()?;
    let (port, seen) = common::serve(vec![(200, fixture["responses"]["success"].clone())])?;
    let spec = local_spec(port)?;
    for input in ["\n", "336939\nhttps://example.com/page\n"] {
        let error = paste_with_pkce(&spec, input, &fixed_pkce())
            .err()
            .ok_or("EOF must fail")?;
        assert!(error.to_string().contains("no code pasted"), "{error}");
        assert_eq!(count(&seen)?, 0);
    }
    Ok(())
}

#[test]
fn paste_loop_accepts_an_empty_line_then_a_valid_code() -> Res {
    let fixture = claude_fixture()?;
    let (port, seen) = common::serve(vec![(200, fixture["responses"]["success"].clone())])?;
    let spec = local_spec(port)?;
    paste_with_pkce(&spec, "\n\nthe-code#state\n", &fixed_pkce())?;
    assert_eq!(count(&seen)?, 1);
    Ok(())
}

#[test]
fn a_pasted_state_that_is_not_ours_is_accepted_and_our_state_is_sent() -> Res {
    let fixture = claude_fixture()?;
    let pkce_value = fixed_pkce();
    let (port, seen) = common::serve(vec![(200, fixture["responses"]["success"].clone())])?;
    let spec = local_spec(port)?;
    paste_with_pkce(&spec, "the-code#someone-elses-state\n", &pkce_value)?;
    assert_eq!(count(&seen)?, 1);
    let raw = first_request(&seen)?;
    let sent = json_body(&raw)?;
    assert_eq!(sent["code"], "the-code");
    assert_eq!(sent["state"], pkce_value.state);
    Ok(())
}

#[test]
fn anthropic_pkce_matches_fixture_rules() -> Res {
    use sha2::Digest;
    let fixture = claude_fixture()?;
    let example_verifier = text(&fixture, "/pkce/example/verifier")?;
    let example_challenge = text(&fixture, "/pkce/example/challenge")?;
    let digest = sha2::Sha256::digest(example_verifier.as_bytes());
    assert_eq!(
        yi_types::encoding::base64url_nopad(&digest),
        example_challenge
    );

    let generated = pkce::generate_anthropic().map_err(|error| format!("pkce: {error}"))?;
    for (label, value) in [
        ("verifier", &generated.verifier),
        ("state", &generated.state),
        ("challenge", &generated.challenge),
    ] {
        assert_eq!(value.len(), 43, "{label} length: {value}");
        assert!(
            value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'),
            "{label} is not base64url: {value}"
        );
    }
    let digest = sha2::Sha256::digest(generated.verifier.as_bytes());
    assert_eq!(
        generated.challenge,
        yi_types::encoding::base64url_nopad(&digest)
    );
    assert_ne!(generated.verifier, generated.state);
    Ok(())
}

#[test]
fn authorize_url_matches_fixture_example() -> Res {
    let fixture = claude_fixture()?;
    let spec = local_spec(1)?;
    let Login::Paste(login) = &spec.login else {
        return Err("not a paste login".into());
    };
    let options = LoginOptions {
        no_browser: true,
        org_uuid: Some("org-1".to_owned()),
        login_hint: Some("user@example.com".to_owned()),
        login_method: Some("sso".to_owned()),
    };
    let url = flow::authorize_url(
        &spec,
        &login.authorize,
        &login.redirect_uri,
        &fixed_pkce(),
        &options,
    );
    assert_eq!(url, text(&fixture, "/flow/authorize_url_example")?);
    Ok(())
}

#[test]
fn authorize_url_default_query_order_starts_with_code_true() -> Res {
    let fixture = claude_fixture()?;
    let spec = local_spec(1)?;
    let Login::Paste(login) = &spec.login else {
        return Err("not a paste login".into());
    };
    let url = flow::authorize_url(
        &spec,
        &login.authorize,
        &login.redirect_uri,
        &fixed_pkce(),
        &no_browser(),
    );
    let (base, query) = url.split_once('?').ok_or("authorize url has no query")?;
    assert_eq!(base, text(&fixture, "/flow/authorize_url")?);
    assert_eq!(query.split('&').next(), Some("code=true"));
    let keys: Vec<&str> = query
        .split('&')
        .filter_map(|pair| pair.split_once('=').map(|(key, _)| key))
        .collect();
    let expected_order: Vec<String> = order(&fixture, "authorize_query_order")?
        .into_iter()
        .take(8)
        .collect();
    assert_eq!(keys, expected_order);
    let expected = format!(
        "{}?code=true&client_id={}&response_type=code&redirect_uri={}&scope={}&code_challenge=challenge&code_challenge_method=S256&state=our-state",
        text(&fixture, "/flow/authorize_url")?,
        text(&fixture, "/flow/client_id")?,
        "https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback",
        text(&fixture, "/flow/login_scopes")?
            .replace(' ', "+")
            .replace(':', "%3A")
    );
    assert_eq!(url, expected);

    let empty_optionals = LoginOptions {
        no_browser: true,
        org_uuid: Some(String::new()),
        login_hint: Some(String::new()),
        login_method: Some(String::new()),
    };
    let url_empty = flow::authorize_url(
        &spec,
        &login.authorize,
        &login.redirect_uri,
        &fixed_pkce(),
        &empty_optionals,
    );
    assert_eq!(url_empty, expected);
    Ok(())
}

#[test]
fn cli_rejects_claude_only_flags_for_other_providers() {
    let args: Vec<String> = ["openai", "--sso"]
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect();
    assert_eq!(cli::run("login", &args), 2);
    let args: Vec<String> = ["openai", "--org-uuid", "org-1"]
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect();
    assert_eq!(cli::run("login", &args), 2);
    let args: Vec<String> = ["openai", "--email", "user@example.com"]
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect();
    assert_eq!(cli::run("login", &args), 2);
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "this offline drift check runs the fixture extraction script"
)]
fn fixture_matches_installed_claude_binary() -> Res {
    if std::env::var_os("CLAUDE_CODE_BINARY").is_none() {
        return Err("CLAUDE_CODE_BINARY is not set: point it at the installed Claude Code binary to run the drift check".into());
    }
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("scripts")
        .join("claude_oauth_fixture.py");
    let status = std::process::Command::new("python3")
        .arg(&script)
        .arg("--check")
        .status()?;
    assert!(
        status.success(),
        "claude oauth fixture drifted from the installed binary: {status}"
    );
    Ok(())
}

#[test]
fn claude_is_built_in_until_a_profile_file_exists_and_anthropic_stays_a_key() -> Res {
    let fixture = claude_fixture()?;
    let home = std::env::temp_dir().join(format!("yi-claude-login-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home)?;
    unsafe { std::env::set_var("HOME", &home) };

    let Kind::OauthCode(spec) = registry::claude()? else {
        return Err("built-in claude is not an oauth-code profile".into());
    };
    assert_eq!(spec.id, "anthropic");
    assert!(spec.json_token);
    assert_eq!(spec.scopes, text(&fixture, "/flow/login_scopes")?);
    assert_eq!(spec.token, text(&fixture, "/flow/token_url")?);
    assert_eq!(spec.client_id, text(&fixture, "/flow/client_id")?);
    assert!(
        spec.stream_headers
            .contains(&("anthropic-beta".to_owned(), "oauth-2025-04-20".to_owned()))
    );
    let Login::Paste(login) = &spec.login else {
        return Err("claude must be a paste login".into());
    };
    assert_eq!(login.authorize, text(&fixture, "/flow/authorize_url")?);
    assert_eq!(login.redirect_uri, text(&fixture, "/flow/redirect_uri")?);
    assert!(matches!(registry::lookup("anthropic")?, Some(Kind::ApiKey)));
    assert!(matches!(
        registry::refresh_kind("anthropic", true)?,
        Some(Kind::OauthCode(_))
    ));
    assert!(matches!(
        registry::refresh_kind("anthropic", false)?,
        Some(Kind::ApiKey)
    ));
    assert!(registry::ids().iter().any(|id| id == "claude"));

    let dir = home.join(".yi").join("oauth");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("anthropic.json"),
        serde_json::json!({
            "kind": "oauth-code", "client_id": "mine", "token": "https://example.invalid/t",
            "authorize": "https://example.invalid/a", "callback_port": 1455
        })
        .to_string(),
    )?;
    let Kind::OauthCode(spec) = registry::claude()? else {
        return Err("profile file must win".into());
    };
    assert_eq!(spec.client_id, "mine");
    assert!(matches!(
        registry::refresh_kind("anthropic", false)?,
        Some(Kind::OauthCode(_))
    ));
    Ok(())
}
