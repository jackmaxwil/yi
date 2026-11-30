//! `_yi/host` on the built binary: a client's host verb sent as data has the authority of a cell
//! the same client sent, its replies are the recorded ones, and a wait is released by a cancel.
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::acp_protocol::{AcpClient, blocking_tool, cell, faux_script, new_faux_session};
use crate::scratch::Scratch;
use crate::yi_bin::yi_command;

type TestResult = Result<(), Box<dyn Error>>;

const FIXTURE: &str = "../types/tests/fixtures/acp/host/host-v1.jsonl";

/// A scratch git repository under target/ holding the run's HOME and sessions, ignored by it.
fn scratch_repo(tag: &str) -> Result<Scratch, Box<dyn Error>> {
    let dir = Scratch::new_at(Path::new(env!("CARGO_TARGET_TMPDIR")), tag)?;
    dir.home()?;
    std::fs::write(dir.join(".gitignore"), "home/\nsessions/\ngo*\n")?;
    crate::repo::init_repo(&dir)?;
    Ok(dir)
}

fn spawn(dir: &Path, flags: &[&str]) -> Result<AcpClient, Box<dyn Error>> {
    let mut command = yi_command(&dir.join("home"));
    // One venv per target dir, reused by every run rather than rebuilt under each HOME.
    let venv = Path::new(env!("CARGO_TARGET_TMPDIR")).join("drive-kernel-venv");
    command.env("YI_KERNEL_VENV", venv).current_dir(dir);
    AcpClient::spawn_in(command, dir, flags)
}

/// The reply frame to one `_yi/host` request, read past every frame before it.
fn host(
    client: &mut AcpClient,
    id: &str,
    session: &str,
    verb: &str,
    payload: Value,
) -> Result<Value, Box<dyn Error>> {
    let params = json!({"sessionId": session, "verb": verb, "payload": payload});
    let frames = client.request(id, "_yi/host", params)?;
    frames.last().cloned().ok_or_else(|| "no reply".into())
}

fn result_of(frame: &Value) -> Result<Value, Box<dyn Error>> {
    frame
        .get("result")
        .cloned()
        .ok_or_else(|| format!("refused: {frame}").into())
}

/// Reads until the child `name` has ended, which may already be among the frames read.
fn settled(client: &mut AcpClient, name: &str) -> TestResult {
    let ended = |frame: &Value| {
        let update = &frame["params"]["update"];
        update["sessionUpdate"] == "_yi/subagent_update"
            && update["name"] == name
            && update["status"] != "running"
    };
    if !client.log.iter().any(ended) {
        client.read_until(ended)?;
    }
    Ok(())
}

