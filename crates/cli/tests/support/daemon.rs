use std::error::Error;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use crate::yi_bin::yi_command;

/// Incident: a daemon on the real HOME started the owner's real classifier sidecar.
pub fn spawn_daemon(dir: &Path) -> Result<(Child, PathBuf), Box<dyn Error>> {
    let home = dir.join("home");
    std::fs::create_dir_all(&home)?;
    spawn_daemon_in(dir, &home)
}

pub fn spawn_daemon_in(dir: &Path, home: &Path) -> Result<(Child, PathBuf), Box<dyn Error>> {
    spawn_daemon_with(dir, home, &["--model", "faux/faux-1"])
}

pub fn spawn_daemon_with(
    dir: &Path,
    home: &Path,
    flags: &[&str],
) -> Result<(Child, PathBuf), Box<dyn Error>> {
    let socket = dir.join("yi.sock");
    let child = yi_command(home)
        .args([
            "serve",
            "--socket",
            &socket.display().to_string(),
            "--session-dir",
            &dir.join("sessions").display().to_string(),
        ])
        .args(flags)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env("HOME", home)
        .env_remove("LAYA_API_KEY")
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    // Incident: the socket file exists between bind() and listen(), and a
    // connect in that gap is refused; under load the gap outlasted the poll.
    while UnixStream::connect(&socket).is_err() {
        if Instant::now() > deadline {
            return Err("daemon socket never accepted a connection".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok((child, socket))
}

/// Kills the daemon however the test ends; an assert that panics skips a trailing kill.
pub struct Reaped(pub Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
