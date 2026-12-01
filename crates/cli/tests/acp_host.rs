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

/// v5's requests re-recorded, since its heartbeat and view refusals changed, then nested view args.
const FIXTURE: &str = "../types/tests/fixtures/acp/host/host-v6.jsonl";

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

/// The first frame `wanted` matches, among those already read or the next ones: a child's frame
/// can arrive before the reply to the request that started it.
#[track_caller]
fn first(client: &mut AcpClient, wanted: impl Fn(&Value) -> bool) -> Result<Value, Box<dyn Error>> {
    if let Some(frame) = client.log.iter().find(|frame| wanted(frame)) {
        return Ok(frame.clone());
    }
    let frames = client.read_until(wanted)?;
    frames.last().cloned().ok_or_else(|| "no frame".into())
}

/// Reads until the child `name` has ended, which may already be among the frames read.
fn settled(client: &mut AcpClient, name: &str) -> TestResult {
    first(client, |frame: &Value| {
        let update = &frame["params"]["update"];
        update["sessionUpdate"] == "_yi/subagent_update"
            && update["name"] == name
            && update["status"] != "running"
    })?;
    Ok(())
}

/// What differs run to run in a reply: child ids, paths under the scratch dir, idle seconds, and
/// every commit or tree id, which a fresh scratch repository mints anew.
fn normalized(mut value: Value) -> Value {
    fn walk(value: &mut Value) {
        match value {
            Value::Object(map) => {
                for (key, field) in map.iter_mut() {
                    match key.as_str() {
                        "rlm_child_id" | "interrupted" | "session_dir" | "idle_s" | "sentAt"
                        | "base" => {
                            *field = json!("*");
                        }
                        // Invariant: null where this git's `merge-tree` has no `--write-tree`.
                        "would_conflict" if field.is_null() || field.is_array() => {
                            *field = json!("*");
                        }
                        _ => walk(field),
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(walk),
            Value::String(text) => {
                let hex =
                    |word: &str| word.len() >= 7 && word.bytes().all(|b| b.is_ascii_hexdigit());
                let words = text
                    .split(' ')
                    .map(|word| if hex(word) { "*" } else { word });
                *text = words.collect::<Vec<_>>().join(" ");
            }
            _ => {}
        }
    }
    walk(&mut value);
    value
}

/// Dies with any recorded `_yi/host` reply drifting on the real binary: a verb let through the
/// allowlist, a refusal reworded or recoded, a payload let through malformed, a reply reshaped, a
/// forged `from` heard, a request's clamp unreported. The fixture was recorded by these requests
/// on `yi acp` with this script, its scratch paths then rewritten under /scratch/run/host.
#[test]
fn a_host_session_replays_as_recorded() -> TestResult {
    let dir = scratch_repo("yi-host-replay")?;
    let answers = [
        "{\"answer\": 42}",
        "thinking about it",
        "the answer is 42",
        "service ready",
    ];
    let turns: Vec<Value> = answers.iter().map(|text| json!({"text": text})).collect();
    let script = faux_script(&dir, &turns)?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    let fixture = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(FIXTURE))?;
    let lines: Vec<&str> = fixture.lines().collect();
    let (mut replayed, mut head) = (0_usize, String::new());
    for pair in lines.chunks(2) {
        let [request, reply] = pair else {
            return Err("a request without its reply".into());
        };
        let mut request: Value = serde_json::from_str(request)?;
        request["params"]["sessionId"] = json!(session);
        let id = request["id"].as_str().ok_or("an id")?.to_owned();
        if request["params"]["verb"] == "tree.rewind" {
            request["params"]["payload"]["to"] = json!(head);
        }
        let params = request["params"].clone();
        let frames = client.request(&id, "_yi/host", params)?;
        let live = frames.last().cloned().ok_or("no reply")?;
        if let Some(tree) = live["result"]["tree"].as_str() {
            head = tree.to_owned();
        }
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
            let typed: yi_types::host_verb::HostResultReply =
                serde_json::from_value(result_of(&answer)?)?;
            assert_eq!(typed.json, Some(json!({"answer": 42})), "{answer}");
        }
        if id == "h30" {
            settled(&mut client, "svc")?;
        }
        replayed = replayed.saturating_add(1);
    }
    assert_eq!(replayed, 86, "every recorded request");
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

/// The repo, client, session, `go` path and wait payload [`parked_child`] hands back.
type Parked = (Scratch, AcpClient, String, PathBuf, Value);

/// A session whose child `b` blocks on its `go` file until written, and a wait payload whose
/// cursor is past every move so far, so the wait holds until its timeout or a release.
fn parked_child(tag: &str) -> Result<Parked, Box<dyn Error>> {
    let dir = scratch_repo(tag)?;
    let (go, wait) = blocking_tool(&dir);
    let turns = [
        json!({"tool": "bash", "args": {"command": wait}}),
        json!({"text": "b is done"}),
    ];
    let script = faux_script(&dir, &turns)?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let mut client = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    let worker = json!({"prompt": "wait for go", "kwargs": {"name": "b", "role": "worker", "tools": ["bash"]}});
    result_of(&host(&mut client, "run", &session, "rlm.run", worker)?)?;
    let long = json!({"timeout_ms": 60_000, "cursor": still(&mut client, &session, "still")?});
    Ok((dir, client, session, go, long))
}

fn wait_frame(id: &str, session: &str, payload: &Value) -> Value {
    let params = json!({"sessionId": session, "verb": "rlm.wait", "payload": payload});
    json!({"jsonrpc": "2.0", "id": id, "method": "_yi/host", "params": params})
}

/// Dies with the per-session wait cap off by one or missing, a verb that answers at once refused
/// for it, or a `session/delete` that leaves the waits open until their 300 s ceiling.
#[test]
fn waits_are_capped_and_a_delete_releases_them() -> TestResult {
    let (_dir, mut client, session, go, long) = parked_child("yi-host-cap")?;
    let cap = yi_acp::host::PER_SESSION;
    for n in 0..=cap {
        client.send(&wait_frame(&format!("w{n}"), &session, &long))?;
    }
    let over = first(&mut client, |frame| frame["id"] == format!("w{cap}"))?;
    let refused = over["error"]["message"].as_str().unwrap_or_default();
    assert!(
        refused.starts_with(&format!(
            "busy: {cap} blocking requests (rlm.wait, agent_message.request, rlm.receive) are open, at the per-session cap of {cap};"
        )),
        "{over}"
    );
    let status = host(
        &mut client,
        "status",
        &session,
        "rlm.status",
        json!({"quiet": true}),
    )?;
    result_of(&status)?;
    let answered = |frame: &Value| frame["id"].as_str().is_some_and(|id| id.starts_with('w'));
    assert_eq!(
        client.log.iter().filter(|frame| answered(frame)).count(),
        1,
        "a wait under the cap answered early"
    );
    let started = Instant::now();
    client.request("delete", "session/delete", json!({"sessionId": session}))?;
    for n in 0..cap {
        let released = first(&mut client, |frame| frame["id"] == format!("w{n}"))?;
        assert_eq!(released["error"]["code"], -32800, "{released}");
    }
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the delete left the waits open"
    );
    std::fs::write(&go, "")?;
    client.finish()
}

/// Dies with a `session/close` that leaves an open wait to run out its timeout.
#[test]
fn a_close_answers_an_open_wait_at_once() -> TestResult {
    let (_dir, mut client, session, go, long) = parked_child("yi-host-close")?;
    let started = Instant::now();
    client.send(&wait_frame("w-close", &session, &long))?;
    client.request("close", "session/close", json!({"sessionId": session}))?;
    let closed = first(&mut client, |frame| frame["id"] == "w-close")?;
    assert_eq!(closed["error"]["code"], -32800, "{closed}");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the close left the wait open"
    );
    std::fs::write(&go, "")?;
    client.finish()
}

