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
pub(crate) fn shipped(home: &Path) -> PathBuf {
    PathBuf::from(crate::yi_bin::yi_command(home).get_program())
}

/// A link where the filesystem allows it, since the debug binary is over 100 MB.
pub(crate) fn link_or_copy(from: &Path, to: &Path) -> Result<(), Box<dyn Error>> {
    if std::fs::hard_link(from, to).is_err() {
        std::fs::copy(from, to)?;
    }
    Ok(())
}

/// Installs `from` at `~/.local/bin/yi` by rename, as `yi update` does: a new file at the same
/// path, which is what makes a server started from the old one stale.
pub(crate) fn install(home: &Path, from: &Path) -> Result<PathBuf, Box<dyn Error>> {
    put(&home.join(".local/bin"), from)
}

/// `from` renamed in as `bin/yi`; outside `~/.local/bin` it is a development build, which never
/// replaces itself on a connect.
fn put(bin: &Path, from: &Path) -> Result<PathBuf, Box<dyn Error>> {
    std::fs::create_dir_all(bin)?;
    let staged = bin.join(".yi-new");
    link_or_copy(from, &staged)?;
    let installed = bin.join("yi");
    std::fs::rename(&staged, &installed)?;
    Ok(installed)
}

/// A new install that runs the shipped binary for the commands `serves` matches and exits 3 for
/// the rest, `--version` always passing: a release the probe cannot tell from a good one. A refused
/// `serve` first adds the record it was handed to `handed`.
fn install_script(home: &Path, dir: &Path, serves: &str) -> Result<(), Box<dyn Error>> {
    let script = dir.join("new-yi");
    let bin = shipped(home);
    let bin = bin.display();
    let body = format!(
        "#!/bin/sh\ncase \"$1\" in --version|{serves}) exec '{bin}' \"$@\";; esac\n\
         {{ cat \"${{3%.sock}}.handover.json\"; echo; }} >> '{}'\nexit 3\n",
        dir.join("handed").display()
    );
    std::fs::write(&script, body)?;
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    install(home, &script)?;
    Ok(())
}

/// Whichever server holds the socket when the test ends is killed: a successor is in its own
/// process group and is not the child the test spawned; its workers exit with its pipes.
pub(crate) struct Stopped(pub(crate) PathBuf);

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

