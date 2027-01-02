//! The built-in `openai-codex` profile against a fake token server: the authorize URL it opens,
//! the code exchange, the ChatGPT account id from the id_token, and a refresh that keeps it.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Once;
use std::time::Duration;

use serde_json::json;
use yi_oauth::flow;
use yi_oauth::registry::{self, CodeLogin, Kind as ProfileKind, Login, OauthCode};
use yi_oauth::store::Store;

mod common;
use common::Res;

#[path = "common/identity.rs"]
mod identity;
use identity::expired;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yi-codex-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn opener_log() -> PathBuf {
    std::env::temp_dir().join(format!("yi-codex-opened-{}", std::process::id()))
}

/// One process-wide setup: HOME holds a profile dir, and PATH starts with a stand-in browser
/// opener that writes the URL it was given to a file instead of launching anything.
fn environment() -> Res {
    static SETUP: Once = Once::new();
    SETUP.call_once(|| {
        let bin = scratch("bin");
        let log = opener_log();
        let _ = std::fs::create_dir_all(&bin);
        let name = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        let script = bin.join(name);
        let _ = std::fs::write(
            &script,
            format!("#!/bin/sh\nprintf '%s' \"$1\" > '{}'\n", log.display()),
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755));
        }
        let mut path = std::ffi::OsString::from(&bin);
        path.push(":");
        path.push(std::env::var_os("PATH").unwrap_or_default());
        let home = scratch("home");
        let _ = std::fs::create_dir_all(&home);
        // SAFETY: runs once, before any test body reads the environment.
        unsafe {
            std::env::set_var("PATH", path);
            std::env::set_var("HOME", &home);
            for name in [
                "ALL_PROXY",
                "all_proxy",
                "HTTPS_PROXY",
                "https_proxy",
                "HTTP_PROXY",
                "http_proxy",
            ] {
                std::env::remove_var(name);
            }
        }
    });
    Ok(())
}

fn codex_spec() -> Result<OauthCode, Box<dyn std::error::Error>> {
    match registry::lookup("openai-codex")?.ok_or("openai-codex is built in")? {
        ProfileKind::OauthCode(spec) => Ok(*spec),
        ProfileKind::ApiKey | ProfileKind::Cursor => {
            Err("openai-codex is not an OAuth code profile".into())
        }
    }
}

fn query(url: &str, key: &str) -> Option<String> {
    let (_, rest) = url.split_once('?')?;
    rest.split('&')
        .find_map(|pair| pair.strip_prefix(&format!("{key}=")))
        .map(str::to_owned)
}

