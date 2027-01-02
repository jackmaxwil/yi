use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::daemon::{spawn_daemon, spawn_daemon_with};
use crate::serve_daemon::{DaemonClient, new_session, wait_until};
use crate::workspace::Workspace;
use crate::yi_bin::yi_command;
type TestResult = Result<(), Box<dyn Error>>;

fn text(output: &Output) -> (i32, String, String) {
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn at(home: &Path, dir: &Path, root: &Path, args: &[&str]) -> Result<Output, Box<dyn Error>> {
    let mut command: Command = yi_command(home);
    command
        .args(args)
        .arg("--session-dir")
        .arg(dir.join("sessions"))
        .arg("--cwd")
        .arg(root)
        .current_dir(root);
    Ok(command.output()?)
}

#[test]
fn a_stop_word_a_missing_daemon_and_the_ps_view_answer_without_the_model() -> TestResult {
    let workspace = Workspace::new("kill-words")?;
    let (code, _stdout, stderr) = text(&workspace.yi(&["quit"])?);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("`yi kill`"), "{stderr}");
    let (code, _, stderr) = text(&workspace.yi(&["exit"])?);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("`yi kill`"), "{stderr}");

    let (code, stdout, stderr) = text(&workspace.yi(&["kill"])?);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("no yi daemon is running"), "{stdout}");
    let (code, stdout, _) = text(&workspace.yi(&["stop"])?);
    assert_eq!(code, 0);
    assert!(stdout.contains("no yi daemon is running"), "{stdout}");

    let (code, _, stderr) = text(&workspace.yi(&["kill", "frobnicate"])?);
    assert_eq!(code, 1);
    assert!(stderr.contains("no yi daemon is running"), "{stderr}");
    assert!(stderr.contains("yi sessions rm"), "{stderr}");

    let (code, stdout, stderr) = text(&workspace.yi(&["ps"])?);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("daemon    not running"), "{stdout}");
    let (code, stdout, stderr) = text(&workspace.yi(&["status", "--json"])?);
    assert_eq!(code, 0, "{stderr}");
    let ps: Value = serde_json::from_str(&stdout)?;
    assert!(ps["daemon"].is_null(), "{stdout}");
    assert_eq!(ps["sessions"], json!([]), "{stdout}");
    Ok(())
}

#[test]
fn kill_stops_one_session_and_ps_names_every_row_with_its_stop_command() -> TestResult {
    let workspace = Workspace::new("kill-session")?;
    let dir = &workspace.0;
    let root = workspace.project();
    let home = dir.join("home");
    let (mut daemon, socket) = spawn_daemon(dir)?;
    let sock = socket.display().to_string();
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 1}))?;
    let session = new_session(&mut client, "new", &root)?;

    let ps: Value = client.request("ps", "_yi/ps", json!({}))?;
    assert_eq!(
        ps["result"]["pid"].as_u64(),
        Some(u64::from(daemon.id())),
        "{ps}"
    );
    assert_eq!(
        ps["result"]["workers"][0]["root"].as_str(),
        Some(root.display().to_string().as_str()),
        "{ps}"
    );

    let (code, stdout, stderr) = text(&at(
        &home,
        dir,
        &root,
        &["ps", "--json", "--socket", &sock],
    )?);
    assert_eq!(code, 0, "{stderr}");
    let listed: Value = serde_json::from_str(&stdout)?;
    assert_eq!(
        listed["daemon"]["pid"].as_u64(),
        Some(u64::from(daemon.id())),
        "{stdout}"
    );
    let row = listed["sessions"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["sessionId"] == session.as_str()))
        .ok_or_else(|| format!("no row for {session}: {stdout}"))?;
    assert_eq!(row["stop"], json!(format!("yi kill {session}")), "{stdout}");

    let (code, stdout, stderr) = text(&at(&home, dir, &root, &["ps", "--socket", &sock])?);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stdout.contains(&format!("stop: yi kill {session}")),
        "{stdout}"
    );
    assert!(stdout.contains("stop: yi kill\n"), "{stdout}");

    let (code, stdout, stderr) = text(&at(
        &home,
        dir,
        &root,
        &["kill", &session, "--socket", &sock],
    )?);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stdout.contains(&format!("stopped session {session}")),
        "{stdout}"
    );
    assert!(stdout.contains("lane is released"), "{stdout}");

    let (code, stdout, stderr) = text(&at(
        &home,
        dir,
        &root,
        &["ps", "--json", "--socket", &sock],
    )?);
    assert_eq!(code, 0, "{stderr}");
    let after: Value = serde_json::from_str(&stdout)?;
    assert!(
        after["sessions"].as_array().is_some_and(Vec::is_empty),
        "{stdout}"
    );

    let (code, _stdout, stderr) = text(&at(
        &home,
        dir,
        &root,
        &["kill", "--turn", &session, "--socket", &sock],
    )?);
    assert_eq!(code, 1);
    assert!(stderr.contains("no session"), "{stderr}");

    let _ = daemon.kill();
    Ok(())
}

