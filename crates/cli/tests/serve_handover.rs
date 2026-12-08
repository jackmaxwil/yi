//! A server whose installed file was replaced hands its socket to a successor started from that
//! file; the sessions load again from disk, and a successor that cannot serve leaves it serving.
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::daemon::spawn_daemon_from;
use crate::reaped::Reaped;
use crate::scratch::Scratch;
use crate::serve_daemon::{DaemonClient, new_session, wait_until, worker_pids};
use crate::yi_bin::yi_command_at;

type TestResult = Result<(), Box<dyn Error>>;

/// The binary under test, by the helper that pins a HOME.
fn shipped(home: &Path) -> PathBuf {
    PathBuf::from(crate::yi_bin::yi_command(home).get_program())
}

/// A link where the filesystem allows it, since the debug binary is over 100 MB.
fn link_or_copy(from: &Path, to: &Path) -> Result<(), Box<dyn Error>> {
    if std::fs::hard_link(from, to).is_err() {
        std::fs::copy(from, to)?;
    }
    Ok(())
}

/// Installs `from` at `~/.local/bin/yi` by rename, as `yi update` does: a new file at the same
/// path, which is what makes a server started from the old one stale.
fn install(home: &Path, from: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let bin = home.join(".local/bin");
    std::fs::create_dir_all(&bin)?;
    let staged = bin.join(".yi-new");
    link_or_copy(from, &staged)?;
    let installed = bin.join("yi");
    std::fs::rename(&staged, &installed)?;
    Ok(installed)
}

/// A new install that runs the shipped binary for the commands `serves` matches and exits 3 for
/// the rest, `--version` always passing: a release the probe cannot tell from a good one.
fn install_script(home: &Path, dir: &Path, serves: &str) -> Result<(), Box<dyn Error>> {
    let script = dir.join("new-yi");
    let bin = shipped(home);
    let bin = bin.display();
    let body = format!(
        "#!/bin/sh\ncase \"$1\" in --version|{serves}) exec '{bin}' \"$@\";; esac\nexit 3\n"
    );
    std::fs::write(&script, body)?;
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    install(home, &script)?;
    Ok(())
}

/// Whichever server holds the socket when the test ends is killed: a successor is in its own
/// process group and is not the child the test spawned; its workers exit with its pipes.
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

fn idle(frame: &Value) -> bool {
    frame["params"]["update"]["state"] == "idle"
}

fn chunk(frame: &Value) -> bool {
    frame["method"] == "session/update"
        && frame["params"]["update"]["sessionUpdate"] == "agent_message_chunk"
}

fn prompt(client: &mut DaemonClient, id: &str, session: &str, text: &str) -> TestResult {
    let params = json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]});
    client.send(id, "session/prompt", params)?;
    let frames = client.read_until(|frame| frame["id"] == id)?;
    let answer = frames.last().ok_or("no prompt answer")?;
    assert!(answer.get("error").is_none(), "the prompt failed: {answer}");
    if !frames.iter().any(idle) {
        client.read_until(idle)?;
    }
    Ok(())
}

