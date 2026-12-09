//! `yi daemon send` as the user runs it, against a stand-in `ssh` on PATH that runs each remote
//! script under a second HOME, waits for what it backgrounds, and stands in a fixed host key.

use std::error::Error;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::daemon::spawn_daemon_from;
use crate::reaped::Reaped;
use crate::scratch::Scratch;
use crate::serve_daemon::{DaemonClient, new_session, wait_until};
use crate::yi_bin::{bin, yi_command, yi_command_at};

type TestResult = Result<(), Box<dyn Error>>;

const CANARY: &str = "canary-7f3a9e1c";

/// `systemctl` and `loginctl` answer as a Linux user session does, with lingering off; `nohup`
/// records the toolchain build rather than run one, since it installs from PyPI.
const FAKES: [(&str, &str); 5] = [
    (
        "ssh",
        r#"f="$(cd "$(dirname "$0")/.." && pwd)"; printf '%s' "$*" | tr '\n' ' ' >> "$f/argv.log"; echo >> "$f/argv.log"; v=
while [ $# -gt 0 ]; do case "$1" in -v) v=1 ;; -o) shift ;; -*) ;; *) break ;; esac; shift; done
shift; [ -n "$v" ] && echo "debug1: Server host key: ssh-ed25519 $(cat "$f/hostkey")" >&2
HOME="$f/remote" PATH="$f/bin:/usr/bin:/bin" exec /bin/sh -c "$*
wait""#,
    ),
    (
        "uname",
        r#"case "$1" in -s) echo Linux ;; -m) echo x86_64 ;; esac"#,
    ),
    (
        "systemctl",
        r#"f="$(cd "$(dirname "$0")/.." && pwd)"; case "$*" in
*is-active*) [ -f "$f/active" ] && echo active && exit 0; echo inactive; exit 3 ;;
*disable*) rm -f "$f/active" ;; *enable*--now*) touch "$f/active" ;; esac"#,
    ),
    (
        "loginctl",
        r#"f="$(cd "$(dirname "$0")/.." && pwd)"; case "$*" in *show-user*) cat "$f/linger" ;; *) exit 1 ;; esac"#,
    ),
    (
        "nohup",
        r#"f="$(cd "$(dirname "$0")/.." && pwd)"; printf '%s\n' "$*" >> "$f/nohup.log""#,
    ),
];

struct Rig {
    dir: Scratch,
    home: PathBuf,
}