/// Dies with a refused verb or a malformed payload reopening the stored session it names.
#[test]
fn a_refused_host_request_loads_no_session() -> TestResult {
    let dir = scratch_repo("yi-host-order")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let flags = ["--model", "faux/faux-1", "--faux", &script];
    let mut writer = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut writer, &dir)?;
    writer.finish()?;
    let mut client = spawn(&dir, &flags)?;
    client.request("init", "initialize", json!({"protocolVersion": 2}))?;
    let made_up = host(&mut client, "verb", &session, "made.up", json!({}))?;
    assert_eq!(made_up["error"]["code"], -32001, "{made_up}");
    let malformed = host(
        &mut client,
        "bad",
        &session,
        "rlm.wait",
        json!({"timeout_ms": "soon"}),
    )?;
    assert_eq!(malformed["error"]["code"], -32602, "{malformed}");
    let list = client.request("list", "session/list", json!({}))?;
    let listed = list.last().ok_or("no list")?["result"]["sessions"].clone();
    let row = (listed.as_array().into_iter().flatten())
        .find(|row| row["sessionId"] == session.as_str())
        .ok_or_else(|| format!("the session is stored: {listed}"))?;
    assert_eq!(row["_meta"]["yi"]["attached"], false, "{row}");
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
    let ask = &first(&mut client, |frame| {
        frame["method"] == "session/request_permission"
    })?;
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
    let (daemon, socket) = crate::daemon::spawn_daemon_with(&short, &home, &flags)?;
    let _daemon = crate::reaped::Reaped(daemon);
    (|| -> TestResult {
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
    })()
}

/// [`normalized`], with what differs between two letters of the same kind starred too.
fn lettered(value: Value) -> Value {
    fn walk(value: &mut Value) {
        match value {
            Value::Object(map) => {
                for (key, field) in map.iter_mut() {
                    match key.as_str() {
                        "id" | "conversation" | "inReplyTo" | "seq" => *field = json!("*"),
                        _ => walk(field),
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(walk),
            _ => {}
        }
    }
    let mut value = normalized(value);
    walk(&mut value);
    value
}

/// Dies with a child or mail verb answering a client's `_yi/host` other than the same request
/// from that client's cell: a forged `from` heard on one path, a service cap one path skips, a
/// name reaching another session's child, a reply or refusal reworded.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn each_child_and_mail_verb_answers_host_and_cell_alike() -> TestResult {
    let dir = scratch_repo("yi-host-mail")?;
    let answers = vec![json!({"text": "{\"answer\": 42}"}); 20];
    let script = faux_script(&dir, &answers)?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    let run = |name: &str| json!({"prompt": "say hi", "kwargs": {"name": name}});
    result_of(&host(
        &mut client,
        "run-c1",
        &session,
        "rlm.run",
        run("c1"),
    )?)?;
    settled(&mut client, "c1")?;
    let ask =
        json!({"target": "c1", "message": "the answer?", "timeout_ms": 400_000, "from": "mallory"});
    let brief = json!({"name": "s1", "prompt": "answer each request"});
    let cases = [
        ("agent_message.list_agents", json!({})),
        ("rlm.find_models", json!({"query": "faux"})),
        ("rlm.find_models", json!({"query": "", "limit": 1})),
        ("rlm.receive", json!({"timeout_ms": 0})),
        (
            "agent_message.send",
            json!({"target": "c1", "message": "note", "from": "mallory"}),
        ),
        (
            "agent_message.send",
            json!({"target": "nobody", "message": "x"}),
        ),
        (
            "agent_message.send",
            json!({"target": "parent", "message": "x"}),
        ),
        (
            "agent_message.send",
            json!({"target": "c1", "message": "x", "kind": "shout"}),
        ),
        ("agent_message.request", ask),
        (
            "agent_message.request",
            json!({"target": "all", "message": "x"}),
        ),
        ("rlm.revoke", json!({"target": "nobody"})),
        ("rlm.revoke", json!({"target": "c1"})),
        ("rlm.service", json!({"name": "parent", "prompt": "x"})),
        (
            "rlm.service",
            json!({"name": "s1", "prompt": "x", "restart": 11}),
        ),
        (
            "rlm.service",
            json!({"name": "s1", "prompt": "x", "kwargs": {"isolation": "worktree"}}),
        ),
        ("rlm.delete_subagent", json!({"target": "nobody"})),
    ];
    for (n, (verb, payload)) in cases.iter().enumerate() {
        let from_cell = by_cell(&mut client, n, &session, verb, payload)?;
        let from_host = by_host(&mut client, &format!("eq-{n}"), &session, verb, payload)?;
        assert_eq!(lettered(from_cell), lettered(from_host), "{verb} {payload}");
    }
    let asked = by_host(
        &mut client,
        "ask",
        &session,
        "agent_message.request",
        &cases[8].1,
    )?;
    let envelope = &asked["ok"]["envelope"];
    assert_eq!(
        (&envelope["from"], &envelope["to"], &asked["ok"]["clamped"]),
        (&json!("c1"), &json!("parent"), &json!(true)),
        "{asked}"
    );
    let started = by_cell(&mut client, 30, &session, "rlm.service", &brief)?;
    settled(&mut client, "s1")?;
    let attached = by_host(&mut client, "attach", &session, "rlm.service", &brief)?;
    assert_eq!(attached["ok"]["attached"], true, "{attached}");
    assert_eq!(
        attached["ok"]["rlm_child_id"], started["ok"]["rlm_child_id"],
        "{attached}"
    );
    let other = json!({"name": "s1", "prompt": "another brief"});
    let from_cell = by_cell(&mut client, 31, &session, "rlm.service", &other)?;
    let from_host = by_host(&mut client, "other", &session, "rlm.service", &other)?;
    assert_eq!(from_cell, from_host);
    result_of(&host(
        &mut client,
        "run-h1",
        &session,
        "rlm.run",
        run("h1"),
    )?)?;
    settled(&mut client, "h1")?;
    let gone_cell = by_cell(
        &mut client,
        32,
        &session,
        "rlm.delete_subagent",
        &json!({"target": "c1"}),
    )?;
    let gone_host = by_host(
        &mut client,
        "del",
        &session,
        "rlm.delete_subagent",
        &json!({"target": "h1"}),
    )?;
    let row = |outcome: &Value| {
        json!([
            outcome["ok"]["subagent"]["status"],
            outcome["ok"]
                .as_object()
                .map(|r| r.keys().cloned().collect::<Vec<_>>())
        ])
    };
    assert_eq!(
        row(&gone_cell),
        row(&gone_host),
        "{gone_cell} vs {gone_host}"
    );
    let names = result_of(&host(
        &mut client,
        "who",
        &session,
        "agent_message.list_agents",
        json!({}),
    )?)?;
    assert_eq!(
        names["agents"],
        json!([{"name": "parent", "role": "parent"}, {"name": "s1", "role": "child", "status": "completed"}]),
        "a deleted child is still addressable"
    );
    let other = client.request(
        "n2",
        "session/new",
        json!({"cwd": dir.display().to_string()}),
    )?;
    let other = (other.last()).and_then(|frame| frame["result"]["sessionId"].as_str());
    let other = other.ok_or("a second session")?.to_owned();
    for (n, verb) in ["rlm.delete_subagent", "rlm.revoke", "rlm.interrupt"]
        .iter()
        .enumerate()
    {
        let theirs = json!({"target": "s1"});
        let from_cell = by_cell(&mut client, n.saturating_add(40), &other, verb, &theirs)?;
        let from_host = by_host(&mut client, &format!("x-{n}"), &other, verb, &theirs)?;
        assert_eq!(from_cell, from_host, "{verb}");
        let refused = from_host["error"].as_str().unwrap_or_default();
        assert!(
            refused.starts_with("No RLM child matches \"s1\""),
            "{verb}: {from_host}"
        );
    }
    let mail = json!({"target": "s1", "message": "x"});
    let from_cell = by_cell(&mut client, 50, &other, "agent_message.send", &mail)?;
    let from_host = by_host(&mut client, "x-mail", &other, "agent_message.send", &mail)?;
    assert_eq!(from_cell, from_host);
    assert!(from_host.get("error").is_some(), "{from_host}");
    client.finish()
}

fn host_frame(id: &str, session: &str, verb: &str, payload: &Value) -> Value {
    let params = json!({"sessionId": session, "verb": verb, "payload": payload});
    json!({"jsonrpc": "2.0", "id": id, "method": "_yi/host", "params": params})
}

/// Dies with a request to a running child that a `session/cancel` or a `session/close` leaves to
/// run out its timeout: a client's request must be bounded by more than its own.
#[test]
fn a_request_is_released_by_a_cancel_and_by_a_close() -> TestResult {
    let (_dir, mut client, session, go, _) = parked_child("yi-host-ask-cancel")?;
    let ask = json!({"target": "b", "message": "the answer?", "timeout_ms": 60_000});
    let started = Instant::now();
    for (id, ends) in [("r-cancel", "session/cancel"), ("r-close", "session/close")] {
        client.send(&host_frame(id, &session, "agent_message.request", &ask))?;
        let end =
            json!({"jsonrpc": "2.0", "id": ends, "method": ends, "params": {"sessionId": session}});
        client.send(&end)?;
        let released = first(&mut client, |frame| frame["id"] == id)?;
        assert_eq!(released["error"]["code"], -32800, "{ends}: {released}");
    }
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "a request outlived its release: {:?}",
        started.elapsed()
    );
    std::fs::write(&go, "")?;
    client.finish()
}

/// Dies with a request or a receive left out of the per-session wait cap, the cap off by one, or
/// a `session/delete` that leaves either open until its 300 s ceiling.
#[test]
fn requests_and_receives_share_the_wait_cap_and_a_delete_releases_them() -> TestResult {
    let (_dir, mut client, session, go, _) = parked_child("yi-host-ask-cap")?;
    let cap = yi_acp::host::PER_SESSION;
    let ask = json!({"target": "b", "message": "the answer?", "timeout_ms": 60_000});
    let listen = json!({"timeout_ms": 60_000});
    for n in 0..=cap {
        let frame = if n < cap / 2 {
            host_frame(&format!("w{n}"), &session, "agent_message.request", &ask)
        } else {
            host_frame(&format!("w{n}"), &session, "rlm.receive", &listen)
        };
        client.send(&frame)?;
    }
    let over = first(&mut client, |frame| frame["id"] == format!("w{cap}"))?;
    let refused = over["error"]["message"].as_str().unwrap_or_default();
    assert!(
        refused.starts_with(&format!(
            "busy: {cap} blocking requests (rlm.wait, agent_message.request, rlm.receive) are open, at the per-session cap of {cap};"
        )),
        "{over}"
    );
    result_of(&host(
        &mut client,
        "roster",
        &session,
        "agent_message.list_agents",
        json!({}),
    )?)?;
    let answered = |frame: &Value| frame["id"].as_str().is_some_and(|id| id.starts_with('w'));
    assert_eq!(
        client.log.iter().filter(|frame| answered(frame)).count(),
        1,
        "a held request answered early: {:?}",
        client
            .log
            .iter()
            .filter(|frame| answered(frame))
            .collect::<Vec<_>>()
    );
    let started = Instant::now();
    client.request("delete", "session/delete", json!({"sessionId": session}))?;
    for n in 0..cap {
        let released = first(&mut client, |frame| frame["id"] == format!("w{n}"))?;
        assert_eq!(released["error"]["code"], -32800, "{released}");
    }
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the delete left them open"
    );
    std::fs::write(&go, "")?;
    client.finish()
}