pub(crate) fn prompt(client: &mut DaemonClient, id: &str, session: &str, text: &str) -> TestResult {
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
pub(crate) fn reconnect(socket: &Path) -> Result<DaemonClient, Box<dyn Error>> {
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

/// Dies with a stop that waits out a handover: a worker that cannot answer held it for 30 s, and
/// no signal was read until it was over.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_server_stopped_during_a_handover_ends_without_finishing_it() -> TestResult {
    use crate::serve_signals::{exit_within, signal};
    let dir = Scratch::new("yi-handover-stop")?;
    let home = dir.home()?;
    let installed = install(&home, &shipped(&home))?;
    let root = dir.join("a");
    std::fs::create_dir_all(&root)?;
    let command = yi_command_at(&installed, &home);
    let (daemon, socket) = spawn_daemon_from(command, &dir, &home, &["--model", "faux/faux-1"])?;
    let mut daemon = Reaped(daemon);
    let _stopped = Stopped(socket.clone());
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    new_session(&mut client, "n", &root)?;
    let worker = worker_pids(&root)?.first().ok_or("no worker")?.clone();
    let release = dir.join("release-yi");
    std::fs::copy(shipped(&home), &release)?;
    install(&home, &release)?;
    signal(&worker, "STOP")?;
    let outcome = (|| -> TestResult {
        let pid = daemon.0.id().to_string();
        DaemonClient::connect(&socket)?.send("i2", "initialize", json!({"protocolVersion": 2}))?;
        std::thread::sleep(Duration::from_secs(2));
        signal(&pid, "TERM")?;
        std::thread::sleep(Duration::from_millis(500));
        signal(&pid, "TERM")?;
        let code = exit_within(&mut daemon.0, Duration::from_secs(8))?;
        assert_eq!(
            code,
            Some(128 + 15),
            "the second signal ends the wait for the worker"
        );
        assert!(
            yi_acp::daemon::stopped_marker(&socket).exists(),
            "a person stopped it"
        );
        Ok(())
    })();
    let _ = signal(&worker, "KILL");
    outcome
}

/// Eleven worktrees run development builds beside the installed server: one started off the
/// install path keeps serving, and its worker, when a rebuild replaces its file under it.
#[test]
fn a_server_off_the_install_path_keeps_serving_when_its_file_is_replaced() -> TestResult {
    let dir = Scratch::new("yi-handover-dev")?;
    let home = dir.home()?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let build = put(&dir.join("target"), &shipped(&home))?;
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
/// request names the failure, one it left open is answered, and the next connect does not retry.
#[test]
fn a_successor_that_cannot_serve_leaves_the_old_server_serving() -> TestResult {
    let dir = Scratch::new("yi-handover-fail")?;
    let home = dir.home()?;
    let installed = install(&home, &shipped(&home))?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    // A keychain that is still asking its person when the server hands over.
    std::fs::write(home.join("asks"), "")?;
    let mut command = yi_command_at(&installed, &home);
    command.env("YI_SECURITY_CLI", crate::yi_bin::FAKE_SECURITY);
    let (daemon, socket) = spawn_daemon_from(command, &dir, &home, &["--model", "faux/faux-1"])?;
    let mut old = Reaped(daemon);
    let _stopped = Stopped(socket.clone());
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "n", &root)?;
    // Halted, a session leaves the follow-up its goal queues when a turn ends unread.
    let goal = json!({"sessionId": session, "action": "create", "objective": "unread goal"});
    client.request("g", "_yi/goal", goal)?;
    let halt = json!({"sessionId": session, "line": "heartbeat halt"});
    client.request("h", "_yi/slash", halt)?;
    prompt(&mut client, "p", &session, "before the failed handover")?;
    let steer = json!({"sessionId": session, "text": "unread steer"});
    client.request("s", "_yi/steer", steer.clone())?;

    install_script(&home, &dir, "--never")?;

    let give = json!({"sessionId": session, "name": "db.pass", "value": "größe-1"});
    client.send("k", "_yi/secret", give)?;
    client.send("w", "_yi/worker_replace", json!({}))?;
    let frames = client.read_until(|frame| frame["id"] == "w")?;
    let secret = frames.iter().find(|frame| frame["id"] == "k");
    let secret = secret.ok_or("the secret was never answered")?;
    assert_eq!(
        secret["error"]["message"],
        yi_types::acp_update::LEFT_OPEN,
        "{secret}"
    );
    let refused = frames.last().ok_or("no answer")?;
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
    // The next attempt hands on whatever the rollback put back.
    next.request("w2", "_yi/worker_replace", json!({}))?;
    let handed = std::fs::read_to_string(dir.join("handed"))?;
    let queues = (handed.lines())
        .map(serde_json::from_str::<Value>)
        .map(|record| Ok(record?["roots"][0]["input"][&session].clone()))
        .collect::<Result<Vec<Value>, serde_json::Error>>()?;
    let [first, second] = queues.as_slice() else {
        return Err(format!("not two handovers: {handed}").into());
    };
    assert_eq!(first, second, "the rollback changed the unread input");
    for (queue, text) in [(&second[0], "unread steer"), (&second[1], "unread goal")] {
        assert_eq!(queue.as_array().map(Vec::len), Some(1), "{second}");
        assert!(queue.to_string().contains(text), "{second}");
    }
    let kept = next.request("u", "_yi/unsteer", steer.clone())?;
    assert!(kept.get("result").is_some(), "{kept}");
    let again = next.request("u2", "_yi/unsteer", steer)?;
    assert!(again.get("error").is_some(), "{again}");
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

/// Reloads a session with an unread steer onto a release whose `serve` first runs the shell line
/// `boot`: the refusal says `why` and the steer comes back once. A reload without it says `then`.
fn hands_unread_input_back(name: &str, boot: &str, why: &str, then: &str) -> TestResult {
    let dir = Scratch::new(name)?;
    let home = dir.home()?;
    install(&home, &shipped(&home))?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let (daemon, socket) = spawn_daemon_from(
        yi_command_at(&home.join(".local/bin/yi"), &home),
        &dir,
        &home,
        &["--model", "faux/faux-1"],
    )?;
    let mut old = Reaped(daemon);
    let _stopped = Stopped(socket.clone());
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "n", &root)?;
    prompt(&mut client, "p", &session, "before the reload")?;
    let steer = json!({"sessionId": session, "text": "unread steer"});
    client.request("s", "_yi/steer", steer.clone())?;

    let script = dir.join("next-yi");
    let bin = shipped(&home);
    let body = format!(
        "#!/bin/sh\nrecord=\"${{3%.sock}}.handover.json\"\n\
         if [ \"$1\" = serve ]; then {boot}\nfi\nexec '{}' \"$@\"\n",
        bin.display()
    );
    std::fs::write(&script, body)?;
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    install(&home, &script)?;

    let reload = json!({"sessionId": session, "line": "reload"});
    let said = client.request("r", "_yi/slash", reload)?;
    let text = said["result"]["text"].as_str().unwrap_or_default();
    assert!(
        text.contains(why) && text.ends_with("; this server keeps serving"),
        "the refusal does not say {why:?}: {said}"
    );
    assert!(old.0.try_wait()?.is_none(), "the old server exited");
    let mut next = DaemonClient::connect(&socket)?;
    next.request("i2", "initialize", json!({"protocolVersion": 2}))?;
    let resume = json!({"sessionId": session, "cwd": root});
    next.request("resume", "session/resume", resume)?;
    let kept = next.request("u", "_yi/unsteer", steer.clone())?;
    assert!(kept.get("result").is_some(), "the message is lost: {kept}");
    let again = next.request("u2", "_yi/unsteer", steer)?;
    assert!(again.get("error").is_some(), "{again}");
    let reload = json!({"sessionId": session, "line": "reload"});
    let said = next.request("r2", "_yi/slash", reload)?;
    assert!(said.to_string().contains(then), "not {then:?}: {said}");
    Ok(())
}

/// Dies with a successor that reports ready although a session with unread input did not load on
/// it: the old server then exited, and the message was nowhere.
#[test]
fn a_successor_that_loses_unread_input_hands_the_session_back() -> TestResult {
    hands_unread_input_back(
        "yi-handover-lost",
        "set -- \"$@\" --session-dir \"$record.none\"",
        "unread input not restored: session ",
        "; not loaded: session ",
    )
}

/// Dies with a reload onto a build from before input was carried: it ignored the record's input
/// and served. Such a build refuses a flag it does not know, and still takes a move without input.
#[test]
fn a_build_that_cannot_carry_unread_input_refuses_it() -> TestResult {
    hands_unread_input_back(
        "yi-handover-older",
        "for flag; do [ \"$flag\" = --carry ] && exit 2; done; \
         sed 's/\"input\"/\"unknown\"/' \"$record\" > \"$record.old\"; mv \"$record.old\" \"$record\"",
        "did not take over (exit status: 2)",
        "; 1 session(s) loaded again",
    )
}

/// Dies with a successor that cannot read its record reporting ready with no sessions.
#[test]
fn a_successor_that_cannot_read_its_record_hands_every_session_back() -> TestResult {
    hands_unread_input_back(
        "yi-handover-unread",
        "echo '{' > \"$record\"",
        "the handover record could not be read",
        "the handover record could not be read",
    )
}

/// A turn in flight in one root holds the upgrade, named, before the idle root's kernel is
/// flushed; new sessions are still served, and the server moves the moment the turn ends.
#[test]
fn queued_reload_carries_idle_input_when_a_running_turn_finishes() -> TestResult {
    let dir = Scratch::new("yi-handover-busy")?;
    let home = dir.home()?;
    let installed = install(&home, &shipped(&home))?;
    let (root, idle_root) = (dir.join("repo"), dir.join("idle"));
    std::fs::create_dir_all(&root)?;
    std::fs::create_dir_all(&idle_root)?;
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
    let idle = new_session(&mut client, "m", &idle_root)?;
    let unread = json!({"sessionId":idle, "text":"pending in other root"});
    let queued = client.request("s1", "_yi/steer", unread.clone())?;
    assert!(queued.get("result").is_some(), "{queued}");
    let untouched = worker_pids(&idle_root)?;
    let session = new_session(&mut client, "n", &root)?;
    let params = json!({"sessionId": session, "prompt": [{"type": "text", "text": "wait"}]});
    client.send("p", "session/prompt", params)?;
    client.read_until(|frame| frame["params"]["update"]["state"] == "running")?;

    install_script(&home, &dir, "*")?;
    let held = client.request("w", "_yi/worker_replace", json!({}))?;
    let slash = client.request(
        "join",
        "_yi/slash",
        json!({"sessionId":session,"line":"reload"}),
    )?;
    assert!(slash.to_string().contains("Reload queued"), "{slash}");
    assert!(!held.to_string().contains("unread follow-up"), "{held}");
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
    let resumed = fresh.request(
        "resume",
        "session/resume",
        json!({"sessionId":idle,"cwd":idle_root}),
    )?;
    assert!(resumed.get("result").is_some(), "{resumed}");
    let kept = fresh.request("recover", "_yi/unsteer", unread)?;
    assert!(kept.get("result").is_some(), "{kept}");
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
fn unread_and_lossy_input_survives_until_explicit_consent() -> TestResult {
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

    use std::os::unix::fs::MetadataExt;
    let old_inode = std::fs::metadata(&installed)?.ino();
    let release = dir.join("release-yi");
    std::fs::copy(shipped(&home), &release)?;
    install(&home, &release)?;
    let new_inode = std::fs::metadata(&installed)?.ino();
    assert_ne!(
        old_inode, new_inode,
        "the installed file's inode did not change"
    );
    let old_pid = old.0.id();
    let old_start = ps_start(old_pid)?;
    let socket_arg = socket.display().to_string();
    let replace = |extra: &[&str]| {
        let mut command = crate::yi_bin::yi_command(&home);
        command
            .args(["worker", "replace", "--socket", &socket_arg])
            .args(extra);
        command.output()
    };
    let steer = json!({"sessionId":session,"text":"keep my unread follow-up"});
    let queued = client.request("steer", "_yi/steer", steer.clone())?;
    assert!(queued.get("result").is_some(), "{queued}");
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
    assert!(!said.contains("unread follow-up"), "{said}");
    assert!(
        !said.contains("held until") && !said.contains("it then runs by itself"),
        "{said}"
    );
    let moved = client.request(
        "accept",
        "_yi/slash",
        json!({"sessionId":session,"line":"reload --accept-kernel-loss"}),
    )?;
    let said = moved["result"]["text"]
        .as_str()
        .ok_or("no reload answer")?
        .to_owned();
    assert!(
        said.contains("now serves yi"),
        "accepting the loss did not move the server: {said}"
    );
    let new_pid: u32 = said
        .strip_prefix("server pid ")
        .and_then(|rest| rest.split(' ').next())
        .and_then(|pid| pid.parse().ok())
        .ok_or("the move names no server pid")?;
    assert_ne!(new_pid, old_pid, "the old server served after the reload");
    wait_until(Instant::now() + Duration::from_secs(30), || {
        Ok(old.0.try_wait()?.is_some())
    })?;
    let new_start = ps_start(new_pid)?;
    assert_ne!(new_start, old_start, "the daemon did not start anew");
    let mut fresh = reconnect(&socket)?;
    let resumed = fresh.request(
        "resume",
        "session/resume",
        json!({"sessionId":session,"cwd":root}),
    )?;
    assert!(resumed.get("result").is_some(), "{resumed}");
    let status = fresh.request(
        "status",
        "_yi/slash",
        json!({"sessionId":session,"line":"update status"}),
    )?;
    let status = status["result"]["text"].as_str().unwrap_or_default();
    assert!(
        status.contains(&format!("server pid {new_pid}")),
        "resumed session is not on the new server: {status}"
    );
    let kept = fresh.request("recover", "_yi/unsteer", steer.clone())?;
    assert!(kept.get("result").is_some(), "{kept}");
    println!(
        "old_pid={old_pid} new_pid={new_pid} old_start={old_start} new_start={new_start} old_inode={old_inode} new_inode={new_inode} resumed=true"
    );
    let once = fresh.request("again", "_yi/unsteer", steer)?;
    assert!(once.get("error").is_some(), "{once}");
    Ok(())
}

#[expect(
    clippy::disallowed_methods,
    reason = "ps reads the daemon's start time"
)]
fn ps_start(pid: u32) -> Result<String, Box<dyn Error>> {
    let out = std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "lstart="])
        .output()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if text.is_empty() {
        return Err("ps named no start time".into());
    }
    Ok(text)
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