impl Rig {
    fn new() -> Result<Self, Box<dyn Error>> {
        let dir = Scratch::new("daemon-send")?;
        let home = dir.home()?;
        std::fs::write(
            home.join(".yi/auth.json"),
            format!("{{\"key\":\"{CANARY}\"}}"),
        )?;
        std::fs::create_dir_all(home.join(".ssh"))?;
        std::fs::write(home.join(".ssh/id_ed25519"), CANARY)?;
        std::fs::create_dir_all(dir.join("fake/bin"))?;
        std::fs::create_dir_all(dir.join("fake/remote"))?;
        for (name, body) in FAKES {
            let path = dir.join("fake/bin").join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n"))?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        }
        std::fs::write(dir.join("fake/hostkey"), "SHA256:first")?;
        std::fs::write(dir.join("fake/linger"), "no")?;
        Ok(Self { dir, home })
    }

    fn fake(&self, name: &str) -> PathBuf {
        self.dir.join("fake").join(name)
    }

    fn yi(&self, words: &[&str]) -> Result<Output, Box<dyn Error>> {
        let path = format!(
            "{}:{}",
            self.fake("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        Ok(yi_command(&self.home)
            .args(words)
            .env("PATH", path)
            .output()?)
    }

    fn connections(&self) -> Result<usize, Box<dyn Error>> {
        Ok(std::fs::read_to_string(self.fake("argv.log"))?
            .lines()
            .count())
    }

    fn hosts(&self) -> Result<serde_json::Value, Box<dyn Error>> {
        let config: serde_json::Value =
            serde_json::from_slice(&std::fs::read(self.home.join(".yi/config.json"))?)?;
        Ok(config["hosts"].clone())
    }
}

fn said(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

fn holds_canary(dir: &Path) -> Result<bool, Box<dyn Error>> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let found = if path.is_dir() {
            holds_canary(&path)?
        } else {
            std::fs::read(&path)?
                .windows(CANARY.len())
                .any(|window| window == CANARY.as_bytes())
        };
        if found {
            return Ok(true);
        }
    }
    Ok(false)
}

#[test]
fn a_send_installs_starts_and_records_and_a_rerun_changes_nothing() -> TestResult {
    let rig = Rig::new()?;
    let binary = bin().to_str().ok_or("binary path")?;
    let sent = rig.yi(&[
        "daemon",
        "send",
        "admin@forge.test",
        "--name",
        "forge",
        "--binary",
        binary,
    ])?;
    let text = said(&sent);
    assert!(sent.status.success(), "send failed: {text}");
    assert_eq!(
        std::fs::read(rig.fake("remote/.local/bin/yi"))?,
        std::fs::read(bin())?
    );
    let unit = std::fs::read_to_string(rig.fake("remote/.config/systemd/user/yi.service"))?;
    assert!(unit.contains("ExecStart=%h/.local/bin/yi serve"), "{unit}");
    assert!(
        text.contains("sudo loginctl enable-linger"),
        "the root command is not named: {text}"
    );
    let forge = &rig.hosts()?["forge"];
    assert_eq!(forge["ssh"], "admin@forge.test");
    assert_eq!(forge["hostKey"], "SHA256:first");
    assert!(std::fs::read_to_string(rig.fake("nohup.log"))?.contains("doctor --fix"));
    assert!(!std::fs::read_to_string(rig.fake("argv.log"))?.contains(CANARY));
    assert!(
        !holds_canary(&rig.fake("remote"))?,
        "a laptop secret reached the host"
    );

    std::fs::write(rig.fake("linger"), "yes")?;
    let status = rig.yi(&["daemon", "status", "forge"])?;
    assert!(
        said(&status).contains("running, survives logout"),
        "{}",
        said(&status)
    );

    let before = rig.connections()?;
    let again = rig.yi(&[
        "daemon",
        "send",
        "admin@forge.test",
        "--name",
        "forge",
        "--binary",
        binary,
    ])?;
    assert!(again.status.success(), "{}", said(&again));
    assert!(said(&again).contains("nothing changed"), "{}", said(&again));
    assert_eq!(rig.connections()?, before + 1, "a rerun did more than look");

    std::fs::write(rig.fake("hostkey"), "SHA256:second")?;
    let moved = rig.yi(&[
        "daemon",
        "send",
        "admin@forge.test",
        "--name",
        "forge",
        "--binary",
        binary,
    ])?;
    let text = said(&moved);
    assert!(
        !moved.status.success(),
        "a moved address was accepted: {text}"
    );
    assert!(
        text.contains("SHA256:first") && text.contains("SHA256:second"),
        "{text}"
    );
    assert_eq!(rig.hosts()?["forge"]["hostKey"], "SHA256:first");
    assert_eq!(
        rig.connections()?,
        before + 2,
        "a refused send went past its probe"
    );

    std::fs::write(rig.fake("hostkey"), "SHA256:third")?;
    let dev = rig.yi(&["daemon", "send", "admin@other.test", "--name", "other"])?;
    assert!(
        !dev.status.success() && said(&dev).contains("--binary"),
        "{}",
        said(&dev)
    );
    assert!(rig.hosts()?.get("other").is_none());
    Ok(())
}

/// Whichever server holds the socket when the test ends is killed: a successor is in its own
/// process group and is not the child the test spawned.
struct Stopped(PathBuf);

impl Drop for Stopped {
    #[expect(
        clippy::disallowed_methods,
        reason = "a successor is no child of the test; only the process table names it"
    )]
    fn drop(&mut self) {
        let serving = format!("serve --socket {}", self.0.display());
        let _killed = std::process::Command::new("pkill")
            .args(["-9", "-f", &serving])
            .status();
    }
}

