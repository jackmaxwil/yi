//! A daemon stopped the way a service manager or Ctrl-C stops one: SIGTERM or SIGINT settles its
//! workers and exits 0, and a second signal exits at once.
use std::error::Error;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::daemon::{spawn_daemon, spawn_daemon_from, spawn_daemon_with};
use crate::reaped::Reaped;
use crate::scratch::Scratch;
use crate::serve_daemon::{DaemonClient, new_session, wait_until, worker_pids};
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
pub(crate) fn ps(args: &[&str]) -> Result<String, Box<dyn Error>> {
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
    crate::threads::spawn(move || {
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

/// Dies with a daemon whose terminal closed taken for one somebody stopped: no client would
/// start it again.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn only_a_stop_somebody_asked_for_keeps_clients_from_starting_the_daemon() -> TestResult {
    for (name, marked) in [("TERM", true), ("HUP", false)] {
        let dir = Scratch::new(&format!("yi-serve-{name}-marker"))?;
        let home = dir.home()?;
        // The runner of this test may itself ignore SIGHUP, which a child inherits.
        let plain = "import os, signal, sys; signal.signal(signal.SIGHUP, signal.SIG_DFL); \
                     os.execv(sys.argv[1], sys.argv[1:])";
        let mut command = crate::yi_bin::yi_command_at(std::path::Path::new("python3"), &home);
        command.args(["-c", plain]);
        command.arg(crate::yi_bin::yi_command(&home).get_program());
        let (daemon, socket) = spawn_daemon_from(command, &dir, &home, &[])?;
        let mut daemon = Reaped(daemon);
        signal(&daemon.0.id().to_string(), name)?;
        let code = exit_within(&mut daemon.0, Duration::from_secs(10))?;
        assert_eq!(code, Some(0), "SIG{name} is a clean stop");
        assert!(
            !socket.exists(),
            "SIG{name}: the socket goes with the daemon"
        );
        let marker = yi_acp::daemon::stopped_marker(&socket);
        assert_eq!(marker.exists(), marked, "SIG{name}");
    }
    Ok(())
}

/// Another `yi serve` on the socket `spawn_daemon` used, as a client starts one.
fn another(dir: &Scratch, socket: &std::path::Path) -> Result<Reaped, Box<dyn Error>> {
    let mut command = crate::yi_bin::yi_command(&dir.home()?);
    command.arg("serve").arg("--socket").arg(socket);
    command.arg("--session-dir").arg(dir.join("sessions"));
    command.args(["--model", "faux/faux-1"]);
    let null = std::process::Stdio::null;
    Ok(Reaped(
        command
            .stdin(null())
            .stdout(null())
            .stderr(null())
            .spawn()?,
    ))
}

/// Dies with a client that comes while a daemon saves getting none: the new one found the old
/// one's socket still answering and left, and then the old one left too.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_client_that_comes_while_a_daemon_ends_gets_the_next_one() -> TestResult {
    let dir = Scratch::new("yi-serve-ending")?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let mut daemon = Reaped(daemon);
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    new_session(&mut client, "n", &root)?;
    let worker = worker_pids(&root)?.first().ok_or("no worker")?.clone();
    signal(&worker, "STOP")?;
    let outcome = (|| -> TestResult {
        signal(&daemon.0.id().to_string(), "TERM")?;
        let marker = yi_acp::daemon::stopped_marker(&socket);
        crate::serve_daemon::wait_until(Instant::now() + Duration::from_secs(10), || {
            Ok(marker.exists())
        })?;
        // Past the moment between the marker and the socket's end, and far inside the save.
        std::thread::sleep(Duration::from_millis(300));
        let mut next = another(&dir, &socket)?;
        std::thread::sleep(Duration::from_millis(500));
        assert!(daemon.0.try_wait()?.is_none(), "the first still saves");
        assert!(next.0.try_wait()?.is_none(), "the next one waits for it");
        signal(&worker, "KILL")?;
        assert_eq!(
            exit_within(&mut daemon.0, Duration::from_secs(10))?,
            Some(0)
        );
        let mut served = None;
        crate::serve_daemon::wait_until(Instant::now() + Duration::from_secs(10), || {
            served = DaemonClient::connect(&socket).ok();
            Ok(served.is_some())
        })?;
        let mut served = served.ok_or("nobody serves")?;
        let ps = served.request("ps", "_yi/ps", json!({}))?;
        assert_eq!(ps["result"]["pid"], json!(next.0.id()), "{ps}");
        let mut third = another(&dir, &socket)?;
        assert_eq!(exit_within(&mut third.0, Duration::from_secs(5))?, Some(0));
        Ok(())
    })();
    let _ = signal(&worker, "KILL");
    outcome
}

/// Dies with a daemon that ran out of files once running on and answering nobody after it.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_daemon_that_ran_out_of_files_answers_again_once_it_has_some() -> TestResult {
    let dir = Scratch::new("yi-serve-files")?;
    let home = dir.home()?;
    let mut command = crate::yi_bin::yi_command_at(std::path::Path::new("/bin/sh"), &home);
    command.args(["-c", "ulimit -n 40; exec \"$0\" \"$@\""]);
    command.arg(crate::yi_bin::yi_command(&home).get_program());
    let (daemon, socket) = spawn_daemon_from(command, &dir, &home, &["--model", "faux/faux-1"])?;
    let _daemon = Reaped(daemon);
    let many: Vec<_> = (0..60)
        .filter_map(|_| std::os::unix::net::UnixStream::connect(&socket).ok())
        .collect();
    assert!(many.len() > 40, "{} connected", many.len());
    std::thread::sleep(Duration::from_millis(500));
    drop(many);
    let mut client = DaemonClient::connect(&socket)?;
    let ps = client.request("ps", "_yi/ps", json!({}))?;
    assert!(ps["result"]["pid"].is_u64(), "{ps}");
    Ok(())
}

