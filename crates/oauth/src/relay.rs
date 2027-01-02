//! `yi login <provider> --on HOST`: the login runs and stores its credential on the host over one
//! ssh channel; this machine opens the browser and passes a loopback callback on to it.

use std::io::{BufRead, BufReader, Write};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::loopback::{self, Callback};
use crate::registry::CodeLogin;

/// The host's lines on its stdout that ask this machine to act; anything else is printed.
pub const OPEN: &str = "yi-relay open ";
pub const LISTEN: &str = "yi-relay listen ";

/// Invariant: set once, by `--relay`, before any flow runs; a relayed login opens no browser
/// and binds no port of its own.
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn enter() {
    ACTIVE.store(true, Ordering::Relaxed);
}

pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

pub(crate) fn send(prefix: &str, value: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{prefix}{value}");
    let _ = out.flush();
}

/// The redirect a relayed login names, on the profile's own port: the browser comes back to the
/// other machine, which listens there, so a port picked here would mean nothing to it.
pub(crate) fn redirect(login: &CodeLogin) -> Result<String, String> {
    if login.callback_port == 0 {
        return Err("a login run with --on needs a fixed callback_port in its profile".to_owned());
    }
    let path = if login.callback_path.starts_with('/') {
        login.callback_path.clone()
    } else {
        format!("/{}", login.callback_path)
    };
    let redirect = format!(
        "http://{}:{}{path}",
        login.redirect_host, login.callback_port
    );
    send(LISTEN, &redirect);
    Ok(redirect)
}

/// Blank lines are skipped: a stray Enter on the other machine is not the callback.
pub(crate) fn read_callback(
    input: &mut impl BufRead,
    expected_path: &str,
) -> Result<Callback, String> {
    loop {
        let mut line = String::new();
        let read = input
            .read_line(&mut line)
            .map_err(|error| format!("reading the relayed callback: {error}"))?;
        if read == 0 {
            return Err("the other machine closed the login before the browser came back".into());
        }
        let line = line.trim();
        if !line.is_empty() {
            return loopback::parse_callback(line, expected_path);
        }
    }
}

/// Invariant: a word reaches the host through its shell, so only these characters pass.
fn shell_safe(word: &str) -> bool {
    !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn host_ok(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('-')
        && !host.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn listen_address(redirect: &str) -> Option<(u16, String)> {
    let rest = redirect.strip_prefix("http://")?;
    let (authority, path) = rest.split_once('/')?;
    let (host, port) = authority.rsplit_once(':')?;
    if !matches!(host, "localhost" | "127.0.0.1") {
        return None;
    }
    Some((port.parse().ok()?, format!("/{path}")))
}

/// One line per message to the host's stdin; `None` closes it.
fn write_lines(mut stdin: ChildStdin, lines: Receiver<Option<String>>) {
    for line in lines {
        let Some(line) = line else {
            return;
        };
        if writeln!(stdin, "{line}")
            .and_then(|()| stdin.flush())
            .is_err()
        {
            return;
        }
    }
}

fn listen(redirect: &str, to_host: Sender<Option<String>>) {
    let Some((port, path)) = listen_address(redirect) else {
        eprintln!("error: the host asked to listen on {redirect}, which is not a loopback address");
        let _ = to_host.send(None);
        return;
    };
    let listener = match loopback::bind(port, false) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("error: {error}");
            let _ = to_host.send(None);
            return;
        }
    };
    let refused = to_host.clone();
    let waiting = std::thread::Builder::new().spawn(move || {
        match loopback::wait_for_callback(&listener, &path) {
            Ok(callback) => {
                let _ = to_host.send(Some(callback.target));
            }
            Err(error) => {
                eprintln!("error: {error}");
                let _ = to_host.send(None);
            }
        }
    });
    if let Err(error) = waiting {
        eprintln!("error: {error}");
        let _ = refused.send(None);
    }
}