/// A client that connects once the successor accepts, initialized.
fn reconnect(socket: &Path) -> Result<DaemonClient, Box<dyn Error>> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(mut client) = DaemonClient::connect(socket)
            && let Ok(answer) = client.request("i", "initialize", json!({"protocolVersion": 2}))
            && answer.get("result").is_some()
        {
            return Ok(client);
        }
        if Instant::now() > deadline {
            return Err("no server answered initialize after the handover".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The owner's incident: `yi update` replaced the installed file and the server kept serving
/// the old build for days. A client connecting after the replacement must reach the new build
/// with every session and its history, from two roots.
#[test]
fn a_replaced_install_hands_over_on_connect_and_every_session_resumes() -> TestResult {
    let dir = Scratch::new("yi-handover")?;
    let home = dir.home()?;
    let installed = install(&home, &shipped(&home))?;
    let roots = [dir.join("a"), dir.join("b")];
    for root in &roots {
        std::fs::create_dir_all(root)?;
    }
    let (daemon, socket) = spawn_daemon_from(
        yi_command_at(&installed, &home),
        &dir,
        &home,
        &["--model", "faux/faux-1"],
    )?;
    let mut old = Reaped(daemon);
    let _stopped = Stopped(socket.clone());

    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let mut sessions = Vec::new();
    for (n, root) in roots.iter().enumerate() {
        let session = new_session(&mut client, &format!("n{n}"), root)?;
        prompt(
            &mut client,
            &format!("p{n}"),
            &session,
            &format!("said in root {n}"),
        )?;
        sessions.push(session);
    }

    let release = dir.join("release-yi");
    std::fs::copy(shipped(&home), &release)?;
    install(&home, &release)?;
    let mut stale = DaemonClient::connect(&socket)?;
    let answered = stale.request("i2", "initialize", json!({"protocolVersion": 2}));
    assert!(
        answered.is_err(),
        "the stale server answered instead of handing over: {answered:?}"
    );
    wait_until(Instant::now() + Duration::from_secs(30), || {
        Ok(old.0.try_wait()?.is_some())
    })?;

    let mut fresh = reconnect(&socket)?;
    for root in &roots {
        let restored = worker_pids(root)?;
        assert_eq!(
            restored.len(),
            1,
            "{} was not restored: {restored:?}",
            root.display()
        );
    }
    let listed = fresh.request("l", "session/list", json!({}))?;
    for (n, (session, root)) in sessions.iter().zip(&roots).enumerate() {
        assert!(
            listed.to_string().contains(session.as_str()),
            "{session} is not listed after the handover: {listed}"
        );
        fresh.send(
            &format!("r{n}"),
            "session/resume",
            json!({"sessionId": session, "cwd": root.display().to_string(), "replayFrom": 0}),
        )?;
        let resumed = fresh.read_until(|frame| frame["id"] == format!("r{n}"))?;
        let said = format!("said in root {n}");
        assert!(
            resumed
                .iter()
                .any(|frame| frame.to_string().contains(&said)),
            "{session} did not come back with its history: {resumed:?}"
        );
        fresh.send(
            &format!("q{n}"),
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": "after"}]}),
        )?;
        fresh.read_until(chunk)?;
    }
    Ok(())
}

/// Eleven worktrees run development builds beside the installed server: one started off the
/// install path keeps serving, and its worker, when a rebuild replaces its file under it.
#[test]
fn a_server_off_the_install_path_keeps_serving_when_its_file_is_replaced() -> TestResult {
    let dir = Scratch::new("yi-handover-dev")?;
    let home = dir.home()?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    std::fs::create_dir_all(dir.join("target"))?;
    let build = dir.join("target/yi");
    link_or_copy(&shipped(&home), &build)?;
    let (daemon, socket) = spawn_daemon_from(
        yi_command_at(&build, &home),
        &dir,
        &home,
        &["--model", "faux/faux-1"],
    )?;
    let mut old = Reaped(daemon);
    let _stopped = Stopped(socket.clone());
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    new_session(&mut client, "n", &root)?;
    let serving = worker_pids(&root)?;

    let rebuilt = dir.join("rebuilt-yi");
    std::fs::copy(shipped(&home), &rebuilt)?;
    std::fs::rename(&rebuilt, &build)?;
    let mut next = DaemonClient::connect(&socket)?;
    let answer = next.request("i2", "initialize", json!({"protocolVersion": 2}));
    assert!(
        answer
            .as_ref()
            .is_ok_and(|answer| answer.get("result").is_some()),
        "a rebuilt development server did not answer initialize itself: {answer:?}"
    );
    assert!(
        old.0.try_wait()?.is_none(),
        "the server exited on a rebuild"
    );
    assert_eq!(
        worker_pids(&root)?,
        serving,
        "a rebuild under the server retired its worker"
    );
    Ok(())
}

/// A new install that passes `--version` and can neither serve nor run a worker: the old server
/// keeps the socket, its sessions load again on its own build, its ledger is written again, the
/// request names the failure, and the next connect does not retry it.
#[test]
fn a_successor_that_cannot_serve_leaves_the_old_server_serving() -> TestResult {
    let dir = Scratch::new("yi-handover-fail")?;
    let home = dir.home()?;
    let installed = install(&home, &shipped(&home))?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let (daemon, socket) = spawn_daemon_from(
        yi_command_at(&installed, &home),
        &dir,
        &home,
        &["--model", "faux/faux-1"],
    )?;
    let mut old = Reaped(daemon);
    let _stopped = Stopped(socket.clone());
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "n", &root)?;
    prompt(&mut client, "p", &session, "before the failed handover")?;

    install_script(&home, &dir, "--never")?;

    let refused = client.request("w", "_yi/worker_replace", json!({}))?;
    let why = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(
        why.contains("did not take over") && why.contains("exit status: 3"),
        "the refusal does not name the successor's failure: {refused}"
    );
    assert!(old.0.try_wait()?.is_none(), "the old server exited");
    let restored = worker_pids(&root)?;
    assert_eq!(
        restored.len(),
        1,
        "the root's worker was not restored: {restored:?}"
    );
    assert!(
        !socket.with_extension("handover.json").exists(),
        "the failed handover left its record for the next server to restore"
    );

    let mut next = DaemonClient::connect(&socket)?;
    let answer = next.request("i2", "initialize", json!({"protocolVersion": 2}))?;
    assert!(answer.get("result").is_some(), "{answer}");
    assert_eq!(
        worker_pids(&root)?,
        restored,
        "a connect retried the handover that failed and retired the worker again"
    );
    next.send(
        "r",
        "session/resume",
        json!({"sessionId": session, "cwd": root.display().to_string(), "replayFrom": 0}),
    )?;
    let resumed = next.read_until(|frame| frame["id"] == "r")?;
    assert!(
        resumed
            .iter()
            .any(|frame| frame.to_string().contains("before the failed handover")),
        "the session did not load again on the old server: {resumed:?}"
    );
    prompt(&mut next, "q", &session, "still served")?;
    assert!(old.0.try_wait()?.is_none(), "the old server exited");
    next.request(
        "pin",
        "_yi/pin",
        json!({"sessionId": session, "pinned": true}),
    )?;
    let ledger = socket.with_extension("ledger.json");
    wait_until(Instant::now() + Duration::from_secs(10), || {
        Ok(std::fs::read_to_string(&ledger)?.contains("pinnedMs"))
    })?;
    Ok(())
}

/// A turn in flight in one root holds the upgrade, named, before the idle root's kernel is
/// flushed; new sessions are still served, and the server moves the moment the turn ends.
#[test]
fn a_running_turn_holds_the_upgrade_until_it_ends() -> TestResult {
    let dir = Scratch::new("yi-handover-busy")?;
    let home = dir.home()?;
    let installed = install(&home, &shipped(&home))?;
    let (root, idle_root) = (dir.join("repo"), dir.join("idle"));
    std::fs::create_dir_all(&root)?;
    std::fs::create_dir_all(&idle_root)?;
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
    std::fs::write(home.join(".yi/config.json"), config.to_string())?;
    let (daemon, socket) = spawn_daemon_from(
        yi_command_at(&installed, &home),
        &dir,
        &home,
        &["--model", "silent/m1"],
    )?;
    let mut old = Reaped(daemon);
    let _stopped = Stopped(socket.clone());
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    new_session(&mut client, "m", &idle_root)?;
    let untouched = worker_pids(&idle_root)?;
    let session = new_session(&mut client, "n", &root)?;
    let params = json!({"sessionId": session, "prompt": [{"type": "text", "text": "wait"}]});
    client.send("p", "session/prompt", params)?;
    client.read_until(|frame| frame["params"]["update"]["state"] == "running")?;

    install_script(&home, &dir, "*")?;
    let held = client.request("w", "_yi/worker_replace", json!({}))?;
    let running = format!("session {session} is running a turn");
    assert!(
        held["error"]["data"]["waiting"]
            .to_string()
            .contains(&running),
        "the running turn is not named as what the upgrade waits on: {held}"
    );
    assert!(
        old.0.try_wait()?.is_none(),
        "the server exited under a running turn"
    );
    assert_eq!(
        worker_pids(&idle_root)?,
        untouched,
        "the idle root's worker was retired although another root was busy"
    );
    new_session(&mut client, "m2", &idle_root)?;
    let mut later = DaemonClient::connect(&socket)?;
    let hello = later.request("i2", "initialize", json!({"protocolVersion": 2}))?;
    assert!(
        hello["result"]["_meta"]["yi"]["upgrade"]["waiting"]
            .to_string()
            .contains(&running),
        "a client connecting while the upgrade waits is not told what it waits on: {hello}"
    );
    let doctor = crate::yi_bin::yi_command(&home)
        .args([
            "doctor",
            "--json",
            "--socket",
            &socket.display().to_string(),
        ])
        .env("YI_KERNEL_PYTHON", "/nonexistent/python3")
        .output()?;
    let rows = String::from_utf8_lossy(&doctor.stdout);
    assert!(
        rows.contains(&running),
        "yi doctor does not name what the server upgrade waits on: {rows}"
    );

    client.send("c", "session/cancel", json!({"sessionId": session}))?;
    wait_until(Instant::now() + Duration::from_secs(60), || {
        Ok(old.0.try_wait()?.is_some())
    })?;
    let mut fresh = reconnect(&socket)?;
    for root in [&root, &idle_root] {
        let restored = worker_pids(root)?;
        assert_eq!(
            restored.len(),
            1,
            "{} was not restored: {restored:?}",
            root.display()
        );
    }
    let listed = fresh.request("l", "session/list", json!({}))?;
    assert!(
        listed.to_string().contains(session.as_str()),
        "{session} is not listed after the held upgrade ran: {listed}"
    );
    Ok(())
}

/// `yi doctor` is a read-only health check: against a stale installed server with every root
/// idle it reads the server and moves nothing, where a client's `initialize` would hand over.
#[test]
fn doctor_against_a_stale_idle_server_moves_nothing() -> TestResult {
    let dir = Scratch::new("yi-handover-doctor")?;
    let home = dir.home()?;
    let installed = install(&home, &shipped(&home))?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let (daemon, socket) = spawn_daemon_from(
        yi_command_at(&installed, &home),
        &dir,
        &home,
        &["--model", "faux/faux-1"],
    )?;
    let mut old = Reaped(daemon);
    let _stopped = Stopped(socket.clone());
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    new_session(&mut client, "n", &root)?;
    let serving = worker_pids(&root)?;

    let release = dir.join("release-yi");
    std::fs::copy(shipped(&home), &release)?;
    install(&home, &release)?;
    let doctor = crate::yi_bin::yi_command(&home)
        .args([
            "doctor",
            "--json",
            "--socket",
            &socket.display().to_string(),
        ])
        .env("YI_KERNEL_PYTHON", "/nonexistent/python3")
        .output()?;
    let rows = String::from_utf8_lossy(&doctor.stdout);
    assert!(
        rows.contains("daemon answers: yi"),
        "yi doctor did not read the server: {rows}"
    );
    assert!(
        old.0.try_wait()?.is_none(),
        "yi doctor made the server hand over"
    );
    assert_eq!(
        worker_pids(&root)?,
        serving,
        "yi doctor retired the idle root's worker"
    );
    Ok(())
}

/// A file under `dir` named `<prefix>…<suffix>`: the state a debounced write leaves behind.
fn written(dir: &Path, prefix: &str, suffix: &str) -> bool {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries.into_iter().any(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        (name.starts_with(prefix) && name.ends_with(suffix))
            || (entry.path().is_dir() && written(&entry.path(), prefix, suffix))
    })
}