/// What differs run to run in a reply: child ids, paths under the scratch dir, idle seconds.
fn normalized(mut value: Value) -> Value {
    fn walk(value: &mut Value) {
        match value {
            Value::Object(map) => {
                for (key, field) in map.iter_mut() {
                    match key.as_str() {
                        "rlm_child_id" | "interrupted" | "session_dir" | "idle_s" => {
                            *field = json!("*");
                        }
                        _ => walk(field),
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(walk),
            _ => {}
        }
    }
    walk(&mut value);
    value
}

/// Dies with any recorded `_yi/host` reply drifting on the real binary: a verb let through the
/// allowlist, a refusal reworded or recoded, a payload let through malformed, a reply reshaped.
#[test]
fn a_host_session_replays_as_recorded() -> TestResult {
    let dir = scratch_repo("yi-host-replay")?;
    let script = faux_script(&dir, &[json!({"text": "{\"answer\": 42}"})])?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    let fixture = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(FIXTURE))?;
    let lines: Vec<&str> = fixture.lines().collect();
    let mut replayed = 0_usize;
    for pair in lines.chunks(2) {
        let [request, reply] = pair else {
            return Err("a request without its reply".into());
        };
        let mut request: Value = serde_json::from_str(request)?;
        request["params"]["sessionId"] = json!(session);
        let id = request["id"].as_str().ok_or("an id")?.to_owned();
        let params = request["params"].clone();
        let frames = client.request(&id, "_yi/host", params)?;
        let live = frames.last().cloned().ok_or("no reply")?;
        let recorded: Value = serde_json::from_str(reply)?;
        assert_eq!(normalized(live), normalized(recorded), "{request}");
        if id == "h0" {
            settled(&mut client, "kid")?;
            let answer = host(
                &mut client,
                "typed",
                &session,
                "rlm.result",
                json!({"target": "kid"}),
            )?;
            let typed: yi_types::acp_method::HostResultReply =
                serde_json::from_value(result_of(&answer)?)?;
            assert_eq!(typed.json, Some(json!({"answer": 42})), "{answer}");
        }
        replayed = replayed.saturating_add(1);
    }
    assert_eq!(replayed, 17, "every recorded request");
    client.finish()
}

/// Waits with `cursor` until a whole `timeout_ms` passes with nothing moving; the cursor then.
fn still(client: &mut AcpClient, session: &str, tag: &str) -> Result<u64, Box<dyn Error>> {
    let mut cursor = 0_u64;
    for n in 0..20 {
        let payload = json!({"timeout_ms": 1500, "cursor": cursor});
        let reply = result_of(&host(
            client,
            &format!("{tag}-{n}"),
            session,
            "rlm.wait",
            payload,
        )?)?;
        cursor = reply["cursor"].as_u64().ok_or("a cursor")?;
        if reply["state"] == "timeout" {
            return Ok(cursor);
        }
    }
    Err("the family never went still".into())
}

/// Dies with a host wait that a cancel cannot release, one that misses its child settling, or an
/// interrupt that leaves the child running: a client's wait must be bounded by more than its own.
#[test]
fn a_host_wait_returns_on_a_settle_is_released_by_a_cancel_and_an_interrupt_stops_a_child()
-> TestResult {
    let dir = scratch_repo("yi-host-wait")?;
    let (go, wait) = blocking_tool(&dir);
    let (_, wait2) = blocking_tool(&dir.join("second"));
    std::fs::create_dir_all(dir.join("second"))?;
    let turns = [
        json!({"tool": "bash", "args": {"command": wait}}),
        json!({"text": "b is done"}),
        json!({"tool": "bash", "args": {"command": wait2}}),
        json!({"text": "c is done"}),
    ];
    let script = faux_script(&dir, &turns)?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let mut client = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    let worker = |name: &str| json!({"prompt": "wait for go", "kwargs": {"name": name, "role": "worker", "tools": ["bash"]}});
    result_of(&host(
        &mut client,
        "run-b",
        &session,
        "rlm.run",
        worker("b"),
    )?)?;
    let cursor = still(&mut client, &session, "still-b")?;
    let long = json!({"timeout_ms": 60_000, "cursor": cursor});
    let started = Instant::now();
    let params = json!({"sessionId": session, "verb": "rlm.wait", "payload": long});
    client.send(
        &json!({"jsonrpc": "2.0", "id": "w-cancel", "method": "_yi/host", "params": params}),
    )?;
    client.send(
        &json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": session}}),
    )?;
    let cancelled = client.read_until(|frame| frame["id"] == "w-cancel")?;
    let cancelled = cancelled.last().ok_or("no reply")?;
    assert_eq!(cancelled["error"]["code"], -32800, "{cancelled}");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the cancel waited {:?}",
        started.elapsed()
    );
    let params = json!({"sessionId": session, "verb": "rlm.wait", "payload": long});
    client.send(
        &json!({"jsonrpc": "2.0", "id": "w-settle", "method": "_yi/host", "params": params}),
    )?;
    std::fs::write(&go, "")?;
    let moved = client.read_until(|frame| frame["id"] == "w-settle")?;
    let moved = result_of(moved.last().ok_or("no reply")?)?;
    assert!(
        started.elapsed() < Duration::from_secs(40),
        "the wait outlived the settle"
    );
    assert_eq!(moved["causes"]["b"], "finished", "{moved}");
    let spawned = result_of(&host(
        &mut client,
        "run-c",
        &session,
        "rlm.run",
        worker("c"),
    )?)?;
    still(&mut client, &session, "still-c")?;
    let stopped = result_of(&host(
        &mut client,
        "stop-c",
        &session,
        "rlm.interrupt",
        json!({"target": "c"}),
    )?)?;
    assert_eq!(stopped["interrupted"], spawned["rlm_child_id"], "{stopped}");
    let interrupted = Instant::now();
    settled(&mut client, "c")?;
    // Its command gives up on its own after 20 s; an interrupt ends the child well before.
    assert!(interrupted.elapsed() < Duration::from_secs(10), "c ran on");
    let answer = host(
        &mut client,
        "result-c",
        &session,
        "rlm.result",
        json!({"target": "c"}),
    )?;
    assert_ne!(answer["result"]["text"], "c is done", "{answer}");
    client.finish()
}

/// Dies with a child's ask under a host-started child not reaching the client, not naming the
/// child, or a rejection that still lets the child's write land.
#[test]
fn a_host_childs_ask_reaches_the_client_and_a_rejection_stops_its_write() -> TestResult {
    let dir = scratch_repo("yi-host-ask")?;
    let turns = [
        json!({"tool": "write", "args": {"path": "note.txt", "content": "tidy\n"}}),
        json!({"text": "could not write"}),
    ];
    let script = faux_script(&dir, &turns)?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    client.request(
        "mode",
        "session/set_config_option",
        json!({"sessionId": session, "configId": "mode", "type": "id", "value": "ask"}),
    )?;
    let payload = json!({"prompt": "write the note", "kwargs": {"name": "w", "role": "worker", "tools": ["write"]}});
    result_of(&host(&mut client, "run-w", &session, "rlm.run", payload)?)?;
    let frames = client.read_until(|frame| frame["method"] == "session/request_permission")?;
    let ask = frames.last().ok_or("no ask")?;
    assert_eq!(
        ask["params"]["_meta"]["yi"]["asker"]["childId"], "w",
        "{ask}"
    );
    let options = ask["params"]["options"].as_array().ok_or("options")?;
    let reject = options
        .iter()
        .find(|option| option["kind"] == "reject_once")
        .ok_or("a reject option")?;
    client.send(&json!({"jsonrpc": "2.0", "id": ask["id"],
        "result": {"outcome": {"outcome": "selected", "optionId": reject["optionId"]}}}))?;
    settled(&mut client, "w")?;
    let answer = result_of(&host(
        &mut client,
        "result-w",
        &session,
        "rlm.result",
        json!({"target": "w"}),
    )?)?;
    assert_eq!(answer["text"], "could not write", "{answer}");
    assert!(!dir.join("note.txt").exists(), "a rejected write landed");
    client.finish()
}

/// One verb's outcome as a cell sees it: the reply, or the error the host raised.
fn by_cell(
    client: &mut AcpClient,
    n: usize,
    session: &str,
    verb: &str,
    payload: &Value,
) -> Result<Value, Box<dyn Error>> {
    let code = format!(
        "import json\ntry:\n    print('HOSTEQ' + json.dumps({{'ok': await rlm.host_request({verb:?}, json.loads({payload:?}))}}))\nexcept Exception as error:\n    print('HOSTEQ' + json.dumps({{'error': str(error)}}))",
        payload = payload.to_string()
    );
    let frame = cell(client, n, session, &code)?;
    fn marked(value: &Value) -> Option<&str> {
        match value {
            Value::String(text) => text.split_once("HOSTEQ").map(|(_, rest)| rest),
            Value::Array(items) => items.iter().find_map(marked),
            Value::Object(map) => map.values().find_map(marked),
            _ => None,
        }
    }
    let line = marked(&frame).ok_or_else(|| format!("no outcome: {frame}"))?;
    let mut stream = serde_json::Deserializer::from_str(line).into_iter::<Value>();
    Ok(stream.next().ok_or("an outcome")??)
}

/// The same outcome through `_yi/host`, in the cell's terms.
fn by_host(
    client: &mut AcpClient,
    id: &str,
    session: &str,
    verb: &str,
    payload: &Value,
) -> Result<Value, Box<dyn Error>> {
    let frame = host(client, id, session, verb, payload.clone())?;
    Ok(match frame.get("result") {
        Some(reply) => json!({"ok": reply}),
        None => json!({"error": frame["error"]["message"]}),
    })
}

/// Dies with any offered verb, or `tool.call`, answering a client's `_yi/host` other than it
/// answers the same request from that client's own cell: a gate one path keeps and one skips.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn each_offered_verb_answers_host_and_cell_alike() -> TestResult {
    let dir = scratch_repo("yi-host-cell")?;
    let answers = vec![json!({"text": "{\"answer\": 42}"}); 6];
    let script = faux_script(&dir, &answers)?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    let run = |name: &str| json!({"prompt": "say hi", "kwargs": {"name": name}});
    let from_cell = by_cell(&mut client, 0, &session, "rlm.run", &run("c1"))?;
    settled(&mut client, "c1")?;
    let from_host = by_host(&mut client, "run", &session, "rlm.run", &run("h1"))?;
    settled(&mut client, "h1")?;
    let spawned = |outcome: &Value| {
        let reply = &outcome["ok"];
        let next = reply["next"]
            .as_str()
            .unwrap_or_default()
            .replace("'c1'", "'h1'");
        json!([
            reply["model"],
            next,
            reply
                .as_object()
                .map(|r| r.keys().cloned().collect::<Vec<_>>())
        ])
    };
    assert_eq!(
        spawned(&from_cell),
        spawned(&from_host),
        "{from_cell} vs {from_host}"
    );
    let tool = json!({"name": "read", "args": {"path": "x"}});
    let cases = [
        ("rlm.wait", json!({"timeout_ms": 2000, "cursor": 0})),
        ("rlm.status", json!({"quiet": true})),
        ("rlm.status", json!({"name": "h1", "quiet": true})),
        ("rlm.list_subagents", json!({})),
        ("rlm.result", json!({"target": "h1"})),
        (
            "rlm.result",
            json!({"target": "c1", "schema": {"type": "object", "required": ["gone"]}}),
        ),
        ("rlm.result", json!({"target": "nobody"})),
        ("rlm.interrupt", json!({"target": "c1"})),
        ("rlm.interrupt", json!({"target": "nobody"})),
    ];
    for (n, (verb, payload)) in cases.iter().enumerate() {
        let from_cell = by_cell(&mut client, n.saturating_add(1), &session, verb, payload)?;
        let from_host = by_host(&mut client, &format!("eq-{n}"), &session, verb, payload)?;
        assert_eq!(
            normalized(from_cell),
            normalized(from_host),
            "{verb} {payload}"
        );
    }
    let from_cell = by_cell(&mut client, 20, &session, "tool.call", &tool)?;
    let from_host = by_host(&mut client, "eq-tool", &session, "tool.call", &tool)?;
    assert_eq!(from_cell["ok"]["ok"], false, "{from_cell}");
    assert_eq!(
        from_cell["ok"]["message"], from_host["error"],
        "{from_cell} vs {from_host}"
    );
    client.finish()
}