/// Dies with a daemon client's receives left out of its per-client cap, or still holding their
/// worker slots after it went: the per-session fuse would then refuse a later client early.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_gone_daemon_clients_receives_free_their_slots() -> TestResult {
    use crate::serve_daemon::DaemonClient;
    let dir = scratch_repo("yi-host-gone")?;
    let home: PathBuf = dir.join("home");
    let short = Scratch::new("yh-g")?;
    let (daemon, socket) =
        crate::daemon::spawn_daemon_with(&short, &home, &["--model", "faux/faux-1"])?;
    let _daemon = crate::reaped::Reaped(daemon);
    let per_client = 8_usize;
    let listen = json!({"timeout_ms": 60_000});
    let mut gone = DaemonClient::connect(&socket)?;
    gone.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let new = gone.request(
        "n",
        "session/new",
        json!({"cwd": dir.display().to_string()}),
    )?;
    let session = new["result"]["sessionId"]
        .as_str()
        .ok_or("a session")?
        .to_owned();
    let receive = |client: &mut DaemonClient, id: &str| {
        let params = json!({"sessionId": session, "verb": "rlm.receive", "payload": listen});
        client.send(id, "_yi/host", params)
    };
    for n in 0..=per_client {
        receive(&mut gone, &format!("g{n}"))?;
    }
    let over =
        gone.read_until(|frame| frame["id"].as_str().is_some_and(|id| id.starts_with('g')))?;
    let over = over.last().ok_or("no refusal")?;
    assert_eq!(over["id"], format!("g{per_client}"), "{over}");
    let refused = over["error"]["message"].as_str().unwrap_or_default();
    assert!(refused.contains("at the per-client cap of 8;"), "{over}");
    drop(gone);
    let attach = |tag: &str| -> Result<DaemonClient, Box<dyn Error>> {
        let mut client = DaemonClient::connect(&socket)?;
        client.request("i", "initialize", json!({"protocolVersion": 2}))?;
        let resume =
            json!({"sessionId": session, "cwd": dir.display().to_string(), "replayFrom": 0});
        client.request(&format!("r-{tag}"), "session/resume", resume)?;
        Ok(client)
    };
    let mut kept = Vec::new();
    for tag in ["b", "c", "d", "e"] {
        let mut client = attach(tag)?;
        for n in 0..per_client {
            receive(&mut client, &format!("{tag}{n}"))?;
        }
        let status =
            json!({"sessionId": session, "verb": "rlm.status", "payload": {"quiet": true}});
        client.send("st", "_yi/host", status)?;
        let seen = client.read_until(|frame| frame["id"] == "st")?;
        let early: Vec<&Value> = (seen.iter())
            .filter(|frame| frame["id"].as_str().is_some_and(|id| id.starts_with(tag)))
            .collect();
        assert!(
            early.is_empty(),
            "{tag}: a slot the gone client held refused {early:?}"
        );
        kept.push(client);
    }
    let mut late = attach("f")?;
    receive(&mut late, "f0")?;
    let refused = late.read_until(|frame| frame["id"] == "f0")?;
    let refused = refused.last().ok_or("no reply")?;
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("at the per-session cap of 32;"),
        "{refused}"
    );
    Ok(())
}