/// `alone`: only `--no-browser` rides beside `--on`; `--key` would put the key on a command line.
pub fn login_on(host: &str, provider: Option<&str>, alone: bool, no_browser: bool) -> i32 {
    let Some(provider) = provider.filter(|_| alone) else {
        eprintln!(
            "error: --on takes a provider and --no-browser only; a key is typed at the host's prompt, never put on its command line"
        );
        return 2;
    };
    if !host_ok(host) {
        eprintln!("error: {host:?} is not an ssh destination");
        return 2;
    }
    if !shell_safe(provider) {
        eprintln!("error: {provider:?} is not a provider id");
        return 2;
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "the login runs on the host over the user's own ssh; this is the one spawn"
    )]
    let spawned = Command::new("ssh")
        .args([
            "-T",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
        ])
        .args(["--", host, "yi", "login", provider, "--relay"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            eprintln!("error: cannot run ssh: {error}");
            return 1;
        }
    };
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        eprintln!("error: ssh started without its pipes");
        let _ = child.kill();
        return 1;
    };
    let (to_host, lines) = channel();
    let writing = std::thread::Builder::new().spawn(move || write_lines(stdin, lines));
    let typed = to_host.clone();
    // Invariant: what is typed here (a pasted code, an API key) reaches the host's prompt over
    // the ssh channel and nowhere else; it is never an argument.
    let typing = std::thread::Builder::new().spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else {
                return;
            };
            if typed.send(Some(line)).is_err() {
                return;
            }
        }
    });
    if let Err(error) = writing.and(typing) {
        eprintln!("error: {error}");
        let _ = child.kill();
        return 1;
    }
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else {
            break;
        };
        if let Some(url) = line.strip_prefix(OPEN) {
            if url.starts_with("https://") || url.starts_with("http://") {
                crate::flow::open_url(url, no_browser);
            }
        } else if let Some(redirect) = line.strip_prefix(LISTEN) {
            listen(redirect, to_host.clone());
        } else {
            println!("{line}");
        }
    }
    let _ = to_host.send(None);
    match child.wait().map(|status| status.code()) {
        Ok(Some(127)) => {
            eprintln!("error: no `yi` on {host}'s PATH for a non-interactive ssh command");
            127
        }
        Ok(Some(code)) => code,
        Ok(None) | Err(_) => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_loopback_redirect_is_listened_on() {
        assert_eq!(
            listen_address("http://localhost:1455/auth/callback"),
            Some((1455, "/auth/callback".to_owned()))
        );
        assert_eq!(
            listen_address("http://127.0.0.1:51121/oauth-callback"),
            Some((51121, "/oauth-callback".to_owned()))
        );
        assert_eq!(listen_address("http://example.com:1455/cb"), None);
        assert_eq!(listen_address("http://localhost:99999/cb"), None);
    }

    #[test]
    fn a_word_that_would_reach_the_hosts_shell_is_refused() {
        assert!(shell_safe("openai-codex"));
        for word in ["", "a;b", "$(id)", "a b", "x`y`", "ключ"] {
            assert!(!shell_safe(word), "{word:?}");
        }
        assert!(host_ok("user@forge"));
        for host in ["", "-oProxyCommand=x", "a b"] {
            assert!(!host_ok(host), "{host:?}");
        }
    }

    #[test]
    fn a_relayed_callback_skips_blank_lines_and_a_closed_channel_is_an_error() {
        let mut input = "\n  \n/auth/callback?code=c1&state=s1\n".as_bytes();
        let callback = read_callback(&mut input, "/auth/callback");
        assert!(
            matches!(&callback, Ok(cb) if cb.code == "c1" && cb.state == "s1"),
            "{:?}",
            callback.as_ref().map(|cb| &cb.target)
        );
        let mut closed = "\n".as_bytes();
        assert!(read_callback(&mut closed, "/auth/callback").is_err());
    }
}