/// Dies with `_yi/host` not reaching a daemon's worker, or a second client attached to the same
/// session not seeing the host-started child's updates.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_host_child_through_the_daemon_streams_to_a_second_client() -> TestResult {
    let dir = scratch_repo("yi-host-daemon")?;
    // A daemon refuses `--faux`: the stand-in answers its default `faux: ` text.
    let home: PathBuf = dir.join("home");
    let flags = ["--model", "faux/faux-1"];
    // A socket path under target/ outruns sun_path's 104 bytes; the socket lives in a short dir.
    let short = Scratch::new("yh-d")?;
    let (mut daemon, socket) = crate::daemon::spawn_daemon_with(&short, &home, &flags)?;
    let outcome = (|| -> TestResult {
        let mut first = crate::serve_daemon::DaemonClient::connect(&socket)?;
        first.request("i1", "initialize", json!({"protocolVersion": 2}))?;
        let new = first.request(
            "n1",
            "session/new",
            json!({"cwd": dir.display().to_string()}),
        )?;
        let session = new["result"]["sessionId"]
            .as_str()
            .ok_or("a session")?
            .to_owned();
        let mut second = crate::serve_daemon::DaemonClient::connect(&socket)?;
        second.request("i2", "initialize", json!({"protocolVersion": 2}))?;
        second.request(
            "r2",
            "session/resume",
            json!({"sessionId": session, "cwd": dir.display().to_string(), "replayFrom": 0}),
        )?;
        let run = json!({"sessionId": session, "verb": "rlm.run", "payload": {"prompt": "say hi", "kwargs": {"name": "kid"}}});
        let spawned = first.request("run", "_yi/host", run)?;
        assert_eq!(spawned["result"]["name"], "kid", "{spawned}");
        let done = |frame: &Value| {
            let update = &frame["params"]["update"];
            update["sessionUpdate"] == "_yi/subagent_update"
                && update["name"] == "kid"
                && update["status"] == "completed"
        };
        second.read_until(done)?;
        let answer = first.request(
            "result",
            "_yi/host",
            json!({"sessionId": session, "verb": "rlm.result", "payload": {"target": "kid"}}),
        )?;
        assert_eq!(answer["result"]["text"], "faux: ", "{answer}");
        Ok(())
    })();
    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome
}