#[test]
fn kill_stops_the_daemon_and_force_skips_the_settle() -> TestResult {
    let workspace = Workspace::new("kill-daemon")?;
    let dir = &workspace.0;
    let root = workspace.project();
    let home = dir.join("home");
    let (mut daemon, socket) = spawn_daemon(dir)?;
    let sock = socket.display().to_string();
    let (code, stdout, stderr) = text(&at(&home, dir, &root, &["kill", "--socket", &sock])?);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("stopped the daemon at"), "{stdout}");
    assert!(stdout.contains("0 session(s)"), "{stdout}");
    assert!(!socket.exists(), "socket left at {}", socket.display());
    assert!(daemon.wait()?.success(), "daemon did not exit 0");

    let (workspace, mut daemon, socket) = silent_daemon("kill-force")?;
    let dir = &workspace.0;
    let root = workspace.project();
    let home = dir.join("home");
    let sock = socket.display().to_string();
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "n", &root)?;
    prompt(&mut client, "p", &session, "hold the build")?;
    let started = Instant::now();
    let (code, stdout, stderr) = text(&at(
        &home,
        dir,
        &root,
        &["kill", "--force", "--socket", &sock],
    )?);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("killed the daemon at"), "{stdout}");
    assert!(!socket.exists(), "socket left at {}", socket.display());
    assert!(daemon.wait()?.success(), "daemon did not exit 0");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "the running worker was settled, not killed: {:?}",
        started.elapsed()
    );
    Ok(())
}

/// Dies with `yi kill --force` giving up on the one daemon it is for: one that answers nobody.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn force_kills_a_daemon_that_answers_nobody() -> TestResult {
    let workspace = Workspace::new("kill-stuck")?;
    let (dir, root) = (&workspace.0, workspace.project());
    let (daemon, socket) = spawn_daemon(dir)?;
    let mut daemon = crate::reaped::Reaped(daemon);
    let pid = daemon.0.id();
    crate::serve_signals::signal(&pid.to_string(), "STOP")?;
    let sock = socket.display().to_string();
    let args = ["kill", "--force", "--socket", &sock];
    let (code, stdout, stderr) = text(&at(&dir.join("home"), dir, &root, &args)?);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stdout.contains(&format!("(pid {pid}), which did not answer")),
        "{stdout}"
    );
    let code = crate::serve_signals::exit_within(&mut daemon.0, Duration::from_secs(5))?;
    assert_eq!(code, None, "killed, not ended");
    Ok(())
}

#[test]
fn sessions_rm_refuses_a_live_session_and_names_kill() -> TestResult {
    let workspace = Workspace::new("kill-rm-live")?;
    let dir = &workspace.0;
    let root = workspace.project();
    let home = dir.join("home");
    let (mut daemon, socket) = spawn_daemon(dir)?;
    let sock = socket.display().to_string();
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "new", &root)?;
    let (code, _, stderr) = text(&at(
        &home,
        dir,
        &root,
        &["sessions", "rm", &session, "--socket", &sock],
    )?);
    assert_eq!(code, 1);
    assert!(
        stderr.contains("is live; stop it first with `yi kill"),
        "{stderr}"
    );
    let (code, stdout, stderr) = text(&at(
        &home,
        dir,
        &root,
        &["kill", &session, "--socket", &sock],
    )?);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stdout.contains(&format!("stopped session {session}")),
        "{stdout}"
    );
    let (code, stdout, stderr) = text(&at(
        &home,
        dir,
        &root,
        &["sessions", "rm", &session, "--socket", &sock],
    )?);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains(&format!("removed {session}")), "{stdout}");
    let _ = daemon.kill();
    Ok(())
}

/// Every path under `dirs` named by `id`, and the daemon's ledger where it still names it.
fn named_by(id: &str, dirs: &[PathBuf], socket: &Path) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let (mut found, mut stack) = (Vec::new(), dirs.to_vec());
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_name().to_string_lossy().contains(id) {
                found.push(path);
            } else if path.is_dir() {
                stack.push(path);
            }
        }
    }
    let ledger = socket.with_extension("ledger.json");
    if std::fs::read_to_string(&ledger).is_ok_and(|rows| rows.contains(id)) {
        found.push(ledger);
    }
    Ok(found)
}