/// Every pane row of every frame the console drew: past the pane's border, its `·` dropped.
fn pane_rows(frames: &Path) -> Result<Vec<String>, Box<dyn Error>> {
    Ok(rows_of(&crate::session_files::frames_text(frames)?))
}

fn rows_of(text: &str) -> Vec<String> {
    let rows = text
        .lines()
        .filter_map(|line| line.trim_matches('"').split_once('│'));
    let rows = rows.map(|(_, row)| row.trim().trim_start_matches("· ").to_owned());
    rows.collect()
}

/// The rows of the last frame the console drew: what the pane shows when the drive ends.
fn last_rows(frames: &Path) -> Result<Vec<String>, Box<dyn Error>> {
    let entries = crate::session_files::frame_entries(frames)?;
    let last = entries.last().ok_or("no frame was dumped")?;
    Ok(rows_of(&std::fs::read_to_string(last.path())?))
}

/// `yi console --headless` on `socket`, 160 columns wide so a path stays on one row.
fn console(dir: &Path, home: &Path, socket: &Path, script: &str) -> TestResult {
    let (keys, frames) = (dir.join("keys"), dir.join("frames"));
    std::fs::write(&keys, script)?;
    let _fresh = std::fs::remove_dir_all(&frames);
    let status = crate::yi_bin::yi_command(home)
        .args(["console", "--headless", "--size", "160x40", "--socket"])
        .arg(socket)
        .arg("--cwd")
        .arg(dir.join("repo"))
        .arg("--keys")
        .arg(&keys)
        .arg("--frames")
        .arg(&frames)
        .stdin(std::process::Stdio::null())
        .status()?;
    assert!(status.success(), "the console drive exited {status}");
    Ok(())
}