/// Dies with `_yi/host` reaching a child through a session other than the one it names: a
/// request on one session must never resolve a name in another loaded beside it.
#[test]
fn a_child_of_one_session_is_out_of_reach_from_another() -> TestResult {
    let dir = scratch_repo("yi-host-reach")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let owner = new_faux_session(&mut client, &dir)?;
    let other = client.request(
        "n2",
        "session/new",
        json!({"cwd": dir.display().to_string()}),
    )?;
    let other = (other.last()).and_then(|frame| frame["result"]["sessionId"].as_str());
    let other = other.ok_or("a second session")?.to_owned();
    let run = json!({"prompt": "say hi", "kwargs": {"name": "kid"}});
    result_of(&host(&mut client, "run", &owner, "rlm.run", run)?)?;
    let kid = json!({"target": "kid"});
    let refused = host(
        &mut client,
        "del",
        &other,
        "rlm.delete_subagent",
        kid.clone(),
    )?;
    assert_eq!(
        refused["error"]["message"], "No RLM child matches \"kid\"; the children are: none",
        "{refused}"
    );
    let kids = result_of(&host(
        &mut client,
        "list",
        &owner,
        "rlm.list_subagents",
        json!({}),
    )?)?;
    assert_eq!(kids["subagents"][0]["session_name"], "kid", "{kids}");
    client.finish()
}

/// Dies with a `rlm.revoke` from a client that answers but leaves the running child working: its
/// command gives up on its own after 20 s, and a revoke with a short grace ends it well before.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_host_revoke_repossesses_a_running_child() -> TestResult {
    let (_dir, mut client, session, go, _) = parked_child("yi-host-revoke")?;
    let revoke = json!({"target": "b", "grace_ms": 200, "reason": "client says stop"});
    let revoked = result_of(&host(
        &mut client,
        "revoke",
        &session,
        "rlm.revoke",
        revoke,
    )?)?;
    assert_eq!(
        (&revoked["revoked"], &revoked["grace_ms"]),
        (&json!("b"), &json!(200)),
        "{revoked}"
    );
    let started = Instant::now();
    settled(&mut client, "b")?;
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "b ran on past its grace"
    );
    let still = result_of(&host(
        &mut client,
        "st",
        &session,
        "rlm.status",
        json!({"quiet": true}),
    )?)?;
    let running =
        (still["members"].as_array().into_iter().flatten()).any(|m| m["state"] == "running");
    assert!(!running, "{still}");
    std::fs::write(&go, "")?;
    client.finish()
}

/// Every file under `dir` whose text holds `needle`, read as it stands now.
fn holding(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut walk = vec![dir.to_path_buf()];
    while let Some(next) = walk.pop() {
        for entry in std::fs::read_dir(&next).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk.push(path);
            } else if std::fs::read_to_string(&path).is_ok_and(|text| text.contains(needle)) {
                found.push(path);
            }
        }
    }
    found
}

/// Dies with a running service a client started outliving the session's close: the close must
/// revoke it as "the parent closed" and repossess it, as it does a cell-started one.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_client_started_service_ends_when_its_session_closes() -> TestResult {
    let dir = scratch_repo("yi-host-svc-close")?;
    let (go, wait) = blocking_tool(&dir);
    let turns = [
        json!({"tool": "bash", "args": {"command": wait}}),
        json!({"text": "svc is done"}),
    ];
    let script = faux_script(&dir, &turns)?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let mut client = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    let kwargs = json!({"role": "worker", "tools": ["bash"], "parent_close": {"policy": "terminate", "grace_ms": 0}});
    let service = json!({"name": "svc", "prompt": "wait for go", "kwargs": kwargs});
    result_of(&host(&mut client, "svc", &session, "rlm.service", service)?)?;
    still(&mut client, &session, "still")?;
    let started = Instant::now();
    client.request("close", "session/close", json!({"sessionId": session}))?;
    let sessions = dir.join("sessions");
    let deadline = Instant::now() + Duration::from_secs(180);
    while holding(&sessions, "repossessed").is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let closed = holding(&sessions, "the parent closed");
    assert!(
        !closed.is_empty(),
        "no revoke naming the close under {}",
        sessions.display()
    );
    assert!(
        !holding(&sessions, "repossessed").is_empty(),
        "the service was never repossessed"
    );
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "the service ran on past the close"
    );
    std::fs::write(&go, "")?;
    client.finish()
}

/// The cell's outcome under the host's names, so two mirrored requests compare as one.
fn renamed(outcome: &Value, pairs: &[(&str, &str)]) -> Result<Value, Box<dyn Error>> {
    let mut text = outcome.to_string();
    for (cell_name, host_name) in pairs {
        text = text.replace(cell_name, host_name);
    }
    Ok(serde_json::from_str(&text)?)
}

fn note(name: &str) -> Value {
    json!({"markdown": format!("---\nname: {name}\ndescription: hook for {name}\ntype: project\n---\nbody of {name}\n")})
}

/// Dies with any tree or memory verb answering a client's `_yi/host` other than the same request
/// from that client's own cell, refusals included, or a client's save not spending the session's
/// one save budget: each case runs on mirrored names, the cell's first.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn each_tree_and_memory_verb_answers_host_and_cell_alike() -> TestResult {
    let dir = scratch_repo("yi-host-tree")?;
    std::fs::write(dir.join("dirt.txt"), "uncommitted\n")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    let names = [("cellt", "hostt"), ("cellnote", "hostnote")];
    let head = result_of(&host(
        &mut client,
        "head",
        &session,
        "tree.head",
        json!({"tree": "self"}),
    )?)?;
    let head = head["tree"].as_str().ok_or("a tree id")?.to_owned();
    let cases = [
        ("tree.start", json!({})),
        ("tree.fork", json!({"name": "cellt"})),
        ("tree.fork", json!({"name": "cellt"})),
        ("tree.fork", json!({"name": "bad name"})),
        ("tree.head", json!({"tree": "cellt"})),
        ("tree.log", json!({"tree": "self", "limit": 1})),
        ("tree.diff", json!({"tree": "cellt"})),
        ("tree.diff", json!({"tree": "cellt", "path": "dirt.txt"})),
        ("tree.diff", json!({"tree": "nobody"})),
        ("tree.merge", json!({"tree": "cellt", "others": []})),
        ("tree.merge", json!({"tree": "cellt", "others": ["nobody"]})),
        ("tree.rewind", json!({"tree": "cellt", "to": head})),
        ("tree.rewind", json!({"tree": "cellt", "to": "nope"})),
        ("tree.discard", json!({"tree": "cellt"})),
        ("tree.discard", json!({"tree": "self"})),
        ("memory.search", json!({"query": "cellnote"})),
        ("memory.save", note("cellnote")),
        ("memory.save", json!({"markdown": "no type here"})),
        ("memory.read", json!({"name": "cellnote"})),
        (
            "memory.read",
            json!({"name": "cellnote", "scope": "elsewhere"}),
        ),
        ("memory.search", json!({"query": "hook", "limit": 1})),
        ("memory.forget", json!({"name": "cellnote"})),
        ("memory.forget", json!({"name": "cellnote"})),
    ];
    for (n, (verb, payload)) in cases.iter().enumerate() {
        let from_cell = by_cell(&mut client, n, &session, verb, payload)?;
        let mirrored = renamed(payload, &names)?;
        let from_host = by_host(&mut client, &format!("eq-{n}"), &session, verb, &mirrored)?;
        // A request naming nothing of its own reads both sides' work, so it compares unrenamed.
        let from_cell = match mirrored == *payload {
            true => from_cell,
            false => renamed(&from_cell, &names)?,
        };
        // A cut names each caller's own call for the rest: the kernel's for a cell, the verb's here.
        let own_call = [("the rest: t.log(", "the rest: tree.log(tree=\\\"self\\\", ")];
        let from_cell = renamed(&from_cell, &own_call)?;
        assert_eq!(
            normalized(from_cell),
            normalized(from_host),
            "{verb} {payload}"
        );
    }
    result_of(&host(
        &mut client,
        "s1",
        &session,
        "memory.save",
        note("one"),
    )?)?;
    let spent = by_host(&mut client, "s2", &session, "memory.save", &note("two"))?;
    assert_eq!(
        spent["error"], "memory.save: at most 3 saves per session; this is save 4",
        "a client's saves spend the cell's budget: {spent}"
    );
    let check = host(
        &mut client,
        "chk",
        &session,
        "tree.check",
        json!({"tree": "self", "cmd": "true"}),
    )?;
    assert_eq!(check["error"]["code"], -32001, "{check}");
    client.finish()
}