/// How long an idle worker, and after it an idle daemon, stays in these tests.
const SHORT: &str = "1500";

/// A daemon on a shortened wait; `first` goes ahead of the binary, as a service manager would.
fn short_lived(dir: &Scratch, first: &str) -> Result<(Reaped, PathBuf), Box<dyn Error>> {
    short_lived_in(&dir.home()?, dir, first)
}

fn short_lived_in(
    home: &Path,
    dir: &Scratch,
    first: &str,
) -> Result<(Reaped, PathBuf), Box<dyn Error>> {
    let mut command = crate::yi_bin::yi_command_at(Path::new("/bin/sh"), home);
    command.args(["-c", &format!("{first} exec \"$0\" \"$@\"")]);
    command.arg(crate::serve_handover::install(
        home,
        &crate::serve_handover::shipped(home),
    )?);
    command.env(yi_types::IDLE_UNLOAD_VAR, SHORT);
    let (daemon, socket) = spawn_daemon_from(command, dir, home, &["--model", "faux/faux-1"])?;
    Ok((Reaped(daemon), socket))
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

/// Dies with workers that outlive their use, a terminal's program or a session lost to a worker's
/// end, or a daemon left running with nothing to do after its last client.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn idle_workers_end_then_the_daemon_and_what_runs_is_kept() -> TestResult {
    let dir = Scratch::new("yi-serve-idle")?;
    let (mut daemon, socket) = short_lived(&dir, "")?;
    let pid = daemon.0.id();
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let mut opened = Vec::new();
    for n in 0..10 {
        let root = dir.join(format!("repo-{n}"));
        std::fs::create_dir_all(&root)?;
        let session = new_session(&mut client, &format!("n{n}"), &root)?;
        crate::serve_handover::prompt(&mut client, &format!("p{n}"), &session, "hello")?;
        opened.push((root, session));
    }
    let (root, shown) = opened.first().ok_or("no session")?;
    client.request(
        "o",
        "_yi/pty_open",
        json!({"sessionId": shown, "terminalId": "t"}),
    )?;
    let line = crate::serve_pty::base64(b"sleep 300 & echo $! > $PWD/pid; wait\n");
    let typed = json!({"sessionId": shown, "terminalId": "t", "data": line});
    client.request("t", "_yi/pty_input", typed)?;
    let mut program = String::new();
    wait_until(soon(), || {
        program = std::fs::read_to_string(root.join("pid")).unwrap_or_default();
        Ok(program.ends_with('\n'))
    })?;
    let program = program.trim();
    for (n, (_, session)) in opened.iter().enumerate() {
        let gone = client.request(
            &format!("d{n}"),
            "_yi/detach",
            json!({"sessionId": session}),
        )?;
        assert_eq!(gone["result"], json!({}), "{gone}");
    }
    let workers = || -> Result<usize, Box<dyn Error>> {
        let mut left = 0;
        for (root, _) in &opened {
            left += worker_pids(root)?.len();
        }
        Ok(left)
    };
    wait_until(soon(), || Ok(workers()? == 0))?;
    let listed = client.request("l", "session/list", json!({}))?.to_string();
    for (_, session) in &opened {
        assert!(listed.contains(session.as_str()), "{session}: {listed}");
    }
    assert!(
        alive(program),
        "the terminal's program went with the worker"
    );

    // A session whose worker ended loads again for whoever comes back to it.
    let resume = json!({"sessionId": shown, "cwd": root, "replayFrom": 0});
    client.send("r", "session/resume", resume)?;
    let seen = client.read_until(|frame| frame["id"] == "r")?;
    assert!(seen.iter().any(|frame| frame.to_string().contains("hello")));
    drop(client);
    wait_until(soon(), || Ok(workers()? == 0))?;
    std::thread::sleep(Duration::from_secs(4));
    assert!(daemon.0.try_wait()?.is_none(), "it left a running program");
    let mut asks = DaemonClient::connect(&socket)?;
    let ps = asks.request("ps", "_yi/ps", json!({}))?;
    assert_eq!(
        ps["result"]["keeps"],
        json!(["1 terminal(s) running a program"])
    );
    drop(asks);

    signal(program, "KILL")?;
    assert_eq!(
        exit_within(&mut daemon.0, Duration::from_secs(30))?,
        Some(0)
    );
    assert!(!socket.exists() && !yi_acp::daemon::stopped_marker(&socket).exists());
    assert_eq!(descendants(pid)?, Vec::<String>::new());
    Ok(())
}