/// The owner's demo: `/update` typed in the console shows the update's own lines in the pane and
/// the server moves onto the file it installed; the session then answers from the new server.
#[test]
fn slash_update_in_the_console_shows_the_update_and_moves_the_server() -> TestResult {
    let dir = Scratch::new("yi-slash-update")?;
    let home = dir.home()?;
    let bin = dir.join("bin");
    let path = put(&bin, &shipped(&home))?;
    std::fs::create_dir_all(dir.join("repo"))?;
    let (daemon, socket) = spawn_daemon_from(
        yi_command_at(&path, &home),
        &dir,
        &home,
        &["--model", "faux/faux-1"],
    )?;
    let mut old = Reaped(daemon);
    let _stopped = Stopped(socket.clone());
    let mut client = DaemonClient::connect(&socket)?;
    let hello = client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let version = hello["result"]["info"]["version"].as_str().unwrap_or("?");
    let session = new_session(&mut client, "n", &dir.join("repo"))?;
    prompt(&mut client, "p", &session, "before the update")?;

    // A release whose `update` renames a new build over its own path, says so, then asks a
    // running server to move unless a server runs it, as `yi update` does; other verbs are the
    // shipped binary.
    let release = dir.join("release-yi");
    std::fs::copy(shipped(&home), &release)?;
    let (shipped, bin_shown, socket_shown) = (shipped(&home), bin.display(), socket.display());
    let said = format!("installed 0.1 → 0.2 at {bin_shown}");
    let script = format!(
        "#!/bin/sh\ncase \"$1\" in update) ln -f '{}' '{bin_shown}/.yi-new' && mv '{bin_shown}/.yi-new' '{bin_shown}/yi' && echo '{said}' && {{ [ -n \"$YI_SERVED_WORKER\" ] || '{bin_shown}/yi' worker replace --if-running --socket '{socket_shown}'; }};; *) exec '{}' \"$@\";; esac\n",
        release.display(),
        shipped.display()
    );
    std::fs::write(dir.join("new-yi"), script)?;
    std::fs::set_permissions(
        dir.join("new-yi"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )?;
    put(&bin, &dir.join("new-yi"))?;

    // The new server says it after the pane's replay; `/update status` then reaches it alone.
    console(
        &dir,
        &home,
        &socket,
        "wait-frame 8000 1 BE\nkey enter\nwait-frame 15000 faux:\nwait-idle 15000\ntype /update\nkey enter\n\
         wait-frame 30000 installed 0.1\nwait-frame 60000 this session loaded again from disk\n\
         type /update status\nkey enter\nwait-frame 15000 is still the file the server started from\nquit\n",
    )?;
    assert!(
        pane_rows(&dir.join("frames"))?.contains(&said),
        "the update's own line is not a row of the pane"
    );
    let rows = last_rows(&dir.join("frames"))?;
    let new_pid = |row: &String, tail: &str| {
        let pid = row.strip_prefix("server pid ")?.split(' ').next()?;
        let whole = format!("server pid {pid} {tail}");
        (*row == whole && pid != old.0.id().to_string()).then(|| pid.to_owned())
    };
    let moved = format!("now serves yi {version}; this session loaded again from disk");
    let told = rows.iter().find_map(|row| new_pid(row, &moved));
    assert!(told.is_some(), "the pane does not keep the move: {rows:?}");
    let path = path.display();
    let serving = format!("serves yi {version} from {path}");
    assert_eq!(
        rows.iter().find_map(|row| new_pid(row, &serving)),
        told,
        "the server that said the move does not answer /update status: {rows:?}"
    );
    assert!(
        rows.contains(&format!("{path} is still the file the server started from")),
        "the new server does not say its file is current: {rows:?}"
    );
    wait_until(Instant::now() + Duration::from_secs(60), || {
        Ok(old.0.try_wait()?.is_some())
    })?;
    Ok(())
}

/// While `/update`'s child runs a second is refused by name and `/reload` is held; once it is done
/// the move it asks for runs. An app's button asks from no session and still gets its lines.
#[test]
fn a_running_update_refuses_a_second_and_holds_every_other_handover() -> TestResult {
    let dir = Scratch::new("yi-update-once")?;
    let home = dir.home()?;
    let bin = dir.join("bin");
    let path = put(&bin, &shipped(&home))?;
    std::fs::create_dir_all(dir.join("repo"))?;
    let (daemon, socket) = spawn_daemon_from(
        yi_command_at(&path, &home),
        &dir,
        &home,
        &["--model", "faux/faux-1"],
    )?;
    let mut old = Reaped(daemon);
    let _stopped = Stopped(socket.clone());
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "n", &dir.join("repo"))?;
    prompt(&mut client, "p", &session, "before the update")?;
    // A release whose `update` says it started, then waits for `go` (30 s at most, so a failed
    // run leaves nothing behind); the file is already new, so the server moves once it is done.
    let go = dir.join("go");
    let script = format!(
        "#!/bin/sh\ncase \"$1\" in update) echo started; i=0; while [ ! -e '{}' ] && [ $i -lt 600 ]; do sleep 0.05; i=$((i+1)); done;; *) exec '{}' \"$@\";; esac\n",
        go.display(),
        shipped(&home).display()
    );
    std::fs::write(dir.join("new-yi"), script)?;
    std::fs::set_permissions(
        dir.join("new-yi"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )?;
    put(&bin, &dir.join("new-yi"))?;
    let line = |text: &str| json!({"sessionId": session, "line": text});
    client.send(
        "u1",
        "_yi/slash",
        json!({"sessionId": "", "line": "update"}),
    )?;
    let started = client.read_until(|frame| frame["params"]["update"]["text"] == "started")?;
    assert_eq!(
        started.last().map(|f| &f["params"]["sessionId"]),
        Some(&json!(""))
    );
    let answer = |frame: Value| frame["result"]["text"].as_str().map(str::to_owned);
    let second = answer(client.request("u2", "_yi/slash", line("update"))?);
    assert_eq!(
        second.as_deref(),
        Some("an /update is already running; its lines go to the session that asked")
    );
    let reload = answer(client.request("a", "_yi/slash", line("reload"))?);
    assert!(
        reload
            .as_deref()
            .is_some_and(|text| text.contains("Reload queued")),
        "{reload:?}"
    );
    assert!(
        old.0.try_wait()?.is_none(),
        "a handover ran beside the update"
    );
    std::fs::write(&go, "")?;
    let moved = answer(
        client
            .read_until(|frame| frame["id"] == "u1")?
            .pop()
            .unwrap_or_default(),
    );
    assert!(
        moved
            .as_deref()
            .is_some_and(|said| said.contains(" now serves yi ")),
        "the update's own move did not run once it was done: {moved:?}"
    );
    wait_until(Instant::now() + Duration::from_secs(60), || {
        Ok(old.0.try_wait()?.is_some())
    })?;
    Ok(())
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn reload_before_snapshot_settles_waits_for_snapshot() -> TestResult {
    let dir = Scratch::new("yi-handover-snapshot")?;
    let home = dir.home()?;
    let installed = install(&home, &shipped(&home))?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let mut command = yi_command_at(&installed, &home);
    command.env(
        "YI_KERNEL_VENV",
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("drive-kernel-venv"),
    );
    let (daemon, socket) = spawn_daemon_from(command, &dir, &home, &["--model", "faux/faux-1"])?;
    let mut old = Reaped(daemon);
    let _stopped = Stopped(socket.clone());
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "n", &root)?;
    let cell = json!({"sessionId": session, "code": "g = (i for i in range(3))", "token": "t"});
    let call = client.request("k", "_yi/kernel_execute", cell)?["result"]["callId"]
        .as_str()
        .ok_or("no callId")?
        .to_owned();
    client.read_until(|frame| {
        let update = &frame["params"]["update"];
        update["toolCallId"] == call.as_str() && update["status"] == "completed"
    })?;
    let queued = client.request(
        "r",
        "_yi/slash",
        json!({"sessionId": session, "line": "reload"}),
    )?;
    let text = queued["result"]["text"]
        .as_str()
        .ok_or("no reload answer")?;
    assert!(text.contains("Reload queued"), "{text}");
    assert!(text.contains("snapshot"), "{text}");
    assert!(
        !text.contains("held until") && !text.contains("it then runs by itself"),
        "{text}"
    );
    assert!(
        old.0.try_wait()?.is_none(),
        "reload moved before the snapshot settled"
    );
    wait_until(Instant::now() + Duration::from_secs(30), || {
        Ok(written(&dir, &session, ".dill"))
    })?;
    let first = client.request(
        "a1",
        "_yi/slash",
        json!({"sessionId": session, "line": "reload"}),
    )?["result"]["text"]
        .as_str()
        .ok_or("no reload answer")?
        .to_owned();
    let second = client.request(
        "a2",
        "_yi/slash",
        json!({"sessionId": session, "line": "reload"}),
    )?["result"]["text"]
        .as_str()
        .ok_or("no reload answer")?
        .to_owned();
    assert_eq!(
        first, second,
        "the same settled state produced different blocker lists"
    );
    let accepted = client.request(
        "accept",
        "_yi/slash",
        json!({"sessionId": session, "line": "reload --accept-kernel-loss"}),
    )?;
    let accepted = accepted["result"]["text"]
        .as_str()
        .ok_or("no accepted answer")?;
    assert!(
        accepted.contains("now serves yi") || accepted.contains("Reload queued"),
        "{accepted}"
    );
    wait_until(Instant::now() + Duration::from_secs(30), || {
        Ok(old.0.try_wait()?.is_some())
    })?;
    let mut fresh = reconnect(&socket)?;
    fresh.request("i2", "initialize", json!({"protocolVersion": 2}))?;
    let resumed = fresh.request(
        "resume",
        "session/resume",
        json!({"sessionId": session, "cwd": root}),
    )?;
    assert!(resumed.get("result").is_some(), "{resumed}");
    Ok(())
}

#[test]
fn each_reload_form_loads_again_on_a_server_whose_file_is_unchanged() -> TestResult {
    let dir = Scratch::new("yi-slash-reload")?;
    let home = dir.home()?;
    let path = put(&dir.join("bin"), &shipped(&home))?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let (daemon, socket) = spawn_daemon_from(
        yi_command_at(&path, &home),
        &dir,
        &home,
        &["--model", "faux/faux-1"],
    )?;
    let mut old = Reaped(daemon);
    let _stopped = Stopped(socket.clone());
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "n", &root)?;
    prompt(&mut client, "p", &session, "said before the reloads")?;
    let line = |text: &str| json!({"sessionId": session, "line": text});
    let mut ask = |id: &str, method: &str, params: Value| -> Result<Vec<Value>, Box<dyn Error>> {
        client.send(id, method, params)?;
        client.read_until(|frame| frame["id"] == id)
    };
    let text = |frames: &[Value]| {
        let answer = frames.iter().find(|frame| frame.get("result").is_some());
        answer.map(|frame| frame["result"]["text"].to_string())
    };
    let cwd = root.display().to_string();
    let resume = json!({"sessionId": session, "cwd": cwd, "replayFrom": 0});

    let worker = worker_pids(&root)?;
    let mistyped = ask("m", "_yi/slash", line("reload everything"))?;
    let usage = json!(yi_runtime::image::USAGE).to_string();
    assert_eq!(text(&mistyped), Some(usage.clone()), "{mistyped:?}");
    let replaced =
        |frame: &Value| frame["params"]["update"]["sessionUpdate"] == "_yi/worker_replaced";
    assert_eq!(
        text(&ask("s", "_yi/slash", line("reload all"))?),
        Some(usage)
    );
    let mut moved = Vec::new();
    wait_until(Instant::now() + Duration::from_secs(30), || {
        moved = ask("r", "_yi/slash", line("reload project"))?;
        Ok(!text(&moved)
            .unwrap_or_default()
            .contains("is still starting"))
    })?;
    assert!(moved.iter().any(replaced));
    let project = text(&moved).unwrap_or_default();
    let opening = format!("\"project {cwd} restarted on ");
    assert!(
        project.starts_with(&opening) && project.ends_with("; 1 session(s) loaded again\""),
        "{moved:?}"
    );
    let resumed = ask("rp", "session/resume", resume.clone())?;
    let opening = format!("project {cwd} restarted on ");
    assert!(
        said_after_replay(&resumed, |said| said.starts_with(&opening)),
        "the project's restart is not said after the replay: {resumed:?}"
    );
    let restarted = worker_pids(&root)?;
    assert!(restarted.len() == 1 && restarted != worker, "{restarted:?}");
    let status = text(&ask("st", "_yi/slash", line("update status"))?).unwrap_or_default();
    assert!(
        !status.contains("project "),
        "the project kept an override of the server's own build: {status}"
    );

    let kept = ask("u", "_yi/slash", line("update"))?;
    let refusal = kept.iter().any(|frame| {
        let update = &frame["params"]["update"];
        update["sessionUpdate"] == "_yi/notice"
            && update["text"]
                .as_str()
                .is_some_and(|t| t.ends_with("is not the installed binary"))
    });
    assert!(refusal, "the update's own refusal is not relayed: {kept:?}");
    let last = text(&kept).unwrap_or_default();
    assert!(
        last.starts_with("\"update failed (exit status: 1): error: ")
            && last.ends_with("is not the installed binary; this server keeps serving\""),
        "{last}"
    );
    assert!(
        old.0.try_wait()?.is_none(),
        "an update with nothing new moved the server"
    );

    // Incident: sent unread, a refusal while the resumed session still built sat out the exit
    // wait; the resume answers from disk, and a reload onto an unchanged file is not held.
    let mut all = Vec::new();
    wait_until(Instant::now() + Duration::from_secs(30), || {
        all = ask("a", "_yi/slash", line("reload"))?;
        Ok(!text(&all).unwrap_or_default().contains("is still starting"))
    })?;
    assert!(
        text(&all).is_some_and(|said| said.contains(" now serves yi ")),
        "/reload did not hand over: {all:?}"
    );
    wait_until(Instant::now() + Duration::from_secs(60), || {
        Ok(old.0.try_wait()?.is_some())
    })?;
    let mut fresh = reconnect(&socket)?;
    fresh.send("r2", "session/resume", resume)?;
    let resumed = fresh.read_until(|frame| frame["id"] == "r2")?;
    assert!(
        resumed
            .iter()
            .any(|frame| frame.to_string().contains("said before the reloads")),
        "the session did not come back after /reload: {resumed:?}"
    );
    let old_pid = format!("server pid {} ", old.0.id());
    let moved = |said: &str| {
        said.starts_with("server pid ")
            && !said.starts_with(&old_pid)
            && said.ends_with("; this session loaded again from disk")
    };
    assert!(
        said_after_replay(&resumed, moved),
        "the new server's move is not said after the replay: {resumed:?}"
    );
    Ok(())
}