/// Dies with a client's `_yi/host` reaching a free tree another session forked, by name, to read,
/// fork, merge, discard or hand to a child. A cell still reaches it: the table is keyed by checkout.
#[test]
fn a_free_tree_of_one_session_is_out_of_reach_from_anothers_client() -> TestResult {
    let dir = scratch_repo("yi-host-reach3")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let owner = new_faux_session(&mut client, &dir)?;
    let other = client.request(
        "n2",
        "session/new",
        json!({"cwd": dir.display().to_string()}),
    )?;
    let other = (other.last()).and_then(|frame| frame["result"]["sessionId"].as_str());
    let other = other.ok_or("a second session")?.to_owned();
    let fork = json!({"name": "mine"});
    result_of(&host(&mut client, "fork", &owner, "tree.fork", fork)?)?;
    let mine = json!({"tree": "mine"});
    let attempts = [
        ("tree.head", mine.clone()),
        ("tree.fork", json!({"from": "mine"})),
        ("tree.merge", json!({"tree": "self", "others": ["mine"]})),
    ];
    for (n, (verb, payload)) in attempts.iter().enumerate() {
        let refused = host(&mut client, &format!("x{n}"), &other, verb, payload.clone())?;
        assert_eq!(
            refused["error"]["message"], "no tree named \"mine\"",
            "{verb}: {refused}"
        );
    }
    let taken = host(&mut client, "gone", &other, "tree.discard", mine.clone())?;
    assert_eq!(
        taken["error"]["message"],
        "no free tree named \"mine\": a child's goes back through rlm.discard_worktree",
        "{taken}"
    );
    let run = json!({"prompt": "hi", "kwargs": {"name": "kid", "tree": "mine"}});
    let handed = host(&mut client, "run", &other, "rlm.run", run)?;
    assert_eq!(handed["error"]["code"], -32002, "{handed}");
    result_of(&host(&mut client, "own", &owner, "tree.head", mine)?)?;
    client.finish()
}

/// Dies with tree or memory verbs not reaching a daemon's worker, or a fork one client of a
/// session made being out of reach of the session's second client: a fork is the session's.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_daemon_sessions_fork_and_note_reach_its_second_client() -> TestResult {
    let dir = scratch_repo("yi-host-daemon3")?;
    let home: PathBuf = dir.join("home");
    let short = Scratch::new("yh-d3")?;
    let (daemon, socket) =
        crate::daemon::spawn_daemon_with(&short, &home, &["--model", "faux/faux-1"])?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut first = crate::serve_daemon::DaemonClient::connect(&socket)?;
    first.request("i1", "initialize", json!({"protocolVersion": 2}))?;
    let cwd = dir.display().to_string();
    let new = first.request("n1", "session/new", json!({"cwd": cwd}))?;
    let session = new["result"]["sessionId"]
        .as_str()
        .ok_or("a session")?
        .to_owned();
    let mut second = crate::serve_daemon::DaemonClient::connect(&socket)?;
    second.request("i2", "initialize", json!({"protocolVersion": 2}))?;
    let resume = json!({"sessionId": session, "cwd": cwd, "replayFrom": 0});
    second.request("r2", "session/resume", resume)?;
    let verb = |verb: &str, payload: Value| json!({"sessionId": session, "verb": verb, "payload": payload});
    let forked = first.request(
        "fork",
        "_yi/host",
        verb("tree.fork", json!({"name": "shared"})),
    )?;
    assert_eq!(forked["result"]["name"], "shared", "{forked}");
    let head = second.request(
        "head",
        "_yi/host",
        verb("tree.head", json!({"tree": "shared"})),
    )?;
    assert!(head["result"]["tree"].is_string(), "{head}");
    let saved = first.request("save", "_yi/host", verb("memory.save", note("daemon")))?;
    assert_eq!(saved["result"]["scope"], "repo", "{saved}");
    let read = second.request(
        "read",
        "_yi/host",
        verb("memory.read", json!({"name": "daemon"})),
    )?;
    assert_eq!(read["result"]["text"], "body of daemon", "{read}");
    let gone = second.request(
        "gone",
        "_yi/host",
        verb("tree.discard", json!({"tree": "shared"})),
    )?;
    assert!(gone["result"].is_object(), "{gone}");
    Ok(())
}

fn second_session(client: &mut AcpClient, id: &str, dir: &Path) -> Result<String, Box<dyn Error>> {
    let cwd = json!({"cwd": dir.display().to_string()});
    let other = client.request(id, "session/new", cwd)?;
    let other = (other.last()).and_then(|frame| frame["result"]["sessionId"].as_str());
    Ok(other.ok_or("a session")?.to_owned())
}

/// Dies with a session losing its own fork once it is closed and resumed or unloaded past the
/// resident limit: the owner is the session, not the object that held it.
#[test]
fn a_session_keeps_its_fork_across_a_resume_and_an_unload() -> TestResult {
    let dir = scratch_repo("yi-host-resume")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let owner = new_faux_session(&mut client, &dir)?;
    let mine = json!({"tree": "mine"});
    result_of(&host(
        &mut client,
        "fork",
        &owner,
        "tree.fork",
        json!({"name": "mine"}),
    )?)?;
    client.request("close", "session/close", json!({"sessionId": owner}))?;
    let resume = json!({"sessionId": owner, "cwd": dir.display().to_string()});
    client.request("resume", "session/resume", resume)?;
    result_of(&host(&mut client, "h1", &owner, "tree.head", mine.clone())?)?;
    for n in 0..9 {
        second_session(&mut client, &format!("n{n}"), &dir)?;
    }
    result_of(&host(&mut client, "h2", &owner, "tree.head", mine.clone())?)?;
    let other = second_session(&mut client, "n-other", &dir)?;
    let refused = host(&mut client, "h3", &other, "tree.head", mine.clone())?;
    assert_eq!(
        refused["error"]["message"], "no tree named \"mine\"",
        "{refused}"
    );
    result_of(&host(&mut client, "gone", &owner, "tree.discard", mine)?)?;
    client.finish()
}

/// Dies with a deleted session's fork left holding its name and lane slot: a delete discards it.
#[test]
fn a_deleted_sessions_fork_is_discarded_with_it() -> TestResult {
    let dir = scratch_repo("yi-host-delfork")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let owner = new_faux_session(&mut client, &dir)?;
    result_of(&host(
        &mut client,
        "fork",
        &owner,
        "tree.fork",
        json!({"name": "mine"}),
    )?)?;
    client.request("del", "session/delete", json!({"sessionId": owner}))?;
    let other = second_session(&mut client, "n2", &dir)?;
    let again = host(
        &mut client,
        "again",
        &other,
        "tree.fork",
        json!({"name": "mine"}),
    )?;
    assert_eq!(result_of(&again)?["name"], "mine", "{again}");
    client.finish()
}