/// Dies with a job lost to a daemon that left before the job was due.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_job_due_tomorrow_keeps_the_daemon() -> TestResult {
    let dir = Scratch::new("yi-serve-owed")?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let (mut daemon, socket) = short_lived(&dir, "")?;
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "n", &root)?;
    let job = json!({"sessionId": session, "line": "heartbeat every 24h check the build"});
    let armed = client.request("h", "_yi/slash", job)?;
    assert!(armed.get("result").is_some(), "{armed}");
    drop(client);
    std::thread::sleep(Duration::from_secs(8));
    assert!(daemon.0.try_wait()?.is_none(), "it left with a job to run");
    let mut asks = DaemonClient::connect(&socket)?;
    let ps = asks.request("ps", "_yi/ps", json!({}))?;
    let keeps = ps["result"]["keeps"].to_string();
    assert!(keeps.contains(&session), "{ps}");
    let halt = json!({"sessionId": session, "line": "heartbeat clear"});
    asks.request("c", "_yi/slash", halt)?;
    drop(asks);
    assert_eq!(
        exit_within(&mut daemon.0, Duration::from_secs(30))?,
        Some(0)
    );
    Ok(())
}

/// Dies with a request nobody reads: with no daemon running, the one that mails a stopped session
/// starts it, unless a person stopped the daemon.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_request_to_a_stopped_session_starts_a_daemon() -> TestResult {
    let dir = Scratch::new("yi-serve-mailed")?;
    let (home, repo) = (dir.home()?, dir.join("repo"));
    std::fs::create_dir_all(&repo)?;
    let sleeper = crate::serve_daemon::mailed_session(&dir.join("sessions"), &repo)?;
    let socket = home.join("d.sock");
    let _stopped = crate::serve_handover::Stopped(socket.clone());
    let mut command = crate::yi_bin::yi_command(&home);
    command.env(yi_types::IDLE_UNLOAD_VAR, SHORT);
    let at = socket.display().to_string();
    let model = ["--model", "faux/faux-1", "--socket", &at];
    let mut asker = crate::acp_protocol::AcpClient::spawn_in(command, &dir, &model)?;
    asker.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let new = asker.request("n", "session/new", json!({"cwd": repo}))?;
    let session = new
        .last()
        .and_then(|frame| frame["result"]["sessionId"].as_str());
    let session = session
        .ok_or_else(|| format!("no session: {new:?}"))?
        .to_owned();
    let mut mail = |n: &str| {
        let payload = json!({"target": format!("history://{sleeper}"), "message": "is it green?",
            "kind": "request"});
        asker.ask_session(
            n,
            "_yi/host",
            &session,
            json!({"verb": "agent_message.send", "payload": payload}),
        )
    };
    std::fs::write(yi_acp::daemon::stopped_marker(&socket), b"")?;
    let sent = mail("m1")?;
    assert!(sent.get("result").is_some(), "{sent}");
    std::thread::sleep(Duration::from_secs(1));
    assert!(!socket.exists(), "it started what a person stopped");
    std::fs::remove_file(yi_acp::daemon::stopped_marker(&socket))?;
    mail("m2")?;
    wait_until(soon(), || Ok(!worker_pids(&repo)?.is_empty()))?;
    // Read, answered by nobody, and left: the daemon goes again on its own.
    wait_until(soon() + Duration::from_secs(60), || Ok(!socket.exists()))?;
    Ok(())
}

