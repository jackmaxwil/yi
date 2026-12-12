//! Bare `yi` and `yi --on HOST` with a binding: the console joins the checkout's home and opens in
//! the home's own checkout. The home is a local daemon reached by an `ssh` script running `yi attach`.
use std::error::Error;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

use serde_json::Value;

use crate::daemon::spawn_daemon;
use crate::scratch::Scratch;
use crate::yi_bin::{bin, yi_command};

type TestResult = Result<(), Box<dyn Error>>;

const ORIGIN: &str = "https://example.invalid/yi.git";
const QUIT: &str = "wait-frame 8000 no sessions for this root\nquit\n";

struct Rig {
    dir: Scratch,
    /// The daemon's HOME, which holds its `workspaces.json`.
    host_home: PathBuf,
    laptop: PathBuf,
    path: String,
    _daemon: crate::reaped::Reaped,
}

fn git(dir: &Path, args: &[&str]) -> Result<String, Box<dyn Error>> {
    let output = yi_tools::keyless_command("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned().into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn repo(path: &Path, origin: bool) -> Result<(), Box<dyn Error>> {
    std::fs::create_dir_all(path)?;
    git(path, &["init", "-q"])?;
    if origin {
        git(path, &["remote", "add", "origin", ORIGIN])?;
    }
    let identity = ["-c", "user.name=t", "-c", "user.email=t@t"];
    git(
        path,
        &[
            &identity[..],
            &["commit", "-q", "--allow-empty", "-m", "first"],
        ]
        .concat(),
    )?;
    Ok(())
}

fn rig(tag: &str) -> Result<Rig, Box<dyn Error>> {
    let dir = Scratch::new(&format!("yi-bind-remote-{tag}"))?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let tools = dir.join("bin");
    std::fs::create_dir_all(&tools)?;
    let ssh = tools.join("ssh");
    std::fs::write(
        &ssh,
        format!(
            "#!/bin/sh\nexec env HOME='{}' '{}' attach --socket '{}'\n",
            dir.join("home").display(),
            bin().display(),
            socket.display()
        ),
    )?;
    std::fs::set_permissions(&ssh, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    let path = format!(
        "{}:{}",
        tools.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let laptop = dir.join("laptop");
    std::fs::create_dir_all(laptop.join(".yi"))?;
    std::fs::write(
        laptop.join(".yi/config.json"),
        r#"{"kernel":{"prewarm":false}}"#,
    )?;
    Ok(Rig {
        host_home: dir.join("home"),
        laptop,
        path,
        dir,
        _daemon: crate::reaped::Reaped(daemon),
    })
}

/// `yi bind local` run on the host in `checkout`: the host's daemon is now its home.
fn host_bind(rig: &Rig, checkout: &Path) -> Result<String, Box<dyn Error>> {
    let bound = yi_command(&rig.host_home)
        .args(["bind", "local"])
        .current_dir(checkout)
        .output()?;
    assert!(
        bound.status.success(),
        "{}",
        String::from_utf8_lossy(&bound.stderr)
    );
    git(checkout, &["config", "--local", "yi.workspace"])
}

/// A headless console in `cwd` on the laptop, `answer` on its stdin, `keys` as its drive.
fn console(
    rig: &Rig,
    cwd: &Path,
    flags: &[&str],
    answer: &str,
    keys: &str,
) -> Result<Output, Box<dyn Error>> {
    let script = rig.dir.join("drive.keys");
    std::fs::write(&script, keys)?;
    let mut child = yi_command(&rig.laptop)
        .args(["console", "--headless"])
        .args(flags)
        .arg("--keys")
        .arg(&script)
        .current_dir(cwd)
        .env("PATH", &rig.path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(answer.as_bytes())?;
    }
    Ok(child.wait_with_output()?)
}

/// The `cwd` in the header of the one session the host's daemon saved.
fn session_cwd(rig: &Rig) -> Result<String, Box<dyn Error>> {
    let text = crate::session_files::first_session_text(&rig.dir.join("sessions"))?;
    let header: Value = serde_json::from_str(text.lines().next().ok_or("an empty session")?)?;
    Ok(header["cwd"]
        .as_str()
        .ok_or("a header with no cwd")?
        .to_owned())
}

/// Dies with bare `yi` refusing a bound checkout, dialing this machine's socket, or opening in
/// the laptop's path: with no flag the console reaches the home and runs in the home's tree.
#[test]
fn bare_yi_in_a_bound_checkout_joins_its_home_in_the_homes_checkout() -> TestResult {
    let rig = rig("bare")?;
    let (there, here) = (rig.dir.join("host-yi"), rig.dir.join("laptop-yi"));
    repo(&there, true)?;
    repo(&here, true)?;
    let id = host_bind(&rig, &there)?;
    let bound = yi_command(&rig.laptop)
        .args(["bind", "forge", &id])
        .current_dir(&here)
        .output()?;
    assert!(
        bound.status.success(),
        "{}",
        String::from_utf8_lossy(&bound.stderr)
    );
    let keys = "wait-frame 8000 no sessions for this root\nkey alt-n\nwait-frame 8000 untitled\n\
        type hello home\nkey enter\nwait-frame 15000 faux:\nwait-idle 15000\nquit\n";
    let ran = console(&rig, &here, &[], "", keys)?;
    let stderr = String::from_utf8_lossy(&ran.stderr);
    assert_eq!(ran.status.code(), Some(0), "{stderr}");
    assert!(
        !stderr.contains("[y/N]"),
        "a bound checkout asked: {stderr}"
    );
    assert_eq!(session_cwd(&rig)?, there.display().to_string());
    Ok(())
}

/// Dies with a matching origin binding silently, asking twice, or a yes minting a new id: the
/// first `--on` asks once, a no is kept, and a yes in another clone adopts the home's id.
#[ignore = "tier-2 journey: `just journeys`"]
#[test]
fn a_matching_origin_proposes_once_and_binds_only_on_yes() -> TestResult {
    let rig = rig("origin")?;
    let there = rig.dir.join("host-yi");
    repo(&there, true)?;
    let id = host_bind(&rig, &there)?;
    let declined = rig.dir.join("clone-no");
    repo(&declined, true)?;
    let first = console(&rig, &declined, &["--on", "forge"], "n\n", QUIT)?;
    let stderr = String::from_utf8_lossy(&first.stderr);
    let offer = format!(
        "forge has a checkout of this repository at {}",
        there.display()
    );
    assert!(stderr.contains(&offer), "{stderr}");
    let refusal = "forge has no checkout for this workspace; name it once: yi --on forge --cwd <its path on forge>";
    assert!(stderr.contains(refusal), "{stderr}");
    assert_eq!(first.status.code(), Some(2), "{stderr}");
    let again = console(&rig, &declined, &["--on", "forge"], "y\n", QUIT)?;
    let stderr = String::from_utf8_lossy(&again.stderr);
    assert!(!stderr.contains("[y/N]"), "asked a second time: {stderr}");
    assert_ne!(git(&declined, &["config", "--local", "yi.workspace"])?, id);

    let accepted = rig.dir.join("clone-yes");
    repo(&accepted, true)?;
    let joined = console(&rig, &accepted, &["--on", "forge"], "y\n", QUIT)?;
    let stderr = String::from_utf8_lossy(&joined.stderr);
    assert_eq!(joined.status.code(), Some(0), "{stderr}");
    assert_eq!(git(&accepted, &["config", "--local", "yi.workspace"])?, id);
    Ok(())
}

/// Dies with `--on HOST --cwd PATH` binding without asking, or binding the laptop without telling
/// the home: a yes on first use maps the new id to PATH in the home's `workspaces.json` too.
#[test]
fn a_first_on_with_a_path_binds_both_sides_after_one_question() -> TestResult {
    let rig = rig("first")?;
    let (there, here) = (rig.dir.join("host-notes"), rig.dir.join("laptop-notes"));
    repo(&there, false)?;
    repo(&here, false)?;
    let shown = there.display().to_string();
    let ran = console(
        &rig,
        &here,
        &["--on", "forge", "--cwd", &shown],
        "y\n",
        QUIT,
    )?;
    let stderr = String::from_utf8_lossy(&ran.stderr);
    assert_eq!(ran.status.code(), Some(0), "{stderr}");
    let asked = format!("Bind this checkout to {shown} on forge? [y/N]");
    assert!(stderr.contains(&asked), "{stderr}");
    let id = git(&here, &["config", "--local", "yi.workspace"])?;
    assert_eq!(git(&there, &["config", "--local", "yi.workspace"])?, id);
    let placed = std::fs::read_to_string(rig.host_home.join(".yi/workspaces.json"))?;
    let placed: Value = serde_json::from_str(&placed)?;
    assert_eq!(placed[&id], Value::from(shown));
    let bindings = std::fs::read_to_string(rig.laptop.join(".yi/bindings.json"))?;
    let bindings: Value = serde_json::from_str(&bindings)?;
    assert_eq!(bindings[&id], Value::from("forge"));
    Ok(())
}

/// Dies with an older daemon's refusal shown as a hang or a bare "unknown sessionId": the client
/// names the missing method and the command that updates the home.
#[test]
fn a_home_too_old_to_list_its_checkouts_is_named_with_its_update() -> TestResult {
    let dir = Scratch::new("yi-bind-remote-old")?;
    let tools = dir.join("bin");
    std::fs::create_dir_all(&tools)?;
    let old =
        r#"{"jsonrpc":"2.0","id":"ask","error":{"code":-32602,"message":"unknown sessionId"}}"#;
    let ssh = tools.join("ssh");
    std::fs::write(&ssh, format!("#!/bin/sh\nread line\necho '{old}'\n"))?;
    std::fs::set_permissions(&ssh, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    let here = dir.join("laptop-yi");
    std::fs::create_dir_all(&here)?;
    let path = format!(
        "{}:{}",
        tools.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let ran = yi_command(&dir.home()?)
        .args([
            "console",
            "--headless",
            "--on",
            "forge",
            "--keys",
            "/dev/null",
        ])
        .current_dir(&here)
        .env("PATH", path)
        .stdin(Stdio::null())
        .output()?;
    let stderr = String::from_utf8_lossy(&ran.stderr);
    assert_eq!(ran.status.code(), Some(2), "{stderr}");
    let named = "forge did not list its checkouts (unknown sessionId); a daemon older than this yi \
        has no _yi/workspaces: ssh forge yi update";
    assert!(stderr.contains(named), "{stderr}");
    Ok(())
}
