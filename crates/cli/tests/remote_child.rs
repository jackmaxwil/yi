//! `rlm.run(host=)` on the built binary: a stand-in `ssh` on PATH runs the remote command here,
//! so the child is a second `yi acp` reached only through what the parent put on ssh's argv.
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::acp_protocol::{AcpClient, faux_script, new_faux_session};
use crate::scratch::Scratch;
use crate::yi_bin::yi_command;

type TestResult = Result<(), Box<dyn Error>>;

/// Records its argv, drops ssh's own options and the destination, and runs the remote command
/// with `REMOTE_EXTRA` appended, as sshd would hand it to the remote shell.
const FAKE_SSH: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$REMOTE_DIR/argv"
while [ $# -gt 0 ]; do
  case "$1" in -T) shift ;; -o) shift 2 ;; --) shift; break ;; *) break ;; esac
done
shift
echo $$ > "$REMOTE_DIR/pid"
exec sh -c "exec $1 $REMOTE_EXTRA"
"#;

struct Far {
    dir: Scratch,
    remote: PathBuf,
}

/// A scratch repository, a `bin/` holding the stand-in `ssh` and `yi`, and the remote's own
/// session directory; `extra` are flags only the remote worker gets.
fn far(tag: &str) -> Result<Far, Box<dyn Error>> {
    let dir = Scratch::new_at(Path::new(env!("CARGO_TARGET_TMPDIR")), tag)?;
    dir.home()?;
    std::fs::write(dir.join(".gitignore"), "home/\nsessions/\nbin/\nremote/\n")?;
    crate::repo::init_repo(&dir)?;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin)?;
    std::fs::write(bin.join("ssh"), FAKE_SSH)?;
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(bin.join("ssh"), mode)?;
    let program = yi_command(&dir.join("home")).get_program().to_owned();
    std::os::unix::fs::symlink(program, bin.join("yi"))?;
    let remote = dir.join("remote");
    std::fs::create_dir_all(&remote)?;
    Ok(Far { dir, remote })
}

fn parent(far: &Far, extra: &str) -> Result<AcpClient, Box<dyn Error>> {
    let mut command = yi_command(&far.dir.join("home"));
    let path = std::env::var("PATH").unwrap_or_default();
    let sessions = far.remote.join("sessions").display().to_string();
    command
        .env("PATH", format!("{}:{path}", far.dir.join("bin").display()))
        .env("REMOTE_DIR", &far.remote)
        .env("REMOTE_EXTRA", format!("--session-dir {sessions} {extra}"))
        .current_dir(&far.dir);
    AcpClient::spawn_in(command, &far.dir, &["--model", "faux/faux-1"])
}

fn host(client: &mut AcpClient, id: &str, session: &str, verb: &str, payload: Value) -> Value {
    let params = json!({"sessionId": session, "verb": verb, "payload": payload});
    let frames = client.request(id, "_yi/host", params).unwrap_or_default();
    frames.last().cloned().unwrap_or_default()
}

fn settled(client: &mut AcpClient, name: &str) -> TestResult {
    let done = |frame: &Value| {
        let update = &frame["params"]["update"];
        update["sessionUpdate"] == "_yi/subagent_update"
            && update["name"] == name
            && update["status"] != "running"
    };
    if !client.log.iter().any(done) {
        client.read_until(done)?;
    }
    Ok(())
}

fn far_run(name: &str) -> Value {
    json!({"prompt": "say hello", "kwargs": {
        "host": "build-box", "role": "root", "name": name, "model": "faux/faux-1",
        "tokens": 50_000, "deadline_s": 600,
    }})
}