/// The lines a relay was dialed on that their other end still holds.
fn held(relay: &std::net::TcpListener) -> Result<usize, Box<dyn Error>> {
    relay.set_nonblocking(true)?;
    let mut lines: Vec<_> = std::iter::from_fn(|| relay.accept().ok()).collect();
    std::thread::sleep(Duration::from_secs(1));
    for (line, _) in &lines {
        line.set_nonblocking(true)?;
    }
    lines.retain_mut(|(line, _)| {
        let read = std::io::copy(line, &mut std::io::sink());
        read.is_err_and(|error| error.kind() == std::io::ErrorKind::WouldBlock)
    });
    Ok(lines.len())
}

/// Dies with a service manager that loses its process to an upgrade, and starts a daemon every ten
/// seconds beside the one that serves: the first stays, passes a stop on, and is a failure only
/// once no daemon answers.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn the_process_a_service_started_stays_for_the_daemon_after_it() -> TestResult {
    for stopped in [true, false] {
        let dir = Scratch::new("yi-serve-service")?;
        let home = dir.home()?;
        let dialed = std::net::TcpListener::bind("127.0.0.1:0")?;
        let relay =
            json!({"relay": {"url": dialed.local_addr()?.to_string(), "listen": "127.0.0.1:0"}});
        std::fs::create_dir_all(home.join(".yi"))?;
        std::fs::write(home.join(".yi/config.json"), relay.to_string())?;
        let (mut first, socket) = short_lived_in(&home, &dir, "SYSTEMD_EXEC_PID=$$")?;
        let _stopped = crate::serve_handover::Stopped(socket.clone());
        std::thread::sleep(Duration::from_secs(4));
        assert!(
            first.0.try_wait()?.is_none(),
            "a service left for being idle"
        );
        let release = dir.join("release-yi");
        std::fs::copy(crate::serve_handover::shipped(&home), &release)?;
        crate::serve_handover::install(&home, &release)?;
        let mut stale = DaemonClient::connect(&socket)?;
        let _handed_over = stale.request("i", "initialize", json!({"protocolVersion": 2}));
        let mut fresh = crate::serve_handover::reconnect(&socket)?;
        let ps = fresh.request("ps", "_yi/ps", json!({}))?;
        let next = ps["result"]["pid"].as_u64().ok_or("no pid")?.to_string();
        assert_ne!(next, first.0.id().to_string());
        assert_eq!(ps["result"]["stays"], "a service runs it", "{ps}");
        drop((stale, fresh));
        std::thread::sleep(Duration::from_secs(4));
        assert!(first.0.try_wait()?.is_none() && alive(&next));
        match stopped {
            true => {
                signal(&first.0.id().to_string(), "TERM")?;
                assert_eq!(exit_within(&mut first.0, Duration::from_secs(20))?, Some(0));
                assert!(!alive(&next), "the stop was not passed on");
                assert!(yi_acp::daemon::stopped_marker(&socket).exists());
            }
            false => {
                signal(&next, "KILL")?;
                let still = held(&dialed)?;
                assert_eq!(still, 0, "it answers what comes over the relay");
                assert_eq!(exit_within(&mut first.0, Duration::from_secs(60))?, Some(1));
            }
        }
    }
    Ok(())
}