/// A notice matching `said` comes after the last replayed frame, so a pane redrawn from the
/// replay still shows it.
fn said_after_replay(frames: &[Value], said: impl Fn(&str) -> bool) -> bool {
    let update = |frame: &Value| frame["params"]["update"].clone();
    let shown = frames.iter().rposition(|frame| {
        let update = update(frame);
        update["sessionUpdate"] == "_yi/notice" && update["text"].as_str().is_some_and(&said)
    });
    let history = frames
        .iter()
        .rposition(|frame| update(frame)["sessionUpdate"] == "_yi/replay");
    history.is_some() && shown > history
}

/// An installed console under a real pty, driven over its control socket.
struct InstalledConsole {
    harness: Reaped,
    stream: std::os::unix::net::UnixStream,
    control: PathBuf,
    raw: PathBuf,
}

impl InstalledConsole {
    /// It has its server once it is idle, which it is not while connecting.
    fn start(
        dir: &Scratch,
        home: &Path,
        installed: &Path,
        socket: &Path,
    ) -> Result<Self, Box<dyn Error>> {
        let control = dir.unix_socket("c.sock");
        let started = std::os::unix::net::UnixListener::bind(&control)?;
        let raw = dir.join("raw");
        #[expect(
            clippy::disallowed_methods,
            reason = "the console's exec is only observable under a real pty"
        )]
        let harness = std::process::Command::new("python3")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../scripts/tui_pty.py"
            ))
            .args([
                "--seconds",
                "90",
                "--cols",
                "140",
                "--rows",
                "40",
                "--stdin",
                "--binary",
            ])
            .arg(installed)
            .arg("--home")
            .arg(home)
            .arg("--raw")
            .arg(&raw)
            .args(["--", "console", "--socket"])
            .arg(socket)
            .arg("--control")
            .arg(&control)
            .envs([("SHELL", "/bin/sh"), ("ENV", "/dev/null")])
            .current_dir(dir.join("repo"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()?;
        let harness = Reaped(harness);
        // The console has read its own file once it dials the control socket, and has its server
        // once it is idle, which it is not while connecting.
        started.set_nonblocking(true)?;
        let deadline = Instant::now() + Duration::from_secs(30);
        let stream = loop {
            match started.accept() {
                Ok((stream, _)) => break stream,
                Err(_) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                Err(error) => return Err(format!("the console never ran: {error}").into()),
            }
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(30)))?;
        let console = Self {
            harness,
            stream,
            control,
            raw,
        };
        console.step("wait-idle 20000")?;
        Ok(console)
    }

    /// Waits for `text` among what the console wrote. A cell that already holds its letter is
    /// not written again, so this reads the letters and not the gaps between them.
    fn drawn(&self, text: &str) -> TestResult {
        let want: String = text.split_whitespace().collect();
        let shown = || -> Result<bool, Box<dyn Error>> {
            let raw = String::from_utf8_lossy(&std::fs::read(&self.raw)?).into_owned();
            let mut letters = String::new();
            for (n, part) in raw.split('\x1b').enumerate() {
                let text = match part.strip_prefix('[') {
                    Some(rest) if n > 0 => rest
                        .find(|c: char| c.is_ascii_alphabetic())
                        .and_then(|end| rest.get(end + 1..))
                        .unwrap_or_default(),
                    _ => part,
                };
                letters.extend(text.chars().filter(|c| !c.is_whitespace()));
            }
            Ok(letters.contains(&want))
        };
        wait_until(Instant::now() + Duration::from_secs(20), shown)
            .map_err(|_| format!("the console never showed {text:?}").into())
    }

    /// Keys reach a console on a real screen by its terminal only.
    fn keys(&mut self, bytes: &str) -> TestResult {
        let typed = self.harness.0.stdin.as_mut().ok_or("no keyboard")?;
        std::io::Write::write_all(typed, bytes.as_bytes())?;
        Ok(std::io::Write::flush(typed)?)
    }

    fn step(&self, step: &str) -> TestResult {
        std::io::Write::write_all(&mut &self.stream, format!("{step}\n").as_bytes())?;
        let mut answer = String::new();
        let mut answers = std::io::BufReader::new(self.stream.try_clone()?);
        std::io::BufRead::read_line(&mut answers, &mut answer)?;
        match answer.trim_end() {
            "ok" => Ok(()),
            said => Err(format!("the console did not do {step:?}: {said}").into()),
        }
    }
}

