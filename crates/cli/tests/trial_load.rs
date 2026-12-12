//! A project's worker moved onto a trial build: held until its turn ends, the asking session
//! woken on the new build, the installed build back when the trial cannot serve, and the trial
//! dropped at the next server handover.
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::daemon::spawn_daemon_from;
use crate::reaped::Reaped;
use crate::scratch::Scratch;
use crate::serve_daemon::{DaemonClient, new_session, wait_until, worker_pids};
use crate::serve_handover::{Stopped, install, link_or_copy, prompt, reconnect, shipped};
use crate::yi_bin::yi_command_at;

type TestResult = Result<(), Box<dyn Error>>;

/// A server on the installed copy of the binary under test, with one session in `repo/`.
struct Served {
    _daemon: Reaped,
    _stopped: Stopped,
    socket: PathBuf,
    client: DaemonClient,
    root: PathBuf,
    session: String,
}

/// `home` comes from the caller, since [`Scratch::home`] writes its config again.
fn serve(dir: &Scratch, home: &Path, flags: &[&str]) -> Result<Served, Box<dyn Error>> {
    let installed = install(home, &shipped(home))?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let (daemon, socket) = spawn_daemon_from(yi_command_at(&installed, home), dir, home, flags)?;
    let (daemon, stopped) = (Reaped(daemon), Stopped(socket.clone()));
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "n", &root)?;
    Ok(Served {
        _daemon: daemon,
        _stopped: stopped,
        socket,
        client,
        root,
        session,
    })
}

