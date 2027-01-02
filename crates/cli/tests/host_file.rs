//! `yi-host` as a person runs it on a new machine: the release executable under a second name,
//! with the service manager stood in by a script that starts the command its unit names.

use std::error::Error;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::plan_ops::streams as text;
use crate::reaped::Reaped;
use crate::scratch::Scratch;
use crate::serve_daemon::{DaemonClient, new_session, wait_until};
use crate::yi_bin::{bin, yi_command, yi_command_at};

type TestResult = Result<(), Box<dyn Error>>;

/// The service managers' stand-in: logs its words, and loading a unit starts `yi serve` with
/// `--relay` only where the unit on disk says so. Unloading it ends that process, as launchd and
/// systemd do, and waits for it. `loginctl` answers that lingering is off.
const MANAGER: &str = r#"#!/bin/sh
f="$(cd "$(dirname "$0")/.." && pwd)"; echo "$*" >> "$f/calls"
case "$*" in
"list yi.daemon") [ -f "$f/active" ] && echo '	"PID" = 1;'; exit ;;
*is-active*) [ -f "$f/active" ] && echo active; exit ;;
bootout*|*" stop yi.service")
  rm -f "$f/active"; p="$(cat "$f/daemon.pid" 2>/dev/null)" && kill "$p" 2>/dev/null \
    && while ps -o stat= -p "$p" | grep -q '^[^Z]'; do sleep 0.1; done ;;
