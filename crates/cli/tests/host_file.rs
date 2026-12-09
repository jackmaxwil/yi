//! `yi-host` as a person runs it on a new machine: the release executable under a second name,
//! with the service manager stood in by a script that starts the command its unit names.

use std::error::Error;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use crate::plan_ops::streams as text;
use crate::scratch::Scratch;
use crate::yi_bin::{bin, yi_command, yi_command_at};

type TestResult = Result<(), Box<dyn Error>>;

/// A PATH holding `launchctl` and `systemctl` stand-ins: each logs its argv to `calls`, and the
/// one that loads the unit starts `yi serve --relay` from the install, its pid in `daemon.pid`.
fn stand_ins(scratch: &Scratch) -> Result<String, Box<dyn Error>> {
    let dir = scratch.join("bin");
    std::fs::create_dir_all(&dir)?;
    let (calls, pid) = (scratch.join("calls"), scratch.join("daemon.pid"));
    for name in ["launchctl", "systemctl"] {
        let script = format!(
            "#!/bin/sh\necho \"{name} $*\" >> '{}'\ncase \"$*\" in *bootstrap*|*enable*)\n  \"$HOME/.local/bin/yi\" serve --relay </dev/null >/dev/null 2>&1 &\n  echo $! > '{}' ;;\nesac\n",
            calls.display(),
            pid.display()
        );
        std::fs::write(dir.join(name), script)?;
        std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(format!("{}:/usr/bin:/bin", dir.display()))
}

fn host_file(scratch: &Scratch) -> Result<PathBuf, Box<dyn Error>> {
    let path = scratch.join("download/yi-host");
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

fn new_machine(scratch: &Scratch, relay: &str) -> Result<PathBuf, Box<dyn Error>> {
    let home = scratch.join("home");
    std::fs::create_dir_all(home.join(".yi"))?;
    let config = format!(r#"{{"relay": {{"url": "{relay}"}}}}"#);
    std::fs::write(home.join(".yi/config.json"), config)?;
    Ok(home)
}

#[test]
fn the_host_file_installs_itself_starts_the_daemon_and_shows_a_pairing_code() -> TestResult {
    let scratch = Scratch::new("yh-i")?;
    let port = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port();
    let url = format!("127.0.0.1:{port}");
    let home = new_machine(&scratch, &url)?;
    let quiet = std::process::Stdio::null;
    let relay = yi_command(&home)
        .args(["relay", &url])
        .stdout(quiet())
        .stderr(quiet())
        .spawn()?;
    let _relay = crate::reaped::Reaped(relay);
    let _daemon = Started(scratch.join("daemon.pid"));
    let out = yi_command_at(&host_file(&scratch)?, &home)
        .env("PATH", stand_ins(&scratch)?)
        .output()?;
    let said = text(&out);
    assert!(out.status.success(), "{said}");
    let installed = home.join(".local/bin/yi");
    assert_eq!(
        std::fs::read(&installed)?,
        std::fs::read(bin())?,
        "the copy is not the release"
    );
    assert!(
        said.contains(&format!("relay: waiting at {url} for paired laptops")),
        "{said}"
    );
    let code = said
        .lines()
        .find_map(|line| line.strip_prefix("Pairing code:  "));
    assert!(code.is_some_and(|code| code.len() > 18), "{said}");
    assert!(said.contains("On your Mac, run:  yi host pair"), "{said}");
    let calls = std::fs::read_to_string(scratch.join("calls"))?;
    let unit = if cfg!(target_os = "macos") {
        assert!(calls.contains("launchctl bootstrap gui/"), "{calls}");
        std::fs::read_to_string(home.join("Library/LaunchAgents/dev.yi.daemon.plist"))?
    } else {
        assert!(
            calls.contains("systemctl --user enable --now yi.service"),
            "{calls}"
        );
        std::fs::read_to_string(home.join(".config/systemd/user/yi.service"))?
    };
    assert!(unit.contains(&*installed.to_string_lossy()), "{unit}");
    assert!(unit.contains("serve") && unit.contains("--relay"), "{unit}");
    Ok(())
}

#[test]
fn a_host_file_that_cannot_reach_the_relay_says_so_and_shows_no_code() -> TestResult {
    let scratch = Scratch::new("yh-n")?;
    let home = new_machine(&scratch, "127.0.0.1:9")?;
    let _daemon = Started(scratch.join("daemon.pid"));
    let out = yi_command_at(&host_file(&scratch)?, &home)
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