/// Puts a file that answers `--version` at the install path and moves the server onto it by
/// `/reload`; anything else it is run as writes the answered path.
fn replace_and_reload(
    dir: &Scratch,
    home: &Path,
    socket: &Path,
) -> Result<PathBuf, Box<dyn Error>> {
    let marker = dir.join("execed");
    let probe = dir.join("probe");
    let script = format!(
        "#!/bin/sh\n[ \"$1\" = --version ] && exit 0\nprintf '\\nEXECED\\n'\n{{ echo \"$*\"; stty -a; }} > '{}'\n",
        marker.display()
    );
    std::fs::write(&probe, script)?;
    std::fs::set_permissions(&probe, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    install(home, &probe)?;
    let mut client = DaemonClient::connect(socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let reload = json!({"sessionId": "none", "line": "reload"});
    // The console's own new session refuses the move until it has started.
    wait_until(Instant::now() + Duration::from_secs(30), || {
        let moved = client.request("a", "_yi/slash", reload.clone())?;
        Ok(moved.to_string().contains("now serves yi"))
    })?;
    Ok(marker)
}

/// Dies with a console that restarts under a live shell: the program in it is hung up with the
/// old console. It says it waits, and restarts once the shell is closed.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn an_installed_console_with_a_shell_open_waits_to_restart() -> TestResult {
    let dir = Scratch::new("yi-console-held")?;
    let home = dir.home()?;
    let installed = install(&home, &shipped(&home))?;
    std::fs::create_dir_all(dir.join("repo"))?;
    let command = crate::yi_bin::yi_command(&home);
    let (daemon, socket) = spawn_daemon_from(command, &dir, &home, &["--model", "faux/faux-1"])?;
    let mut old = Reaped(daemon);
    let _stopped = Stopped(socket.clone());
    let mut console = InstalledConsole::start(&dir, &home, &installed, &socket)?;
    let pid = dir.join("repo").join("job");
    let mut client = DaemonClient::connect(&socket)?;
    wait_until(Instant::now() + Duration::from_secs(20), || {
        let listed = client.request("l", "session/list", json!({}))?;
        Ok(listed["result"]["sessions"]
            .as_array()
            .is_some_and(|all| !all.is_empty()))
    })?;
    // The first key a person types only ends the title; an arrow does nothing after it.
    console.keys("\x1b[C")?;
    console.keys("\x1by")?;
    console.keys("sh -c 'echo $$ > job; exec sleep 60'\r")?;
    wait_until(Instant::now() + Duration::from_secs(20), || {
        Ok(std::fs::read_to_string(&pid).is_ok_and(|text| text.ends_with('\n')))
    })?;
    let job = std::fs::read_to_string(&pid)?.trim().to_owned();
    let marker = replace_and_reload(&dir, &home, &socket)?;
    wait_until(Instant::now() + Duration::from_secs(60), || {
        Ok(old.0.try_wait()?.is_some())
    })?;
    console.drawn("this console restarts once its shells and browser panes are closed")?;
    assert!(
        crate::serve_signals::alive(&job),
        "the program went with the restart"
    );
    assert!(!marker.exists(), "the console restarted under a live shell");
    crate::serve_signals::signal(&job, "KILL")?;
    console.keys("exit\r")?;
    wait_until(Instant::now() + Duration::from_secs(30), || {
        Ok(console.harness.0.try_wait()?.is_some())
    })?;
    assert!(
        marker.exists(),
        "a console with nothing left to lose restarts"
    );
    Ok(())
}

/// Dies with an install that replaced itself ending the programs in open terminals: a connect
/// waits for them and says so, and a person's own `/reload` goes ahead.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_terminal_running_a_program_holds_an_automatic_upgrade_and_not_an_asked_one() -> TestResult {
    use crate::serve_signals::alive;
    let dir = Scratch::new("yi-handover-held")?;
    let home = dir.home()?;
    let installed = install(&home, &shipped(&home))?;
    let root = dir.join("a");
    std::fs::create_dir_all(&root)?;
    let mut command = yi_command_at(&installed, &home);
    command.env("SHELL", "/bin/sh").env("ENV", "/dev/null");
    let (daemon, socket) = spawn_daemon_from(command, &dir, &home, &["--model", "faux/faux-1"])?;
    let mut old = Reaped(daemon);
    let _stopped = Stopped(socket.clone());
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "n", &root)?;
    prompt(&mut client, "p", &session, "said before the upgrade")?;
    let opened = client.request("o", "_yi/pty_open", json!({"sessionId": session}))?;
    let terminal = opened["result"]["terminalId"]
        .as_str()
        .ok_or("no terminal")?;
    let file = root.join("job");
    let line = "sh -c 'echo $$ > job; exec sleep 60'\n";
    let data = crate::serve_pty::base64(line.as_bytes());
    let typed = json!({"sessionId": session, "terminalId": terminal, "data": data});
    client.request("t", "_yi/pty_input", typed)?;
    wait_until(Instant::now() + Duration::from_secs(20), || {
        Ok(std::fs::read_to_string(&file).is_ok_and(|text| text.ends_with('\n')))
    })?;
    let job = std::fs::read_to_string(&file)?.trim().to_owned();

    let release = dir.join("release-yi");
    std::fs::copy(shipped(&home), &release)?;
    install(&home, &release)?;
    let mut later = DaemonClient::connect(&socket)?;
    let answer = later.request("i2", "initialize", json!({"protocolVersion": 2}))?;
    assert_eq!(
        answer["result"]["_meta"]["yi"]["upgrade"]["waiting"],
        json!(["1 terminal(s) running a program"]),
        "{answer}"
    );
    assert!(alive(&job), "the upgrade ended the program");
    let reload = json!({"sessionId": "none", "line": "reload"});
    let moved = later.request("a", "_yi/slash", reload)?;
    assert!(moved.to_string().contains("now serves yi"), "{moved}");
    wait_until(Instant::now() + Duration::from_secs(30), || {
        Ok(old.0.try_wait()?.is_some())
    })
}