/// Dies with the app's delete leaving what the command's takes: the kernel, the board and its
/// spills, the mail, the clocks and the daemon's own row stayed for good.
#[test]
fn a_delete_in_the_app_or_the_command_leaves_nothing_of_the_session() -> TestResult {
    let workspace = Workspace::new("delete-all")?;
    let (dir, root) = (&workspace.0, workspace.project());
    let home = dir.join("home");
    let sessions = dir.join("sessions");
    let places = [sessions.clone(), home.join(".yi")];
    let (mut daemon, socket) = spawn_daemon(dir)?;
    let sock = socket.display().to_string();
    let outcome = (|| -> TestResult {
        let mut client = DaemonClient::connect(&socket)?;
        client.request("i", "initialize", json!({"protocolVersion": 2}))?;
        for way in ["in the app", "by the command", "with the daemon stopped"] {
            let id = new_session(&mut client, "new", &root)?;
            let ask = json!([{"type": "text", "text": "keep me"}]);
            client.send(
                "p",
                "session/prompt",
                json!({"sessionId": id, "prompt": ask}),
            )?;
            client.read_until(|frame| {
                frame.pointer("/params/update/state") == Some(&json!("idle"))
            })?;
            for side in ["kernels", "schedules", "family"] {
                let side = sessions.join(side).join(&id);
                std::fs::create_dir_all(&side)?;
                std::fs::write(side.join("left"), "x")?;
            }
            std::fs::create_dir_all(home.join(".yi/spills").join(&id))?;
            let before = named_by(&id, &places, &socket)?;
            assert!(before.len() >= 6, "it kept little to remove: {before:?}");
            let board = std::fs::File::open(sessions.join("family").join(&id))?;
            if board.try_lock().is_ok() {
                return Err("the sweep may take the board of a running session".into());
            }
            if way == "in the app" {
                let said = client.request("d", "session/delete", json!({"sessionId": id}))?;
                assert!(said["error"].is_null(), "{said}");
            } else {
                let kill = match way {
                    "by the command" => vec!["kill", &id],
                    _ => vec!["kill"],
                };
                for verb in [kill, vec!["sessions", "rm", &id]] {
                    let args = [&verb[..], &["--socket", &sock][..]].concat();
                    let (code, _, stderr) = text(&at(&home, dir, &root, &args)?);
                    assert_eq!(code, 0, "{verb:?}: {stderr}");
                }
            }
            // The ledger is written by a thread of its own, after the answer.
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                let left = named_by(&id, &places, &socket)?;
                if left.is_empty() {
                    break;
                }
                if Instant::now() > deadline {
                    return Err(format!("{way}, left {left:?}").into());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        Ok(())
    })();
    let _ = (daemon.kill(), daemon.wait());
    outcome
}

#[test]
fn sessions_rm_refuses_when_daemon_does_not_answer() -> TestResult {
    use std::io::Read;
    use std::os::unix::net::UnixListener;
    use yi_runtime::session_store::{JsonlRepo, SessionRepo, lock_session};

    let workspace = Workspace::new("kill-rm-silent")?;
    let dir = &workspace.0;
    let root = workspace.project();
    let home = dir.join("home");
    let mut repo = JsonlRepo::new(dir.join("sessions"), root.display().to_string());
    let store = repo.create(Default::default())?;
    let session = lock_session(&store).metadata().id.clone();
    drop(store);
    let file = crate::session_files::first_session_file(&dir.join("sessions"))?;
    let saved = std::fs::read(&file)?;
    let socket = crate::scratch::unix_socket(dir, "yi.sock");
    let listener = UnixListener::bind(&socket)?;
    let sock = socket.display().to_string();
    let (code, _, stderr) = text(&at(
        &home,
        dir,
        &root,
        &["sessions", "rm", &session, "--socket", &sock],
    )?);
    listener.set_nonblocking(true)?;
    let (mut request, _) = listener.accept()?;
    let mut sent = String::new();
    request.read_to_string(&mut sent)?;
    let frame: Value = serde_json::from_str(&sent)?;
    assert_eq!(frame["method"], "_yi/ps");
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains(&format!("session {session} may be live: the daemon at {sock} did not answer; stop it first with `yi kill {session}`")),
        "{stderr}"
    );
    assert_eq!(std::fs::read(&file)?, saved);
    listener.accept()?;
    Ok(())
}

fn silent_daemon(tag: &str) -> Result<(Workspace, std::process::Child, PathBuf), Box<dyn Error>> {
    let workspace = Workspace::new(tag)?;
    let home = workspace.0.join("home");
    let silent = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = silent.local_addr()?.port();
    crate::threads::spawn(move || {
        let held: Vec<_> = silent.incoming().take(8).collect();
        std::thread::sleep(Duration::from_secs(120));
        drop(held);
    });
    let provider = json!({"baseUrl": format!("http://127.0.0.1:{port}/v1"), "apiKey": "silent",
        "models": [{"id": "m1", "contextWindow": 200_000, "maxTokens": 8000}]});
    let config = json!({"kernel": {"prewarm": false}, "providers": {"silent": provider}});
    std::fs::create_dir_all(home.join(".yi"))?;
    std::fs::write(home.join(".yi/config.json"), config.to_string())?;
    let (daemon, socket) = spawn_daemon_with(&workspace.0, &home, &["--model", "silent/m1"])?;
    Ok((workspace, daemon, socket))
}

fn prompt(client: &mut DaemonClient, id: &str, session: &str, text: &str) -> TestResult {
    client.send(
        id,
        "session/prompt",
        json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]}),
    )?;
    client.read_until(|frame| frame["params"]["update"]["state"] == "running")?;
    Ok(())
}