/// A generator in a session's kernel cannot be saved, so it holds the upgrade by name for as long
/// as it lives; `--accept-kernel-loss` lifts that one blocker and the server moves.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_kernel_variable_that_cannot_be_saved_holds_the_upgrade_until_its_loss_is_accepted()
-> TestResult {
    let dir = Scratch::new("yi-handover-lossy")?;
    let home = dir.home()?;
    let installed = install(&home, &shipped(&home))?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let mut command = yi_command_at(&installed, &home);
    let venv = Path::new(env!("CARGO_TARGET_TMPDIR")).join("drive-kernel-venv");
    command.env("YI_KERNEL_VENV", venv);
    let (daemon, socket) = spawn_daemon_from(command, &dir, &home, &["--model", "faux/faux-1"])?;
    let mut old = Reaped(daemon);
    let _stopped = Stopped(socket.clone());
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "n", &root)?;
    let cell = json!({"sessionId": session, "code": "g = (i for i in range(3))", "token": "t"});
    let sent = client.request("k", "_yi/kernel_execute", cell)?;
    let call = sent["result"]["callId"]
        .as_str()
        .ok_or("no callId")?
        .to_owned();
    client.read_until(|frame| {
        let update = &frame["params"]["update"];
        update["toolCallId"] == call.as_str() && update["status"] == "completed"
    })?;
    wait_until(Instant::now() + Duration::from_secs(30), || {
        Ok(written(&dir, &session, ".dill"))
    })?;

    let release = dir.join("release-yi");
    std::fs::copy(shipped(&home), &release)?;
    install(&home, &release)?;
    let socket_arg = socket.display().to_string();
    let replace = |extra: &[&str]| {
        let mut command = crate::yi_bin::yi_command(&home);
        command
            .args(["worker", "replace", "--socket", &socket_arg])
            .args(extra);
        command.output()
    };
    let held = replace(&[])?;
    let said = String::from_utf8_lossy(&held.stdout);
    let lost = format!("session {session} has a kernel variable its snapshot cannot hold");
    assert!(
        said.contains(&lost),
        "the generator does not hold the upgrade by name: {said}"
    );
    assert!(
        old.0.try_wait()?.is_none(),
        "the server moved and lost the generator"
    );
    let moved = replace(&["--accept-kernel-loss"])?;
    let said = String::from_utf8_lossy(&moved.stdout);
    assert!(
        said.contains("now serves yi"),
        "accepting the loss did not move the server: {said}"
    );
    wait_until(Instant::now() + Duration::from_secs(30), || {
        Ok(old.0.try_wait()?.is_some())
    })?;
    Ok(())
}