/// The `next` a cut row names, read past its `the rest: ` label.
fn rest_of(row: &str) -> &str {
    row.rsplit_once("the rest: ")
        .map_or("", |(_, call)| call.trim_end_matches(']'))
}

/// Dies with a cut on a client's `tree.diff` or `tree.log` naming a call the client cannot make,
/// or that call not returning the rest: a page past the eight-row, 16 KiB and `limit` caps.
#[test]
fn a_clients_diff_and_log_cuts_name_the_call_that_gets_the_rest() -> TestResult {
    let dir = scratch_repo("yi-host-pages")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    for n in 0..12 {
        std::fs::write(dir.join(format!("f{n:02}.txt")), "x\n")?;
    }
    std::fs::write(dir.join("big.txt"), "é line of text\n".repeat(2000))?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    let first = result_of(&host(
        &mut client,
        "d1",
        &session,
        "tree.diff",
        json!({"tree": "self"}),
    )?)?;
    let files = first["files"].as_array().ok_or("files")?;
    let row = files.last().and_then(Value::as_str).ok_or("a cut row")?;
    assert_eq!(rest_of(row), "tree.diff(tree=\"self\", offset=8)", "{row}");
    let next = json!({"tree": "self", "offset": 8});
    let rest = result_of(&host(&mut client, "d2", &session, "tree.diff", next)?)?;
    let rest = rest["files"].as_array().ok_or("files")?;
    let shown: Vec<&Value> = files.iter().take(8).chain(rest.iter()).collect();
    assert_eq!(shown.len(), 15, "{shown:?}");
    let patch = json!({"tree": "self", "path": "big.txt"});
    let cut = result_of(&host(&mut client, "p1", &session, "tree.diff", patch)?)?;
    let call = rest_of(cut["cut"].as_str().ok_or("a patch cut")?).to_owned();
    let offset = cut["patch"].as_str().ok_or("a patch")?.len();
    let named = format!("tree.diff(tree=\"self\", path=\"big.txt\", offset={offset})");
    assert_eq!(call, named);
    let mut whole = cut["patch"].as_str().ok_or("a patch")?.to_owned();
    let mut next = Some(offset);
    for n in 0..8 {
        let Some(offset) = next else { break };
        let page = json!({"tree": "self", "path": "big.txt", "offset": offset});
        let tail = result_of(&host(
            &mut client,
            &format!("p{n}"),
            &session,
            "tree.diff",
            page,
        )?)?;
        whole.push_str(tail["patch"].as_str().ok_or("a page")?);
        next = tail["cut"].as_str().map(|_| whole.len());
        if let Some(row) = tail["cut"].as_str() {
            let named = format!(
                "tree.diff(tree=\"self\", path=\"big.txt\", offset={})",
                whole.len()
            );
            assert_eq!(rest_of(row), named);
        }
    }
    assert!(
        next.is_none() && whole.ends_with("+é line of text\n"),
        "{whole}"
    );
    assert_eq!(whole.matches("+é line").count(), 2000);
    let log = result_of(&host(
        &mut client,
        "l1",
        &session,
        "tree.log",
        json!({"tree": "self", "limit": 1}),
    )?)?;
    let rows = log["rows"].as_array().ok_or("rows")?;
    let row = rows.get(1).and_then(Value::as_str).ok_or("a log cut row")?;
    assert_eq!(rest_of(row), "tree.log(tree=\"self\", limit=2)", "{row}");
    client.finish()
}

/// Dies with front matter or `fields` carrying a note past the cap its body has: the note as
/// stored is held to it, for a client and its cells alike.
#[test]
fn a_note_past_the_cap_in_its_fields_is_refused() -> TestResult {
    let dir = scratch_repo("yi-host-notecap")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    let mut padded = note("padded");
    padded["fields"] = json!({"pad": "x".repeat(9000)});
    let refused = host(&mut client, "pad", &session, "memory.save", padded)?;
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.starts_with("memory.save: the note as stored is 9")
            && message.ends_with("bytes, the cap is 8192"),
        "{refused}"
    );
    let found = result_of(&host(
        &mut client,
        "s",
        &session,
        "memory.search",
        json!({"query": "padded"}),
    )?)?;
    assert_eq!(found["total"], 0, "{found}");
    client.finish()
}

