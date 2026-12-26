use std::error::Error;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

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
    spawn_daemon_from(crate::yi_bin::yi_command(home), dir, home, flags)
}

/// A server started by `command`, which may name a copy of the binary where an install puts it.
pub fn spawn_daemon_from(
    mut command: std::process::Command,
    dir: &Path,
    home: &Path,
    flags: &[&str],
) -> Result<(Child, PathBuf), Box<dyn Error>> {
    let socket = crate::scratch::unix_socket(dir, "yi.sock");
    let mut child = command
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
    // Incident: twelve concurrent starts took 10.4 s; a 5 s wait failed a live daemon.
    let deadline = Instant::now() + Duration::from_secs(30);
    // Incident: the socket file exists between bind() and listen(), and a
    // connect in that gap is refused; under load the gap outlasted the poll.
    while UnixStream::connect(&socket).is_err() {
        if let Some(status) = child.try_wait()? {
            return Err(format!("daemon exited {status} before the socket accepted").into());
        }
        if Instant::now() > deadline {
            drop(crate::reaped::Reaped(child));
            return Err("daemon socket never accepted a connection".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok((child, socket))
}