/// The issue's done line: an upgrade during a running turn on the host waits, says what it waits
/// on, and a server answers on the socket again once the turn ends and the old one exits.
#[test]
fn an_upgrade_waits_for_a_running_turn_then_the_host_moves_onto_the_sent_build() -> TestResult {
    let rig = Rig::new()?;
    let binary = bin().to_str().ok_or("binary path")?;
    let sent = rig.yi(&[
        "daemon",
        "send",
        "admin@forge.test",
        "--name",
        "forge",
        "--binary",
        binary,
    ])?;
    assert!(sent.status.success(), "{}", said(&sent));
    let remote = rig.fake("remote");
    // A provider that takes the request and never answers holds the turn open.
    let silent = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = silent.local_addr()?.port();
    std::thread::spawn(move || {
        let held: Vec<_> = silent.incoming().take(4).collect();
        std::thread::sleep(Duration::from_secs(120));
        drop(held);
    });
    let provider = json!({"baseUrl": format!("http://127.0.0.1:{port}/v1"), "apiKey": "silent",
        "models": [{"id": "m1", "contextWindow": 200_000, "maxTokens": 8000}]});
    let config = json!({"kernel": {"prewarm": false}, "providers": {"silent": provider}});
    std::fs::write(remote.join(".yi/config.json"), config.to_string())?;
    let installed = remote.join(".local/bin/yi");
    let (daemon, socket) = spawn_daemon_from(
        yi_command_at(&installed, &remote),
        &remote.join(".yi"),
        &remote,
        &["--model", "silent/m1"],
    )?;
    let mut old = Reaped(daemon);
    let _stopped = Stopped(socket.clone());
    std::os::unix::fs::symlink(&socket, remote.join(".yi/daemon.sock"))?;
    let root = rig.dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "n", &root)?;
    let params = json!({"sessionId": session, "prompt": [{"type": "text", "text": "wait"}]});
    client.send("p", "session/prompt", params)?;
    client.read_until(|frame| frame["params"]["update"]["state"] == "running")?;

    let upgrade = rig.yi(&["daemon", "upgrade", "forge", "--binary", binary])?;
    let text = said(&upgrade);
    assert!(upgrade.status.success(), "{text}");
    assert!(
        text.contains(&format!("session {session} is running a turn")),
        "the upgrade does not say what it waits on: {text}"
    );
    assert!(
        old.0.try_wait()?.is_none(),
        "the server exited under a running turn"
    );

    client.send("c", "session/cancel", json!({"sessionId": session}))?;
    wait_until(Instant::now() + Duration::from_secs(60), || {
        Ok(old.0.try_wait()?.is_some())
    })?;
    wait_until(Instant::now() + Duration::from_secs(30), || {
        Ok(DaemonClient::connect(&socket)
            .and_then(|mut fresh| fresh.request("j", "initialize", json!({"protocolVersion": 2})))
            .is_ok_and(|answer| answer.get("result").is_some()))
    })?;
    Ok(())
}

#[test]
fn remove_stops_the_service_forgets_the_host_and_names_every_file_it_leaves() -> TestResult {
    let rig = Rig::new()?;
    let binary = bin().to_str().ok_or("binary path")?;
    let sent = rig.yi(&[
        "daemon",
        "send",
        "admin@forge.test",
        "--name",
        "forge",
        "--binary",
        binary,
    ])?;
    assert!(sent.status.success(), "{}", said(&sent));
    let session = rig.fake("remote/.yi/sessions/--repo--/2026-12-08T10-00-00_a.jsonl");
    std::fs::create_dir_all(session.parent().ok_or("session dir")?)?;
    std::fs::write(&session, "{}\n")?;
    std::fs::create_dir_all(rig.fake("remote/.yi/place/box-1"))?;

    let removed = rig.yi(&["daemon", "remove", "forge"])?;
    let text = said(&removed);
    assert!(removed.status.success(), "{text}");
    assert!(
        text.contains(&session.display().to_string()),
        "the session file is not named: {text}"
    );
    assert!(text.contains("box box-1"), "the box is not named: {text}");
    assert!(session.exists() && rig.fake("remote/.yi/place/box-1").exists());
    assert!(!rig.fake("active").exists(), "the service still runs");
    assert!(!rig.fake("remote/.config/systemd/user/yi.service").exists());
    assert!(rig.hosts()?.get("forge").is_none(), "the host entry stayed");
    Ok(())
}
