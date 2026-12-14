//! A daemon stopped the way a service manager or Ctrl-C stops one: SIGTERM or SIGINT settles its
//! workers and exits 0, and a second signal exits at once.
use std::error::Error;
use std::net::TcpListener;
use std::process::{Child, Command};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::daemon::{spawn_daemon, spawn_daemon_with};
use crate::reaped::Reaped;
use crate::scratch::Scratch;
use crate::serve_daemon::{DaemonClient, new_session, worker_pids};
use crate::session_files::session_files;

type TestResult = Result<(), Box<dyn Error>>;

#[expect(
    clippy::disallowed_methods,
    reason = "the test signals a yi process it started, as a service manager would"
)]
pub(crate) fn signal(pid: &str, name: &str) -> TestResult {
    let sent = Command::new("kill")
        .args([&format!("-{name}"), pid])
        .status()?;
    if !sent.success() {
        return Err(format!("kill -{name} {pid} failed").into());
    }
    Ok(())
}

/// The exit code once `child` ends inside `limit`.
pub(crate) fn exit_within(
    child: &mut Child,
    limit: Duration,
) -> Result<Option<i32>, Box<dyn Error>> {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.code());
        }
        if Instant::now() > deadline {
            return Err(format!("still running {limit:?} later").into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "a worker's own children are only visible through the process table"
)]
fn ps(args: &[&str]) -> Result<String, Box<dyn Error>> {
    let out = Command::new("ps").args(args).output()?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Every process below `pid`, the daemon's workers and whatever they started.
fn descendants(pid: u32) -> Result<Vec<String>, Box<dyn Error>> {
    let table = ps(&["-A", "-o", "pid=,ppid="])?;
    let rows: Vec<(&str, &str)> = table
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            Some((words.next()?, words.next()?))
        })
        .collect();
    let mut found = vec![pid.to_string()];
    let mut at = 0;
    while let Some(parent) = found.get(at).cloned() {
        let children = rows.iter().filter(|(_, ppid)| *ppid == parent);
        found.extend(children.map(|(child, _)| (*child).to_owned()));
        at += 1;
    }
    Ok(found.into_iter().skip(1).collect())
}

/// Invariant: a zombie counts as gone, since the forge container's pid 1 never reaps one.
pub(crate) fn alive(pid: &str) -> bool {
    let stat = ps(&["-o", "stat=", "-p", pid]).unwrap_or_default();
    let stat = stat.trim();
    !stat.is_empty() && !stat.starts_with('Z')
}

/// A model server that takes every request and never answers it, so a turn stays mid-stream.
fn silent_gateway() -> Result<(u16, Receiver<()>), Box<dyn Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let (asked, heard) = channel();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in listener.incoming().flatten() {
            held.push(stream);
            if asked.send(()).is_err() {
                break;
            }
        }
    });
    Ok((port, heard))
}

/// Dies with a service stop that is a kill: the daemon must exit 0 inside its settle limit, leave
/// no process behind, and leave the session file whole.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_sigterm_mid_turn_settles_the_daemon_and_exits_0() -> TestResult {
    let dir = Scratch::new("yi-serve-sigterm")?;
    let (home, root) = (dir.join("home"), dir.join("repo"));
    std::fs::create_dir_all(&root)?;
    let (port, heard) = silent_gateway()?;
    crate::gateway::use_gateway(&home, port)?;
    let (daemon, socket) = spawn_daemon_with(&dir, &home, &["--model", "localgw/m1"])?;
    let mut daemon = Reaped(daemon);
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "n", &root)?;
    let text = "a turn the model never answers";
    let prompt = json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]});
    client.send("p", "session/prompt", prompt)?;
    heard.recv_timeout(Duration::from_secs(30))?;
    let below = descendants(daemon.0.id())?;
    if below.is_empty() {
        return Err("the daemon runs no worker to settle".into());
    }
    signal(&daemon.0.id().to_string(), "TERM")?;
    // Inside the daemon's 15 s settle limit: a worker that hung would be killed at it, not settled.
    let code = exit_within(&mut daemon.0, Duration::from_secs(10))?;
    assert_eq!(code, Some(0), "the first SIGTERM is a clean stop");
    assert!(!socket.exists(), "the socket goes with the daemon");
    let left: Vec<&String> = below.iter().filter(|pid| alive(pid)).collect();
    assert!(left.is_empty(), "processes left behind: {left:?}");
    let files = session_files(&dir.join("sessions"))?;
    let stored = files.first().ok_or("no session file")?;
    let lines = std::fs::read_to_string(stored)?;
    let entries: Vec<Value> = lines
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    assert_eq!(entries.first().map(|e| &e["kind"]), Some(&json!("header")));
    assert!(lines.contains(text), "the prompt is stored: {lines}");
    Ok(())
}

/// Dies with a second signal that waits out the settle limit: a stopped worker holds the first
/// stop open, and the second SIGTERM must end the daemon and that worker at once.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_second_sigterm_stops_a_settling_daemon_at_once() -> TestResult {
    stopped_twice("TERM", 128 + 15)
}

/// Dies with Ctrl-C left at its default kill: the first SIGINT must settle like SIGTERM, the
/// second must end the wait.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_second_sigint_stops_a_settling_daemon_at_once() -> TestResult {
    stopped_twice("INT", 128 + 2)
}

fn stopped_twice(name: &str, forced: i32) -> TestResult {
    let dir = Scratch::new(&format!("yi-serve-{name}-twice"))?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let mut daemon = Reaped(daemon);
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    new_session(&mut client, "n", &root)?;
    let workers = worker_pids(&root)?;
    let worker = workers.first().ok_or("no worker")?.clone();
    signal(&worker, "STOP")?;
    let outcome = (|| -> TestResult {
        let pid = daemon.0.id().to_string();
        signal(&pid, name)?;
        std::thread::sleep(Duration::from_millis(500));
        if daemon.0.try_wait()?.is_some() {
            return Err(format!("the first SIG{name} must wait for the worker to settle").into());
        }
        signal(&pid, name)?;
        let code = exit_within(&mut daemon.0, Duration::from_secs(2))?;
        assert_eq!(
            code,
            Some(forced),
            "a forced stop says which signal forced it"
        );
        assert!(!alive(&worker), "the stopped worker is killed, not left");
        Ok(())
    })();
    let _ = signal(&worker, "KILL");
    outcome
}