bootstrap*|*"enable --now yi.service")
  relay=; cat "$HOME"/Library/LaunchAgents/*.plist "$HOME/.config/systemd/user/yi.service" 2>/dev/null \
    | grep -q -- --relay && relay=--relay
  "$HOME/.local/bin/yi" serve $relay </dev/null >/dev/null 2>&1 &
  echo $! > "$f/daemon.pid"; touch "$f/active" ;;
esac
"#;

fn stand_ins(scratch: &Scratch) -> Result<String, Box<dyn Error>> {
    let dir = scratch.join("bin");
    std::fs::create_dir_all(&dir)?;
    for name in ["launchctl", "systemctl", "loginctl"] {
        std::fs::write(dir.join(name), MANAGER)?;
        std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o755))?;
    }
    let path = std::env::var("PATH").unwrap_or_default();
    Ok(format!("{}:{path}", dir.display()))
}

fn host_file(scratch: &Scratch, name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let path = scratch.join("download").join(name);
    std::fs::create_dir_all(scratch.join("download"))?;
    // Incident: the CI runner's scratch dir is another device, where a hard link fails.
    std::fs::hard_link(bin(), &path).or_else(|_| std::fs::copy(bin(), &path).map(drop))?;
    Ok(path)
}

/// Stops the daemon the stand-in started, if it did.
struct Started(PathBuf);

impl Drop for Started {
    fn drop(&mut self) {
        if let Ok(pid) = std::fs::read_to_string(&self.0) {
            #[expect(
                clippy::disallowed_methods,
                reason = "the daemon was started by a stand-in script, so only its pid is known"
            )]
            let _ = std::process::Command::new("kill").arg(pid.trim()).status();
        }
    }
}

fn new_machine(scratch: &Scratch, name: &str, relay: &str) -> Result<PathBuf, Box<dyn Error>> {
    let home = scratch.join(name);
    std::fs::create_dir_all(home.join(".yi"))?;
    let config = format!(r#"{{"relay": {{"url": "{relay}"}}}}"#);
    std::fs::write(home.join(".yi/config.json"), config)?;
    Ok(home)
}

/// A real `yi relay` on a free port, and its address.
fn relay(scratch: &Scratch) -> Result<(Reaped, String), Box<dyn Error>> {
    let port = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port();
    let url = format!("127.0.0.1:{port}");
    let quiet = std::process::Stdio::null;
    let relay = yi_command(&new_machine(scratch, "relay", &url)?)
        .args(["relay", &url])
        .stdout(quiet())
        .stderr(quiet())
        .spawn()?;
    Ok((Reaped(relay), url))
}

/// The one unit `yi daemon send` writes too, so its status, upgrade and remove find this daemon.
fn unit(home: &Path) -> PathBuf {
    home.join(if cfg!(target_os = "macos") {
        "Library/LaunchAgents/yi.daemon.plist"
    } else {
        ".config/systemd/user/yi.service"
    })
}

#[test]
fn the_host_file_installs_itself_starts_the_daemon_and_shows_a_pairing_code() -> TestResult {
    let scratch = Scratch::new("yh-i")?;
    let (_relay, url) = relay(&scratch)?;
    let home = new_machine(&scratch, "home", &url)?;
    let _daemon = Started(scratch.join("daemon.pid"));
    let out = yi_command_at(&host_file(&scratch, "yi-host")?, &home)
        .env("PATH", stand_ins(&scratch)?)
        .output()?;
    let said = text(&out);
    assert!(out.status.success(), "{said}");
    assert_eq!(
        std::fs::read(home.join(".local/bin/yi"))?,
        std::fs::read(bin())?,
        "the copy is not the release"
    );
    assert!(
        said.contains(&format!("relay: waiting at {url} for paired laptops")),
        "{said}"
    );
    assert!(said.contains("On your Mac, run:  yi host pair"), "{said}");
    assert!(
        !said.contains("only on the home network"),
        "this machine's config names its own relay: {said}"
    );
    let unit = std::fs::read_to_string(unit(&home))?;
    assert!(unit.contains("--relay"), "{unit}");
    let code = said
        .lines()
        .find_map(|line| line.strip_prefix("Pairing code:  "))
        .and_then(|line| line.split_whitespace().next())
        .ok_or_else(|| format!("no code: {said}"))?;
    let paired = yi_command(&new_machine(&scratch, "laptop", &url)?)
        .args(["host", "pair", code])
        .output()?;
    let said = text(&paired);
    assert!(said.contains("Paired with "), "`{code}`: {said}");
    Ok(())
}

/// Dies when the daemon already here, started without `--relay`, keeps the socket and refuses the
/// code, or when a second service is left beside the one `yi daemon send` wrote.
#[test]
fn a_host_file_over_an_older_daemon_leaves_one_service_that_waits_at_the_relay() -> TestResult {
    let scratch = Scratch::new("yh-o")?;
    let (_relay, url) = relay(&scratch)?;
    let home = new_machine(&scratch, "home", &url)?;
    let unit = unit(&home);
    let units = unit.parent().ok_or("a unit has a folder")?;
    std::fs::create_dir_all(units)?;
    std::fs::write(&unit, "yi serve")?;
    let quiet = std::process::Stdio::null;
    let mut older = Reaped(
        yi_command(&home)
            .arg("serve")
            .stdin(quiet())
            .stdout(quiet())
            .stderr(quiet())
            .spawn()?,
    );
    let socket = home.join(".yi/daemon.sock");
    wait_until(Instant::now() + Duration::from_secs(30), || {
        Ok(std::os::unix::net::UnixStream::connect(&socket).is_ok())
    })?;
    std::fs::write(scratch.join("active"), "")?;
    let _daemon = Started(scratch.join("daemon.pid"));
    let out = yi_command_at(&host_file(&scratch, "yi-host")?, &home)
        .env("PATH", stand_ins(&scratch)?)
        .output()?;
    let said = text(&out);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("Pairing code:  "), "{said}");
    wait_until(Instant::now() + Duration::from_secs(30), || {
        Ok(older.0.try_wait()?.is_some())
    })?;
    let left: Vec<PathBuf> = std::fs::read_dir(units)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()?;
    assert_eq!(left, std::slice::from_ref(&unit));
    let calls = std::fs::read_to_string(scratch.join("calls"))?;
    let at = |words: [&str; 2]| words.iter().find_map(|word| calls.find(word));
    let stopped = at(["bootout", "stop yi.service"]);
    assert!(stopped.is_some(), "{calls}");
    assert!(stopped < at(["bootstrap", "enable --now"]), "{calls}");
    Ok(())
}

/// Run under the release page's own name for the file.
#[test]
fn a_host_file_that_cannot_reach_the_relay_says_so_and_shows_no_code() -> TestResult {
    let scratch = Scratch::new("yh-n")?;
    let home = new_machine(&scratch, "home", "127.0.0.1:9")?;
    let _daemon = Started(scratch.join("daemon.pid"));
    let name = "yi-host-9.9.9-aarch64-apple-darwin";
    let out = yi_command_at(&host_file(&scratch, name)?, &home)
        .env("PATH", stand_ins(&scratch)?)
        .output()?;
    let said = text(&out);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(
        said.contains("cannot reach the relay at 127.0.0.1:9"),
        "{said}"
    );
    assert!(said.contains("set `relay.url`"), "{said}");
    assert!(!said.contains("Pairing code"), "{said}");
    assert!(
        home.join(".local/bin/yi").is_file(),
        "the install did not land: {said}"
    );
    Ok(())
}

/// Dies when a second run cuts a turn the daemon is running, or cuts it without a word.
#[test]
fn a_host_file_run_again_during_a_turn_changes_nothing_until_the_turn_is_done() -> TestResult {
    let scratch = Scratch::new("yh-r")?;
    let (_relay, url) = relay(&scratch)?;
    let home = new_machine(&scratch, "home", &url)?;
    // A provider that takes the request and never answers holds the turn open.
    let silent = std::net::TcpListener::bind("127.0.0.1:0")?;
    let provider = json!({"baseUrl": format!("http://{}/v1", silent.local_addr()?), "apiKey": "silent",
        "models": [{"id": "m1", "contextWindow": 200_000, "maxTokens": 8000}]});
    let config = json!({"relay": {"url": url}, "kernel": {"prewarm": false},
        "models": {"primary": "silent/m1"}, "providers": {"silent": provider}});
    std::fs::write(home.join(".yi/config.json"), config.to_string())?;
    let _daemon = Started(scratch.join("daemon.pid"));
    let file = host_file(&scratch, "yi-host")?;
    let path = stand_ins(&scratch)?;
    let run = || yi_command_at(&file, &home).env("PATH", &path).output();
    let state = || -> Result<_, Box<dyn Error>> {
        let calls = std::fs::read_to_string(scratch.join("calls"))?;
        let yi = std::fs::metadata(home.join(".local/bin/yi"))?;
        Ok((calls, std::os::unix::fs::MetadataExt::ino(&yi)))
    };
    let first = run()?;
    assert!(first.status.success(), "{}", text(&first));
    let mut client = DaemonClient::connect(&home.join(".yi/daemon.sock"))?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let root = scratch.join("repo");
    std::fs::create_dir_all(&root)?;
    let session = new_session(&mut client, "n", &root)?;
    let params = json!({"sessionId": session, "prompt": [{"type": "text", "text": "wait"}]});
    client.send("p", "session/prompt", params)?;
    client.read_until(|frame| frame["params"]["update"]["state"] == "running")?;

    let before = state()?;
    let refused = run()?;
    let said = text(&refused);
    assert_eq!(refused.status.code(), Some(1), "{said}");
    assert!(said.contains(&format!("session {session}")), "{said}");
    assert!(said.contains("run yi-host again"), "{said}");
    assert_eq!(state()?, before, "the refused run changed the machine");

    client.send("c", "session/cancel", json!({"sessionId": session}))?;
    client.read_until(|frame| frame["params"]["update"]["state"] == "idle")?;
    let old = std::fs::read_to_string(scratch.join("daemon.pid"))?;
    let again = run()?;
    let said = text(&again);
    assert!(said.contains("Pairing code:  "), "{said}");
    assert_ne!(std::fs::read_to_string(scratch.join("daemon.pid"))?, old);
    Ok(())
}

/// Dies when a yi-host left on a USB stick since an older release takes this machine back to it.
#[test]
fn an_older_host_file_keeps_the_newer_yi_and_pairs_with_it() -> TestResult {
    let scratch = Scratch::new("yh-k")?;
    let (_relay, url) = relay(&scratch)?;
    let home = new_machine(&scratch, "home", &url)?;
    let installed = home.join(".local/bin/yi");
    std::fs::create_dir_all(home.join(".local/bin"))?;
    let newer = format!(
        "#!/bin/sh\n[ \"$1\" = --version ] && exec echo yi 99.0.0\nexec '{}' \"$@\"\n",
        bin().display()
    );
    std::fs::write(&installed, &newer)?;
    std::fs::set_permissions(&installed, std::fs::Permissions::from_mode(0o755))?;
    let _daemon = Started(scratch.join("daemon.pid"));
    let out = yi_command_at(&host_file(&scratch, "yi-host")?, &home)
        .env("PATH", stand_ins(&scratch)?)
        .output()?;
    let said = text(&out);
    assert!(
        std::fs::read(&installed)? == newer.as_bytes(),
        "the newer yi was replaced: {said}"
    );
    assert!(said.contains("Kept yi 99.0.0"), "{said}");
    assert!(said.contains("Pairing code:  "), "{said}");
    Ok(())
}

/// Dies when a run with no HOME installs under the current folder, or a failed copy leaves its
/// half beside the target.
#[test]
fn a_host_file_with_nowhere_to_install_says_why_and_leaves_nothing() -> TestResult {
    let scratch = Scratch::new("yh-w")?;
    let file = host_file(&scratch, "yi-host")?;
    let path = stand_ins(&scratch)?;
    let nowhere = scratch.join("nowhere");
    std::fs::create_dir_all(&nowhere)?;
    let out = yi_command_at(&file, &nowhere)
        .env("PATH", &path)
        .env_remove("HOME")
        .current_dir(&nowhere)
        .output()?;
    let said = text(&out);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("HOME is not set"), "{said}");
    assert_eq!(std::fs::read_dir(&nowhere)?.count(), 0, "{said}");

    let home = new_machine(&scratch, "home", "127.0.0.1:9")?;
    std::fs::create_dir_all(home.join(".local/bin/yi/taken"))?;
    let out = yi_command_at(&file, &home).env("PATH", &path).output()?;
    let said = text(&out);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("cannot install to"), "{said}");
    let left = std::fs::read_dir(home.join(".local/bin"))?.count();
    assert_eq!(left, 1, "the half copy is still there: {said}");
    Ok(())
}
