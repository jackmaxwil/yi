//! `yi login <provider> --on HOST` through the real binary, offline: a stand-in `ssh` runs the
//! host's `yi` under a second HOME, so where the credential lands is read off two disks.

use std::error::Error;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;

use crate::loopback::{read_request, reply};
use crate::scratch::Scratch;
use crate::yi_bin::{bin, yi_command};

type TestResult = Result<(), Box<dyn Error>>;

struct Machines {
    dir: Scratch,
    laptop: PathBuf,
    host: PathBuf,
    bin: PathBuf,
    argv: PathBuf,
}

impl Machines {
    fn new(tag: &str) -> Result<Self, Box<dyn Error>> {
        let dir = Scratch::new(&format!("yi-remote-login-{tag}"))?;
        let laptop = dir.home()?;
        let host = dir.join("host");
        std::fs::create_dir_all(host.join(".yi/oauth"))?;
        std::fs::write(
            host.join(".yi/config.json"),
            r#"{"kernel":{"prewarm":false}}"#,
        )?;
        let bin_dir = dir.join("bin");
        std::fs::create_dir_all(&bin_dir)?;
        std::os::unix::fs::symlink(bin(), bin_dir.join("yi"))?;
        let argv = dir.join("ssh-argv");
        let ssh = bin_dir.join("ssh");
        std::fs::write(
            &ssh,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" >> '{}'\nwhile [ \"$#\" -gt 0 ] && [ \"$1\" != \"--\" ]; do shift; done\nshift 2\nHOME='{}' exec \"$@\"\n",
                argv.display(),
                host.display()
            ),
        )?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755))?;
        Ok(Self {
            dir,
            laptop,
            host,
            bin: bin_dir,
            argv,
        })
    }

    fn login(&self, args: &[&str]) -> std::io::Result<Child> {
        let mut path = std::ffi::OsString::from(&self.bin);
        path.push(":");
        path.push(std::env::var_os("PATH").unwrap_or_default());
        yi_command(&self.laptop)
            .args(args)
            .env("PATH", path)
            .env_remove("HTTPS_PROXY")
            .env_remove("HTTP_PROXY")
            .current_dir(&*self.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
    }

    fn token(&self, home: &std::path::Path, provider: &str) -> Option<String> {
        std::fs::read_to_string(home.join(format!(".yi/providers/tokens/{provider}.json"))).ok()
    }
}

/// The child's stdout a line at a time, and its stderr whole once it closes.
fn streams(child: &mut Child) -> Result<(Receiver<String>, Receiver<String>), Box<dyn Error>> {
    let (out_tx, out) = channel();
    let stdout = child.stdout.take().ok_or("no stdout")?;
    crate::threads::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = out_tx.send(line);
        }
    });
    let (err_tx, err) = channel();
    let mut stderr = child.stderr.take().ok_or("no stderr")?;
    crate::threads::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        let _ = err_tx.send(text);
    });
    Ok((out, err))
}