/// Dies with the child running here instead of through ssh, ssh's argv lacking batch mode or
/// keepalive, the lease and name off the remote launch, or the reply not reaching the parent.
#[test]
fn a_child_placed_on_a_host_runs_there_over_ssh_and_its_reply_reaches_the_parent() -> TestResult {
    let far = far("yi-remote-child")?;
    let mut client = parent(&far, "")?;
    let session = new_faux_session(&mut client, &far.dir)?;
    let admitted = host(&mut client, "run", &session, "rlm.run", far_run("far"));
    assert!(admitted["result"]["rlm_child_id"].is_string(), "{admitted}");
    settled(&mut client, "far")?;
    let answer = host(
        &mut client,
        "res",
        &session,
        "rlm.result",
        json!({"target": "far"}),
    );
    let text = answer["result"]["text"].as_str().unwrap_or_default();
    assert!(text.starts_with("faux:"), "the remote reply: {answer}");

    let argv = std::fs::read_to_string(far.remote.join("argv"))
        .map_err(|error| format!("ssh was never dialed: {error}"))?;
    let argv: Vec<&str> = argv.lines().collect();
    for option in [
        "BatchMode=yes",
        "ServerAliveInterval=15",
        "ServerAliveCountMax=3",
    ] {
        assert!(argv.contains(&option), "ssh {option} missing: {argv:?}");
    }
    assert!(
        !argv.iter().any(|arg| arg.contains("StrictHostKeyChecking")),
        "{argv:?}"
    );
    let at = argv
        .iter()
        .position(|arg| *arg == "--")
        .ok_or("no -- before the host")?;
    assert_eq!(argv.get(at + 1), Some(&"build-box"), "{argv:?}");
    let launch = argv.get(at + 2).ok_or("no remote command")?;
    for word in [
        "'acp'",
        "'--tokens' '50000'",
        "'--name' 'far'",
        "'--model' 'faux/faux-1'",
    ] {
        assert!(launch.contains(word), "{word} not in {launch}");
    }
    assert!(launch.contains("'--deadline' '"), "{launch}");
    let remote_sessions = std::fs::read_dir(far.remote.join("sessions"))?.count();
    assert!(remote_sessions > 0, "the child kept no session on its host");
    client.finish()
}

/// Dies with a far worker never told its parent is there: it could not tell a cut link from a
/// quiet one, so it ran on, billed, after the parent was gone.
#[test]
fn a_parent_tells_its_far_child_it_is_there() -> TestResult {
    let far = far("yi-remote-ping")?;
    let heard = far.remote.join("heard");
    let tee = FAKE_SSH.replace(
        "exec sh -c \"exec $1",
        "tee \"$REMOTE_DIR/heard\" | sh -c \"exec $1",
    );
    std::fs::write(far.dir.join("bin").join("ssh"), tee)?;
    let mut client = parent(&far, "")?;
    let session = new_faux_session(&mut client, &far.dir)?;
    let admitted = host(&mut client, "run", &session, "rlm.run", far_run("far"));
    assert!(admitted["result"].is_object(), "{admitted}");
    settled(&mut client, "far")?;
    let heard = std::fs::read_to_string(heard)?;
    assert!(heard.contains("\"_yi/ping\""), "{heard}");
    client.finish()
}

/// Dies with any of the first release's refusals admitting a child: a reader on a host, a fork
/// of this history, a check against this checkout, or a host spelled as an ssh option.
#[test]
fn what_a_child_on_a_host_cannot_have_is_refused_by_name() -> TestResult {
    let far = far("yi-remote-refused")?;
    let mut client = parent(&far, "")?;
    let session = new_faux_session(&mut client, &far.dir)?;
    let cases = [
        (
            json!({"host": "build-box"}),
            "runs a whole child, role=\"root\"",
        ),
        (
            json!({"host": "build-box", "role": "root", "fork": "all"}),
            "fork= is refused with host=",
        ),
        (
            json!({"host": "build-box", "role": "root", "check": "true"}),
            "check= is refused with host=",
        ),
        (
            json!({"host": "-oProxyCommand=touch pwned", "role": "root"}),
            "is not an ssh destination",
        ),
    ];
    for (index, (kwargs, said)) in cases.into_iter().enumerate() {
        let payload = json!({"prompt": "go", "kwargs": kwargs});
        let reply = host(
            &mut client,
            &format!("r{index}"),
            &session,
            "rlm.run",
            payload,
        );
        let message = reply["error"]["message"].as_str().unwrap_or_default();
        assert!(message.contains(said), "{kwargs}: {reply}");
    }
    assert!(
        !far.remote.join("argv").exists(),
        "a refused placement dialed ssh"
    );
    client.finish()
}