/// The console the owner keeps open: after the handover `yi update` asks for, it reconnects on
/// its own and its pane's session is attached again on the new server, with no keypress.
#[test]
fn a_console_pane_reattaches_after_a_handover() -> TestResult {
    let dir = Scratch::new("yi-handover-console")?;
    let home = dir.home()?;
    let installed = install(&home, &shipped(&home))?;
    let (daemon, socket) = spawn_daemon_from(
        yi_command_at(&installed, &home),
        &dir,
        &home,
        &["--model", "faux/faux-1"],
    )?;
    let mut old = Reaped(daemon);
    let _stopped = Stopped(socket.clone());
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "n", &dir)?;
    prompt(&mut client, "p", &session, "kept across the handover")?;

    let (event_tx, events) = yi_console::client::events();
    let (outbound, _threads) = yi_console::client::spawn_restarting(
        yi_console::client::Dial::Socket(socket.clone()),
        event_tx,
        None,
    );
    let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::Ansi16, true);
    let mut app = yi_console::app::App::new(dir.display().to_string(), theme);
    let pane_id = app.state.focused_pane_id().ok_or("no pane")?;
    let id = yi_console::model::SessionId(session.clone());
    if let Some(pane) = app.state.panes.get_mut(&pane_id) {
        pane.content = yi_console::model::PaneContent::Session {
            session: Some(id.clone()),
            chat: None,
        };
    }
    let mut dropped = false;
    let settle = |app: &mut yi_console::app::App, dropped: &mut bool| {
        while let Ok(event) = events.try_recv() {
            app.reduce_client(&outbound, event);
            *dropped |= app.state.link != yi_console::model::Link::Connected;
        }
        app.tick(&outbound);
        app.state.link == yi_console::model::Link::Connected
            && app.state.sessions.get(&id).is_some_and(|row| row.attached)
    };
    wait_until(Instant::now() + Duration::from_secs(10), || {
        Ok(settle(&mut app, &mut dropped))
    })?;
    dropped = false;

    install_script(&home, &dir, "*")?;
    // The command `yi update` ends with, run from the new install.
    let asked = crate::yi_bin::yi_command_at(&installed, &home)
        .args([
            "worker",
            "replace",
            "--socket",
            &socket.display().to_string(),
        ])
        .output()?;
    let said = String::from_utf8_lossy(&asked.stdout);
    assert!(
        asked.status.success() && said.contains("now serves yi"),
        "the handover failed: {said} {}",
        String::from_utf8_lossy(&asked.stderr)
    );
    wait_until(Instant::now() + Duration::from_secs(30), || {
        Ok(old.0.try_wait()?.is_some())
    })?;
    wait_until(Instant::now() + Duration::from_secs(30), || {
        Ok(settle(&mut app, &mut dropped) && dropped)
    })?;
    outbound.shutdown();
    Ok(())
}
