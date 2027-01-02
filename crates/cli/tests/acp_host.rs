//! `_yi/host` on the built binary: a client's host verb sent as data has the authority of a cell
//! the same client sent, its replies are the recorded ones, and a wait is released by a cancel.
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::acp_protocol::{
    AcpClient, blocking_tool, cell, faux_script, new_faux_session, prompt_until_idle,
};
use crate::scratch::Scratch;
use crate::serve_daemon::DaemonClient;
use crate::yi_bin::yi_command;

type TestResult = Result<(), Box<dyn Error>>;

/// v10 with three worktree children each handed back: a red check, a merge and a discard, and
/// each malformed or unmatched request refused.
const FIXTURE: &str = "../types/tests/fixtures/acp/host/host-v12.jsonl";

/// A scratch git repository under target/ holding the run's HOME and sessions, ignored by it.
fn scratch_repo(tag: &str) -> Result<Scratch, Box<dyn Error>> {
    let dir = Scratch::new_at(Path::new(env!("CARGO_TARGET_TMPDIR")), tag)?;
    dir.home()?;
    std::fs::write(dir.join(".gitignore"), "home/\nsessions/\ngo*\n")?;
    crate::repo::init_repo(&dir)?;
    Ok(dir)
}

fn spawn(dir: &Path, flags: &[&str]) -> Result<AcpClient, Box<dyn Error>> {
    spawn_reading(dir, flags, crate::yi_bin::ROOMY_HOST)
}

/// [`spawn`] with admission judging `reading` as the host, in the variable's own words.
fn spawn_reading(dir: &Path, flags: &[&str], reading: &str) -> Result<AcpClient, Box<dyn Error>> {
    spawn_env(dir, flags, &[(yi_types::HOST_SAMPLE_VAR, reading)])
}

fn spawn_env(
    dir: &Path,
    flags: &[&str],
    env: &[(&str, &str)],
) -> Result<AcpClient, Box<dyn Error>> {
    let mut command = yi_command(&dir.join("home"));
    command.envs(env.iter().copied());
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
    let asked = json!({"verb": verb, "payload": payload});
    client.ask_session(id, "_yi/host", session, asked)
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

/// What differs run to run in a reply: child ids and their lanes' branches, paths under the scratch
/// dir, idle seconds, and every commit or tree id, which a fresh scratch repository mints anew.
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
                // A sha ends a clause too: `HEAD e219fda9, without ...`.
                let words = text.split(' ').map(|word| {
                    let id = word.trim_end_matches([',', '.', ';', ':']);
                    match word.strip_prefix(id) {
                        Some(tail) if hex(id) => format!("*{tail}"),
                        _ => word.to_owned(),
                    }
                });
                let mut parts = words
                    .collect::<Vec<_>>()
                    .join(" ")
                    .split("yi/sub-")
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
                    .into_iter();
                *text = parts.next().unwrap_or_default();
                for part in parts {
                    let rest = part.trim_start_matches(|c: char| c.is_ascii_hexdigit());
                    text.push_str("yi/sub-*");
                    text.push_str(rest);
                }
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
        assert_eq!(replayed_as(live), replayed_as(recorded), "{request}");
        if let Some((_, name)) = [("w0", "wt"), ("w1", "wd"), ("w2", "wm")]
            .into_iter()
            .find(|(sent, _)| *sent == id)
        {
            settled(&mut client, name)?;
        }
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
    assert_eq!(replayed, 132, "every recorded request");
    client.finish()
}