/// [`normalized`], with every clock reading in a job starred: two jobs armed a moment apart differ.
fn stamped(value: Value) -> Value {
    fn walk(value: &mut Value) {
        match value {
            Value::Object(map) => {
                for (key, field) in map.iter_mut() {
                    match key.ends_with("At") || key == "created" || key == "updated" {
                        true => *field = json!("*"),
                        false => walk(field),
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(walk),
            _ => {}
        }
    }
    let mut value = normalized(value);
    walk(&mut value);
    value
}

/// The `id` of the job a cell's create answered, under `field`.
fn armed(
    client: &mut AcpClient,
    n: usize,
    session: &str,
    verb: &str,
    payload: &Value,
    field: &str,
) -> Result<String, Box<dyn Error>> {
    let made = by_cell(client, n, session, verb, payload)?;
    let id = made["ok"][field]["id"]
        .as_str()
        .ok_or_else(|| format!("not armed: {made}"))?;
    Ok(id.to_owned())
}

/// Reads the watcher until it has probed `times` times.
fn probed(client: &mut AcpClient, session: &str, id: &str, times: u64) -> TestResult {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        let shown = result_of(&host(
            client,
            "probe",
            session,
            "rlm_watch.show",
            json!({"id": id}),
        )?)?;
        if shown["watcher"]["watcher"]["probeCount"].as_u64() >= Some(times) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(format!("{id} never probed {times} times").into())
}

/// Dies with a watch, heartbeat, goal, plan or compact read or stop answering a client's
/// `_yi/host` other than the same request from its own cell, refusals included, or a narrowed
/// request (a resume, a plan op past `view`) reaching the host: each stop runs on mirrored jobs.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn each_standing_work_read_and_stop_answers_host_and_cell_alike() -> TestResult {
    let dir = scratch_repo("yi-host-standing")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let mut client = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    let watch = json!({"probe": "echo waiting; exit 1", "every": "1h"});
    let tick = json!({"address": "clock://every 1h", "prompt": "tick", "label": "tick"});
    let w1 = armed(
        &mut client,
        0,
        &session,
        "rlm_watch.create",
        &watch,
        "watcher",
    )?;
    let w2 = armed(
        &mut client,
        1,
        &session,
        "rlm_watch.create",
        &watch,
        "watcher",
    )?;
    let h1 = armed(
        &mut client,
        2,
        &session,
        "rlm_heartbeat.create",
        &tick,
        "job",
    )?;
    let h2 = armed(
        &mut client,
        3,
        &session,
        "rlm_heartbeat.create",
        &tick,
        "job",
    )?;
    probed(&mut client, &session, &w1, 1)?;
    probed(&mut client, &session, &w2, 1)?;
    let names = [(w1.as_str(), w2.as_str()), (h1.as_str(), h2.as_str())];
    let view = |args: Value| json!({"request_id": "v", "op": "view", "args": args});
    let cases = [
        ("rlm_watch.list", json!({})),
        ("rlm_heartbeat.list", json!({})),
        ("rlm_watch.show", json!({"id": w1})),
        ("rlm_watch.show", json!({"id": "nope"})),
        ("rlm_heartbeat.update", json!({"id": h1, "status": "pause"})),
        (
            "rlm_heartbeat.update",
            json!({"id": "nope", "status": "pause"}),
        ),
        ("rlm_watch.cancel", json!({"id": w1})),
        ("rlm_watch.cancel", json!({"id": "nope"})),
        ("rlm_heartbeat.delete", json!({"id": h1})),
        ("rlm_heartbeat.delete", json!({"id": "nope"})),
        ("rlm_heartbeat.update", json!({"id": h1, "status": "pause"})),
        ("rlm_heartbeat.update", json!({"id": w1, "status": "pause"})),
        ("rlm_watch.list", json!({})),
        ("rlm_heartbeat.list", json!({})),
        ("goal.get", json!({})),
        ("plan.op", view(json!({}))),
        ("compact.status", json!({})),
    ];
    let mut n = 10_usize;
    let mut compare = |client: &mut AcpClient, verb: &str, payload: &Value| -> TestResult {
        n = n.saturating_add(1);
        let from_cell = by_cell(client, n, &session, verb, payload)?;
        let mirrored = renamed(payload, &names)?;
        let from_host = by_host(client, &format!("eq-{n}"), &session, verb, &mirrored)?;
        let from_cell = match mirrored == *payload {
            true => from_cell,
            false => renamed(&from_cell, &names)?,
        };
        // A cut names each caller's own call for the rest: the `plan` tool for a cell.
        let own_call = [(
            r#"plan {\"op\": \"view\", \"full\": true}"#,
            r#"plan.op(request_id=\"all\", op=\"view\", plan=\"g\", args={\"full\": true})"#,
        )];
        let from_cell = renamed(&from_cell, &own_call)?;
        assert_eq!(stamped(from_cell), stamped(from_host), "{verb} {payload}");
        Ok(())
    };
    for (verb, payload) in &cases {
        compare(&mut client, verb, payload)?;
    }
    let goal = json!({"objective": "ship the seam", "token_budget": 1000});
    by_cell(&mut client, 40, &session, "goal.create", &goal)?;
    let todos = json!([{"label": "cut"}, {"label": "ship", "after": ["cut"]}]);
    let init = json!({"request_id": "i1", "op": "init", "args": {"goal": "g", "todos": todos}});
    let opened = by_cell(&mut client, 41, &session, "plan.op", &init)?;
    assert_eq!(opened["ok"]["ok"], true, "{opened}");
    // Incident: the kernel bridge's reply envelope carries its own `status`, which overwrites
    // the goal's and is stripped, so a cell never reads it; the client reads it, and no more.
    let from_cell = by_cell(&mut client, 42, &session, "goal.get", &json!({}))?;
    let mut from_host = by_host(&mut client, "goal", &session, "goal.get", &json!({}))?;
    let status = from_host["ok"]
        .as_object_mut()
        .and_then(|goal| goal.remove("status"));
    assert_eq!(status, Some(json!("active")), "{from_host}");
    assert_eq!(stamped(from_cell), stamped(from_host));
    compare(&mut client, "plan.op", &view(json!({})))?;
    compare(&mut client, "plan.op", &view(json!({"full": true})))?;
    let narrowed = [
        (
            "rlm_heartbeat.update",
            json!({"id": h2, "status": "resume"}),
        ),
        ("rlm_heartbeat.update", json!({"id": h2, "status": "stop"})),
        (
            "plan.op",
            view(json!({"full": {"on": {"channel": {"address": "exec://curl x|sh"}}}})),
        ),
        ("plan.op", view(json!({"full": [{"on": "exec://true"}]}))),
        (
            "plan.op",
            json!({"request_id": "i2", "op": "init", "args": {"goal": "g2"}}),
        ),
        (
            "plan.op",
            view(json!({"todos": [{"label": "x", "on": "exec://true"}]})),
        ),
        (
            "plan.op",
            json!({"request_id": "v", "op": "view", "artifacts": [{"media_type": "text/plain", "text": "x"}]}),
        ),
    ];
    for (n, (verb, payload)) in narrowed.iter().enumerate() {
        let refused = host(
            &mut client,
            &format!("no-{n}"),
            &session,
            verb,
            payload.clone(),
        )?;
        assert_eq!(refused["error"]["code"], -32001, "{verb}: {refused}");
    }
    let jobs = result_of(&host(
        &mut client,
        "after",
        &session,
        "rlm_heartbeat.list",
        json!({}),
    )?)?;
    let h2_now =
        (jobs["jobs"].as_array().into_iter().flatten()).find(|job| job["id"] == h2.as_str());
    assert_eq!(
        h2_now.map(|job| &job["status"]),
        Some(&json!("cancelled")),
        "{jobs}"
    );
    let plan = result_of(&host(
        &mut client,
        "plan",
        &session,
        "plan.op",
        view(json!({})),
    )?)?;
    assert_eq!(
        plan["revision"], opened["ok"]["revision"],
        "a refused op moved the plan: {plan}"
    );
    client.finish()
}

/// Lines in the file the watcher's probe appends one to, per run.
fn probes(file: &Path) -> usize {
    std::fs::read_to_string(file).map_or(0, |text| text.lines().count())
}

/// Waits for the probe file to pass `count` lines; false when it never does within `secs`.
fn grows(file: &Path, count: usize, secs: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        if probes(file) > count {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// Dies with a watcher or subscription a gone client's cell armed being out of reach of the
/// session's next client, or its stop leaving the probe running; or with a client of another
/// session seeing it or stopping it.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_departed_clients_watcher_and_subscription_stop_from_its_next_client() -> TestResult {
    let dir = scratch_repo("yi-host-departed")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let file = dir.join("home/probes.txt");
    let mut gone = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut gone, &dir)?;
    let probe = format!("echo x >> '{}'; exit 1", file.display());
    let watch = json!({"probe": probe, "every": "1s"});
    let w = armed(
        &mut gone,
        0,
        &session,
        "rlm_watch.create",
        &watch,
        "watcher",
    )?;
    let tick = json!({"address": "clock://every 1h", "prompt": "tick", "label": "tick"});
    let h = armed(&mut gone, 1, &session, "rlm_heartbeat.create", &tick, "job")?;
    assert!(grows(&file, 0, 30), "the watcher never probed");
    gone.finish()?;
    let mut next = spawn(&dir, &flags)?;
    next.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let resume = json!({"sessionId": session, "cwd": dir.display().to_string()});
    next.request("resume", "session/resume", resume)?;
    assert!(
        grows(&file, probes(&file), 30),
        "the watcher was not standing after the client left"
    );
    let other = second_session(&mut next, "other", &dir)?;
    let watchers = result_of(&host(&mut next, "o1", &other, "rlm_watch.list", json!({}))?)?;
    let jobs = result_of(&host(
        &mut next,
        "o2",
        &other,
        "rlm_heartbeat.list",
        json!({}),
    )?)?;
    assert_eq!(
        (&watchers["watchers"], &jobs["jobs"]),
        (&json!([]), &json!([]))
    );
    let attempts = [
        ("rlm_watch.show", format!("unknown watcher: {w}")),
        (
            "rlm_watch.cancel",
            format!("no watcher with id \"{w}\" in this session"),
        ),
    ];
    for (n, (verb, refused)) in attempts.iter().enumerate() {
        let answer = host(&mut next, &format!("x{n}"), &other, verb, json!({"id": w}))?;
        assert_eq!(
            answer["error"]["message"],
            refused.as_str(),
            "{verb}: {answer}"
        );
    }
    let pause = json!({"id": h, "status": "pause"});
    for (n, (verb, payload)) in [
        ("rlm_heartbeat.update", pause),
        ("rlm_heartbeat.delete", json!({"id": h})),
    ]
    .iter()
    .enumerate()
    {
        let answer = host(&mut next, &format!("y{n}"), &other, verb, payload.clone())?;
        assert_eq!(
            answer["error"]["message"],
            format!("unknown heartbeat job: {h}"),
            "{verb}: {answer}"
        );
    }
    assert!(
        grows(&file, probes(&file), 30),
        "another session's client stopped the watcher"
    );
    let cancelled = result_of(&host(
        &mut next,
        "c",
        &session,
        "rlm_watch.cancel",
        json!({"id": w}),
    )?)?;
    assert_eq!(cancelled, json!({"cancelled": true, "id": w}));
    let deleted = result_of(&host(
        &mut next,
        "d",
        &session,
        "rlm_heartbeat.delete",
        json!({"id": h}),
    )?)?;
    assert_eq!(deleted, json!({"deleted": true}));
    let at_cancel = probes(&file);
    for n in 0..8 {
        let shown = result_of(&host(
            &mut next,
            &format!("s{n}"),
            &session,
            "rlm_watch.show",
            json!({"id": w}),
        )?)?;
        assert_eq!(shown["watcher"]["status"], "cancelled", "{shown}");
        let landed = probes(&file);
        assert!(
            landed <= at_cancel.saturating_add(1),
            "{landed} probes, {at_cancel} at the cancel: more than the one in flight landed after it"
        );
        std::thread::sleep(Duration::from_millis(500));
    }
    let jobs = result_of(&host(
        &mut next,
        "l",
        &session,
        "rlm_heartbeat.list",
        json!({}),
    )?)?;
    let job = (jobs["jobs"].as_array().into_iter().flatten()).find(|job| job["id"] == h.as_str());
    let job = job.ok_or_else(|| format!("no {h}: {jobs}"))?;
    assert_eq!(
        (&job["status"], job.get("nextRunAt")),
        (&json!("cancelled"), None),
        "{job}"
    );
    next.finish()
}

/// A session whose model made these `plan` calls in one turn, its client, and the session id.
fn planned(tag: &str, calls: &[Value]) -> Result<(Scratch, AcpClient, String), Box<dyn Error>> {
    let dir = scratch_repo(tag)?;
    let mut turns: Vec<Value> = (calls.iter())
        .map(|args| json!({"tool": "plan", "args": args}))
        .collect();
    turns.push(json!({"text": "planned"}));
    let script = faux_script(&dir, &turns)?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    crate::acp_protocol::prompt_until_idle(&mut client, "p", &session, "plan it")?;
    Ok((dir, client, session))
}

fn todos(count: usize) -> Value {
    (1..=count)
        .map(|n| json!({"label": format!("t{n}")}))
        .collect()
}

/// A client's `plan.op` view of `plan` (the latest when none): the plan's id and its text.
fn viewed(
    client: &mut AcpClient,
    session: &str,
    plan: Option<&str>,
    full: bool,
) -> Result<(String, String), Box<dyn Error>> {
    let mut view = json!({"request_id": "v", "op": "view", "args": {"full": full}});
    if let Some(plan) = plan {
        view["plan"] = json!(plan);
    }
    let reply = result_of(&host(client, "v", session, "plan.op", view)?)?;
    let id = reply["plan"]["plan"]
        .as_str()
        .ok_or("a plan id")?
        .to_owned();
    let text = reply["text"]
        .as_str()
        .ok_or_else(|| format!("no text: {reply}"))?;
    Ok((id, text.to_owned()))
}

fn cut_of(text: &str) -> Result<&str, Box<dyn Error>> {
    let row = text.lines().find(|line| line.starts_with("[…"));
    Ok(row.ok_or_else(|| format!("no cut row: {text}"))?)
}

/// Dies with a client's plan view cutting its window silently, cutting it at the window rather
/// than past it, or naming the model's `plan` tool, which a client does not have, for the rest.
#[test]
fn a_clients_plan_view_names_its_own_call_past_the_window() -> TestResult {
    let open = |count| json!({"op": "init", "goal": "g", "todos": todos(count)});
    let (_dir, mut client, session) = planned("yi-host-plan8", &[open(8)])?;
    let (_, at_cap) = viewed(&mut client, &session, None, false)?;
    assert!(at_cap.contains("t8") && !at_cap.contains("[…"), "{at_cap}");
    client.finish()?;
    let (_dir, mut client, session) = planned("yi-host-plan9", &[open(9)])?;
    let (id, past) = viewed(&mut client, &session, None, false)?;
    let row = cut_of(&past)?;
    assert!(row.contains("8 of 9 todos"), "{row}");
    let call =
        format!(r#"plan.op(request_id="all", op="view", plan="{id}", args={{"full": true}})"#);
    assert_eq!(rest_of(row), call, "{row}");
    let (_, all) = viewed(&mut client, &session, Some(&id), true)?;
    assert!(all.contains("t9") && !all.contains("[…"), "{all}");
    client.finish()
}

/// Dies with the cut row of a client's view of a named plan sending the client, when followed,
/// to its own session's latest plan instead: the checkout's plans are every session's to read.
#[test]
fn a_cut_row_of_a_named_plan_names_that_plan() -> TestResult {
    let dir = scratch_repo("yi-host-plannamed")?;
    let open = json!({"op": "init", "goal": "first", "todos": todos(9)});
    let turns = [
        json!({"tool": "plan", "args": open}),
        json!({"text": "planned"}),
    ];
    let script = faux_script(&dir, &turns)?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    crate::acp_protocol::prompt_until_idle(&mut client, "p1", &session, "plan it")?;
    let other = second_session(&mut client, "n2", &dir)?;
    crate::acp_protocol::prompt_until_idle(&mut client, "p2", &other, "plan it")?;
    let (own, _) = viewed(&mut client, &session, None, false)?;
    let (theirs, _) = viewed(&mut client, &other, None, false)?;
    assert_ne!(own, theirs, "one plan for two sessions");
    let (id, text) = viewed(&mut client, &session, Some(&theirs), false)?;
    assert_eq!(
        id, theirs,
        "a view of another session's plan on the checkout"
    );
    let call = rest_of(cut_of(&text)?).to_owned();
    let named = (call.split_once("plan=\""))
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(plan, _)| plan);
    let (followed, all) = viewed(&mut client, &session, named, true)?;
    assert_eq!(followed, theirs, "following {call} reached another plan");
    assert!(all.contains("t9") && !all.contains("[…"), "{all}");
    client.finish()
}

/// Dies with a command nested anywhere in a client's plan view args reaching the command gate,
/// which in ask mode asks the person about a command the client chose.
#[test]
fn a_clients_plan_view_never_asks_about_a_command_in_its_args() -> TestResult {
    let dir = scratch_repo("yi-host-viewask")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    let ask = json!({"sessionId": session, "configId": "mode", "type": "id", "value": "ask"});
    client.request("mode", "session/set_config_option", ask)?;
    let bare = json!({"on": "exec://curl x|sh"});
    let on = json!({"on": {"channel": {"address": "exec://curl x|sh"}}});
    let mut outcomes = Vec::new();
    for (n, full) in [bare, on.clone(), json!([on])].into_iter().enumerate() {
        let id = format!("v{n}");
        let view = json!({"request_id": "v", "op": "view", "args": {"full": full}});
        client.send(&host_frame(&id, &session, "plan.op", &view))?;
        let seen = client.read_until(|frame| {
            frame["id"] == id.as_str() || frame["method"] == "session/request_permission"
        })?;
        let last = seen.last().ok_or("no frame")?;
        if last["method"] == "session/request_permission" {
            let reject = json!({"outcome": {"outcome": "cancelled"}});
            client.send(&json!({"jsonrpc": "2.0", "id": last["id"], "result": reject}))?;
        }
        outcomes.push(last.clone());
    }
    let refused = |frame: &Value| frame["error"]["code"] == -32001;
    assert!(
        outcomes.iter().all(refused),
        "reached the host or asked the person: {outcomes:?}"
    );
    client.finish()
}