fn ps_json(home: &Path, dir: &Path, root: &Path, sock: &str) -> Result<Value, Box<dyn Error>> {
    let (code, stdout, stderr) = text(&at(home, dir, root, &["ps", "--json", "--socket", sock])?);
    assert_eq!(code, 0, "{stderr}");
    Ok(serde_json::from_str(&stdout)?)
}

fn row_for<'a>(ps: &'a Value, session: &str) -> Option<&'a Value> {
    ps["sessions"]
        .as_array()?
        .iter()
        .find(|row| row["sessionId"] == session)
}

#[test]
fn kill_turn_cancels_a_running_turn_and_keeps_the_session_loaded() -> TestResult {
    let (workspace, mut daemon, socket) = silent_daemon("kill-turn")?;
    let dir = &workspace.0;
    let root = workspace.project();
    let home = dir.join("home");
    let sock = socket.display().to_string();
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "n", &root)?;
    prompt(&mut client, "p", &session, "hold the build")?;

    let listed = ps_json(&home, dir, &root, &sock)?;
    let row = row_for(&listed, &session).ok_or("/no session row")?;
    assert_eq!(row["running"], json!(true), "{listed}");
    assert_eq!(row["name"], json!("hold the build"), "{listed}");

    let (code, stdout, stderr) = text(&at(
        &home,
        dir,
        &root,
        &["kill", "--turn", &session, "--socket", &sock],
    )?);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stdout.contains(&format!("cancelled the turn of session {session}")),
        "{stdout}"
    );
    wait_until(Instant::now() + Duration::from_secs(10), || {
        let listed = ps_json(&home, dir, &root, &sock)?;
        Ok(row_for(&listed, &session).is_some_and(|row| row["running"] == json!(false)))
    })?;
    let listed = ps_json(&home, dir, &root, &sock)?;
    assert!(
        row_for(&listed, &session).is_some(),
        "the session left the listing after a turn cancel: {listed}"
    );

    prompt(&mut client, "p2", &session, "hold it again")?;
    let (code, stdout, stderr) = text(&at(
        &home,
        dir,
        &root,
        &["kill", &session, "--socket", &sock],
    )?);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stdout.contains(&format!("stopped session {session}")),
        "{stdout}"
    );
    let after = ps_json(&home, dir, &root, &sock)?;
    assert!(row_for(&after, &session).is_none(), "{after}");
    let _ = daemon.kill();
    Ok(())
}