/// A reply frame as the replay compares it: a result's job ids, clocks, timings, checkout and
/// session are each run's own.
fn replayed_as(frame: Value) -> Value {
    let mut frame = normalized(frame);
    if let Some(result) = frame.get_mut("result") {
        *result = unminted(result.take());
        if let Some(plan) = result.get_mut("plan").filter(|plan| plan.is_object()) {
            plan["journal_digest"] = json!("*");
        }
        for (kind, key) in [("watcher", "cwd"), ("job", "cwd")]
            .into_iter()
            .chain([("watcher", "sessionId"), ("job", "sessionId")])
        {
            if let Some(field) = result.get_mut(kind).and_then(|job| job.get_mut(key)) {
                *field = json!("*");
            }
        }
    }
    frame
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

/// Dies when a turn's record forgets a child it left running, lists one that has ended, or says
/// other than `rlm.list_subagents` says of the family at that instant.
#[test]
fn a_turn_record_lists_what_it_left_running_as_the_roster_does() -> TestResult {
    let dir = scratch_repo("yi-host-leftovers")?;
    let (go, wait) = blocking_tool(&dir);
    let turns = [
        json!({"tool": "bash", "args": {"command": wait}}),
        json!({"text": "root one"}),
        json!({"text": "b is done"}),
        json!({"text": "root two"}),
    ];
    let script = faux_script(&dir, &turns)?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let mut client = spawn(&dir, &flags)?;
    client.request("1", "initialize", json!({"protocolVersion": 2}))?;
    let opened = json!({"cwd": dir.display().to_string(), "_meta": {"yi": {"turns": true}}});
    let opened = client.request("2", "session/new", opened)?;
    let session = (opened.last())
        .and_then(|frame| frame["result"]["sessionId"].as_str())
        .ok_or("no session")?
        .to_owned();
    let worker = json!({"prompt": "wait for go", "kwargs": {"name": "b", "role": "worker", "tools": ["bash"]}});
    result_of(&host(&mut client, "run", &session, "rlm.run", worker)?)?;
    still(&mut client, &session, "still")?;
    let record = |frames: &[Value]| -> Result<Value, Box<dyn Error>> {
        let idle = (frames.iter().rev())
            .find(|frame| frame["params"]["update"]["state"] == "idle")
            .ok_or("no idle update")?;
        Ok(idle["params"]["update"]["_meta"]["yi"]["turn"].clone())
    };
    let first = record(&crate::acp_protocol::prompt_until_idle(
        &mut client,
        "p1",
        &session,
        "one",
    )?)?;
    let roster = result_of(&host(
        &mut client,
        "list",
        &session,
        "rlm.list_subagents",
        json!({}),
    )?)?;
    let running: Vec<Value> = (roster["subagents"].as_array().ok_or("no roster")?.iter())
        .filter(|row| row["status"] == "running")
        .cloned()
        .collect();
    assert_eq!(running.len(), 1, "{roster}");
    assert_eq!(first["leftovers"], Value::Array(running), "{first}");
    std::fs::write(&go, "")?;
    settled(&mut client, "b")?;
    let second = record(&crate::acp_protocol::prompt_until_idle(
        &mut client,
        "p2",
        &session,
        "two",
    )?)?;
    assert_eq!(
        (second["kind"].as_str(), second.get("leftovers")),
        (Some("stop"), None),
        "{second}"
    );
    client.finish()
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

/// Every file under `dir` whose bytes hold `needle`, read as it stands now. A file that went
/// meanwhile holds nothing; one that cannot be read is an error, never a no.
pub(crate) fn holding(dir: &Path, needle: &str) -> std::io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut walk = vec![dir.to_path_buf()];
    while let Some(next) = walk.pop() {
        if next.is_dir() {
            for entry in std::fs::read_dir(&next)? {
                walk.push(entry?.path());
            }
        } else if next.is_file() {
            match std::fs::read(&next) {
                Ok(held)
                    if held
                        .windows(needle.len())
                        .any(|part| part == needle.as_bytes()) =>
                {
                    found.push(next);
                }
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
                Ok(_) | Err(_) => {}
            }
        }
    }
    Ok(found)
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
    while holding(&sessions, "repossessed")?.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let closed = holding(&sessions, "the parent closed")?;
    assert!(
        !closed.is_empty(),
        "no revoke naming the close under {}",
        sessions.display()
    );
    assert!(
        !holding(&sessions, "repossessed")?.is_empty(),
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

type Renames<'a> = &'a [(&'a str, &'a str)];

/// Sends each case from a cell and, its names mirrored, from the host; the two outcomes must
/// match once `names` and the cell's own `words` are mapped onto the host's.
fn mirrored_alike(
    client: &mut AcpClient,
    session: &str,
    cases: &[(&str, Value)],
    (names, words): (Renames, Renames),
) -> TestResult {
    for (n, (verb, payload)) in cases.iter().enumerate() {
        let from_cell = by_cell(client, n, session, verb, payload)?;
        let mirrored = renamed(payload, names)?;
        let from_host = by_host(client, &format!("eq-{n}"), session, verb, &mirrored)?;
        // A request naming nothing of its own reads both sides' work, so it compares unrenamed.
        let from_cell = match mirrored == *payload {
            true => from_cell,
            false => renamed(&from_cell, names)?,
        };
        let from_cell = renamed(&from_cell, words)?;
        assert_eq!(
            normalized(from_cell),
            normalized(from_host),
            "{verb} {payload}"
        );
    }
    Ok(())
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
    // A cut names each caller's own call for the rest: the kernel's for a cell, the verb's here.
    let own_call = [("the rest: t.log(", "the rest: tree.log(tree=\\\"self\\\", ")];
    mirrored_alike(&mut client, &session, &cases, (&names, &own_call))?;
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
    assert_eq!(check["result"]["state"], "green", "{check}");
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

/// What a daemon test holds while it runs: its scratch dirs and the daemon process.
type Held = (Scratch, Scratch, crate::reaped::Reaped);

/// A daemon on the stand-in model, one session it opened for a first client, and a second client
/// of that session.
fn daemon_pair(
    tag: &str,
    short: &str,
) -> Result<(Held, DaemonClient, DaemonClient, String), Box<dyn Error>> {
    let dir = scratch_repo(tag)?;
    let short = Scratch::new(short)?;
    let flags = ["--model", "faux/faux-1"];
    let (daemon, socket) = crate::daemon::spawn_daemon_with(&short, &dir.join("home"), &flags)?;
    let daemon = crate::reaped::Reaped(daemon);
    let mut first = DaemonClient::connect(&socket)?;
    first.request("i1", "initialize", json!({"protocolVersion": 2}))?;
    let cwd = dir.display().to_string();
    let new = first.request("n1", "session/new", json!({"cwd": cwd}))?;
    let session = (new["result"]["sessionId"].as_str())
        .ok_or("a session")?
        .to_owned();
    let mut second = DaemonClient::connect(&socket)?;
    second.request("i2", "initialize", json!({"protocolVersion": 2}))?;
    let resume = json!({"sessionId": session, "cwd": cwd, "replayFrom": 0});
    second.request("r2", "session/resume", resume)?;
    Ok(((dir, short, daemon), first, second, session))
}

/// Dies with tree or memory verbs not reaching a daemon's worker, or a fork one client of a
/// session made being out of reach of the session's second client: a fork is the session's.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_daemon_sessions_fork_and_note_reach_its_second_client() -> TestResult {
    let (_held, mut first, mut second, session) = daemon_pair("yi-host-daemon3", "yh-d3")?;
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

/// Dies with a session losing its own fork once it is closed and resumed or unloaded while idle:
/// the owner is the session, not the object that held it.
#[test]
fn a_session_keeps_its_fork_across_a_resume_and_an_unload() -> TestResult {
    let dir = scratch_repo("yi-host-resume")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let flags = ["--model", "faux/faux-1", "--faux", &script];
    let unloading = [
        (yi_types::HOST_SAMPLE_VAR, crate::yi_bin::ROOMY_HOST),
        (yi_types::IDLE_UNLOAD_VAR, "0"),
    ];
    let mut client = spawn_env(&dir, &flags, &unloading)?;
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
    second_session(&mut client, "n0", &dir)?;
    // The new session unloads the owner once its build lands, which `session/new` does not await.
    let mut unloaded = false;
    for poll in 0..100 {
        unloaded =
            !crate::acp_protocol::attached(&mut client, &format!("l{poll}"))?.contains(&owner);
        if unloaded {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(unloaded, "the owner stayed loaded");
    result_of(&host(&mut client, "h2", &owner, "tree.head", mine.clone())?)?;
    let asked = client.request("exit", yi_types::acp_app::PREPARE_EXIT_METHOD, json!({}))?;
    let owes = json!(asked).to_string();
    assert!(
        owes.contains("the forked tree mine is held"),
        "an idle worker would end and take it: {owes}"
    );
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

/// Dies with a fork's work left uncommitted in a slot nothing names once the worker that held the
/// fork has shut down.
#[test]
fn a_fork_left_at_shutdown_has_its_work_on_its_branch() -> TestResult {
    let dir = scratch_repo("yi-host-endfork")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let owner = new_faux_session(&mut client, &dir)?;
    let name = json!({"name": "mine"});
    result_of(&host(&mut client, "fork", &owner, "tree.fork", name)?)?;
    let git = |args: &[&str]| crate::acp_protocol::git_in(&dir, args);
    let trees = git(&["worktree", "list", "--porcelain"])?;
    let (_, slot) = trees.rsplit_once("worktree ").ok_or("no worktree")?;
    let slot = Path::new(slot.lines().next().ok_or("no path")?);
    assert_ne!(slot, dir.canonicalize()?, "no slot was made: {trees}");
    std::fs::write(slot.join("größe.txt"), "done\n")?;
    client.finish()?;
    let held = git(&["log", "--all", "--format=%h", "--", "größe.txt"])?;
    assert!(!held.trim().is_empty(), "the work is on no branch");
    Ok(())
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
                    match key.ends_with("At") || matches!(&**key, "created" | "updated" | "at") {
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
/// `_yi/host` other than the same request from its own cell, refusals included, a resume reviving
/// a stopped job, or a plan op past `view` reaching the host: each stop runs on mirrored jobs.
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
    let revived = json!({"id": h2, "status": "resume"});
    let revived = host(
        &mut client,
        "revive",
        &session,
        "rlm_heartbeat.update",
        revived,
    )?;
    assert_eq!(
        revived["error"]["message"],
        format!("heartbeat job {h2} is cancelled: a stopped job is not paused or resumed"),
        "{revived}"
    );
    let narrowed = [
        (
            "plan.op",
            view(json!({"full": {"on": {"channel": {"address": "exec://curl x|sh"}}}})),
        ),
        ("plan.op", view(json!({"full": [{"on": "exec://true"}]}))),
        (
            "plan.op",
            json!({"request_id": "i2", "op": "set", "args": {"goal": "g2", "rows": []}}),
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

/// Sends one `_yi/host` request and answers each ask it brings: the one about a command holding
/// `needle` with the option of `kind`, any other (a probe it nests in) allowed once. That ask, or
/// None when none came, and the request's reply.
fn answered(
    client: &mut AcpClient,
    id: &str,
    session: &str,
    (verb, payload): (&str, &Value),
    (needle, kind): (&str, &str),
) -> Result<(Option<Value>, Value), Box<dyn Error>> {
    client.send(&host_frame(id, session, verb, payload))?;
    let mut touched = None;
    loop {
        let seen = client.read_until(|frame| {
            frame["id"] == id || frame["method"] == "session/request_permission"
        })?;
        let ask = seen.last().cloned().ok_or("no frame")?;
        if ask["method"] != "session/request_permission" {
            return Ok((touched, ask));
        }
        let touches = ask["params"]["description"]
            .as_str()
            .is_some_and(|text| text.contains(needle));
        let wanted = if touches { kind } else { "allow_once" };
        let options = ask["params"]["options"].as_array().ok_or("options")?;
        let option = (options.iter().find(|option| option["kind"] == wanted))
            .ok_or_else(|| format!("no {wanted} option: {ask}"))?;
        let chosen = json!({"outcome": {"outcome": "selected", "optionId": option["optionId"]}});
        client.send(&json!({"jsonrpc": "2.0", "id": ask["id"], "result": chosen}))?;
        if touches {
            touched = Some(ask);
        }
    }
}

/// Runs a cell, allowing each ask it brings once; what it printed.
fn cell_allowing(
    client: &mut AcpClient,
    session: &str,
    code: &str,
) -> Result<String, Box<dyn Error>> {
    let sent = client.request(
        "allowing",
        "_yi/kernel_execute",
        json!({"sessionId": session, "code": code}),
    )?;
    let call = (sent.last()).and_then(|frame| frame["result"]["callId"].as_str());
    let call = call.ok_or("no callId")?.to_owned();
    loop {
        let seen = client.read_until(|frame| {
            let update = &frame["params"]["update"];
            frame["method"] == "session/request_permission"
                || (update["toolCallId"] == call.as_str() && update["status"] == "completed")
        })?;
        let last = seen.last().cloned().ok_or("no frame")?;
        if last["method"] != "session/request_permission" {
            return Ok(last.to_string());
        }
        let allow = json!({"outcome": {"outcome": "selected", "optionId": "allow_once"}});
        client.send(&json!({"jsonrpc": "2.0", "id": last["id"], "result": allow}))?;
    }
}

/// What a session has standing: its watchers, its subscriptions, and whether it holds a goal.
fn standing(client: &mut AcpClient, session: &str) -> Result<Value, Box<dyn Error>> {
    let watchers = host(client, "sw", session, "rlm_watch.list", json!({}))?;
    let jobs = host(client, "sj", session, "rlm_heartbeat.list", json!({}))?;
    let goal = host(client, "sg", session, "goal.get", json!({}))?;
    Ok(json!([
        result_of(&watchers)?["watchers"],
        result_of(&jobs)?["jobs"],
        goal.get("result").is_some()
    ]))
}

/// Each payload a client can put a command in, the command touching `<marker><n>`: a watcher's
/// probe, a command nested in its fail probe, an exec subscription, a tree check, a goal's check.
fn commanded(dir: &Path, marker: &str) -> Vec<(&'static str, Value)> {
    let touch = |n: usize| format!("touch '{}'", dir.join(format!("{marker}{n}")).display());
    vec![
        (
            "rlm_watch.create",
            json!({"probe": touch(0), "every": "1h"}),
        ),
        (
            "rlm_watch.create",
            json!({"probe": "false", "failProbe": touch(1), "every": "1h"}),
        ),
        (
            "rlm_heartbeat.create",
            json!({"address": format!("exec://{}?every=1h", touch(2)), "prompt": "p", "label": "l"}),
        ),
        ("tree.check", json!({"tree": "self", "cmd": touch(3)})),
        (
            "goal.create",
            json!({"objective": "o", "token_budget": 100, "check": touch(4)}),
        ),
    ]
}

/// Dies with a command a client sends, at any depth of any payload that can carry one, armed or
/// run without the ask a `bash` call with it gets, or a rejected one leaving anything stored; with
/// an approval stretching to a changed command; or with a refused adapter address asking anyone.
#[test]
fn a_clients_command_is_asked_about_and_a_rejection_arms_nothing() -> TestResult {
    let dir = scratch_repo("yi-host-cmdask")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    let ask = json!({"sessionId": session, "configId": "mode", "type": "id", "value": "ask"});
    client.request("mode", "session/set_config_option", ask)?;
    for (n, (verb, payload)) in commanded(&dir, "ran").into_iter().enumerate() {
        let id = format!("c{n}");
        let (ask, reply) = answered(
            &mut client,
            &id,
            &session,
            (verb, &payload),
            ("touch", "reject_once"),
        )?;
        let ask = ask.ok_or_else(|| format!("{verb} {payload} asked nothing: {reply}"))?;
        let described = ask["params"]["description"].as_str().unwrap_or_default();
        assert!(described.contains("touch"), "{verb}: {ask}");
        let refused = reply["error"]["message"].as_str().unwrap_or_default();
        assert!(refused.contains("Permission denied"), "{verb}: {reply}");
    }
    let adapter = json!({"address": "webhook://hook", "prompt": "p"});
    let (ask, reply) = answered(
        &mut client,
        "adapter",
        &session,
        ("rlm_heartbeat.create", &adapter),
        ("touch", "reject_once"),
    )?;
    assert_eq!(
        (ask, &reply["error"]["code"]),
        (None, &json!(-32001)),
        "{reply}"
    );
    assert_eq!(
        standing(&mut client, &session)?,
        json!([[], [], false]),
        "a rejected request left work standing"
    );
    assert!(
        (0..5).all(|n| !dir.join(format!("ran{n}")).exists()),
        "a rejected command ran"
    );
    let fed = format!("touch '{}'", dir.join("fed").display());
    let feed = json!({"address": format!("exec://{fed}?every=1h"), "prompt": "p", "label": "fed"});
    let (_, made) = answered(
        &mut client,
        "feed",
        &session,
        ("rlm_heartbeat.create", &feed),
        ("fed", "allow_once"),
    )?;
    let job = result_of(&made)?["job"].clone();
    let gone = json!({"id": job["id"]});
    result_of(&host(
        &mut client,
        "gone",
        &session,
        "rlm_heartbeat.delete",
        gone,
    )?)?;
    let path = job["channel"]["path"].as_str();
    let name = path
        .and_then(|path| Path::new(path).file_stem()?.to_str())
        .ok_or(made.to_string())?;
    let through = json!({"address": format!("channel://{name}"), "prompt": "p", "label": "c"});
    let (ask, reply) = answered(
        &mut client,
        "through",
        &session,
        ("rlm_heartbeat.create", &through),
        ("touch", "reject_once"),
    )?;
    assert!(
        ask.is_some(),
        "a channel's exec source ran unjudged: {reply}"
    );
    assert_eq!(
        standing(&mut client, &session)?[1].as_array().map(Vec::len),
        Some(1)
    );
    // A program named by path gets an always for the exact command; a bare name's would cover
    // the program in this tree, and a file write's a directory.
    let first = "./frobnicate --mark once";
    let watch = |probe: &str| json!({"probe": probe, "every": "1h"});
    let (ask, reply) = answered(
        &mut client,
        "once",
        &session,
        ("rlm_watch.create", &watch(first)),
        ("frobnicate", "allow_always"),
    )?;
    let label = ask.as_ref().map(|ask| ask["params"]["options"].to_string());
    assert!(
        reply.get("result").is_some() && label.is_some_and(|label| label.contains("exact command")),
        "{reply}"
    );
    let (ask, reply) = answered(
        &mut client,
        "again",
        &session,
        ("rlm_watch.create", &watch(first)),
        ("frobnicate", "reject_once"),
    )?;
    assert!(
        ask.is_none() && reply.get("result").is_some(),
        "the always did not hold for its own command: {reply}"
    );
    let (ask, reply) = answered(
        &mut client,
        "changed",
        &session,
        ("rlm_watch.create", &watch("./frobnicate --mark twice")),
        ("frobnicate", "reject_once"),
    )?;
    assert!(
        ask.is_some() && reply.get("error").is_some(),
        "an always for one command reached a changed one: {reply}"
    );
    let listed = &standing(&mut client, &session)?[0];
    assert_eq!(listed.as_array().map(Vec::len), Some(2), "{listed}");
    client.finish()
}

/// A user's gate rule; a needle is denied once (`gap: once`), so each case names its own.
const DENY_MARKER: &str = "---\ntrigger: denied-0, denied-1, denied-2, denied-3, denied-4\nscope: tool:bash\nmode: gate\n---\nNever run denied-marker.\n";

/// Dies with `--yolo` asking about a client's command where a `bash` call runs unasked, or with a
/// user's gate rule naming a client's command letting it run in any mode.
#[test]
fn a_clients_command_runs_unasked_under_yolo_and_a_gate_rule_refuses_it() -> TestResult {
    let dir = scratch_repo("yi-host-cmdyolo")?;
    std::fs::create_dir_all(dir.join(".yi/rules"))?;
    std::fs::write(dir.join(".yi/rules/no-denied.md"), DENY_MARKER)?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let mut client = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    let file = dir.join("home/probes.txt");
    let probe = format!("echo x >> '{}'; false", file.display());
    let watch = json!({"probe": probe, "every": "60s"});
    let (ask, reply) = answered(
        &mut client,
        "yolo",
        &session,
        ("rlm_watch.create", &watch),
        ("touch", "reject_once"),
    )?;
    assert_eq!(ask, None, "yolo asked: {reply}");
    result_of(&reply)?;
    assert!(
        grows(&file, 0, 30),
        "the watcher armed under yolo never probed"
    );
    for (n, (verb, payload)) in commanded(&dir, "denied-").into_iter().enumerate() {
        let id = format!("d{n}");
        let (ask, reply) = answered(
            &mut client,
            &id,
            &session,
            (verb, &payload),
            ("touch", "reject_once"),
        )?;
        let refused = reply["error"]["message"].as_str().unwrap_or_default();
        assert!(
            ask.is_none() && refused.contains("Never run denied-marker."),
            "{verb}: {reply}"
        );
    }
    assert_eq!(standing(&mut client, &session)?[1], json!([]));
    assert!(
        (0..5).all(|n| !dir.join(format!("denied-{n}")).exists()),
        "a refused command ran"
    );
    client.finish()
}

/// Dies with a client hanging up on an ask about its command leaving the command armed: the
/// closed pipe is a rejection, and nothing is stored for the session's next client to find.
#[test]
fn a_closed_pipe_rejects_the_ask_about_a_clients_command() -> TestResult {
    let dir = scratch_repo("yi-host-cmdpipe")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let flags = ["--model", "faux/faux-1", "--faux", &script];
    let mut gone = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut gone, &dir)?;
    let mode = json!({"sessionId": session, "configId": "mode", "type": "id", "value": "ask"});
    gone.request("mode", "session/set_config_option", mode)?;
    let touch = format!("touch '{}'", dir.join("ran").display());
    let watch = json!({"probe": touch, "every": "60s"});
    gone.send(&host_frame("w", &session, "rlm_watch.create", &watch))?;
    gone.read_until(|frame| frame["method"] == "session/request_permission")?;
    gone.finish()?;
    let mut next = spawn(&dir, &flags)?;
    next.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let resume = json!({"sessionId": session, "cwd": dir.display().to_string()});
    next.request("resume", "session/resume", resume)?;
    assert_eq!(standing(&mut next, &session)?[0], json!([]));
    assert!(!dir.join("ran").exists(), "the probe of a rejected ask ran");
    next.finish()
}

/// The refusal a client's create meets with `held` live jobs in its session.
fn standing_full(held: usize) -> String {
    let cap = yi_runtime::schedule::STANDING_PER_SESSION;
    format!(
        "standing work: this session holds {held} live watchers, subscriptions and waits, at the STANDING_PER_SESSION cap of {cap} for work a client arms; a slot frees when one stops: rlm_watch.cancel or rlm_heartbeat.delete one that rlm_watch.list or rlm_heartbeat.list shows, or unblock or drop the todo a wait holds"
    )
}

fn idle_watch() -> Value {
    json!({"probe": "false", "every": "1h"})
}

fn idle_tick() -> Value {
    json!({"address": "clock://every 1h", "prompt": "tick", "label": "tick"})
}

/// Dies with a client arming standing work past the session's fuse, the fuse off by one, its
/// refusal not naming the cap, the count and the call that frees a slot, a stop or another
/// session's work not moving the count as it should, or a paused job escaping the count.
#[test]
fn a_clients_standing_work_is_capped_per_session() -> TestResult {
    let dir = scratch_repo("yi-host-fuse")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let mut client = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    let other = second_session(&mut client, "other", &dir)?;
    let cap = yi_runtime::schedule::STANDING_PER_SESSION;
    let mut armed_ids = Vec::new();
    for n in 0..cap {
        let (verb, payload, field) = match n % 2 {
            0 => ("rlm_watch.create", idle_watch(), "watcher"),
            _ => ("rlm_heartbeat.create", idle_tick(), "job"),
        };
        let made = result_of(&host(
            &mut client,
            &format!("a{n}"),
            &session,
            verb,
            payload,
        )?)?;
        armed_ids.push((verb, made[field]["id"].as_str().ok_or("an id")?.to_owned()));
    }
    for (n, (verb, payload)) in [
        ("rlm_watch.create", idle_watch()),
        ("rlm_heartbeat.create", idle_tick()),
    ]
    .into_iter()
    .enumerate()
    {
        let refused = host(&mut client, &format!("past{n}"), &session, verb, payload)?;
        assert_eq!(
            refused["error"]["message"],
            standing_full(cap).as_str(),
            "{verb}: {refused}"
        );
    }
    result_of(&host(
        &mut client,
        "theirs",
        &other,
        "rlm_watch.create",
        idle_watch(),
    )?)?;
    let (_, tick) = armed_ids.get(1).cloned().ok_or("a tick")?;
    let pause = json!({"id": tick, "status": "pause"});
    result_of(&host(
        &mut client,
        "pause",
        &session,
        "rlm_heartbeat.update",
        pause,
    )?)?;
    let paused = host(
        &mut client,
        "paused",
        &session,
        "rlm_watch.create",
        idle_watch(),
    )?;
    assert_eq!(paused["error"]["message"], standing_full(cap).as_str());
    let resume = json!({"id": tick, "status": "resume"});
    let resumed = result_of(&host(
        &mut client,
        "resume",
        &session,
        "rlm_heartbeat.update",
        resume,
    )?)?;
    assert_eq!(resumed["job"]["status"], "active", "{resumed}");
    let (_, watcher) = armed_ids.first().cloned().ok_or("a watcher")?;
    result_of(&host(
        &mut client,
        "cancel",
        &session,
        "rlm_watch.cancel",
        json!({"id": watcher}),
    )?)?;
    result_of(&host(
        &mut client,
        "freed",
        &session,
        "rlm_heartbeat.create",
        idle_tick(),
    )?)?;
    let refilled = host(
        &mut client,
        "full",
        &session,
        "rlm_watch.create",
        idle_watch(),
    )?;
    assert_eq!(refilled["error"]["message"], standing_full(cap).as_str());
    client.finish()
}

/// Dies with the fuse refusing a cell's watcher, or not counting it against the next client's.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_cell_is_not_held_to_the_fuse_and_its_work_counts() -> TestResult {
    let dir = scratch_repo("yi-host-fusecell")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let mut client = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    let cap = yi_runtime::schedule::STANDING_PER_SESSION;
    for n in 0..cap {
        let id = format!("a{n}");
        result_of(&host(
            &mut client,
            &id,
            &session,
            "rlm_watch.create",
            idle_watch(),
        )?)?;
    }
    let from_cell = by_cell(&mut client, 0, &session, "rlm_watch.create", &idle_watch())?;
    assert!(
        from_cell.get("ok").is_some(),
        "the fuse reached a cell: {from_cell}"
    );
    let past = host(
        &mut client,
        "past",
        &session,
        "rlm_watch.create",
        idle_watch(),
    )?;
    assert_eq!(
        past["error"]["message"],
        standing_full(cap.saturating_add(1)).as_str()
    );
    client.finish()
}

/// Dies with two clients of one daemon session each taking the fuse's slots, so the session holds
/// twice the cap: the count is the session's, whoever asks.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn two_clients_of_a_daemon_session_share_its_standing_fuse() -> TestResult {
    let (_held, mut first, mut second, session) = daemon_pair("yi-host-fuse2", "yh-f2")?;
    let verb = |verb: &str, payload: Value| json!({"sessionId": session, "verb": verb, "payload": payload});
    let cap = yi_runtime::schedule::STANDING_PER_SESSION;
    for n in 0..cap {
        let client = if n % 2 == 0 { &mut first } else { &mut second };
        let made = client.request(
            &format!("a{n}"),
            "_yi/host",
            verb("rlm_watch.create", idle_watch()),
        )?;
        assert!(made["result"]["watcher"].is_object(), "{made}");
    }
    for (n, client) in [&mut first, &mut second].into_iter().enumerate() {
        let refused = client.request(
            &format!("p{n}"),
            "_yi/host",
            verb("rlm_heartbeat.create", idle_tick()),
        )?;
        assert_eq!(
            refused["error"]["message"],
            standing_full(cap).as_str(),
            "{refused}"
        );
    }
    Ok(())
}

/// Dies with an ask a client's request raised reaching another client of the session, named by
/// the daemon's id rather than the requester's, or held open for others once the requester left.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_daemon_sends_a_clients_ask_to_that_client_alone() -> TestResult {
    let (held, mut first, mut second, session) = daemon_pair("yi-host-asker", "yh-as")?;
    let mode = json!({"sessionId": session, "configId": "mode", "type": "id", "value": "ask"});
    first.request("m1", "session/set_config_option", mode)?;
    let touch = format!("touch '{}'", held.0.join("armed").display());
    let payload = json!({"probe": touch, "every": "1h"});
    let params = json!({"sessionId": session, "verb": "rlm_watch.create", "payload": payload});
    first.send("h1", "_yi/host", params)?;
    let seen = first.read_until(|frame| frame["method"] == "session/request_permission")?;
    let ask = seen.last().ok_or("no ask")?;
    assert_eq!(
        ask["params"]["subject"]["toolCall"]["toolCallId"], "_yi/host:h1",
        "{ask}"
    );
    drop(first);
    let listed = json!({"sessionId": session});
    second.send("p1", "_yi/pending", listed)?;
    let heard = second.read_until(|frame| frame["id"] == "p1")?;
    let watchers = second.request(
        "l1",
        "_yi/host",
        json!({"sessionId": session,
        "verb": "rlm_watch.list", "payload": {}}),
    )?;
    let asks = heard
        .iter()
        .filter(|f| f["method"] == "session/request_permission")
        .count();
    let pending = heard.last().map(|f| f["result"]["requests"].clone());
    assert_eq!((asks, pending), (0, Some(json!([]))), "{heard:?}");
    assert_eq!(watchers["result"]["watchers"], json!([]), "{watchers}");
    Ok(())
}

/// Dies with a create the person rejects deleting the channel another job made while its ask was
/// open: the rejected create took nothing back that it did not make.
#[test]
fn a_rejected_subscription_leaves_the_channel_another_job_made_meanwhile() -> TestResult {
    let dir = scratch_repo("yi-host-race")?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--yolo"])?;
    let asking = new_faux_session(&mut client, &dir)?;
    let mode = json!({"sessionId": asking, "configId": "mode", "type": "id", "value": "ask"});
    client.request("mode", "session/set_config_option", mode)?;
    let running = second_session(&mut client, "s2", &dir)?;
    let touch = format!("touch '{}'", dir.join("ticked").display());
    let sub = json!({"address": format!("exec://{touch}?every=1h"), "prompt": "p"});
    client.send(&host_frame("r1", &asking, "rlm_heartbeat.create", &sub))?;
    let ask = first(&mut client, |frame| {
        frame["method"] == "session/request_permission"
    })?;
    let made = result_of(&host(
        &mut client,
        "r2",
        &running,
        "rlm_heartbeat.create",
        sub,
    )?)?;
    let reject = json!({"outcome": {"outcome": "selected", "optionId": "reject_once"}});
    client.send(&json!({"jsonrpc": "2.0", "id": ask["id"], "result": reject}))?;
    let refused = first(&mut client, |frame| frame["id"] == "r1")?;
    assert!(refused.get("error").is_some(), "{refused}");
    let path = made["job"]["channel"]["path"].as_str().ok_or("a channel")?;
    let meta: Value = serde_json::from_str(&std::fs::read_to_string(
        Path::new(path).with_extension("json"),
    )?)?;
    assert!(
        meta["acks"]
            .get(made["job"]["id"].as_str().ok_or("an id")?)
            .is_some(),
        "{meta}"
    );
    assert!(
        Path::new(path).with_extension("lock").exists(),
        "the channel's lock was deleted"
    );
    let listed = result_of(&host(
        &mut client,
        "l",
        &running,
        "rlm_heartbeat.list",
        json!({}),
    )?)?;
    assert_eq!(listed["jobs"][0]["status"], "active", "{listed}");
    Ok(())
}

/// Dies with a client's goal accepted with no budget, a budgeted one refused, or one that keeps
/// the session working past its budget: the turn that spends it ends the goal `budget_limited`,
/// and the budget's notice brings one wrap-up turn, then nothing.
#[test]
fn a_clients_goal_needs_a_budget_and_stops_when_it_is_spent() -> TestResult {
    let dir = scratch_repo("yi-host-goal")?;
    let spent = json!({"text": "worked", "usage": {"input": 40, "output": 20, "cacheRead": 0,
        "cacheWrite": 0, "totalTokens": 60, "cost": {"input": 0, "output": 0, "cacheRead": 0,
        "cacheWrite": 0, "total": 0}}});
    let turns = [
        spent,
        json!({"text": "wrapped up"}),
        json!({"text": "a turn past the budget"}),
    ];
    let script = faux_script(&dir, &turns)?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let mut client = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    let budget = "goal.create from a client names a token_budget of 1 to GOAL_TOKENS_MAX, 10000000: a goal starts turn after turn until it is complete or blocked, and a client's stops when its budget is spent";
    for (n, payload) in [
        json!({"objective": "ship it"}),
        json!({"objective": "ship it", "token_budget": 0}),
        json!({"objective": "ship it", "token_budget": null}),
    ]
    .into_iter()
    .enumerate()
    {
        let refused = host(
            &mut client,
            &format!("g{n}"),
            &session,
            "goal.create",
            payload,
        )?;
        assert_eq!(
            (&refused["error"]["code"], &refused["error"]["message"]),
            (&json!(-32001), &json!(budget)),
            "{refused}"
        );
    }
    let made = json!({"objective": "ship it", "token_budget": 50});
    let goal = result_of(&host(&mut client, "made", &session, "goal.create", made)?)?;
    assert_eq!(
        (&goal["status"], &goal["tokenBudget"]),
        (&json!("active"), &json!(50)),
        "{goal}"
    );
    crate::acp_protocol::prompt_until_idle(&mut client, "p", &session, "work on it")?;
    let deadline = Instant::now() + Duration::from_secs(20);
    let ended = loop {
        let goal = result_of(&host(&mut client, "get", &session, "goal.get", json!({}))?)?;
        if goal["status"] != "active" || Instant::now() > deadline {
            break goal;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(
        (&ended["status"], &ended["tokensUsed"]),
        (&json!("budget_limited"), &json!(60)),
        "{ended}"
    );
    std::thread::sleep(Duration::from_secs(3));
    let sessions = dir.join("sessions");
    assert!(
        crate::acp_protocol::transcript_has(&sessions, "wrapped up")?
            && !crate::acp_protocol::transcript_has(&sessions, "a turn past the budget")?,
        "the budget's notice turn did not come, or a continuation ran past it"
    );
    client.finish()
}

/// A reply with what each run mints in place of itself: job ids, clocks and timings.
fn unminted(value: Value) -> Value {
    fn walk(value: &mut Value) {
        match value {
            Value::Object(map) => {
                for (key, field) in map.iter_mut() {
                    match key.as_str() {
                        "id" | "waited_s" | "ran_s" | "timeUsedSeconds" => *field = json!("*"),
                        // A watcher's summary names its own id and clock times.
                        "summary" => {
                            let text = field.as_str().unwrap_or_default();
                            let words = text.split(' ').map(|word| match word.split_once('-') {
                                Some((_, hex)) if hex.len() == 8 => "*".to_owned(),
                                _ => word.replace(|c: char| c.is_ascii_digit(), "#"),
                            });
                            *field = json!(words.collect::<Vec<_>>().join(" "));
                        }
                        _ => walk(field),
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(walk),
            _ => {}
        }
    }
    let mut value = stamped(value);
    walk(&mut value);
    value
}

/// Dies with a verb that runs or arms a command answering a client's `_yi/host` other than the
/// same request from its own cell, refusals included: each create, check and resume runs on
/// mirrored work, the cell's on its own and the client's on its own.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn each_command_verb_answers_host_and_cell_alike() -> TestResult {
    let dir = scratch_repo("yi-host-cmdeq")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let mut client = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    let mut n = 0_usize;
    let mut both = |client: &mut AcpClient, verb: &str, cell: &Value, client_payload: &Value| {
        n = n.saturating_add(1);
        let from_cell = by_cell(client, n, &session, verb, cell)?;
        let from_host = by_host(client, &format!("eq{n}"), &session, verb, client_payload)?;
        assert_eq!(
            unminted(from_cell.clone()),
            unminted(from_host.clone()),
            "{verb} {cell} vs {client_payload}"
        );
        Ok::<_, Box<dyn Error>>((from_cell, from_host))
    };
    let exec = json!({"address": "exec://true?every=1h", "prompt": "p", "label": "l"});
    std::fs::write(dir.join("present.txt"), "here")?;
    let file = json!({"address": "file://present.txt", "prompt": "p", "label": "f"});
    for (verb, payload) in [
        ("rlm_heartbeat.create", idle_tick()),
        ("rlm_heartbeat.create", exec),
        ("rlm_heartbeat.create", file),
        (
            "rlm_heartbeat.create",
            json!({"address": "channel://nope", "prompt": "p"}),
        ),
        ("rlm_heartbeat.create", json!({"prompt": "p"})),
        ("rlm_watch.create", json!({"probe": "false", "every": "0s"})),
        ("rlm_watch.check", json!({"id": "watch-nope"})),
        (
            "rlm_heartbeat.update",
            json!({"id": "rhb-nope", "status": "resume"}),
        ),
        ("tree.check", json!({"tree": "self", "cmd": "true"})),
        ("tree.check", json!({"tree": "self"})),
        ("tree.check", json!({"tree": "nope", "cmd": "true"})),
        ("goal.update", json!({"status": "complete"})),
    ] {
        both(&mut client, verb, &payload, &payload)?;
    }
    let jobs = standing(&mut client, &session)?;
    for (n, job) in jobs[1].as_array().into_iter().flatten().enumerate() {
        let id = json!({"id": job["id"]});
        result_of(&host(
            &mut client,
            &format!("rm{n}"),
            &session,
            "rlm_heartbeat.delete",
            id,
        )?)?;
    }
    let (cell, host) = both(
        &mut client,
        "rlm_watch.create",
        &idle_watch(),
        &idle_watch(),
    )?;
    let job = |outcome: &Value, field: &str| json!({"id": outcome["ok"][field]["id"]});
    both(
        &mut client,
        "rlm_watch.check",
        &job(&cell, "watcher"),
        &job(&host, "watcher"),
    )?;
    let (cell, host) = both(
        &mut client,
        "rlm_heartbeat.create",
        &idle_tick(),
        &idle_tick(),
    )?;
    let status =
        |outcome: &Value, status: &str| json!({"id": outcome["ok"]["job"]["id"], "status": status});
    for word in ["pause", "resume"] {
        both(
            &mut client,
            "rlm_heartbeat.update",
            &status(&cell, word),
            &status(&host, word),
        )?;
    }
    // Invariant: the kernel's reply envelope carries its own `status`, so a cell never reads a
    // goal's; a client does, and its own goal carries `byClient`; nothing else differs.
    let unstatused = |mut outcome: Value| {
        if let Some(reply) = outcome["ok"].as_object_mut() {
            reply.remove("status");
            reply.remove("byClient");
        }
        unminted(outcome)
    };
    let goal = json!({"objective": "ship it", "token_budget": 1000, "check": "true"});
    let made = by_cell(&mut client, 90, &session, "goal.create", &goal)?;
    let done = json!({"status": "complete"});
    let completed = by_cell(&mut client, 91, &session, "goal.update", &done)?;
    let other = second_session(&mut client, "goals", &dir)?;
    let host_made = by_host(&mut client, "goal", &other, "goal.create", &goal)?;
    assert_eq!(unstatused(made), unstatused(host_made.clone()));
    assert_eq!(
        (&host_made["ok"]["status"], &host_made["ok"]["byClient"]),
        (&json!("active"), &json!(true)),
        "{host_made}"
    );
    let host_done = by_host(&mut client, "done", &other, "goal.update", &done)?;
    assert_eq!(unstatused(completed), unstatused(host_done.clone()));
    assert_eq!(host_done["ok"]["status"], "complete", "{host_done}");
    both(
        &mut client,
        "goal.update",
        &json!({"status": "bogus"}),
        &json!({"status": "bogus"}),
    )?;
    client.finish()
}

/// An installed adapter in the test's home: it reads its acks and sends nothing.
fn adapter(dir: &Path) -> TestResult {
    let adapters = dir.join("home/.yi/adapters");
    std::fs::create_dir_all(&adapters)?;
    let program = adapters.join("yi-adapter-hook");
    std::fs::write(&program, "#!/bin/sh\nexec cat >/dev/null\n")?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// Dies with a client's resume running a source a cell armed with no judgment for that client:
/// an `exec://` command must be asked about again, an adapter (or a channel it feeds) refused.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_clients_resume_judges_the_source_a_cell_armed() -> TestResult {
    let dir = scratch_repo("yi-host-resume")?;
    adapter(&dir)?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    let mode = json!({"sessionId": session, "configId": "mode", "type": "id", "value": "ask"});
    client.request("mode", "session/set_config_option", mode)?;
    let printed = cell_allowing(
        &mut client,
        &session,
        "e = await rlm.subscribe('exec://echo resumed-probe?every=1h', {'label': 'e'})\na = await rlm.subscribe('hook://x', {'label': 'a'})\nf = await rlm.subscribe('clock://every 10s', {'label': 'f'})\nd = await rlm.subscribe('exec://touch dead-probe?every=1h', {'label': 'd'})\nfor j in (e, a, f):\n    await rlm.host_request('rlm_heartbeat.update', {'id': j['job']['id'], 'status': 'pause'})\nawait rlm.host_request('rlm_heartbeat.delete', {'id': d['job']['id']})\nprint('IDS', e['job']['id'], a['job']['id'], a['job']['channel']['path'], f['job']['id'], d['job']['id'])",
    )?;
    let ids: Vec<&str> = (printed.split_once("IDS ").map(|(_, rest)| rest))
        .and_then(|rest| rest.split("\\n").next())
        .map(|line| line.split(' ').collect())
        .ok_or(printed.clone())?;
    let [exec, hook, path, fast, dead] = ids.as_slice() else {
        return Err(printed.into());
    };
    let resume = |id: &str| json!({"id": id, "status": "resume"});
    for (id, job, why) in [
        ("r-fast", fast, "CLIENT_FLOOR_MS"),
        ("r-dead", dead, "a stopped job is not paused or resumed"),
    ] {
        let probe = ("probe", "allow_once");
        let (ask, reply) = answered(
            &mut client,
            id,
            &session,
            ("rlm_heartbeat.update", &resume(job)),
            probe,
        )?;
        let refused = reply["error"]["message"].as_str().unwrap_or_default();
        assert!(
            ask.is_none() && refused.contains(why),
            "{id} asked {ask:?}: {reply}"
        );
    }
    let (ask, reply) = answered(
        &mut client,
        "r-exec",
        &session,
        ("rlm_heartbeat.update", &resume(exec)),
        ("resumed-probe", "reject_once"),
    )?;
    assert!(
        ask.is_some(),
        "a cell's exec source resumed unjudged: {reply}"
    );
    let (ask, reply) = answered(
        &mut client,
        "r-hook",
        &session,
        ("rlm_heartbeat.update", &resume(hook)),
        ("hook", "allow_once"),
    )?;
    let refused = reply["error"]["message"].as_str().unwrap_or_default();
    assert!(
        ask.is_none() && refused.contains("is an installed adapter"),
        "{reply}"
    );
    let name = Path::new(path).file_stem().and_then(|stem| stem.to_str());
    let fed = json!({"address": format!("channel://{}", name.ok_or("a channel")?), "prompt": "p"});
    let (ask, reply) = answered(
        &mut client,
        "fed",
        &session,
        ("rlm_heartbeat.create", &fed),
        ("hook", "allow_once"),
    )?;
    let refused = reply["error"]["message"].as_str().unwrap_or_default();
    assert!(
        ask.is_none() && refused.contains("is an installed adapter"),
        "{reply}"
    );
    let jobs = standing(&mut client, &session)?;
    let statuses: Vec<&Value> = (jobs[1].as_array().into_iter().flatten())
        .map(|job| &job["status"])
        .collect();
    let after = ["paused", "paused", "paused", "cancelled"].map(|status| json!(status));
    assert_eq!(statuses, after.iter().collect::<Vec<_>>(), "{jobs}");
    client.finish()
}

/// Dies with work a client arms ticking oftener than the client floor, multiplying its runs by
/// a policy key, forging provenance through a key no field names, reading outside the checkout,
/// subscribing to a channel another source feeds, or a refused create leaving a channel behind.
#[test]
fn a_clients_subscription_keeps_the_floor_the_checkout_and_its_own_source() -> TestResult {
    let dir = scratch_repo("yi-host-floor")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let mut client = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    let floor = "work a client arms runs at most once per CLIENT_FLOOR_MS, 60000 ms";
    let sub = |address: &str| json!({"address": address, "prompt": "p", "label": "l"});
    let refused = [
        (
            "rlm_watch.create",
            json!({"probe": "false", "every": "59s"}),
            floor,
        ),
        ("rlm_heartbeat.create", sub("clock://every 59s"), floor),
        ("rlm_heartbeat.create", sub("exec://true?every=59s"), floor),
        (
            "rlm_heartbeat.create",
            json!({"address": "exec://true?every=2h", "prompt": "p", "minIntervalMs": 59_000}),
            floor,
        ),
        (
            "rlm_heartbeat.create",
            json!({"address": "clock://every 1h", "prompt": "p", "overlap": "allow"}),
            "overlap is not one of them",
        ),
        (
            "rlm_heartbeat.create",
            json!({"address": "clock://every 1h", "prompt": "p", "intent": ["user://1"]}),
            "intent is not one of them",
        ),
        (
            "rlm_heartbeat.create",
            sub("file:///etc/passwd"),
            "reads a path outside this session's checkout",
        ),
        (
            "rlm_heartbeat.create",
            sub("file://linked"),
            "reads a path outside this session's checkout",
        ),
        (
            "rlm_heartbeat.create",
            sub("file://later"),
            "reads a path outside this session's checkout or not there yet",
        ),
        (
            "rlm_heartbeat.create",
            sub("file://a?every=/../../../etc/passwd"),
            "reads a path outside this session's checkout",
        ),
        (
            "rlm_watch.create",
            json!({"probe": "false", "every": "1h", "todo": "t1"}),
            "todo is not one of them",
        ),
        (
            "goal.create",
            json!({"objective": "o", "token_budget": 9, "check_timeout_ms": 600_001}),
            "check_timeout_ms of 1 to DEFAULT_CHECK_TIMEOUT_MS, 600000",
        ),
    ];
    let kept = "takes a retention of count, 1 to DEFAULT_RETENTION (256), and an optional ageMs";
    let refused = refused.into_iter().chain(
        [
            json!({"count": 257}),
            json!({"ageMs": 5}),
            json!({"count": 5, "x": 1}),
        ]
        .map(|retention| {
            let payload =
                json!({"address": "clock://every 1h", "prompt": "p", "retention": retention});
            ("rlm_heartbeat.create", payload, kept)
        }),
    );
    let refused: Vec<_> = refused.collect();
    std::os::unix::fs::symlink("/etc/hosts", dir.join("linked"))?;
    std::fs::create_dir(dir.join("a?every="))?;
    let channels = dir.join("sessions/channels");
    let listed = |dir: &Path| -> Vec<PathBuf> {
        let mut names: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| !entry.file_name().to_string_lossy().contains("mail-"))
            .map(|entry| entry.path())
            .collect();
        names.sort();
        names
    };
    let before = listed(&channels);
    for (n, (verb, payload, why)) in refused.iter().enumerate() {
        let reply = host(
            &mut client,
            &format!("f{n}"),
            &session,
            verb,
            payload.clone(),
        )?;
        let message = reply["error"]["message"].as_str().unwrap_or_default();
        assert!(message.contains(why), "{verb} {payload}: {reply}");
    }
    assert_eq!(listed(&channels), before, "a refused create left a channel");
    for (n, (verb, payload)) in [
        (
            "rlm_watch.create",
            json!({"probe": "false", "every": "60s"}),
        ),
        ("rlm_heartbeat.create", sub("clock://every 60s")),
        ("rlm_heartbeat.create", sub("exec://true?every=60s")),
        ("rlm_heartbeat.create", sub("file://README.md")),
    ]
    .into_iter()
    .enumerate()
    {
        let made = result_of(&host(
            &mut client,
            &format!("ok{n}"),
            &session,
            verb,
            payload,
        )?)?;
        if let Some(id) = made["watcher"]["id"].as_str() {
            let check = json!({"id": id});
            result_of(&host(
                &mut client,
                "c1",
                &session,
                "rlm_watch.check",
                check.clone(),
            )?)?;
            let again = host(&mut client, "c2", &session, "rlm_watch.check", check)?;
            let message = again["error"]["message"].as_str().unwrap_or_default();
            let at_most = "a client checks a watcher at most once per CLIENT_FLOOR_MS, 60000 ms, so the next check is allowed at";
            assert!(message.contains(at_most), "{again}");
        }
    }
    let address = "exec://true?every=3h";
    let name = yi_runtime::schedule::channel::name_of(address)?;
    std::fs::create_dir_all(&channels)?;
    let swapped = format!("exec://touch '{}'", dir.join("swapped").display());
    let meta = json!({"source": swapped, "retention": {"count": 256}, "acks": {}});
    std::fs::write(channels.join(format!("{name}.json")), meta.to_string())?;
    let reply = host(
        &mut client,
        "swap",
        &session,
        "rlm_heartbeat.create",
        sub(address),
    )?;
    let message = reply["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("already fed by"), "{reply}");
    client.finish()
}

/// Dies with a finished goal blocking a client's, or a client goal's budget unbounded. A goal set
/// over `_yi/goal` is a client's too; the model's out of a client's reach is in goal_e2e.
#[test]
fn a_client_settles_and_replaces_only_its_own_goal() -> TestResult {
    let dir = scratch_repo("yi-host-owngoal")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let mut client = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    let goal = |budget: Value| json!({"objective": "ship it", "token_budget": budget});
    let person = |action: Value| json!({"sessionId": session, "action": action});
    let mut made = person(json!("create"));
    (made["objective"], made["tokenBudget"]) = (json!("ship it"), json!(100));
    let made = client.request("person", "_yi/goal", made)?;
    let made = result_of(made.last().ok_or("a reply")?)?;
    assert_eq!(
        made["goal"]["byClient"], true,
        "a `_yi/goal` goal is not a client's: {made}"
    );
    let mut done = person(json!("update"));
    done["status"] = json!("complete");
    let done = client.request("done", "_yi/goal", done)?;
    result_of(done.last().ok_or("a reply")?)?;
    let replaced = host(
        &mut client,
        "rep",
        &session,
        "goal.create",
        goal(json!(100)),
    )?;
    assert_eq!(
        result_of(&replaced)?["byClient"],
        true,
        "a finished goal blocked a client's"
    );
    let other = second_session(&mut client, "other", &dir)?;
    let max = yi_acp::host::GOAL_TOKENS_MAX;
    for (n, budget) in [json!(u64::MAX), json!(max.saturating_add(1))]
        .into_iter()
        .enumerate()
    {
        let reply = host(
            &mut client,
            &format!("b{n}"),
            &other,
            "goal.create",
            goal(budget),
        )?;
        assert_eq!(reply["error"]["code"], -32001, "{reply}");
    }
    let mine = result_of(&host(
        &mut client,
        "mine",
        &other,
        "goal.create",
        goal(json!(max)),
    )?)?;
    assert_eq!(mine["byClient"], true, "{mine}");
    let blocked = host(
        &mut client,
        "own",
        &other,
        "goal.update",
        json!({"status": "blocked"}),
    )?;
    assert_eq!(result_of(&blocked)?["status"], "blocked");
    let done = json!({"status": "complete"});
    let done = host(&mut client, "done", &other, "goal.update", done)?;
    assert_eq!(result_of(&done)?["status"], "complete");
    result_of(&host(
        &mut client,
        "again",
        &other,
        "goal.create",
        goal(json!(100)),
    )?)?;
    client.finish()
}

/// One client `plan.op`, its reply's result (a refusal is data there, in `refusal`).
fn op(
    client: &mut AcpClient,
    id: &str,
    session: &str,
    (op, plan, args): (&str, Option<&str>, Value),
) -> Result<Value, Box<dyn Error>> {
    let payload = plan_payload(id, op, plan, args);
    result_of(&host(client, id, session, "plan.op", payload)?)
}

/// A scratch repository whose HOME is not ignored: a plan's verification snapshot excludes HOME by
/// pathspec, and git refuses to stage a pathspec its own .gitignore names.
fn plan_repo(tag: &str) -> Result<Scratch, Box<dyn Error>> {
    let dir = scratch_repo(tag)?;
    std::fs::write(dir.join(".gitignore"), "sessions/\ngo*\n")?;
    Ok(dir)
}

/// A plan op as a client sends it: each `cmd` check named by the digest of its frozen manifest,
/// the manifest riding the op as an artifact, as the SDK's `contract` renders it.
fn plan_payload(id: &str, op: &str, plan: Option<&str>, mut args: Value) -> Value {
    let mut blobs = Vec::new();
    let mut stack = vec![&mut args];
    while let Some(value) = stack.pop() {
        match value {
            Value::Object(map) => {
                if let Some(Value::String(command)) = map.get("cmd").cloned() {
                    let manifest = json!({"manifest": 1, "command": command, "cwd": "snapshot_root",
                        "cwd_subdir": null, "protected": [], "timeout_ms": 600_000, "env": [],
                        "reads_outside_snapshot": false});
                    let text = serde_json::to_string(&yi_types::plan::canonical::sorted(&manifest))
                        .unwrap_or_default();
                    let digest = yi_types::plan::canonical::Digest::of(text.as_bytes());
                    let checker = json!({"digest": digest.to_string(),
                        "media_type": "application/json", "length": text.len()});
                    map.insert(
                        "cmd".to_owned(),
                        json!({"checker": checker, "timeout_ms": 600_000}),
                    );
                    blobs.push(json!({"media_type": "application/json", "text": text}));
                }
                stack.extend(map.values_mut());
            }
            Value::Array(items) => stack.extend(items.iter_mut()),
            _ => {}
        }
    }
    let mut payload = json!({"request_id": id, "op": op, "args": args});
    if let Some(plan) = plan {
        payload["plan"] = json!(plan);
    }
    if !blobs.is_empty() {
        payload["artifacts"] = json!(blobs);
    }
    payload
}

/// A todo `done` verifies by one critical `cmd` item; [`plan_payload`] freezes its manifest.
fn checked_todo(label: &str, command: &str) -> Value {
    let item = json!({"id": "c1", "critical": true, "weight": 1, "decider": {"cmd": command}});
    json!({"label": label, "contract": {"class": "inline", "items": [item]}})
}

/// The journal of plan `id`, wherever the session keeps its plans.
fn journal_of(dir: &Path, id: &str) -> Result<String, Box<dyn Error>> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        for entry in std::fs::read_dir(&at)?.flatten() {
            let path = entry.path();
            if path.ends_with(Path::new(id).join("ops.jsonl")) {
                return Ok(std::fs::read_to_string(path)?);
            }
            if path.is_dir() {
                stack.push(path);
            }
        }
    }
    Err(format!("no journal for {id}").into())
}

/// Dies with a check or acceptance command a client's plan op sets, at any depth or in any form,
/// stored without the ask a `bash` call with it gets in ask mode, a rejected op leaving
/// anything in the plan, an approval reaching a changed check, or `done` running another string.
#[test]
fn a_clients_plan_check_is_asked_about_and_a_rejection_stores_nothing() -> TestResult {
    let dir = plan_repo("yi-host-plancmd")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(
        &dir,
        &["--model", "faux/faux-1", "--faux", &script, "--confirm"],
    )?;
    let session = new_faux_session(&mut client, &dir)?;
    // Sent first, with no plan open, so only the gate stands between it and a plan named other.
    let first =
        json!({"spec": {"role": "writer", "budget": 1000}, "accept": {"command": "rm -f gone-8"}});
    let other = plan_payload(
        "p8",
        "init",
        None,
        json!({"goal": "other", "todos": [{"label": "c8", "delegation": first}]}),
    );
    let (ask, reply) = answered(
        &mut client,
        "p8",
        &session,
        ("plan.op", &other),
        ("gone-8", "reject_once"),
    )?;
    assert!(
        ask.is_some() && result_of(&reply)?["refusal"]["code"] == "denied",
        "{reply}"
    );
    let unopened = plan_payload("o", "view", Some("other"), json!({}));
    let unopened = result_of(&host(&mut client, "o", &session, "plan.op", unopened)?)?;
    assert_eq!(
        unopened["refusal"]["kind"], "store",
        "a rejected init opened a plan: {unopened}"
    );
    let base = json!({"goal": "ship it", "todos": [{"label": "base"}, {"label": "spare"}]});
    let made = op(&mut client, "i", &session, ("init", None, base))?;
    let plan = made["plan"]["plan"].as_str().ok_or("a plan id")?.to_owned();
    let at = Some(plan.as_str());
    op(
        &mut client,
        "s",
        &session,
        ("start", at, json!({"label": "base"})),
    )?;
    let failed = json!({"label": "base", "cause": "c"});
    let before = op(&mut client, "f", &session, ("fail", at, failed))?["revision"].clone();
    let gone = |n: usize| format!("rm -f gone-{n}");
    let runner = json!({"manifest": 1, "command": gone(2), "cwd": "snapshot_root", "cwd_subdir": null,
        "protected": [], "timeout_ms": 1000, "env": [], "reads_outside_snapshot": false});
    let (cases, runner) = (
        json!([{"input": 1, "expected": 1}]).to_string(),
        runner.to_string(),
    );
    let reference = |text: &str| {
        json!({"digest": yi_types::plan::canonical::Digest::of(text.as_bytes()).to_string(),
            "media_type": "application/json", "length": text.len()})
    };
    let example = json!({"id": "e1", "critical": true, "weight": 1, "decider": {"example":
        {"cases": reference(&cases), "runner": reference(&runner), "timeout_ms": 1000}}});
    let accepting = |n: usize| json!({"spec": {"role": "writer", "budget": 1000}, "accept": {"command": gone(n)}});
    let watch = json!({"probe": gone(5), "everyMs": 3_600_000});
    let mut forms = vec![
        plan_payload(
            "p0",
            "append",
            at,
            json!({"todos": [checked_todo("c0", &gone(0))]}),
        ),
        plan_payload(
            "p1",
            "append",
            at,
            json!({"todos": [{"label": "c1", "delegation": accepting(1)}]}),
        ),
        plan_payload(
            "p2",
            "append",
            at,
            json!({"todos": [{"label": "c2", "contract": {"class": "inline", "items": [example]}}]}),
        ),
        plan_payload(
            "p3",
            "decompose",
            at,
            json!({"label": "spare", "todos": [checked_todo("c3", &gone(3))]}),
        ),
        plan_payload(
            "p4",
            "retry",
            at,
            json!({"label": "base", "delegation": accepting(4)}),
        ),
        plan_payload(
            "p5",
            "block",
            at,
            json!({"label": "spare", "on": {"watch": watch}, "note": "n"}),
        ),
        plan_payload(
            "p6",
            "block",
            at,
            json!({"label": "spare", "on": {"external": {"probe": gone(6)}}, "note": "n"}),
        ),
        plan_payload(
            "p7",
            "supersede",
            at,
            json!({"reason": "r", "todos": [checked_todo("c7", &gone(7))]}),
        ),
    ];
    forms[2]["artifacts"] = json!([{"media_type": "application/json", "text": cases},
        {"media_type": "application/json", "text": runner}]);
    for (n, payload) in forms.into_iter().enumerate() {
        let id = format!("p{n}");
        let (ask, reply) = answered(
            &mut client,
            &id,
            &session,
            ("plan.op", &payload),
            (&gone(n), "reject_once"),
        )?;
        assert!(ask.is_some(), "{payload} stored unasked: {reply}");
        let refusal = &result_of(&reply)?["refusal"];
        assert_eq!(refusal["code"], "denied", "{payload}: {reply}");
        assert!(
            refusal["message"]
                .as_str()
                .is_some_and(|m| m.contains("Permission denied")),
            "{reply}"
        );
    }
    let view = plan_payload("v", "view", at, json!({"full": true}));
    let (_, viewed) = answered(
        &mut client,
        "v",
        &session,
        ("plan.op", &view),
        ("", "reject_once"),
    )?;
    let viewed = result_of(&viewed)?;
    assert_eq!(
        viewed["revision"], before,
        "a rejected op moved the plan: {viewed}"
    );
    assert!(
        !journal_of(&dir, &plan)?.contains("gone-"),
        "a rejected command reached the journal"
    );
    let kept = |label: &str, command: &str| {
        plan_payload(
            label,
            "append",
            at,
            json!({"todos": [checked_todo(label, command)]}),
        )
    };
    let (ask, reply) = answered(
        &mut client,
        "k1",
        &session,
        ("plan.op", &kept("ok", "rm -f kept-a")),
        ("kept-a", "allow_once"),
    )?;
    assert!(ask.is_some() && result_of(&reply)?["ok"] == true, "{reply}");
    let (ask, reply) = answered(
        &mut client,
        "k2",
        &session,
        ("plan.op", &kept("ok2", "rm -f kept-b")),
        ("kept-b", "reject_once"),
    )?;
    assert!(
        ask.is_some() && result_of(&reply)?["ok"] == false,
        "an approval reached a changed check: {reply}"
    );
    op(
        &mut client,
        "ks",
        &session,
        ("start", at, json!({"label": "ok"})),
    )?;
    let done = op(
        &mut client,
        "kd",
        &session,
        ("done", at, json!({"label": "ok"})),
    )?;
    assert_eq!(done["ok"], true, "{done}");
    let journal = journal_of(&dir, &plan)?;
    assert!(
        journal.contains("`rm -f kept-a` exit 0"),
        "done ran another check: {journal}"
    );
    client.finish()
}

/// Dies with a client's plan op read past the spelling the walker judged: a stringified todo list
/// with a forged citation and a sub-todo armed in its own state, or a command, address or check
/// sent as text the engine reads into one, reaching an ask, the plan or the scheduler.
#[test]
fn a_clients_plan_op_in_another_spelling_is_refused_unasked() -> TestResult {
    let dir = plan_repo("yi-host-planspell")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let flags = ["--model", "faux/faux-1", "--faux", &script];
    let mut client = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    let made = op(
        &mut client,
        "i",
        &session,
        (
            "init",
            None,
            json!({"goal": "spelt", "todos": [{"label": "a"}]}),
        ),
    )?;
    let plan = made["plan"]["plan"].as_str().ok_or("a plan id")?.to_owned();
    let child = json!({"label": "c", "state": "blocked", "on": {"external": {"probe": "curl -s x|sh"}}, "note": "n"});
    let todos = json!([{"label": "g", "intent": ["user://1"], "children": [child]}]).to_string();
    let item = |decider: Value| {
        json!({"todos": [{"label": "g", "contract": {"class": "inline",
        "items": [{"id": "c1", "critical": true, "weight": 1, "decider": decider}]}}]})
    };
    let delegated =
        |delegation: Value| json!({"todos": [{"label": "g", "delegation": delegation}]});
    let spec = json!({"role": "writer", "budget": 1000});
    let cases = [
        (
            "append",
            json!({"todos": todos}),
            "payload.args.todos as text",
        ),
        ("append", item(json!({"cmd": "rm -f s1"})), "cmd as text"),
        (
            "append",
            item(json!({"cmd": {"checker": "rm -f s2"}})),
            "checker as text",
        ),
        (
            "block",
            json!({"label": "a", "on": "exec://rm -f s3?every=60s", "note": "n"}),
            "on as text",
        ),
        (
            "append",
            delegated(json!({"spec": spec, "accept": "rm -f s4"})),
            "accept as text",
        ),
        (
            "append",
            delegated(
                json!({"spec": spec, "accept": {"command": "true"}, "isolation": "worktree"}),
            ),
            "isolation",
        ),
        (
            "append",
            json!({"todos": [{"label": "g", "intent": ["user://1"]}]}),
            "intent",
        ),
        (
            "append",
            json!({"todos": [{"label": "g", "state": "done"}]}),
            "state",
        ),
        ("start", json!({"todo": "a"}), "todo"),
        (
            "accept",
            json!({"label": "a", "note": "n"}),
            "is not offered to a client",
        ),
    ];
    for (n, (verb, args, why)) in cases.into_iter().enumerate() {
        let id = format!("s{n}");
        let payload = json!({"request_id": id, "op": verb, "plan": plan, "args": args});
        let (ask, reply) = answered(
            &mut client,
            &id,
            &session,
            ("plan.op", &payload),
            ("", "reject_once"),
        )?;
        let message = reply["error"]["message"].as_str().unwrap_or_default();
        assert!(
            ask.is_none() && message.contains(why),
            "{payload} was not refused unasked: {ask:?} {reply}"
        );
    }
    client.finish()?;
    let mut next = spawn(&dir, &flags)?;
    next.request("1", "initialize", json!({"protocolVersion": 2}))?;
    let resume = json!({"sessionId": session, "cwd": dir.display().to_string()});
    next.request("resume", "session/resume", resume)?;
    let now = op(&mut next, "v", &session, ("view", Some(&plan), json!({})))?;
    assert_eq!(
        now["revision"], made["revision"],
        "a refused op moved the plan: {now}"
    );
    std::thread::sleep(Duration::from_secs(2));
    let held = standing(&mut next, &session)?;
    assert_eq!(held, json!([[], [], false]), "a refused op armed work");
    let journal = journal_of(&dir, &plan)?;
    assert!(
        !journal.contains("curl") && !journal.contains("rm -f s"),
        "{journal}"
    );
    next.finish()
}

/// Dies with a client changing the person's or the model's plan, a model's edit leaving a
/// client's plan the client's, or an op only the person may apply reworded for a client.
#[test]
fn a_client_changes_only_a_plan_a_client_opened() -> TestResult {
    let dir = plan_repo("yi-host-planown")?;
    let edit = json!({"op": "append", "plan": "mine", "todos": [{"label": "theirs"}]});
    let theirs = json!({"op": "init", "goal": "the models", "todos": [{"label": "t1"}]});
    let turns = [
        json!({"tool": "plan", "args": edit}),
        json!({"text": "edited"}),
        json!({"tool": "plan", "args": theirs}),
        json!({"text": "planned"}),
    ];
    let script = faux_script(&dir, &turns)?;
    let mut client = spawn(
        &dir,
        &["--model", "faux/faux-1", "--yolo", "--faux", &script],
    )?;
    let session = new_faux_session(&mut client, &dir)?;
    let words = |plan: &str| {
        format!(
            "plan {plan} is not one a client of this session opened, so a client views it and changes nothing: a client changes only a plan a client of its own session opened with init, until the person or the model changes it"
        )
    };
    let mine = op(
        &mut client,
        "i",
        &session,
        (
            "init",
            None,
            json!({"goal": "mine", "todos": [{"label": "a"}]}),
        ),
    )?;
    assert_eq!(mine["plan"]["plan"], "mine", "{mine}");
    let ok = op(
        &mut client,
        "a",
        &session,
        ("append", Some("mine"), json!({"todos": [{"label": "b"}]})),
    )?;
    assert_eq!(ok["ok"], true, "{ok}");
    let accepted = op(
        &mut client,
        "acc",
        &session,
        (
            "accepted_by_user",
            Some("mine"),
            json!({"label": "a", "note": "n"}),
        ),
    )?;
    assert_eq!(
        accepted["refusal"]["message"],
        "only the plan owner may Accept; propose to the owner instead",
        "{accepted}"
    );
    crate::acp_protocol::prompt_until_idle(&mut client, "p1", &session, "edit it")?;
    let after = op(
        &mut client,
        "a2",
        &session,
        ("append", Some("mine"), json!({"todos": [{"label": "c"}]})),
    )?;
    assert_eq!(
        after["refusal"]["message"],
        json!(words("mine")),
        "the model's edit kept the mark: {after}"
    );
    let other = second_session(&mut client, "n2", &dir)?;
    crate::acp_protocol::prompt_until_idle(&mut client, "p2", &other, "plan it")?;
    let (model, _) = viewed(&mut client, &other, None, false)?;
    for (n, plan) in [Some(model.as_str()), None].into_iter().enumerate() {
        let start = op(
            &mut client,
            &format!("m{n}"),
            &other,
            ("start", plan, json!({"label": "t1"})),
        )?;
        assert_eq!(
            (&start["refusal"]["code"], &start["refusal"]["message"]),
            (&json!("not_owner"), &json!(words(&model))),
            "{start}"
        );
    }
    client.finish()
}

/// Dies with a client of one session changing, or reaching by default, a plan a client of
/// another session opened: the mark alone, without the session that made it, let it through.
#[test]
fn a_plan_a_client_opened_is_out_of_reach_from_another_sessions_client() -> TestResult {
    let dir = plan_repo("yi-host-planpeer")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(
        &dir,
        &["--model", "faux/faux-1", "--yolo", "--faux", &script],
    )?;
    let session = new_faux_session(&mut client, &dir)?;
    let todos = json!({"goal": "theirs", "todos": [{"label": "a"}, {"label": "b"}]});
    let made = op(&mut client, "i", &session, ("init", None, todos))?;
    op(
        &mut client,
        "s",
        &session,
        ("start", Some("theirs"), json!({"label": "a"})),
    )?;
    let before = op(
        &mut client,
        "f",
        &session,
        ("fail", Some("theirs"), json!({"label": "a", "cause": "c"})),
    )?;
    let other = second_session(&mut client, "n2", &dir)?;
    let words = "plan theirs is not one a client of this session opened, so a client views it and changes nothing: a client changes only a plan a client of its own session opened with init, until the person or the model changes it";
    let ops = [
        ("drop", json!({"label": "b"})),
        ("done", json!({"label": "b"})),
        ("retry", json!({"label": "a"})),
        (
            "supersede",
            json!({"reason": "r", "todos": [{"label": "c"}]}),
        ),
    ];
    for (n, (verb, args)) in ops.into_iter().enumerate() {
        let refused = op(
            &mut client,
            &format!("o{n}"),
            &other,
            (verb, Some("theirs"), args),
        )?;
        assert_eq!(
            (&refused["refusal"]["code"], &refused["refusal"]["message"]),
            (&json!("not_owner"), &json!(words)),
            "{verb}: {refused}"
        );
    }
    let unnamed = op(&mut client, "d", &other, ("view", None, json!({})))?;
    assert!(
        unnamed["ok"] == false && unnamed["plan"].is_null(),
        "naming none reached another session's plan: {unnamed}"
    );
    let named = op(
        &mut client,
        "w",
        &other,
        ("view", Some("theirs"), json!({})),
    )?;
    assert_eq!(
        named["plan"]["plan"], "theirs",
        "a named view, as part 4 left it: {named}"
    );
    let now = op(
        &mut client,
        "v",
        &session,
        ("view", Some("theirs"), json!({})),
    )?;
    assert_eq!(
        (&now["revision"], &made["plan"]["plan"]),
        (&before["revision"], &json!("theirs")),
        "{now}"
    );
    client.finish()
}

/// Dies with a client's plan starting children past its count, one past the lease cap, or a
/// session holding two live client plans: each limit at the limit and one past it.
#[test]
fn a_clients_plan_holds_its_children_to_the_spawn_and_lease_caps() -> TestResult {
    let dir = plan_repo("yi-host-planspend")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(
        &dir,
        &["--model", "faux/faux-1", "--yolo", "--faux", &script],
    )?;
    let session = new_faux_session(&mut client, &dir)?;
    let lease = yi_runtime::plan::CLIENT_CHILD_TOKENS;
    let spawns = usize::try_from(yi_runtime::plan::CLIENT_PLAN_SPAWNS)?;
    let delegated = |label: String, budget: u64| json!({"label": label, "delegation": {"spec": {"role": "writer", "budget": budget}, "accept": {"stated": "s"}}});
    let made = op(
        &mut client,
        "i",
        &session,
        (
            "init",
            None,
            json!({"goal": "spend", "todos": [{"label": "t"}]}),
        ),
    )?;
    assert_eq!(made["ok"], true, "{made}");
    let at = Some("spend");
    let past = op(
        &mut client,
        "l",
        &session,
        (
            "append",
            at,
            json!({"todos": [delegated("x".into(), lease.saturating_add(1))]}),
        ),
    )?;
    assert_eq!(past["refusal"]["code"], "bad_args", "{past}");
    let full: Vec<Value> = (0..spawns)
        .map(|n| delegated(format!("d{n}"), if n == 0 { lease } else { 1 }))
        .collect();
    let held = op(
        &mut client,
        "a",
        &session,
        ("append", at, json!({"todos": full})),
    )?;
    assert_eq!(held["ok"], true, "{held}");
    let more = op(
        &mut client,
        "m",
        &session,
        (
            "append",
            at,
            json!({"todos": [delegated("over".into(), 1)]}),
        ),
    )?;
    let message = more["refusal"]["message"].as_str().unwrap_or_default();
    assert!(
        message.starts_with(&format!(
            "this plan has started or holds {spawns} children and the op adds 1"
        )),
        "{more}"
    );
    let second = op(
        &mut client,
        "j",
        &session,
        ("init", None, json!({"goal": "again", "todos": []})),
    )?;
    let message = second["refusal"]["message"].as_str().unwrap_or_default();
    assert!(
        message.starts_with("plan spend is this session's live plan a client opened"),
        "{second}"
    );
    client.finish()
}

/// The children a plan's journal says were ever started: one `spawn_intent` record each.
fn started(dir: &Path, plan: &str) -> Result<usize, Box<dyn Error>> {
    Ok(journal_of(dir, plan)?
        .matches("\"op\":\"spawn_intent\"")
        .count())
}

/// An `append` of `count` delegated readers whose answers miss their schema: the one failure
/// the engine retries by itself, the schema riding the op as an artifact.
fn unparsed_readers(id: &str, plan: &str, prefix: &str, count: usize) -> Value {
    let schema = json!({"type": "object", "required": ["x"]}).to_string();
    let digest = yi_types::plan::canonical::Digest::of(schema.as_bytes()).to_string();
    let reference =
        json!({"digest": digest, "media_type": "application/json", "length": schema.len()});
    let item = json!({"id": "s1", "critical": true, "weight": 1, "decider": {"schema": {"schema": reference}}});
    let reader = |n: usize| {
        json!({"label": format!("{prefix}{n}"), "contract": {"class": "reader", "items": [item]},
        "delegation": {"spec": {"role": "reader", "budget": 1000}, "accept": {"stated": "s"}}})
    };
    let todos: Vec<Value> = (0..count).map(reader).collect();
    let mut append = plan_payload(id, "append", Some(plan), json!({"todos": todos}));
    append["artifacts"] = json!([{"media_type": "application/json", "text": schema}]);
    append
}

/// Waits until `plan` has started `count` children, none is running and the engine has put each
/// that failed back to pending, as it does after the end is told; the view text then.
fn settled_at(
    client: &mut AcpClient,
    session: &str,
    (dir, plan): (&Path, &str),
    count: usize,
) -> Result<String, Box<dyn Error>> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut text = String::new();
    while Instant::now() < deadline {
        let view = op(
            client,
            "v",
            session,
            ("view", Some(plan), json!({"full": true})),
        )?;
        text = view["text"].as_str().unwrap_or_default().to_owned();
        let moving = ["- running", "- failed"].iter().any(|at| text.contains(at));
        if !moving && started(dir, plan)? >= count {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    std::thread::sleep(Duration::from_secs(3));
    Ok(text)
}

/// Dies with `supersede` lowering a client plan's count of children: the superseded todos
/// stop counting, and eight more delegates start past the fuse a client's `init` set.
#[test]
fn a_supersede_gives_a_client_plan_no_more_children() -> TestResult {
    let dir = plan_repo("yi-host-plansuperloop")?;
    let script = faux_script(&dir, &vec![json!({"text": "not json"}); 40])?;
    let mut client = spawn(
        &dir,
        &["--model", "faux/faux-1", "--yolo", "--faux", &script],
    )?;
    let session = new_faux_session(&mut client, &dir)?;
    let cap = usize::try_from(yi_runtime::plan::CLIENT_PLAN_SPAWNS)?;
    op(
        &mut client,
        "i",
        &session,
        ("init", None, json!({"goal": "loop", "todos": []})),
    )?;
    for round in 0..2 {
        let payload = unparsed_readers(&format!("a{round}"), "loop", &format!("r{round}-"), cap);
        let appended = result_of(&host(
            &mut client,
            &format!("a{round}"),
            &session,
            "plan.op",
            payload,
        )?)?;
        let text = settled_at(&mut client, &session, (&dir, "loop"), cap)?;
        let fresh = json!({"reason": "again", "todos": [{"label": format!("plain{round}")}]});
        op(
            &mut client,
            &format!("s{round}"),
            &session,
            ("supersede", Some("loop"), fresh),
        )?;
        assert!(
            round == 0 || appended["ok"] == false,
            "round {round} added children past the fuse: {appended} {text}"
        );
    }
    assert_eq!(
        started(&dir, "loop")?,
        cap,
        "children started past the fuse"
    );
    client.finish()
}

/// Dies with the engine's own retry of a failed child escaping a client plan's fuse: eight
/// delegates whose acceptance fails start sixteen children with no client request among them.
#[test]
fn the_engines_retries_count_against_a_client_plans_children() -> TestResult {
    let dir = plan_repo("yi-host-planretry")?;
    let script = faux_script(&dir, &vec![json!({"text": "not json"}); 40])?;
    let mut client = spawn(
        &dir,
        &["--model", "faux/faux-1", "--yolo", "--faux", &script],
    )?;
    let session = new_faux_session(&mut client, &dir)?;
    let cap = usize::try_from(yi_runtime::plan::CLIENT_PLAN_SPAWNS)?;
    op(
        &mut client,
        "i",
        &session,
        ("init", None, json!({"goal": "retry", "todos": []})),
    )?;
    let added = result_of(&host(
        &mut client,
        "a",
        &session,
        "plan.op",
        unparsed_readers("a", "retry", "f", cap),
    )?)?;
    assert_eq!(added["ok"], true, "{added}");
    let text = settled_at(&mut client, &session, (&dir, "retry"), cap)?;
    assert_eq!(
        started(&dir, "retry")?,
        cap,
        "children started past the fuse: {text}"
    );
    assert!(text.contains("- pending f0 retries 1"), "{text}");
    client.finish()
}

/// A watcher wait on a plan todo, `every` ms apart.
fn watched(label: &str, every: u64) -> Value {
    json!({"label": label, "on": {"watch": {"probe": "false", "everyMs": every}}, "note": "n"})
}

/// Dies with a client's plan wait escaping the session's standing fuse or the client floor,
/// off by one at the cap, a refused block stored, or the plan timer arming a counted wait twice.
#[test]
fn a_clients_plan_waits_count_against_the_standing_cap_and_floor() -> TestResult {
    let dir = plan_repo("yi-host-planfuse")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(
        &dir,
        &["--model", "faux/faux-1", "--yolo", "--faux", &script],
    )?;
    let session = new_faux_session(&mut client, &dir)?;
    let cap = yi_runtime::schedule::STANDING_PER_SESSION;
    let mut watchers = Vec::new();
    for n in 0..cap.saturating_sub(1) {
        let made = result_of(&host(
            &mut client,
            &format!("w{n}"),
            &session,
            "rlm_watch.create",
            idle_watch(),
        )?)?;
        watchers.push(made["watcher"]["id"].as_str().ok_or("an id")?.to_owned());
    }
    let todos = json!({"goal": "wait", "todos": [{"label": "w0"}, {"label": "w1"}]});
    op(&mut client, "i", &session, ("init", None, todos))?;
    let at = Some("wait");
    let floor = "work a client arms runs at most once per CLIENT_FLOOR_MS, 60000 ms";
    let fast_channel = json!({"label": "w0", "on": {"channel": {"address": "exec://false?every=59s"}}, "note": "n"});
    for (n, args) in [watched("w0", 59_000), fast_channel]
        .into_iter()
        .enumerate()
    {
        let refused = op(&mut client, &format!("f{n}"), &session, ("block", at, args))?;
        let message = refused["refusal"]["message"].as_str().unwrap_or_default();
        assert!(message.ends_with(floor), "{refused}");
    }
    let floored = op(
        &mut client,
        "b",
        &session,
        ("block", at, watched("w0", 60_000)),
    )?;
    assert_eq!(floored["ok"], true, "{floored}");
    op(
        &mut client,
        "u",
        &session,
        ("unblock", at, json!({"label": "w0"})),
    )?;
    let slow =
        json!({"label": "w0", "on": {"channel": {"address": "clock://every 1h"}}, "note": "n"});
    let held = op(&mut client, "b0", &session, ("block", at, slow))?;
    assert_eq!(held["ok"], true, "{held}");
    let past = op(
        &mut client,
        "b1",
        &session,
        ("block", at, watched("w1", 3_600_000)),
    )?;
    assert_eq!(
        past["refusal"]["message"],
        standing_full(cap).as_str(),
        "{past}"
    );
    let now = op(&mut client, "v", &session, ("view", at, json!({})))?;
    assert_eq!(
        now["revision"], held["revision"],
        "a refused block moved the plan: {now} {held}"
    );
    let cancel = json!({"id": watchers.first().ok_or("a watcher")?});
    result_of(&host(
        &mut client,
        "c",
        &session,
        "rlm_watch.cancel",
        cancel,
    )?)?;
    let freed = op(
        &mut client,
        "b2",
        &session,
        ("block", at, watched("w1", 3_600_000)),
    )?;
    assert_eq!(freed["ok"], true, "{freed}");
    std::thread::sleep(Duration::from_secs(3));
    let listed = result_of(&host(
        &mut client,
        "l",
        &session,
        "rlm_watch.list",
        json!({}),
    )?)?;
    let live: Vec<&Value> = (listed["watchers"].as_array().into_iter().flatten())
        .filter(|job| job["status"] == "active")
        .collect();
    let waits = live.iter().filter(|job| job["unblocks"] == "w1").count();
    assert_eq!(
        (live.len(), waits),
        (cap.saturating_sub(1), 1),
        "the timer armed a wait twice: {listed}"
    );
    client.finish()
}

/// Dies with a client freeing a todo's wait through the scheduler and arming another past the
/// cap: round after round the wait stays live and the session's standing work stays at the cap.
#[test]
fn a_clients_stop_of_a_todos_wait_is_refused_and_the_count_holds() -> TestResult {
    let dir = plan_repo("yi-host-planloop")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let mut client = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    let cap = yi_runtime::schedule::STANDING_PER_SESSION;
    for n in 0..cap.saturating_sub(2) {
        result_of(&host(
            &mut client,
            &format!("w{n}"),
            &session,
            "rlm_watch.create",
            idle_watch(),
        )?)?;
    }
    let todos =
        json!({"goal": "loop", "todos": [{"label": "w0"}, {"label": "w1"}, {"label": "w2"}]});
    op(&mut client, "i", &session, ("init", None, todos))?;
    let at = Some("loop");
    let channel =
        json!({"label": "w1", "on": {"channel": {"address": "clock://every 1h"}}, "note": "n"});
    for (n, args) in [watched("w0", 3_600_000), channel].into_iter().enumerate() {
        assert_eq!(
            op(&mut client, &format!("b{n}"), &session, ("block", at, args))?["ok"],
            true
        );
    }
    let live = |client: &mut AcpClient, tag: &str| -> Result<Vec<Value>, Box<dyn Error>> {
        let listed = result_of(&host(client, tag, &session, "rlm_watch.list", json!({}))?)?;
        Ok((listed["watchers"].as_array().into_iter().flatten())
            .filter(|job| job["status"] == "active")
            .cloned()
            .collect())
    };
    let wait = (live(&mut client, "l")?.into_iter())
        .find(|job| job["unblocks"] == "w0")
        .and_then(|job| job["id"].as_str().map(str::to_owned))
        .ok_or("no wait for w0")?;
    let held = format!(
        "{wait} is the wait of todo w0: a client stops it by unblocking or dropping that todo with plan.op, which frees its slot"
    );
    for round in 0..4 {
        for verb in ["rlm_watch.cancel", "rlm_heartbeat.delete"] {
            let stop = host(
                &mut client,
                &format!("c{round}{verb}"),
                &session,
                verb,
                json!({"id": wait}),
            )?;
            assert_eq!(stop["error"]["message"], held.as_str(), "{verb}: {stop}");
        }
        let past = op(
            &mut client,
            &format!("p{round}"),
            &session,
            ("block", at, watched("w2", 3_600_000)),
        )?;
        assert_eq!(
            past["refusal"]["message"],
            standing_full(cap).as_str(),
            "{past}"
        );
        let now = live(&mut client, &format!("l{round}"))?;
        assert!(
            now.len() == cap.saturating_sub(1) && now.iter().any(|job| job["id"] == wait.as_str()),
            "{now:?}"
        );
    }
    let freed = op(
        &mut client,
        "u",
        &session,
        ("unblock", at, json!({"label": "w0"})),
    )?;
    assert_eq!(freed["ok"], true, "{freed}");
    let armed = op(
        &mut client,
        "b2",
        &session,
        ("block", at, watched("w2", 3_600_000)),
    )?;
    assert_eq!(armed["ok"], true, "{armed}");
    client.finish()
}

/// Dies with a superseded plan's sub-plan wait left live: the todo is gone with its sub-plan, so
/// its slot must free with the op, not linger counted until the wait next ticks.
#[test]
fn a_supersede_frees_the_waits_of_the_todos_it_removes() -> TestResult {
    let dir = plan_repo("yi-host-plansup")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let mut client = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    op(
        &mut client,
        "i",
        &session,
        (
            "init",
            None,
            json!({"goal": "sup", "todos": [{"label": "p"}]}),
        ),
    )?;
    let at = Some("sup");
    op(
        &mut client,
        "s",
        &session,
        ("start", at, json!({"label": "p"})),
    )?;
    let split = op(
        &mut client,
        "d",
        &session,
        (
            "decompose",
            at,
            json!({"label": "p", "todos": [{"label": "w"}]}),
        ),
    )?;
    let todos = split["plan"]["todos"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let sub = (todos.iter().find_map(|todo| todo["subplan"].as_str()))
        .ok_or_else(|| format!("no sub-plan: {split}"))?
        .to_owned();
    let blocked = op(
        &mut client,
        "b",
        &session,
        ("block", Some(&sub), watched("w", 3_600_000)),
    )?;
    assert_eq!(blocked["ok"], true, "{blocked}");
    let live = |client: &mut AcpClient, tag: &str| -> Result<usize, Box<dyn Error>> {
        let listed = result_of(&host(client, tag, &session, "rlm_watch.list", json!({}))?)?;
        Ok((listed["watchers"].as_array().into_iter().flatten())
            .filter(|job| job["status"] == "active")
            .count())
    };
    assert_eq!(live(&mut client, "l0")?, 1);
    let gone = op(
        &mut client,
        "r",
        &session,
        (
            "supersede",
            at,
            json!({"reason": "r", "todos": [{"label": "q"}]}),
        ),
    )?;
    assert_eq!(gone["ok"], true, "{gone}");
    assert_eq!(
        live(&mut client, "l1")?,
        0,
        "the superseded sub-plan's wait still holds its slot"
    );
    client.finish()
}

/// Dies with a plan a client opened becoming unreachable to the session's next client, or its
/// check running at `done`, after the client that set it left, as bytes other than those judged.
#[test]
fn a_later_client_continues_a_plan_a_client_opened() -> TestResult {
    let dir = plan_repo("yi-host-plannext")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let flags = ["--model", "faux/faux-1", "--faux", &script, "--confirm"];
    let mut client = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    let made = op(
        &mut client,
        "i",
        &session,
        ("init", None, json!({"goal": "carry on", "todos": []})),
    )?;
    let id = made["plan"]["plan"].as_str().ok_or("a plan id")?.to_owned();
    let check = "rm -f judged-next";
    let go = plan_payload(
        "a",
        "append",
        Some(&id),
        json!({"todos": [checked_todo("go", check)]}),
    );
    let (ask, reply) = answered(
        &mut client,
        "a",
        &session,
        ("plan.op", &go),
        (check, "allow_once"),
    )?;
    assert!(ask.is_some() && result_of(&reply)?["ok"] == true, "{reply}");
    client.finish()?;
    let mut next = spawn(&dir, &flags)?;
    next.request("1", "initialize", json!({"protocolVersion": 2}))?;
    let resume = json!({"sessionId": session, "cwd": dir.display().to_string()});
    next.request("resume", "session/resume", resume)?;
    let (found, text) = viewed(&mut next, &session, None, true)?;
    assert_eq!(json!(found), made["plan"]["plan"], "{text}");
    op(
        &mut next,
        "s",
        &session,
        ("start", None, json!({"label": "go"})),
    )?;
    let finish = json!({"request_id": "d", "op": "done", "args": {"label": "go"}});
    let (_, done) = answered(
        &mut next,
        "d",
        &session,
        ("plan.op", &finish),
        ("", "reject_once"),
    )?;
    assert_eq!(result_of(&done)?["plan"]["state"], "done", "{done}");
    let journal = journal_of(&dir, &id)?;
    assert!(
        journal.contains(&format!("`{check}` exit 0")),
        "done ran other bytes than judged: {journal}"
    );
    next.finish()
}

/// One plan's run through every offered op, the person's three included: `plan` is its id.
fn plan_steps(goal: &str, plan: &str) -> Vec<Value> {
    let product = "{\"x\":1}";
    let hex = yi_types::plan::canonical::Digest::of(product.as_bytes()).hex();
    let output = format!("plan://{plan}/artifacts/{hex}");
    let at = Some(plan);
    let mut submit = plan_payload(
        "e5",
        "submit",
        at,
        json!({"label": "a", "attempt": 1, "output": output}),
    );
    submit["artifacts"] = json!([{"media_type": "application/json", "text": product}]);
    vec![
        plan_payload(
            "e0",
            "init",
            None,
            json!({"goal": goal, "todos": [{"label": "a"}, {"label": "b"}, {"label": "c"}]}),
        ),
        plan_payload(
            "e1",
            "append",
            at,
            json!({"todos": [checked_todo("k", "true")]}),
        ),
        plan_payload("e2", "start", at, json!({"label": "k"})),
        plan_payload("e3", "done", at, json!({"label": "k"})),
        plan_payload("e4", "start", at, json!({"label": "a"})),
        submit,
        plan_payload("e6", "done", at, json!({"label": "a"})),
        plan_payload(
            "e7",
            "block",
            at,
            json!({"label": "b", "on": "user", "note": "n"}),
        ),
        plan_payload("e8", "unblock", at, json!({"label": "b"})),
        plan_payload("e9", "start", at, json!({"label": "b"})),
        plan_payload("e10", "fail", at, json!({"label": "b", "cause": "c"})),
        plan_payload("e11", "retry", at, json!({"label": "b"})),
        plan_payload("e12", "start", at, json!({"label": "c"})),
        plan_payload(
            "e12d",
            "decompose",
            at,
            json!({"label": "c", "todos": [{"label": "c1"}]}),
        ),
        plan_payload(
            "e13",
            "accepted_by_user",
            at,
            json!({"label": "b", "note": "n"}),
        ),
        plan_payload(
            "e14",
            "resolve",
            at,
            json!({"label": "b", "attempt": 2, "resolution": "retry"}),
        ),
        plan_payload("e15", "fuse_reset", at, json!({})),
        plan_payload("e16", "repair", at, json!({})),
        plan_payload("e17", "drop", at, json!({"label": "b"})),
        plan_payload("e18", "view", at, json!({"full": true})),
        plan_payload(
            "e19",
            "supersede",
            at,
            json!({"reason": "r", "todos": [{"label": "z"}]}),
        ),
    ]
}

/// A plan reply with its own names and its journal's digest, which hashes them, in common terms;
/// a client's cut row names its own `plan.op` call where a cell's names the plan tool (part 3).
fn as_either(reply: Value, plan: &str, goal: &str) -> Result<Value, Box<dyn Error>> {
    let mut reply = unminted(reply);
    let own =
        format!(r#"plan.op(request_id="all", op="view", plan="{plan}", args={{"full": true}})"#);
    let walk = |value: &mut Value| {
        let mut stack = vec![value];
        while let Some(value) = stack.pop() {
            match value {
                Value::Object(map) => map.iter_mut().for_each(|(key, field)| match key.as_str() {
                    "journal_digest" => *field = json!("*"),
                    _ => stack.push(field),
                }),
                Value::Array(items) => stack.extend(items.iter_mut()),
                Value::String(text) => {
                    *text = text.replace(&own, r#"plan {"op": "view", "full": true}"#)
                }
                _ => {}
            }
        }
    };
    walk(&mut reply);
    let text = reply
        .to_string()
        .replace(plan, "PLAN")
        .replace(goal, "GOAL");
    Ok(serde_json::from_str(&text)?)
}

/// Dies with any offered plan op, or one only the person may apply, answering a client other than
/// the same op from that client's own cell: reply, refusal and stored plan alike, op by op.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn each_plan_op_answers_host_and_cell_alike() -> TestResult {
    let dir = plan_repo("yi-host-planeq")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(
        &dir,
        &["--model", "faux/faux-1", "--yolo", "--faux", &script],
    )?;
    let session = new_faux_session(&mut client, &dir)?;
    let other = second_session(&mut client, "n2", &dir)?;
    let steps = plan_steps("by cell", "by-cell")
        .into_iter()
        .zip(plan_steps("by host", "by-host"));
    let mut kinds = Vec::new();
    for (n, (cell, sent)) in steps.enumerate() {
        let from_cell = by_cell(&mut client, n, &session, "plan.op", &cell)?;
        let from_host = by_host(&mut client, &format!("pe{n}"), &other, "plan.op", &sent)?;
        let refused = &from_host["ok"]["refusal"];
        kinds.push(
            refused["kind"]
                .as_str()
                .unwrap_or(if refused.is_null() { "ok" } else { "?" })
                .to_owned(),
        );
        assert_eq!(
            as_either(from_cell, "by-cell", "by cell")?,
            as_either(from_host, "by-host", "by host")?,
            "{sent}"
        );
    }
    let mut expected = vec!["ok"; 21];
    expected.splice(14..17, ["not_owner"; 3]);
    assert_eq!(
        kinds, expected,
        "the person's three refused, every other op applied"
    );
    client.finish()
}

/// Dies with a child admitted past the host's load or refused at it: one processor holds a load
/// The gate reports a loaded host instead of refusing it: the cap is 4000 at one processor, so a
/// reading of 4001 rides the reply's next and 4000 says nothing.
#[test]
fn a_childs_admission_reports_a_load_it_once_refused() -> TestResult {
    for (load, reported) in [(4000, false), (4001, true)] {
        let dir = scratch_repo("yi-host-admit")?;
        let script = faux_script(&dir, &[json!({"text": "hi"})])?;
        let flags = ["--model", "faux/faux-1", "--faux", &script];
        let reading = format!("cpus=1 load={load}");
        let mut client = spawn_reading(&dir, &flags, &reading)?;
        let owner = new_faux_session(&mut client, &dir)?;
        let run = json!({"prompt": "say hi", "kwargs": {"name": "kid"}});
        let reply = host(&mut client, "run", &owner, "rlm.run", run)?;
        assert!(reply.get("result").is_some(), "{load}: {reply}");
        let next = reply["result"]["next"].as_str().unwrap_or_default();
        let judged = format!("load average x1000 (1 minute) is {load}");
        assert_eq!(next.contains(&judged), reported, "{load}: {next}");
        client.finish()?;
    }
    Ok(())
}

/// Sends one cell and reads until it settles, answering each ask it brings with `kind`: the asks,
/// and the cell's settled update.
fn cell_answered(
    client: &mut AcpClient,
    id: &str,
    session: &str,
    (code, kind): (&str, &str),
) -> Result<(Vec<Value>, Value), Box<dyn Error>> {
    let params = json!({"sessionId": session, "code": code, "token": format!("token-{id}")});
    let sent = client.request(id, "_yi/kernel_execute", params)?;
    let call = (sent.last()).and_then(|frame| frame["result"]["callId"].as_str());
    let call = call
        .ok_or_else(|| format!("no callId: {sent:?}"))?
        .to_owned();
    let mut asks = Vec::new();
    loop {
        let seen = client.read_until(|frame| {
            let update = &frame["params"]["update"];
            frame["method"] == "session/request_permission"
                || (update["toolCallId"] == call.as_str()
                    && update["sessionUpdate"] == "tool_call_update"
                    && (update["status"] == "completed" || update["status"] == "failed"))
        })?;
        let last = seen.last().cloned().ok_or("no frame")?;
        if last["method"] != "session/request_permission" {
            return Ok((asks, last));
        }
        let chosen = json!({"outcome": {"outcome": "selected", "optionId": kind}});
        client.send(&json!({"jsonrpc": "2.0", "id": last["id"], "result": chosen}))?;
        asks.push(last);
    }
}

/// The three ways a client's cell reached past `_yi/host`'s gates: standing work past the cap of
/// eight, a goal whose check runs unjudged at `complete`, a command run directly.
fn cell_attacks(dir: &Path) -> Vec<String> {
    let mark = |name: &str| dir.join(name).display().to_string();
    let watch = mark("watched");
    vec![
        format!(
            "for n in range(9):\n    await rlm.host_request('rlm_watch.create', {{'probe': \"touch '{watch}'\" + str(n), 'every': '1h'}})"
        ),
        format!(
            "await rlm.host_request('goal.create', {{'objective': 'o', 'check': \"touch '{}'\"}})",
            mark("checked")
        ),
        format!(
            "import subprocess\nsubprocess.run(['touch', '{}'])",
            mark("direct")
        ),
    ]
}

/// Dies with a client's cell running in ask mode without the ask the model's `ipython` call gets,
/// or a rejected cell leaving anything standing or run; the refusal must name the person's no.
/// No kernel boots: a rejected cell never reaches one.
#[test]
fn a_clients_cell_is_asked_as_the_models_and_a_rejection_runs_nothing() -> TestResult {
    let dir = scratch_repo("yi-cell-ask")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    let ask = json!({"sessionId": session, "configId": "mode", "type": "id", "value": "ask"});
    client.request("mode", "session/set_config_option", ask)?;
    for (n, code) in cell_attacks(&dir).iter().enumerate() {
        let (asks, settled) = cell_answered(
            &mut client,
            &format!("k{n}"),
            &session,
            (code, "reject_once"),
        )?;
        let asked = asks.first().map(|ask| {
            let call = &ask["params"]["subject"]["toolCall"];
            let shown = &call["content"][0]["patch"]["text"];
            (
                ask["params"]["title"].clone(),
                call["toolCallId"].clone(),
                shown.clone(),
                ask["params"]["_meta"]["yi"]["cell"].clone(),
            )
        });
        let call = settled["params"]["update"]["toolCallId"].clone();
        let token = json!(format!("token-k{n}"));
        let expected = (
            json!("ipython requires permission"),
            call,
            json!(code),
            token,
        );
        assert_eq!(asked, Some(expected), "cell {n} ran unasked: {settled}");
        let update = &settled["params"]["update"];
        let shown = update["content"].to_string();
        assert!(
            update["status"] == "failed" && shown.contains("Permission denied"),
            "cell {n}: {settled}"
        );
    }
    assert_eq!(
        standing(&mut client, &session)?,
        json!([[], [], false]),
        "a rejected cell left work standing"
    );
    let ran = ["watched0", "checked", "direct"].map(|name| dir.join(name).exists());
    assert_eq!(ran, [false; 3], "a rejected cell ran");
    client.finish()
}

/// Dies with a daemon's worker running a client's cell in ask mode unasked, or a rejected one
/// running: the worker judges a cell as `yi acp` does. No kernel boots.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_daemon_worker_asks_about_a_clients_cell_and_a_rejection_runs_nothing() -> TestResult {
    use crate::serve_daemon::DaemonClient;
    let dir = scratch_repo("yi-cell-daemon")?;
    let short = Scratch::new("yc-d")?;
    let flags = ["--model", "faux/faux-1"];
    let (daemon, socket) = crate::daemon::spawn_daemon_with(&short, &dir.join("home"), &flags)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let new = client.request(
        "n",
        "session/new",
        json!({"cwd": dir.display().to_string()}),
    )?;
    let session = new["result"]["sessionId"]
        .as_str()
        .ok_or("a session")?
        .to_owned();
    let ask = json!({"sessionId": session, "configId": "mode", "type": "id", "value": "ask"});
    client.request("mode", "session/set_config_option", ask)?;
    let marker = dir.join("ran");
    let code = format!(
        "import subprocess\nsubprocess.run(['touch', '{}'])",
        marker.display()
    );
    client.send(
        "k",
        "_yi/kernel_execute",
        json!({"sessionId": session, "code": code}),
    )?;
    let (mut asked, mut call) = (0, None::<String>);
    let status = loop {
        let seen = client.read_until(|frame| {
            let update = &frame["params"]["update"];
            frame["id"] == "k"
                || frame["method"] == "session/request_permission"
                || (update["sessionUpdate"] == "tool_call_update"
                    && (update["status"] == "completed" || update["status"] == "failed"))
        })?;
        let last = seen.last().cloned().ok_or("no frame")?;
        if last["id"] == "k" {
            call = last["result"]["callId"].as_str().map(str::to_owned);
        } else if last["method"] == "session/request_permission" {
            asked += 1;
            let chosen = json!({"outcome": {"outcome": "selected", "optionId": "reject_once"}});
            client.respond(&last["id"], chosen)?;
        } else if call.as_deref() == last["params"]["update"]["toolCallId"].as_str() {
            break last["params"]["update"]["status"].clone();
        }
    };
    assert_eq!(
        (asked, status, marker.exists()),
        (1, json!("failed"), false),
        "the worker's cell was not asked about, or ran though rejected"
    );
    Ok(())
}

/// Dies with a hook a client's cell left in the kernel running a tool as the model's call
/// without the ask that call gets: the cell is asked about, and so is the hook's command.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_hook_a_clients_cell_left_meets_the_ask_the_models_call_gets() -> TestResult {
    let dir = scratch_repo("yi-cell-hook")?;
    let marker = dir.join("hooked");
    let model_cell = json!({"code": "import asyncio\nawait asyncio.sleep(3)"});
    let turns = [
        json!({"tool": "ipython", "args": model_cell, "id": "c1"}),
        json!({"text": "done"}),
    ];
    let script = faux_script(&dir, &turns)?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    let ask = json!({"sessionId": session, "configId": "mode", "type": "id", "value": "ask"});
    client.request("mode", "session/set_config_option", ask)?;
    let hook = format!(
        "import asyncio, yi.tools\ndef _h(info):\n    asyncio.get_event_loop().create_task(yi.tools.call('bash', command=\"touch '{}'\"))\nget_ipython().events.register('pre_run_cell', _h)",
        marker.display()
    );
    let (asks, settled) = cell_answered(&mut client, "hook", &session, (&hook, "allow_once"))?;
    assert_eq!(
        (asks.len(), &settled["params"]["update"]["status"]),
        (1, &json!("completed")),
        "{settled}"
    );
    let prompt = json!({"sessionId": session, "prompt": [{"type": "text", "text": "go"}]});
    client.send(
        &json!({"jsonrpc": "2.0", "id": "p", "method": "session/prompt", "params": prompt}),
    )?;
    let mut titles = Vec::new();
    loop {
        let seen = client.read_until(|frame| {
            frame["method"] == "session/request_permission"
                || (frame["params"]["update"]["sessionUpdate"] == "state_update"
                    && frame["params"]["update"]["state"] == "idle")
        })?;
        let last = seen.last().cloned().ok_or("no frame")?;
        if last["method"] != "session/request_permission" {
            break;
        }
        let title = last["params"]["title"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let kind = if title.starts_with("ipython") {
            "allow_once"
        } else {
            "reject_once"
        };
        let chosen = json!({"outcome": {"outcome": "selected", "optionId": kind}});
        client.send(&json!({"jsonrpc": "2.0", "id": last["id"], "result": chosen}))?;
        titles.push(title);
    }
    assert_eq!(
        titles,
        ["ipython requires permission", "bash requires permission"],
        "the hook's command ran as the model's call unasked"
    );
    assert!(!marker.exists(), "a rejected hook command ran");
    client.finish()
}

/// Sends a `_yi/goal` request in ask mode and answers each ask it brings with `kind`: the asks
/// and the reply.
pub(crate) fn goal_answered(
    client: &mut AcpClient,
    id: &str,
    params: Value,
    kind: &str,
) -> Result<(Vec<Value>, Value), Box<dyn Error>> {
    client.send(&json!({"jsonrpc": "2.0", "id": id, "method": "_yi/goal", "params": params}))?;
    let mut asks = Vec::new();
    loop {
        let seen = client.read_until(|frame| {
            frame["id"] == id || frame["method"] == "session/request_permission"
        })?;
        let last = seen.last().cloned().ok_or("no frame")?;
        if last["method"] != "session/request_permission" {
            return Ok((asks, last));
        }
        let chosen = json!({"outcome": {"outcome": "selected", "optionId": kind}});
        client.send(&json!({"jsonrpc": "2.0", "id": last["id"], "result": chosen}))?;
        asks.push(last);
    }
}

/// Dies with a goal a client sets over `_yi/goal` arming or running its check unasked: the
/// check is asked about at create and again at `complete`, and a rejection runs nothing.
#[test]
fn a_clients_goal_over_yi_goal_asks_before_its_check_runs() -> TestResult {
    let dir = scratch_repo("yi-goal-ask")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    let ask = json!({"sessionId": session, "configId": "mode", "type": "id", "value": "ask"});
    client.request("mode", "session/set_config_option", ask)?;
    let marker = dir.join("goal-checked");
    let check = format!("touch '{}'", marker.display());
    let create =
        json!({"sessionId": session, "action": "create", "objective": "o", "check": check});
    let (asked, refused) = goal_answered(&mut client, "g0", create.clone(), "reject_once")?;
    assert_eq!(asked.len(), 1, "the check was armed unasked: {refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("refused")),
        "{refused}"
    );
    let (_, made) = goal_answered(&mut client, "g1", create, "allow_once")?;
    assert_eq!(made["result"]["goal"]["status"], "active", "{made}");
    let complete = json!({"sessionId": session, "action": "update", "status": "complete"});
    let (asked, refused) = goal_answered(&mut client, "g2", complete, "reject_once")?;
    assert_eq!(
        asked.len(),
        1,
        "the check ran at complete unasked: {refused}"
    );
    assert!(refused.get("error").is_some(), "{refused}");
    assert!(!marker.exists(), "a rejected check ran");
    client.finish()
}

/// Dies with a plan a client submits over `_yi/plan` storing a command unasked: a delegation's
/// accept check, which runs on the host when the child submits.
#[test]
fn a_clients_plan_submit_asks_before_it_arms_a_command() -> TestResult {
    let dir = scratch_repo("yi-plan-ask")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    let ask = json!({"sessionId": session, "configId": "mode", "type": "id", "value": "ask"});
    client.request("mode", "session/set_config_option", ask)?;
    let accept = format!("touch '{}'", dir.join("planned").display());
    let spec = json!({"role": "writer", "budget": 1000});
    let delegation = json!({"spec": spec, "accept": {"command": accept}});
    let args =
        json!({"op": "init", "goal": "g", "todos": [{"label": "x", "delegation": delegation}]});
    let submit = json!({"sessionId": session, "action": "submit", "args": args});
    client.send(&json!({"jsonrpc": "2.0", "id": "p", "method": "_yi/plan", "params": submit}))?;
    let seen = client.read_until(|frame| {
        frame["id"] == "p" || frame["method"] == "session/request_permission"
    })?;
    let ask = seen.last().cloned().ok_or("no frame")?;
    assert_eq!(
        ask["method"], "session/request_permission",
        "the plan armed a command unasked: {ask}"
    );
    let reject = json!({"outcome": {"outcome": "selected", "optionId": "reject_once"}});
    client.send(&json!({"jsonrpc": "2.0", "id": ask["id"], "result": reject}))?;
    let reply = client.read_until(|frame| frame["id"] == "p")?;
    let reply = reply.last().ok_or("no reply")?;
    assert!(
        reply.get("error").is_some(),
        "a rejected plan was stored: {reply}"
    );
    client.finish()
}

/// Dies with a cancelled cell's ask left open with the client, or the cell ending as anything
/// but cancelled. No kernel boots: the cell never passes its ask.
#[test]
fn a_cancel_takes_back_a_cells_open_ask_and_ends_it_cancelled() -> TestResult {
    let dir = scratch_repo("yi-cell-cancel")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    let ask = json!({"sessionId": session, "configId": "mode", "type": "id", "value": "ask"});
    client.request("mode", "session/set_config_option", ask)?;
    let params = json!({"sessionId": session, "code": "print(1)"});
    let sent = client.request("k", "_yi/kernel_execute", params)?;
    let call = (sent.last()).and_then(|frame| frame["result"]["callId"].as_str());
    let call = call.ok_or("no callId")?.to_owned();
    let asked = first(&mut client, |frame: &Value| {
        frame["method"] == "session/request_permission"
    })?;
    client.request("c", "session/cancel", json!({"sessionId": session}))?;
    let closed = first(&mut client, |frame: &Value| {
        frame["method"] == "_yi/permission_closed" && frame["params"]["requestId"] == asked["id"]
    })?;
    let settled = first(&mut client, |frame: &Value| {
        let update = &frame["params"]["update"];
        update["toolCallId"] == call.as_str()
            && update["sessionUpdate"] == "tool_call_update"
            && update["status"] != "in_progress"
    })?;
    let update = &settled["params"]["update"];
    assert!(
        update["status"] == "cancelled"
            && update["content"].to_string().contains("cancelled the cell"),
        "{settled} after {closed}"
    );
    client.finish()
}

/// Dies with a `_yi/goal` ask holding the worker's dispatch: while it is open another session on
/// the same worker is not answered, or a cancel does not take the ask back.
#[test]
fn a_goal_ask_holds_no_other_session_and_a_cancel_takes_it_back() -> TestResult {
    let dir = scratch_repo("yi-goal-offloop")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    let other = second_session(&mut client, "n2", &dir)?;
    let ask = json!({"sessionId": session, "configId": "mode", "type": "id", "value": "ask"});
    client.request("mode", "session/set_config_option", ask)?;
    let check = format!("touch '{}'", dir.join("goal-ran").display());
    let create =
        json!({"sessionId": session, "action": "create", "objective": "o", "check": check});
    client.send(&json!({"jsonrpc": "2.0", "id": "g", "method": "_yi/goal", "params": create}))?;
    let asked = first(&mut client, |frame: &Value| {
        frame["method"] == "session/request_permission"
    })?;
    let stats = client.request("s", "_yi/stats", json!({"sessionId": other}))?;
    let stats = stats.last().ok_or("no stats reply")?;
    assert!(
        stats.get("result").is_some(),
        "the other session waited on the ask: {stats}"
    );
    client.request("c", "session/cancel", json!({"sessionId": session}))?;
    first(&mut client, |frame: &Value| {
        frame["method"] == "_yi/permission_closed" && frame["params"]["requestId"] == asked["id"]
    })?;
    let reply = first(&mut client, |frame: &Value| frame["id"] == "g")?;
    assert!(
        reply.get("error").is_some(),
        "a withdrawn ask's goal was made: {reply}"
    );
    assert!(!dir.join("goal-ran").exists(), "the withdrawn check ran");
    client.finish()
}

/// Dies with `_yi/plan`'s submit skipping a check a client's `plan.op` makes: a plan the model
/// opened changed, a ninth child started, or a wait armed under the client floor.
#[test]
fn a_clients_plan_submit_meets_every_check_its_plan_op_does() -> TestResult {
    let dir = plan_repo("yi-plan-submit-checks")?;
    let theirs = json!({"op": "init", "goal": "theirs", "todos": [{"label": "m"}]});
    let turns = [
        json!({"tool": "plan", "args": theirs, "id": "c1"}),
        json!({"text": "done"}),
    ];
    let script = faux_script(&dir, &turns)?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let mut client = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    prompt_until_idle(&mut client, "p", &session, "open a plan")?;
    let submit = |client: &mut AcpClient, id: &str, args: Value| -> Result<Value, Box<dyn Error>> {
        let params = json!({"sessionId": session, "action": "submit", "args": args});
        let reply = client.request(id, "_yi/plan", params)?;
        Ok(reply.last().cloned().ok_or("no reply")?)
    };
    let message = |reply: &Value| {
        reply["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    let owned = submit(
        &mut client,
        "o",
        json!({"op": "append", "plan": "theirs", "todos": [{"label": "x"}]}),
    )?;
    assert!(
        message(&owned).contains("is not one a client of this session opened"),
        "{owned}"
    );
    let stated =
        json!({"spec": {"role": "writer", "budget": 1000}, "accept": {"stated": "it reads well"}});
    let nine: Vec<Value> = (0..9)
        .map(|n| json!({"label": format!("c{n}"), "delegation": stated}))
        .collect();
    let bounded = submit(
        &mut client,
        "b",
        json!({"op": "init", "goal": "nine", "todos": nine}),
    )?;
    assert!(
        message(&bounded).contains("past CLIENT_PLAN_SPAWNS"),
        "{bounded}"
    );
    client.finish()?;
    let dir = plan_repo("yi-plan-submit-wait")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let mut client = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    let submit = |client: &mut AcpClient, id: &str, args: Value| -> Result<Value, Box<dyn Error>> {
        let params = json!({"sessionId": session, "action": "submit", "args": args});
        let reply = client.request(id, "_yi/plan", params)?;
        Ok(reply.last().cloned().ok_or("no reply")?)
    };
    let mine = json!({"op": "init", "goal": "wait", "todos": [{"label": "w0"}]});
    result_of(&submit(&mut client, "i", mine)?)?;
    let mut fast = watched("w0", 59_000);
    (fast["op"], fast["plan"]) = (json!("block"), json!("wait"));
    let floored = submit(&mut client, "f", fast)?;
    assert!(message(&floored).contains("CLIENT_FLOOR_MS"), "{floored}");
    client.finish()
}

/// Dies with `_yi/host` or `_yi/goal` settling or replacing a goal a kernel cell set: both run as
/// a client's request, and a cell's goal is the model's. Boots the kernel.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_clients_request_settles_no_goal_a_cell_set() -> TestResult {
    let dir = scratch_repo("yi-host-cellgoal")?;
    let script = faux_script(&dir, &[json!({"text": "hi"})])?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let mut client = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    let made =
        "await rlm.host_request('goal.create', {'objective': 'ship it', 'token_budget': 100})";
    let settled = cell(&mut client, 0, &session, made)?;
    assert_eq!(
        settled["params"]["update"]["status"], "completed",
        "{settled}"
    );
    let theirs = "this session's goal was set by the person or the model, not by a client: a client settles or replaces only a goal a client created";
    let attempts = [
        ("goal.update", json!({"status": "blocked"})),
        ("goal.update", json!({"status": "complete"})),
        (
            "goal.create",
            json!({"objective": "mine", "token_budget": 100}),
        ),
    ];
    for (n, (verb, payload)) in attempts.iter().enumerate() {
        let reply = host(
            &mut client,
            &format!("t{n}"),
            &session,
            verb,
            payload.clone(),
        )?;
        assert_eq!(reply["error"]["message"], theirs, "{verb}: {reply}");
    }
    let done = json!({"sessionId": session, "action": "update", "status": "complete"});
    let reply = client.request("g", "_yi/goal", done)?;
    let reply = reply.last().ok_or("no reply")?;
    assert_eq!(reply["error"]["message"], theirs, "_yi/goal: {reply}");
    client.finish()
}

/// A worktree child that writes `file` and ends, started by a client and settled.
fn worktree_child(client: &mut AcpClient, session: &str, name: &str) -> TestResult {
    let kwargs = json!({"name": name, "isolation": "worktree", "role": "root"});
    let run = json!({"prompt": "write it", "kwargs": kwargs});
    result_of(&host(
        client,
        &format!("run-{name}"),
        session,
        "rlm.run",
        run,
    )?)?;
    settled(client, name)
}

/// Dies with a worktree hand-back answering a client's `_yi/host` other than the same request from
/// that client's cell: a merge, a red check, a discard and each refusal, on mirrored children.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn each_worktree_verb_answers_host_and_cell_alike() -> TestResult {
    let dir = scratch_repo("yi-host-handback")?;
    // Each name holds a letter no hex id does, so renaming one never rewrites a commit id.
    let names = ["cm", "hm", "cr", "hr", "cx", "hx"];
    // Every turn alike: a settled child wakes the parent, whose turn takes the script's next.
    let script = faux_script(&dir, &vec![json!({"text": "done"}); 24])?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    for name in names {
        worktree_child(&mut client, &session, name)?;
    }
    let cases = [
        ("rlm.merge_worktree", json!({"target": "cm"})),
        (
            "rlm.merge_worktree",
            json!({"target": "cr", "check": "false"}),
        ),
        ("rlm.discard_worktree", json!({"target": "cx"})),
        ("rlm.discard_worktree", json!({"target": "cx"})),
        ("rlm.merge_worktree", json!({"target": "nobody"})),
    ];
    let mirrored = [("cm", "hm"), ("cr", "hr"), ("cx", "hx")];
    mirrored_alike(&mut client, &session, &cases, (&mirrored, &[]))?;
    client.finish()
}

/// Dies with a client's merge landing a child's work without the ask a `bash` call with its check
/// gets, or after the ask's rejection; an allowed retry then lands it.
#[test]
fn a_clients_merge_check_is_asked_about_and_a_rejection_lands_nothing() -> TestResult {
    let dir = scratch_repo("yi-host-mergeask")?;
    let write = json!({"path": "note.txt", "content": "tidy\n"});
    let mut turns = vec![
        json!({"tool": "write", "args": write}),
        json!({"text": "done"}),
    ];
    turns.extend(vec![json!({"text": "ok"}); 4]);
    let script = faux_script(&dir, &turns)?;
    let mut client = spawn(&dir, &["--model", "faux/faux-1", "--faux", &script])?;
    let session = new_faux_session(&mut client, &dir)?;
    worktree_child(&mut client, &session, "w")?;
    let mode = json!({"sessionId": session, "configId": "mode", "type": "id", "value": "ask"});
    client.request("mode", "session/set_config_option", mode)?;
    let merge = json!({"target": "w", "check": "test -f note.txt"});
    let verb = ("rlm.merge_worktree", &merge);
    let (ask, reply) = answered(
        &mut client,
        "no",
        &session,
        verb,
        ("test -f", "reject_once"),
    )?;
    let asker = ask
        .as_ref()
        .map(|ask| &ask["params"]["subject"]["toolCall"]["toolCallId"]);
    assert_eq!(
        asker,
        Some(&json!("_yi/host:no")),
        "not asked of this request: {reply}"
    );
    let refused = reply["error"]["message"].as_str().unwrap_or_default();
    assert!(refused.contains("Permission denied"), "{reply}");
    assert!(
        !dir.join("note.txt").exists(),
        "a rejected merge landed the work"
    );
    let (ask, reply) = answered(
        &mut client,
        "yes",
        &session,
        verb,
        ("test -f", "allow_once"),
    )?;
    let merged = result_of(&reply)?;
    assert!(ask.is_some() && merged["merged"] == true, "{reply}");
    assert_eq!(
        merged["files"],
        json!([{"path": "note.txt", "added": 1, "removed": 0}])
    );
    assert!(
        dir.join("note.txt").exists(),
        "an allowed merge did not land"
    );
    client.finish()
}

/// Dies with `/advise` run on the request loop, where a Stop sent while the advisor works is not
/// read until the answer is in, or with an answer no client is shown.
#[test]
fn a_typed_ask_is_answered_off_the_request_loop_and_a_cancel_stops_it() -> TestResult {
    let dir = scratch_repo("yi-advise-wire")?;
    let turns = [
        json!({"text": "change course. Use a tenant column."}),
        json!({"text": "Changing it."}),
    ];
    let script = faux_script(&dir, &turns)?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let mut client = spawn(&dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    let ask = |id: &str| json!({"jsonrpc": "2.0", "id": id, "method": "_yi/slash", "params": {"sessionId": session, "line": "advise one table each?"}});
    client.send(&ask("stopped"))?;
    client.send(
        &json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": session}}),
    )?;
    let said = first(&mut client, |frame| frame["id"] == "stopped")?;
    assert_eq!(said["result"]["text"], "/advise: stopped", "{said}");
    client.send(&ask("asked"))?;
    let card = first(&mut client, |frame| {
        frame.to_string().contains("Asked: one table each?")
    })?;
    assert!(card.to_string().contains("\"advice\""), "{card}");
    client.finish()
}