#[test]
fn the_login_opens_the_codex_authorize_url_and_exchanges_the_code() -> Res {
    environment()?;
    let body = include_bytes!("fixtures/codex/token-response.json.gz").to_vec();
    let (token_port, seen) = common::serve_gzip(vec![(200, body)])?;

    let mut spec = codex_spec()?;
    spec.token = format!("http://127.0.0.1:{token_port}/oauth/token");
    let Login::Code(CodeLogin { callback_path, .. }) = &spec.login else {
        return Err("openai-codex logs in by code".into());
    };
    assert_eq!(callback_path, "/auth/callback");
    // Incident: bind :0, drop, rebind raced the suite; a failed bind never opened the URL and
    // the 5 s poll then asserted on an empty string.
    if let Login::Code(login) = &mut spec.login {
        login.callback_port = 0;
    }

    let _ = std::fs::remove_file(opener_log());
    let login = common::threads::spawn(move || {
        flow::login_oauth(
            &spec,
            &flow::LoginOptions {
                no_browser: false,
                ..Default::default()
            },
            None,
        )
    });
    let url = loop {
        let opened = std::fs::read_to_string(opener_log()).unwrap_or_default();
        if !opened.is_empty() {
            break opened;
        }
        if login.is_finished() {
            let ended = login
                .join()
                .map_err(|_| "login thread panicked")?
                .err()
                .map(|error| error.to_string())
                .unwrap_or_else(|| "login returned before opening the authorize URL".to_owned());
            return Err(ended.into());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(
        url.starts_with("https://auth.openai.com/oauth/authorize?"),
        "{url}"
    );
    for (key, want) in [
        ("client_id", "app_EMoamEEZ73f0CkXaXp7hrann"),
        ("id_token_add_organizations", "true"),
        ("codex_cli_simplified_flow", "true"),
        ("originator", "codex_cli_rs"),
        ("code_challenge_method", "S256"),
    ] {
        assert_eq!(query(&url, key).as_deref(), Some(want), "{key} in {url}");
    }
    assert_eq!(
        query(&url, "scope").as_deref(),
        Some("openid+profile+email+offline_access")
    );
    let redirect = query(&url, "redirect_uri").ok_or("redirect_uri")?;
    let callback_port: u16 = redirect
        .strip_prefix("http%3A%2F%2Flocalhost%3A")
        .and_then(|rest| rest.strip_suffix("%2Fauth%2Fcallback"))
        .ok_or("redirect_uri")?
        .parse()?;
    assert_eq!(
        redirect,
        format!("http%3A%2F%2Flocalhost%3A{callback_port}%2Fauth%2Fcallback")
    );
    let state = query(&url, "state").ok_or("state")?;

    let mut conn = std::net::TcpStream::connect(("127.0.0.1", callback_port))?;
    conn.write_all(
        format!(
            "GET /auth/callback?code=the-code&state={state} HTTP/1.1\r\nhost: localhost\r\n\r\n"
        )
        .as_bytes(),
    )?;
    let mut buf = [0u8; 1024];
    let _ = conn.read(&mut buf);

    let credential = login.join().map_err(|_| "login thread panicked")??;
    assert_eq!(credential.access, "chatgpt-access");
    assert_eq!(credential.refresh.as_deref(), Some("chatgpt-refresh"));
    assert_eq!(credential.org.as_deref(), Some("acct-7"));

    let rows = seen.lock().map_err(|_| "poisoned")?.clone();
    let [request] = rows.as_slice() else {
        return Err(format!("expected one token request, saw {rows:?}").into());
    };
    assert!(request.starts_with("POST /oauth/token"), "{request}");
    for field in [
        "grant_type=authorization_code",
        "code=the-code",
        "client_id=app_EMoamEEZ73f0CkXaXp7hrann",
        "code_verifier=",
        &format!("redirect_uri=http%3A%2F%2Flocalhost%3A{callback_port}%2Fauth%2Fcallback"),
    ] {
        assert!(request.contains(field), "{field} missing in {request}");
    }
    let lowercase = request.to_ascii_lowercase();
    for header in [
        "content-type: application/x-www-form-urlencoded",
        "accept: */*",
        "accept-encoding: gzip",
        "host: ",
        "content-length: ",
    ] {
        assert!(lowercase.contains(header), "{header} missing in {request}");
    }
    assert!(!lowercase.contains("originator:"), "{request}");
    assert!(!lowercase.contains("user-agent:"), "{request}");
    assert!(!request.contains("&state="), "{request}");
    assert_eq!(
        request
            .split("code_verifier=")
            .nth(1)
            .and_then(|rest| rest.split('&').next())
            .map(str::len),
        Some(86),
        "{request}"
    );
    Ok(())
}

#[test]
fn a_gzip_token_response_is_decoded() -> Res {
    environment()?;
    let body = include_bytes!("fixtures/codex/token-response.json.gz").to_vec();
    let (port, _) = common::serve_gzip(vec![(200, body)])?;
    let mut spec = codex_spec()?;
    spec.token = format!("http://127.0.0.1:{port}/oauth/token");
    let store = Store::open(scratch("gzip-store"));
    store.save(&spec.id, &expired(None))?;

    let live = flow::live_oauth(&spec, &store, None)?;
    assert_eq!(live.access, "chatgpt-access");
    assert_eq!(live.refresh.as_deref(), Some("chatgpt-refresh"));
    assert_eq!(live.org.as_deref(), Some("acct-7"));
    Ok(())
}

#[test]
fn a_refresh_keeps_the_account_id_the_response_does_not_repeat() -> Res {
    environment()?;
    let body = json!({"access_token": "new-access", "expires_in": 3600});
    let (port, seen) = common::serve(vec![(200, body)])?;
    let mut spec = codex_spec()?;
    spec.token = format!("http://127.0.0.1:{port}/oauth/token");
    let store = Store::open(scratch("store"));
    store.save(&spec.id, &expired(Some("acct-7")))?;

    let live = flow::live_oauth(&spec, &store, None)?;
    assert_eq!(live.access, "new-access");
    assert_eq!(live.refresh.as_deref(), Some("old-refresh"));
    assert_eq!(live.org.as_deref(), Some("acct-7"));
    let on_disk = store.load(&spec.id).ok_or("saved")?;
    assert_eq!(on_disk.org.as_deref(), Some("acct-7"));
    let rows = seen.lock().map_err(|_| "poisoned")?.clone();
    assert!(
        rows.iter()
            .any(|row| row.contains("content-type: application/json")
                && row.contains(r#""grant_type":"refresh_token""#)
                && row.contains(r#""refresh_token":"old-refresh""#)
                && row.contains(r#""refresh_reason":"proactive_expiry""#)),
        "{rows:?}"
    );
    assert!(
        rows.iter().all(|row| {
            let lowercase = row.to_ascii_lowercase();
            lowercase.contains("originator: codex_exec")
                && lowercase.contains(&format!(
                    "user-agent: codex_exec/{} (",
                    yi_types::CODEX_CLIENT_VERSION
                ))
                && lowercase.contains("accept: */*")
                && lowercase.contains("accept-encoding: gzip")
        }),
        "{rows:?}"
    );
    Ok(())
}

#[test]
fn an_undecodable_error_response_names_the_gzip_error() -> Res {
    environment()?;
    let (port, seen) = common::serve_gzip(vec![(401, b"not gzip".to_vec())])?;
    let mut spec = codex_spec()?;
    spec.token = format!("http://127.0.0.1:{port}/oauth/token");
    let store = Store::open(scratch("bad-gzip-store"));
    store.save(&spec.id, &expired(None))?;

    let error = flow::live_oauth(&spec, &store, None)
        .err()
        .ok_or("a 401 must fail the refresh")?
        .to_string();
    assert!(error.contains("status code 401"), "{error}");
    assert!(error.contains("<token response is not gzip>"), "{error}");
    let rows = seen.lock().map_err(|_| "poisoned")?.clone();
    assert!(
        rows.iter()
            .any(|row| row.to_ascii_lowercase().contains("accept-encoding: gzip")),
        "{rows:?}"
    );
    Ok(())
}

#[test]
fn a_gzip_error_response_is_reported_decoded() -> Res {
    environment()?;
    let body = include_bytes!("fixtures/codex/error-response.json.gz").to_vec();
    let (port, _) = common::serve_gzip(vec![(401, body)])?;
    let mut spec = codex_spec()?;
    spec.token = format!("http://127.0.0.1:{port}/oauth/token");
    let store = Store::open(scratch("gzip-error-store"));
    store.save(&spec.id, &expired(None))?;

    let error = flow::live_oauth(&spec, &store, None)
        .err()
        .ok_or("a 401 must fail the refresh")?
        .to_string();
    assert!(error.contains("status code 401"), "{error}");
    assert!(error.contains("invalid_grant"), "{error}");
    Ok(())
}