/// The owner's console after `yi update`: an installed console whose file was replaced by one
/// that answers `--version` gives the terminal back (alternate screen left, cursor shown, cooked
/// mode) and runs that file with its own arguments when its server comes back.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn an_installed_console_restarts_on_its_replaced_file_with_the_terminal_given_back() -> TestResult {
    let dir = Scratch::new("yi-console-restart")?;
    let home = dir.home()?;
    let installed = install(&home, &shipped(&home))?;
    std::fs::create_dir_all(dir.join("repo"))?;
    let (daemon, socket) = spawn_daemon_from(
        crate::yi_bin::yi_command(&home),
        &dir,
        &home,
        &["--model", "faux/faux-1"],
    )?;
    let mut old = Reaped(daemon);
    let _stopped = Stopped(socket.clone());
    let mut console = InstalledConsole::start(&dir, &home, &installed, &socket)?;
    let marker = replace_and_reload(&dir, &home, &socket)?;
    wait_until(Instant::now() + Duration::from_secs(60), || {
        Ok(old.0.try_wait()?.is_some())
    })?;
    wait_until(Instant::now() + Duration::from_secs(60), || {
        Ok(console.harness.0.try_wait()?.is_some())
    })?;
    let said = std::fs::read_to_string(&marker)?;
    let args = format!(
        "console --socket {} --control {} --here",
        socket.display(),
        console.control.display()
    );
    assert!(
        said.starts_with(&args),
        "the console did not run its file with its own arguments: {said}"
    );
    let modes: Vec<&str> = said.split_whitespace().collect();
    assert!(
        modes.contains(&"icanon") && modes.contains(&"echo"),
        "the terminal was left in raw mode: {said}"
    );
    let raw = std::fs::read(&console.raw)?;
    let marker = b"EXECED";
    let at = raw.windows(marker.len()).position(|w| w == marker);
    let before = raw
        .get(..at.ok_or("the replaced file never ran")?)
        .unwrap_or_default();
    let count = |escape: &[u8]| {
        before
            .windows(escape.len())
            .filter(|w| *w == escape)
            .count()
    };
    let last = |escape: &[u8]| before.windows(escape.len()).rposition(|w| w == escape);
    assert_eq!(
        count(b"\x1b[?1049h"),
        1,
        "the console did not enter the alternate screen once"
    );
    assert_eq!(
        count(b"\x1b[?1049l"),
        1,
        "the console did not leave the alternate screen"
    );
    assert!(
        last(b"\x1b[?25h") >= last(b"\x1b[?25l"),
        "the cursor was left hidden"
    );
    Ok(())
}