/// A file that runs the binary under test for the commands `serves` matches and exits 3 for
/// the rest.
fn script(home: &Path, at: &Path, serves: &str) -> Result<PathBuf, Box<dyn Error>> {
    let bin = shipped(home);
    let body = format!(
        "#!/bin/sh\ncase \"$1\" in {serves}) exec '{}' \"$@\";; esac\nexit 3\n",
        bin.display()
    );
    std::fs::write(at, body)?;
    std::fs::set_permissions(at, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    Ok(at.to_path_buf())
}

fn replace(served: &mut Served, id: &str, params: Value) -> Result<Value, Box<dyn Error>> {
    let mut params = params;
    params["cwd"] = json!(served.root.display().to_string());
    served.client.request(id, "_yi/worker_replace", params)
}

fn status(client: &mut DaemonClient, id: &str, session: &str) -> Result<String, Box<dyn Error>> {
    let line = json!({"sessionId": session, "line": "update status"});
    let answer = client.request(id, "_yi/slash", line)?;
    Ok(answer["result"]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned())
}

/// The session's ledger lines, once one names `text` and a model answer follows it.
fn woken(dir: &Path, session: &str, text: &str) -> Result<bool, Box<dyn Error>> {
    let files = crate::session_files::session_files(&dir.join("sessions"))?;
    let Some(file) = files.iter().find(|f| f.to_string_lossy().contains(session)) else {
        return Ok(false);
    };
    let ledger = std::fs::read_to_string(file)?;
    let after = ledger.find(text).and_then(|at| ledger.get(at..));
    Ok(after.is_some_and(|rest| rest.contains("\"role\":\"assistant\"")))
}

/// Dies with a session that asks for a trial from inside its own turn: refused as busy, the
/// turn can never end with the swap still pending.
#[test]
fn a_held_replace_answers_with_what_it_waits_on_and_swaps_when_the_turn_ends() -> TestResult {
    let dir = Scratch::new("yi-trial-held")?;
    let home = dir.home()?;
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
    let mut served = serve(&dir, &home, &["--model", "silent/m1"])?;
    let session = served.session.clone();
    let params = json!({"sessionId": session, "prompt": [{"type": "text", "text": "wait"}]});
    served.client.send("p", "session/prompt", params)?;
    (served.client).read_until(|frame| frame["params"]["update"]["state"] == "running")?;
    let before = worker_pids(&served.root)?;

    let binary = shipped(&home);
    let held = replace(
        &mut served,
        "w",
        json!({"binary": binary, "whenIdle": true}),
    )?;
    let running = format!("session {session} is running a turn");
    assert!(
        held["error"]["data"]["waiting"]
            .to_string()
            .contains(&running),
        "the held replace does not name the running turn: {held}"
    );
    assert_eq!(
        worker_pids(&served.root)?,
        before,
        "a busy worker was retired"
    );

    served
        .client
        .send("c", "session/cancel", json!({"sessionId": session}))?;
    wait_until(Instant::now() + Duration::from_secs(60), || {
        let now = worker_pids(&served.root)?;
        Ok(now.len() == 1 && now != before)
    })?;
    Ok(())
}

/// Dies with a trial that loads but leaves its asker asleep: nobody types, so the session never
/// learns it now runs the fix.
#[test]
fn a_trial_wakes_the_session_that_asked_and_shows_in_update_status() -> TestResult {
    let dir = Scratch::new("yi-trial-wake")?;
    let home = dir.home()?;
    let mut served = serve(&dir, &home, &["--model", "faux/faux-1"])?;
    let session = served.session.clone();
    prompt(&mut served.client, "p", &session, "said before the trial")?;
    let trial = dir.join("trial-yi");
    link_or_copy(&shipped(&home), &trial)?;

    let text = "The trial build is loaded; carry on with the task.";
    let wake = json!({"sessionId": session, "text": text});
    let asked = json!({"binary": trial, "trial": "abc1234", "wake": wake});
    let swapped = replace(&mut served, "w", asked)?;
    assert!(swapped.get("error").is_none(), "{swapped}");
    wait_until(Instant::now() + Duration::from_secs(30), || {
        woken(&dir, &session, text)
    })?;
    let rows = status(&mut served.client, "s", &session)?;
    let root = served.root.display();
    assert!(
        rows.lines().any(|row| row
            .starts_with(&format!("project {root} runs trial build abc1234 (yi "))
            && row.ends_with("+trial.abc1234)")),
        "{rows}"
    );
    Ok(())
}

/// Dies with a trial build that starts and dies at once: its override stays, every later
/// request starts it again, and the project is gone until the server restarts.
#[test]
fn a_trial_that_cannot_serve_puts_the_project_back_on_the_installed_build() -> TestResult {
    let dir = Scratch::new("yi-trial-falls-back")?;
    let home = dir.home()?;
    let mut served = serve(&dir, &home, &["--model", "faux/faux-1"])?;
    let session = served.session.clone();
    prompt(&mut served.client, "p", &session, "said before the trial")?;
    let broken = script(&home, &dir.join("broken-yi"), "--version")?;

    let wake = json!({"sessionId": session, "text": "unused"});
    let asked = json!({"binary": broken, "trial": "dead123", "wake": wake});
    let answer = replace(&mut served, "w", asked)?;
    let said = "did not start";
    let back = "is back on the installed build";
    let message = answer["error"]["message"].to_string();
    assert!(message.contains(said) && message.contains(back), "{answer}");
    wait_until(Instant::now() + Duration::from_secs(60), || {
        woken(&dir, &session, back)
    })?;
    prompt(
        &mut served.client,
        "p2",
        &session,
        "said after the fall back",
    )?;
    let rows = status(&mut served.client, "s", &session)?;
    assert!(!rows.contains("trial build"), "{rows}");
    Ok(())
}

/// Dies with a file that cannot even say its version retiring the worker before anything
/// learns it cannot serve.
#[test]
fn a_binary_that_fails_the_probe_is_refused_before_the_worker_is_touched() -> TestResult {
    let dir = Scratch::new("yi-trial-probe")?;
    let home = dir.home()?;
    let mut served = serve(&dir, &home, &["--model", "faux/faux-1"])?;
    let session = served.session.clone();
    prompt(&mut served.client, "p", &session, "said before the replace")?;
    let before = worker_pids(&served.root)?;
    let mute = script(&home, &dir.join("mute-yi"), "--never")?;

    let answer = replace(
        &mut served,
        "w",
        json!({"binary": mute, "trial": "mute123"}),
    )?;
    let message = answer["error"]["message"].to_string();
    assert!(
        message.contains("cannot start") && message.contains("nothing was replaced"),
        "{answer}"
    );
    assert_eq!(worker_pids(&served.root)?, before, "the worker was touched");
    Ok(())
}

/// Dies with a project whose worker is gone and whose one recovery verb answers "no worker
/// serves" for exactly that reason.
#[test]
fn reload_project_starts_a_root_whose_worker_died() -> TestResult {
    let dir = Scratch::new("yi-trial-dead")?;
    let home = dir.home()?;
    let mut served = serve(&dir, &home, &["--model", "faux/faux-1"])?;
    let session = served.session.clone();
    prompt(
        &mut served.client,
        "p",
        &session,
        "said before the worker died",
    )?;
    let worker = worker_pids(&served.root)?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the worker is a grandchild the test can only reach by its pid"
    )]
    let killed = std::process::Command::new("kill")
        .arg("-9")
        .args(&worker)
        .status()?;
    assert!(killed.success());
    let line = json!({"sessionId": session, "line": "reload project"});
    let deadline = Instant::now() + Duration::from_secs(30);
    let answer = loop {
        let answer = served.client.request("r", "_yi/slash", line.clone())?;
        let text = answer["result"]["text"].to_string();
        // The kill's close is read on the server's own clock; until then it writes to the corpse.
        let early = {
            wait_until(Instant::now() + Duration::from_secs(30), || {
                let rows = status(&mut served.client, "before-replace", &served.session)?;
                Ok(!rows.contains("is still starting"))
            })?;
            status(&mut served.client, "early", &served.session)?.contains("upgrade waits on")
        };
        let early = early
            || text.contains("exited before it answered")
            || text.contains("the worker exited");
        if !early || Instant::now() > deadline {
            break text;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(answer.contains("started again on"), "{answer}");
    wait_until(Instant::now() + Duration::from_secs(30), || {
        Ok(worker_pids(&served.root)?.len() == 1)
    })?;
    Ok(())
}

/// Dies with a trial outliving a real update: the server moves onto the new install and the
/// project keeps running code that only ever lived in a lane.
#[test]
fn a_handover_drops_a_trial_and_keeps_a_plain_override() -> TestResult {
    let dir = Scratch::new("yi-trial-handover")?;
    let home = dir.home()?;
    let mut served = serve(&dir, &home, &["--model", "faux/faux-1"])?;
    let plain_root = dir.join("plain");
    std::fs::create_dir_all(&plain_root)?;
    let plain_session = new_session(&mut served.client, "m", &plain_root)?;
    prompt(
        &mut served.client,
        "p",
        &served.session.clone(),
        "said in the trial root",
    )?;
    prompt(
        &mut served.client,
        "q",
        &plain_session,
        "said in the plain root",
    )?;
    let (trial, plain) = (dir.join("trial-yi"), dir.join("plain-yi"));
    link_or_copy(&shipped(&home), &trial)?;
    link_or_copy(&shipped(&home), &plain)?;
    let tried = replace(
        &mut served,
        "t",
        json!({"binary": trial, "trial": "abc1234"}),
    )?;
    assert!(tried.get("error").is_none(), "{tried}");
    let plain_cwd = plain_root.display().to_string();
    let asked = json!({"cwd": plain_cwd, "binary": plain});
    let kept = served.client.request("k", "_yi/worker_replace", asked)?;
    assert!(kept.get("error").is_none(), "{kept}");

    let release = dir.join("release-yi");
    std::fs::copy(shipped(&home), &release)?;
    install(&home, &release)?;
    let mut fresh = reconnect(&served.socket)?;
    let rows = status(&mut fresh, "s", &served.session)?;
    let plain = std::fs::canonicalize(&plain)?;
    let root = served.root.display();
    assert!(
        rows.contains(&format!("project {plain_cwd} runs {}", plain.display())),
        "{rows}"
    );
    assert!(!rows.contains(&format!("project {root} runs")), "{rows}");
    Ok(())
}
