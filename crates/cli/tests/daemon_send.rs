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
cd "$f/remote"; HOME="$f/remote" PATH="$f/bin:$PATH" exec /bin/sh -c "$*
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
        // Incident: the fake host's sockets sit 28 bytes below this dir, which put them past the unix
        // socket path limit under the fixer's worker's 62-byte TMPDIR and macOS's own.
        let dir = Scratch::new_at(Path::new("/tmp"), "daemon-send")?;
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

    fn path(&self) -> String {
        let path = std::env::var("PATH").unwrap_or_default();
        format!("{}:{path}", self.fake("bin").display())
    }

    fn yi(&self, words: &[&str]) -> Result<Output, Box<dyn Error>> {
        Ok(yi_command(&self.home)
            .args(words)
            .env("PATH", self.path())
            .output()?)
    }

    fn yi_in(&self, cwd: &Path, words: &[&str]) -> Result<Output, Box<dyn Error>> {
        let mut command = yi_command(&self.home);
        command
            .args(words)
            .env("PATH", self.path())
            .current_dir(cwd);
        Ok(command.output()?)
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
    // Without it systemd stops the daemon when one command in it runs out of memory.
    assert!(unit.contains("\nOOMPolicy=continue\n"), "{unit}");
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
    crate::threads::spawn(move || {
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

#[expect(
    clippy::disallowed_methods,
    reason = "the fixture is a git repository the test builds with git"
)]
fn git(rig: &Rig, home: &Path, dir: &Path, args: &[&str]) -> Result<String, Box<dyn Error>> {
    let out = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-C"])
        .arg(dir)
        .args(args)
        .env("HOME", home)
        .env("PATH", rig.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// The issue's done line: a host with no checkout gets one from a bundle, a lane claims on it,
/// a branch made there comes back with one fetch, and a file changed here is named, not sent.
#[test]
fn a_host_gets_a_checkout_from_a_bundle_and_its_branch_comes_back_with_one_fetch() -> TestResult {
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
    let repo = rig.dir.join("work/proj");
    std::fs::create_dir_all(&repo)?;
    let here = |args: &[&str]| git(&rig, &rig.home, &repo, args);
    here(&["init", "-q", "-b", "feature"])?;
    std::fs::write(repo.join("lib.txt"), "one\n")?;
    here(&["add", "lib.txt"])?;
    here(&["commit", "-qm", "one"])?;
    here(&["update-ref", "refs/remotes/origin/main", "HEAD"])?;
    here(&[
        "remote",
        "add",
        "origin",
        "https://me:SECRET-TOKEN@forge.example/apex/proj.git",
    ])?;
    std::fs::write(repo.join("draft.txt"), "unsent\n")?;

    let made = rig.yi_in(&repo, &["daemon", "checkout", "forge"])?;
    let text = said(&made);
    assert!(made.status.success(), "{text}");
    assert!(
        text.contains("draft.txt"),
        "the uncommitted file is not named: {text}"
    );
    let clone = rig.fake("remote/yi-work/proj");
    let there = |args: &[&str]| git(&rig, &rig.fake("remote"), &clone, args);
    assert_eq!(there(&["symbolic-ref", "--short", "HEAD"])?, "feature");
    assert_eq!(
        there(&["rev-parse", "refs/remotes/origin/main"])?,
        here(&["rev-parse", "HEAD"])?
    );
    assert_eq!(
        there(&["remote", "get-url", "origin"])?,
        "https://forge.example/apex/proj.git"
    );
    assert!(
        !clone.join("draft.txt").exists(),
        "an uncommitted file was sent"
    );
    let id = here(&["config", "--local", "yi.workspace"])?;
    let workspaces: serde_json::Value =
        serde_json::from_slice(&std::fs::read(rig.fake("remote/.yi/workspaces.json"))?)?;
    assert_eq!(
        workspaces[&id],
        json!(clone.display().to_string()),
        "{workspaces}"
    );

    let asked = yi_command(&rig.fake("remote"))
        .args(["ask", "--model", "faux/faux-1", "--lanes", "hi"])
        .current_dir(&clone)
        .output()?;
    assert!(
        asked.status.success(),
        "no lane claimed on the clone: {}",
        said(&asked)
    );
    let lanes = std::fs::read_dir(rig.fake("remote/.yi/lanes"))?.count();
    assert!(lanes > 0, "the run on the clone claimed no lane");

    there(&["switch", "-q", "-c", "yi/s1"])?;
    std::fs::write(clone.join("lib.txt"), "two\n")?;
    there(&["commit", "-qam", "two"])?;
    here(&["fetch", "-q", "forge", "yi/s1"])?;
    assert_eq!(
        here(&["rev-parse", "FETCH_HEAD"])?,
        there(&["rev-parse", "HEAD"])?
    );
    Ok(())
}