fn wait(child: &mut Child) -> Result<i32, Box<dyn Error>> {
    for _ in 0..600 {
        if let Some(status) = child.try_wait()? {
            return Ok(status.code().unwrap_or(-1));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    Err("the login did not finish in 30 s".into())
}

fn query(url: &str, key: &str) -> Option<String> {
    let (_, rest) = url.split_once('?')?;
    rest.split('&')
        .find_map(|pair| pair.strip_prefix(&format!("{key}=")))
        .map(str::to_owned)
}

/// A token endpoint that answers once and keeps the request it was sent.
fn token_server(body: String) -> std::io::Result<(u16, Arc<Mutex<String>>)> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let seen = Arc::new(Mutex::new(String::new()));
    let kept = Arc::clone(&seen);
    crate::threads::spawn(move || {
        let Ok((stream, _)) = listener.accept() else {
            return;
        };
        let mut reader = std::io::BufReader::new(stream);
        let request = read_request(&mut reader);
        if let Ok(mut held) = kept.lock() {
            *held = request;
        }
        let _ = reader
            .get_mut()
            .write_all(reply("200 OK", "application/json", &body).as_bytes());
    });
    Ok((port, seen))
}

/// The browser comes back to this machine's port, the host makes the exchange: the code crosses
/// on the ssh channel, and the token is written on the host and shown nowhere here.
#[test]
fn a_loopback_login_on_a_host_takes_the_callback_here_and_stores_the_token_there() -> TestResult {
    let machines = Machines::new("loopback")?;
    let (token_port, seen) = token_server(
        json!({"access_token": "host-only-access", "refresh_token": "host-only-refresh", "expires_in": 3600})
            .to_string(),
    )?;
    let callback_port = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port();
    std::fs::write(
        machines.host.join(".yi/oauth/acme.json"),
        json!({
            "kind": "oauth-code",
            "client_id": "yi-test-client",
            "authorize": "https://auth.example.test/authorize",
            "token": format!("http://127.0.0.1:{token_port}/token"),
            "callback_port": callback_port,
            "callback_path": "/auth/callback",
        })
        .to_string(),
    )?;

    let mut child = machines.login(&["login", "acme", "--on", "box", "--no-browser"])?;
    let (out, err) = streams(&mut child)?;
    let mut printed = Vec::new();
    let url = loop {
        let line = out.recv_timeout(Duration::from_secs(30))?;
        printed.push(line.clone());
        if let Some(url) = line.strip_prefix("Open this URL to authorize: ") {
            break url.to_owned();
        }
    };
    assert_eq!(
        query(&url, "redirect_uri").as_deref(),
        Some(format!("http%3A%2F%2Flocalhost%3A{callback_port}%2Fauth%2Fcallback").as_str()),
        "{url}"
    );
    let state = query(&url, "state").ok_or("the authorize URL has no state")?;
    let mut browser = std::net::TcpStream::connect(("127.0.0.1", callback_port))?;
    write!(
        browser,
        "GET /auth/callback?code=browser-code-77&state={state} HTTP/1.1\r\nHost: localhost\r\n\r\n"
    )?;
    let mut page = String::new();
    let _ = browser.read_to_string(&mut page);
    assert!(page.contains("Login complete"), "{page}");

    let code = wait(&mut child)?;
    printed.extend(out.try_iter());
    let stderr = err.recv_timeout(Duration::from_secs(5))?;
    let shown = format!("{}\n{stderr}", printed.join("\n"));
    assert_eq!(code, 0, "{shown}");
    assert!(
        printed.iter().any(|line| line == "logged in as acme"),
        "{shown}"
    );

    let exchange = seen.lock().map_err(|_| "poisoned")?.clone();
    assert!(exchange.contains("code=browser-code-77"), "{exchange}");
    assert!(exchange.contains("code_verifier="), "{exchange}");
    let stored = machines
        .token(&machines.host, "acme")
        .ok_or("no token on the host")?;
    assert!(stored.contains("host-only-access"), "{stored}");
    assert_eq!(machines.token(&machines.laptop, "acme"), None);
    assert!(!shown.contains("host-only"), "{shown}");
    let argv = std::fs::read_to_string(&machines.argv)?;
    for secret in ["browser-code-77", "host-only"] {
        assert!(
            !argv.contains(secret),
            "{secret} on ssh's command line: {argv}"
        );
    }
    Ok(())
}

/// A key typed here reaches the host's own prompt over the channel; it is never an argument.
#[test]
fn an_api_key_typed_here_is_stored_on_the_host_and_never_on_a_command_line() -> TestResult {
    let machines = Machines::new("key")?;
    let mut child = machines.login(&["login", "openrouter", "--on", "box"])?;
    let (out, err) = streams(&mut child)?;
    {
        let mut stdin = BufWriter::new(child.stdin.take().ok_or("no stdin")?);
        writeln!(stdin, "sk-or-typed-secret-91")?;
    }
    let code = wait(&mut child)?;
    let printed: Vec<String> = out.try_iter().collect();
    let stderr = err.recv_timeout(Duration::from_secs(5))?;
    let shown = format!("{}\n{stderr}", printed.join("\n"));
    assert_eq!(code, 0, "{shown}");
    assert!(stderr.contains("API key for openrouter: "), "{shown}");
    let stored = machines
        .token(&machines.host, "openrouter")
        .ok_or("no key on the host")?;
    assert!(stored.contains("sk-or-typed-secret-91"), "{stored}");
    assert_eq!(machines.token(&machines.laptop, "openrouter"), None);
    let argv = std::fs::read_to_string(&machines.argv)?;
    assert!(!argv.contains("sk-or"), "{argv}");
    assert_eq!(
        argv.lines().rev().take(4).collect::<Vec<_>>(),
        ["--relay", "openrouter", "login", "yi"]
    );
    Ok(())
}

/// `--key` would put the secret on the host's command line, so it is refused before ssh runs.
#[test]
fn a_key_flag_with_on_is_refused_before_anything_runs() -> TestResult {
    let machines = Machines::new("refused")?;
    let mut child = machines.login(&["login", "openrouter", "--on", "box", "--key", "sk-x"])?;
    let (_, err) = streams(&mut child)?;
    assert_eq!(wait(&mut child)?, 2);
    let stderr = err.recv_timeout(Duration::from_secs(5))?;
    assert!(stderr.contains("never put on its command line"), "{stderr}");
    assert!(!machines.argv.exists(), "ssh ran");
    Ok(())
}