/// Dies with the remote worker's ask not reaching the person as this child's, or a rejection
/// that still lets the remote write land.
#[test]
fn a_remote_childs_ask_reaches_the_person_and_a_rejection_stops_its_write() -> TestResult {
    let far = far("yi-remote-ask")?;
    let turns = [
        json!({"tool": "write", "args": {"path": "note.txt", "content": "tidy\n"}}),
        json!({"text": "could not write"}),
    ];
    let script = faux_script(&far.remote, &turns)?;
    let mut client = parent(&far, &format!("--faux {script} --confirm"))?;
    let session = new_faux_session(&mut client, &far.dir)?;
    let ask = json!({"sessionId": session, "configId": "mode", "type": "id", "value": "ask"});
    client.request("mode", "session/set_config_option", ask)?;
    let admitted = host(&mut client, "run", &session, "rlm.run", far_run("far"));
    assert!(admitted["result"].is_object(), "{admitted}");
    let ask = client
        .read_until(|frame| frame["method"] == "session/request_permission")?
        .pop()
        .ok_or("no ask")?;
    assert_eq!(
        ask["params"]["_meta"]["yi"]["asker"]["childId"], "far",
        "{ask}"
    );
    let options = ask["params"]["options"].as_array().ok_or("options")?;
    let reject = options
        .iter()
        .find(|option| option["kind"] == "reject_once")
        .ok_or("a reject option")?;
    client.send(&json!({"jsonrpc": "2.0", "id": ask["id"],
        "result": {"outcome": {"outcome": "selected", "optionId": reject["optionId"]}}}))?;
    settled(&mut client, "far")?;
    let answer = host(
        &mut client,
        "res",
        &session,
        "rlm.result",
        json!({"target": "far"}),
    );
    assert_eq!(answer["result"]["text"], "could not write", "{answer}");
    // The worker claims a lane of its own, so the write would land under its HOME, not here.
    assert!(
        !holds(&far.dir, "note.txt"),
        "a rejected remote write landed"
    );
    client.finish()
}

/// Dies with a remote worker that outlives its parent, or whose running command goes on to
/// finish after the input that drove it closed.
#[test]
fn a_remote_childs_command_stops_when_its_parent_is_gone() -> TestResult {
    let far = far("yi-remote-orphan")?;
    let (started, finished) = (far.remote.join("started"), far.remote.join("finished"));
    let command = format!(
        "touch {} && sleep 4 && touch {}",
        started.display(),
        finished.display()
    );
    let turns = [
        json!({"tool": "bash", "args": {"command": command}}),
        json!({"text": "slept"}),
    ];
    let script = faux_script(&far.remote, &turns)?;
    let allowed = far.remote.display();
    let mut client = parent(
        &far,
        &format!("--faux {script} --yolo --allow-write {allowed}"),
    )?;
    let session = new_faux_session(&mut client, &far.dir)?;
    let admitted = host(&mut client, "run", &session, "rlm.run", far_run("far"));
    assert!(admitted["result"].is_object(), "{admitted}");
    wait_for(Duration::from_secs(60), || started.exists())?;
    let pid = std::fs::read_to_string(far.remote.join("pid"))?;
    drop(client);
    wait_for(Duration::from_secs(20), || {
        matches!(crate::acp_check::alive(pid.trim()), Ok(false))
    })?;
    std::thread::sleep(Duration::from_secs(5));
    assert!(
        !finished.exists(),
        "the remote command ran on after its parent was gone"
    );
    Ok(())
}

fn holds(dir: &Path, name: &str) -> bool {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries.into_iter().any(|entry| {
        let path = entry.path();
        entry.file_name() == name || (path.is_dir() && !path.is_symlink() && holds(&path, name))
    })
}

fn wait_for(limit: Duration, done: impl Fn() -> bool) -> TestResult {
    let start = Instant::now();
    while !done() {
        if start.elapsed() > limit {
            return Err(format!("not within {limit:?}").into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}