#[test]
fn kill_takes_a_unique_name_and_refuses_an_ambiguous_one() -> TestResult {
    let (workspace, mut daemon, socket) = silent_daemon("kill-name")?;
    let dir = &workspace.0;
    let root = workspace.project();
    let home = dir.join("home");
    let sock = socket.display().to_string();
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let first = new_session(&mut client, "n1", &root)?;
    let second = new_session(&mut client, "n2", &root)?;
    let third = new_session(&mut client, "n3", &root)?;
    prompt(&mut client, "p1", &first, "tidy the parser")?;
    prompt(&mut client, "p2", &second, "tidy the parser")?;
    prompt(&mut client, "p3", &third, "ship the release")?;
    wait_until(Instant::now() + Duration::from_secs(10), || {
        let listed = ps_json(&home, dir, &root, &sock)?;
        Ok([&first, &second, &third]
            .iter()
            .all(|id| row_for(&listed, id).is_some_and(|row| row["name"].is_string())))
    })?;

    let (code, _, stderr) = text(&at(
        &home,
        dir,
        &root,
        &["kill", "tidy the parser", "--socket", &sock],
    )?);
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains("names 2 sessions"), "{stderr}");
    assert!(
        stderr.contains(&first) && stderr.contains(&second),
        "{stderr}"
    );
    let listed = ps_json(&home, dir, &root, &sock)?;
    assert!(row_for(&listed, &first).is_some(), "{listed}");
    assert!(row_for(&listed, &second).is_some(), "{listed}");

    let (code, stdout, stderr) = text(&at(
        &home,
        dir,
        &root,
        &["kill", "ship the release", "--socket", &sock],
    )?);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stdout.contains(&format!("stopped session {third} (\"ship the release\")")),
        "{stdout}"
    );
    let after = ps_json(&home, dir, &root, &sock)?;
    assert!(row_for(&after, &third).is_none(), "{after}");
    assert!(row_for(&after, &first).is_some(), "{after}");
    let _ = daemon.kill();
    Ok(())
}

#[test]
fn ps_lists_held_and_orphan_lanes_and_watchers_with_their_stop_commands() -> TestResult {
    use yi_runtime::lane::{ClaimBase, Pool};
    let workspace = Workspace::new("ps-rows")?;
    let dir = &workspace.0;
    let root = workspace.project();
    let home = dir.join("home");
    std::fs::create_dir_all(home.join(".yi"))?;
    std::fs::write(home.join(".yi/config.json"), r#"{"lanes":{"slots":2}}"#)?;
    crate::repo::init_repo(&root)?;
    let pool = Pool::open(&home, &root, 2)?;
    let held = pool.claim("0a1b2c3d", ClaimBase::Main)?;
    let second = pool.claim("left-one", ClaimBase::Main)?;
    let stale = second.slot();
    drop(second);
    let state_path = pool.dir().join(format!("{stale}.json"));
    let mut state: yi_types::lane::SlotState =
        serde_json::from_slice(&std::fs::read(&state_path)?)?;
    state.session = Some("left-one".to_owned());
    std::fs::write(state_path, serde_json::to_vec(&state)?)?;

    let session = "0a1b2c3d";
    let schedule = dir.join("sessions/schedules").join(session);
    std::fs::create_dir_all(&schedule)?;
    let job = json!({
        "id": "w-1",
        "status": "active",
        "sessionId": session,
        "cwd": root.display().to_string(),
        "prompt": "watch the build",
        "schedule": {"kind": "interval", "expression": "5m", "intervalMs": 300_000},
        "createdAt": 1,
        "updatedAt": 1,
        "runCount": 0,
        "watcher": {"spec": {"probe": "true"}}
    });
    std::fs::write(
        schedule.join("scheduled-jobs.json"),
        json!({"jobs": [job]}).to_string(),
    )?;

    let (code, stdout, stderr) = text(&at(&home, dir, &root, &["ps"])?);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("stop: yi kill 0a1b2c3d"), "{stdout}");
    assert!(
        stdout.contains(&format!("stop: yi lanes reap {stale}")),
        "{stdout}"
    );
    assert!(stdout.contains("stop: yi watch cancel w-1"), "{stdout}");

    let (code, stdout, stderr) = text(&at(&home, dir, &root, &["ps", "--json"])?);
    assert_eq!(code, 0, "{stderr}");
    let ps: Value = serde_json::from_str(&stdout)?;
    let lanes = ps["lanes"].as_array().ok_or("no lanes array")?;
    assert!(
        lanes
            .iter()
            .any(|row| row["orphan"] == json!(false) && row["stop"] == json!("yi kill 0a1b2c3d")),
        "{stdout}"
    );
    assert!(
        lanes.iter().any(|row| row["orphan"] == json!(true)
            && row["slot"] == json!(stale.to_string())
            && row["stop"] == json!(format!("yi lanes reap {stale}"))),
        "{stdout}"
    );
    let watchers = ps["watchers"].as_array().ok_or("no watchers array")?;
    assert!(
        watchers
            .iter()
            .any(|row| row["id"] == json!("w-1") && row["stop"] == json!("yi watch cancel w-1")),
        "{stdout}"
    );
    drop(held);
    Ok(())
}
