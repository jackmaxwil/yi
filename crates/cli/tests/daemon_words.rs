//! A daemon session's launch words ride its `session/new`: they bind that one session in the worker
//! it shares, through any client and a worker that replaced the first, and no other session.

use std::error::Error;
use std::io::{BufReader, Write as _};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::daemon::spawn_daemon_with;
use crate::reaped::Reaped;
use crate::scratch::Scratch;
use crate::serve_daemon::DaemonClient;

type TestResult = Result<(), Box<dyn Error>>;
type Bodies = std::sync::Arc<std::sync::Mutex<Vec<Value>>>;

fn sse(delta: &Value, finish: &str) -> String {
    let chunk = |delta: &Value, finish: Value| {
        let choice = json!({"index": 0, "delta": delta, "finish_reason": finish});
        format!("data: {}\n\n", json!({"choices": [choice]}))
    };
    let spent = json!({"prompt_tokens": 600, "completion_tokens": 10});
    let last = format!("data: {}\n\n", json!({"choices": [], "usage": spent}));
    chunk(delta, Value::Null) + &chunk(&json!({}), json!(finish)) + &last + "data: [DONE]\n\n"
}

/// The newest user words `call <tool> <json>` get that one call, a tool result gets `ran`.
fn answer(body: &Value) -> String {
    for message in body["messages"].as_array().into_iter().flatten().rev() {
        if message["role"] == "tool" {
            break;
        }
        let text = match &message["content"] {
            Value::String(text) => text.clone(),
            parts => (parts.as_array().into_iter().flatten())
                .filter_map(|part| part["text"].as_str())
                .collect(),
        };
        let said = text
            .split("<yi_internal_context")
            .next()
            .unwrap_or_default();
        let Some((tool, args)) =
            (said.trim().strip_prefix("call ")).and_then(|c| c.split_once(' '))
        else {
            continue;
        };
        let call = json!({"index": 0, "id": "call_1", "type": "function",
            "function": {"name": tool, "arguments": args}});
        return sse(
            &json!({"role": "assistant", "tool_calls": [call]}),
            "tool_calls",
        );
    }
    sse(&json!({"role": "assistant", "content": "ran"}), "stop")
}

struct Rig {
    dir: Scratch,
    _daemon: Reaped,
    socket: PathBuf,
    root: PathBuf,
    bodies: Bodies,
}

/// A daemon in ask mode over a stand-in model, its root a repository holding an untracked secret.
fn rig(tag: &str) -> Result<Rig, Box<dyn Error>> {
    let dir = Scratch::new(tag)?;
    let (home, root) = (dir.home()?, dir.join("repo"));
    crate::repo::init_repo(&root)?;
    std::fs::write(root.join("secret.txt"), "SECRET\n")?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let bodies: Bodies = std::sync::Arc::default();
    let kept = std::sync::Arc::clone(&bodies);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let request = crate::loopback::read_request(&mut reader);
            let body = crate::loopback::json_body(&request).unwrap_or(Value::Null);
            let reply = crate::loopback::reply("200 OK", "text/event-stream", &answer(&body));
            let _ = reader.get_mut().write_all(reply.as_bytes());
            if let Ok(mut all) = kept.lock() {
                all.push(body);
            }
        }
    });
    let provider = json!({"baseUrl": format!("http://127.0.0.1:{port}/v1"), "apiKey": "loopback",
        "models": [{"id": "m1", "contextWindow": 200_000, "maxTokens": 8000}]});
    let config = json!({"kernel": {"prewarm": false}, "lanes": {"enabled": false},
        "providers": {"loop": provider}});
    std::fs::write(home.join(".yi/config.json"), config.to_string())?;
    let (daemon, socket) = spawn_daemon_with(&dir, &home, &["--model", "loop/m1", "--confirm"])?;
    Ok(Rig {
        dir,
        _daemon: Reaped(daemon),
        socket,
        root,
        bodies,
    })
}

impl Rig {
    fn client(&self) -> Result<DaemonClient, Box<dyn Error>> {
        let mut client = DaemonClient::connect(&self.socket)?;
        client.request("i", "initialize", json!({"protocolVersion": 2}))?;
        Ok(client)
    }

    fn open(
        &self,
        client: &mut DaemonClient,
        launch: Option<Value>,
    ) -> Result<Value, Box<dyn Error>> {
        let meta = launch.map_or_else(|| json!({}), |words| json!({"yi": {"launch": words}}));
        let cwd = self.root.display().to_string();
        client.request(
            "n",
            "session/new",
            json!({"cwd": cwd, "mcpServers": [], "_meta": meta}),
        )
    }

    /// A new worker for the root, the binary this one runs: a new process rebuilds each session.
    fn swap(&self, client: &mut DaemonClient) -> TestResult {
        let cwd = self.root.display().to_string();
        let binary = crate::yi_bin::yi_command(&self.dir.join("home"));
        let swap = json!({"cwd": cwd, "binary": Path::new(binary.get_program())});
        let replaced = client.request("w", "_yi/worker_replace", swap)?;
        assert!(replaced.get("error").is_none(), "{replaced}");
        Ok(())
    }

    fn asked(&self) -> usize {
        self.bodies.lock().map_or(0, |all| all.len())
    }

    fn journal(&self, session: &str) -> Result<String, Box<dyn Error>> {
        for file in self.sessions()? {
            let text = std::fs::read_to_string(&file)?;
            if text.contains(session) {
                return Ok(text);
            }
        }
        Err(format!("no session file holds {session}").into())
    }

    fn sessions(&self) -> Result<Vec<PathBuf>, Box<dyn Error>> {
        // The daemon's store, and a private `yi acp`'s beside the repository's files.
        let mut files = Vec::new();
        for dir in [self.dir.join("sessions"), self.root.join("sessions")] {
            let found = if dir.exists() {
                walk(&dir)?
            } else {
                Vec::new()
            };
            files.extend(
                found
                    .into_iter()
                    .filter(|f| f.extension().is_some_and(|e| e == "jsonl")),
            );
        }
        Ok(files)
    }
}

fn walk(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir)?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(walk(&path)?);
        } else {
            found.push(path);
        }
    }
    Ok(found)
}

fn id_of(new: &Value) -> Result<String, Box<dyn Error>> {
    Ok(new["result"]["sessionId"]
        .as_str()
        .ok_or(format!("no session: {new}"))?
        .to_owned())
}

/// The session's frames from one prompt until its run is idle, as one text.
fn run(client: &mut DaemonClient, session: &str, text: &str) -> Result<String, Box<dyn Error>> {
    let prompt = json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]});
    client.send("p", "session/prompt", prompt)?;
    let idle = |f: &Value| {
        let failed = f["id"] == "p" && f.get("error").is_some();
        failed || (f["params"]["update"]["state"] == "idle" && f["params"]["sessionId"] == session)
    };
    let frames = client.read_until(idle)?;
    Ok(frames
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n"))
}

const READ: &str = r#"call read {"path":"secret.txt"}"#;
const WRITE: &str = r#"call write {"path":"loose.txt","content":"x"}"#;

/// Dies with a session's narrowing lost to a second client, to the worker that replaced the one
/// that built it, or spilled onto the session beside it in the same worker.
#[test]
fn a_daemon_sessions_words_bind_it_through_any_client_and_a_new_worker_and_no_other() -> TestResult
{
    let rig = rig("yi-daemon-words")?;
    let mut owner = rig.client()?;
    let walled = json!({"denyRead": ["secret.txt"], "scope": ["notes/**"], "system": "MARK-7Q"});
    let new = rig.open(&mut owner, Some(walled))?;
    assert_eq!(new["result"]["_meta"]["yi"]["launched"], true, "{new}");
    let session = id_of(&new)?;
    let mut other = rig.client()?;
    let plain = rig.open(&mut other, None)?;
    assert_eq!(
        plain["result"]["_meta"]["yi"].get("launched"),
        None,
        "{plain}"
    );
    let beside = id_of(&plain)?;
    let neighbour = run(&mut other, &beside, r#"call read {"path":"./secret.txt"}"#)?;
    assert!(
        neighbour.contains("SECRET"),
        "the attack never reached the file: {neighbour}"
    );

    other.request("j", "session/resume", json!({"sessionId": session}))?;
    let joined = run(&mut other, &session, READ)?;
    assert!(
        !joined.contains("SECRET"),
        "a second client read past the wall: {joined}"
    );
    assert!(joined.contains("Denied by the wall"), "{joined}");
    let scoped = run(&mut other, &session, WRITE)?;
    assert!(
        !rig.root.join("loose.txt").exists(),
        "a write outside the scope landed: {scoped}"
    );

    rig.swap(&mut owner)?;
    let mut fresh = rig.client()?;
    fresh.request("r", "session/resume", json!({"sessionId": session}))?;
    let reopened = run(&mut fresh, &session, READ)?;
    assert!(
        !reopened.contains("SECRET"),
        "the new worker opened it unwalled: {reopened}"
    );
    assert!(
        reopened.contains("Denied by the wall"),
        "the new worker did not run it: {reopened}"
    );

    let records = rig
        .sessions()?
        .iter()
        .map(std::fs::read_to_string)
        .collect::<Result<Vec<_>, _>>()?;
    let narrowed = |id: &str| {
        records
            .iter()
            .any(|r| r.contains(id) && r.contains("\"launch_wall\""))
    };
    assert!(narrowed(&session), "the session journaled no narrowing");
    assert!(
        !narrowed(&beside),
        "the neighbour journaled the other session's narrowing"
    );
    let bodies = rig.bodies.lock().map(|all| all.clone()).unwrap_or_default();
    let (marked, strayed) = bodies
        .iter()
        .map(Value::to_string)
        .fold((0, 0), |(m, s), body| {
            let mark = body.contains("MARK-7Q");
            (
                m + usize::from(mark),
                s + usize::from(mark && body.contains("./secret.txt")),
            )
        });
    assert!(
        marked > 0 && strayed == 0,
        "system text: {marked} marked, {strayed} on the neighbour"
    );
    Ok(())
}

/// Dies with a launch word the worker cannot hold opening the session anyway: a wall git can read
/// past, a word of the wrong shape, one this build does not know, or one sent on a reopen.
#[test]
fn a_daemon_session_whose_words_cannot_hold_is_refused_before_it_exists() -> TestResult {
    let rig = rig("yi-daemon-refused")?;
    let mut client = rig.client()?;
    for (words, said) in [
        (
            json!({"denyRead": ["README.md"]}),
            "the launch wall: deny_read cannot wall",
        ),
        (
            json!({"denyRead": "secret.txt"}),
            "_meta.yi.launch: invalid type",
        ),
        (
            json!({"frobnicate": 1}),
            "does not know the word `frobnicate`",
        ),
        (
            json!({"scope": ["/abs/**"]}),
            "is not relative to the working directory",
        ),
        (
            json!({"isolation": "worktree", "here": true}),
            "--here works in this directory",
        ),
    ] {
        let refused = rig.open(&mut client, Some(words.clone()))?;
        let message = refused["error"]["message"].as_str().unwrap_or_default();
        assert!(message.contains(said), "{words}: {refused}");
    }
    assert_eq!(
        rig.sessions().map(|s| s.len()).unwrap_or(0),
        0,
        "a refused session was stored"
    );
    let session = id_of(&rig.open(&mut client, None)?)?;
    let resume = json!({"sessionId": session, "_meta": {"yi": {"launch": {"scope": ["**"]}}}});
    let reopened = client.request("r", "session/resume", resume)?;
    assert!(
        reopened["error"]["message"]
            .to_string()
            .contains("rides session/new only"),
        "{reopened}"
    );
    Ok(())
}

/// Dies with an allow rule leaking to the session beside it: only the session given the rule
/// runs the command unasked, the other still asks.
#[test]
fn a_daemon_sessions_allow_rule_is_that_sessions_alone() -> TestResult {
    let rig = rig("yi-daemon-allow")?;
    let mut client = rig.client()?;
    let allowed = id_of(&rig.open(&mut client, Some(json!({"allow": ["bash touch made*"]})))?)?;
    let prompt = json!({"sessionId": allowed,
        "prompt": [{"type": "text", "text": r#"call bash {"command":"touch made.txt"}"#}]});
    client.send("p", "session/prompt", prompt)?;
    let asked = |f: &Value| f["method"] == "session/request_permission";
    let ran = client.read_until(|f| asked(f) || f["params"]["update"]["state"] == "idle")?;
    assert!(!ran.iter().any(asked), "the allowed command asked: {ran:?}");
    assert!(rig.root.join("made.txt").exists(), "{ran:?}");
    let plain = id_of(&rig.open(&mut client, None)?)?;
    let prompt = json!({"sessionId": plain,
        "prompt": [{"type": "text", "text": r#"call bash {"command":"touch other.txt"}"#}]});
    client.send("q", "session/prompt", prompt)?;
    client.read_until(|f| f["method"] == "session/request_permission")?;
    Ok(())
}

/// Dies with one client's catch-up replayed into another's view: the replay goes to the client
/// whose resume asked, tagged with that client's own id, and the other reads none of it.
#[test]
fn a_resumes_replay_reaches_the_client_that_asked_alone() -> TestResult {
    let rig = rig("yi-daemon-replay")?;
    let mut asker = rig.client()?;
    let session = id_of(&rig.open(&mut asker, None)?)?;
    run(&mut asker, &session, "hello")?;
    let mut watcher = rig.client()?;
    watcher.request("w", "session/resume", json!({"sessionId": session}))?;
    let resume = json!({"sessionId": session, "replayFrom": 0,
        "_meta": {"yi": {"replayUpdates": false}}});
    asker.send("mine-7", "session/resume", resume)?;
    let frames = asker.read_until(|f| f["id"] == "mine-7")?;
    let replays: Vec<&Value> = (frames.iter())
        .filter(|f| f["params"]["update"]["sessionUpdate"] == "_yi/replay")
        .collect();
    watcher.send("pending", "_yi/pending", json!({"sessionId": session}))?;
    let seen = watcher.read_until(|f| f["id"] == "pending")?;
    let replayed = |f: &&Value| f["params"]["update"]["sessionUpdate"] == "_yi/replay";
    assert_eq!(seen.iter().filter(replayed).count(), 0, "{seen:?}");
    assert!(!replays.is_empty(), "{frames:?}");
    assert!(
        replays
            .iter()
            .all(|f| f["params"]["_meta"]["yi"]["replayTo"] == "mine-7"),
        "{replays:?}"
    );
    Ok(())
}

/// Dies with a malformed or repeated `_meta` read as one without words: the session opened with
/// no wall and no word said. Every request that reads `_meta.yi` refuses it the same way.
#[test]
fn a_malformed_or_repeated_meta_refuses_the_request_and_opens_nothing() -> TestResult {
    let rig = rig("yi-daemon-malformed")?;
    let mut client = rig.client()?;
    let cwd = rig.root.display().to_string();
    let beside = json!({"cwd": cwd, "_meta": {"yi": {"launch": {"denyRead": ["secret.txt"]}, "replayAfter": 5}}});
    let refused = client.request("a", "session/new", beside)?;
    assert!(
        refused["error"]["message"]
            .to_string()
            .contains("_meta.yi.replayAfter does not read"),
        "{refused}"
    );
    let twice = format!(
        r#"{{"jsonrpc":"2.0","id":"b","method":"session/new","params":{{"cwd":{cwd:?},"_meta":{{"yi":{{"launch":{{"denyRead":["secret.txt"]}},"launch":{{}}}}}}}}}}"#
    );
    client.send_line(&twice)?;
    let answer = client.read_until(|f| f["id"] == "b")?;
    let said = answer.last().map(Value::to_string).unwrap_or_default();
    assert!(said.contains("names `launch` twice"), "{said}");
    assert_eq!(
        rig.sessions().map(|s| s.len()).unwrap_or(0),
        0,
        "a refused session was stored"
    );
    let session = id_of(&rig.open(&mut client, None)?)?;
    let resume = json!({"sessionId": session, "_meta": {"yi": {"replayAfter": 5}}});
    let resumed = client.request("r", "session/resume", resume)?;
    assert!(
        resumed["error"]["message"]
            .to_string()
            .contains("replayAfter"),
        "{resumed}"
    );
    let prompt =
        json!({"sessionId": session, "prompt": [{"type": "text", "text": "hi"}], "_meta": "x"});
    let prompted = client.request("p", "session/prompt", prompt)?;
    assert!(
        prompted["error"]["message"]
            .to_string()
            .contains("not an object"),
        "{prompted}"
    );
    Ok(())
}

/// Dies with a worker that takes over between `session/new`'s answer and the session's build
/// opening it unwalled: the narrowing is on disk when the answer comes.
#[test]
fn a_worker_lost_right_after_session_new_keeps_the_wall() -> TestResult {
    let rig = rig("yi-daemon-window")?;
    let mut client = rig.client()?;
    let new = rig.open(&mut client, Some(json!({"denyRead": ["secret.txt"]})))?;
    let session = id_of(&new)?;
    assert!(
        rig.journal(&session)?.contains("\"launch_wall\""),
        "answered before the wall was on disk"
    );
    // The daemon refuses a swap while a session is still starting, so its worker is killed.
    for pid in crate::serve_daemon::worker_pids(&rig.root)? {
        crate::serve_daemon::kill(&["-9", &pid])?;
    }
    let mut fresh = rig.client()?;
    fresh.request("r", "session/resume", json!({"sessionId": session}))?;
    let read = run(&mut fresh, &session, READ)?;
    assert!(
        !read.contains("SECRET") && read.contains("Denied by the wall"),
        "{read}"
    );
    Ok(())
}

/// Dies with a daemon session's token limit or deadline lost to a worker that replaced the one
/// that built it, or its count or clock started again by that rebuild.
#[test]
fn a_daemon_sessions_limits_hold_across_a_worker_swap() -> TestResult {
    let rig = rig("yi-daemon-limits")?;
    let mut client = rig.client()?;
    let tokens = id_of(&rig.open(&mut client, Some(json!({"tokens": 1000})))?)?;
    let clock = id_of(&rig.open(&mut client, Some(json!({"deadlineS": 2})))?)?;
    run(&mut client, &tokens, "hello")?;
    run(&mut client, &tokens, "again")?;
    let journal = rig.journal(&clock)?;
    assert!(journal.contains("\"launch_limits\""), "{journal}");
    rig.swap(&mut client)?;
    std::thread::sleep(std::time::Duration::from_millis(2_500));
    client.request("r", "session/resume", json!({"sessionId": tokens}))?;
    let before = rig.asked();
    let ran = run(&mut client, &tokens, "once more")?;
    assert_eq!(
        rig.asked(),
        before,
        "the model was asked past the token limit: {ran}"
    );
    client.request("r", "session/resume", json!({"sessionId": clock}))?;
    let ran = run(&mut client, &clock, "once more")?;
    // A spent clock aborts the run at once and asks only for its last word.
    let stopped = rig.journal(&clock)?.contains("\"stopReason\":\"aborted\"");
    assert!(
        stopped,
        "the rebuilt session ran on past its deadline: {ran}"
    );
    Ok(())
}

/// Dies with a session's scope widening the process's own: `yi acp --scope` with a session that
/// names a wider glob, or one that names a key twice, which only a raw line can.
#[test]
fn a_hosts_scope_holds_against_a_sessions_wider_words() -> TestResult {
    let rig = rig("yi-acp-scope")?;
    let home = rig.dir.join("home");
    let flags = [
        "--model",
        "loop/m1",
        "--here",
        "--confirm",
        "--scope",
        "notes/**",
    ];
    let mut acp = crate::acp_protocol::AcpClient::spawn_in(
        crate::yi_bin::yi_command(&home),
        &rig.root,
        &flags,
    )?;
    acp.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let cwd = rig.root.display().to_string();
    let new = |scope: Value| json!({"cwd": cwd, "_meta": {"yi": {"launch": {"scope": scope}}}});
    let wider = acp.request("w", "session/new", new(json!(["**"])))?;
    let said = wider.last().map(Value::to_string).unwrap_or_default();
    assert!(
        said.contains("is not inside this worker's own --scope notes/**"),
        "{said}"
    );
    let narrower = acp.request("n", "session/new", new(json!(["notes/sub/**"])))?;
    let answer = narrower.last().ok_or("no answer")?;
    assert_eq!(
        answer["result"]["_meta"]["yi"]["launched"], true,
        "{answer}"
    );
    let twice = format!(
        r#"{{"jsonrpc":"2.0","id":"t","method":"session/new","params":{{"cwd":{cwd:?},"cwd":{cwd:?}}}}}"#
    );
    acp.send_line(&twice)?;
    let repeated = acp.read_until(|f| f["id"] == "t")?;
    let said = repeated.last().map(Value::to_string).unwrap_or_default();
    assert!(said.contains("names `cwd` twice"), "{said}");
    acp.finish()
}

type Spawn<'a> =
    Box<dyn Fn(&[&str]) -> Result<crate::acp_protocol::AcpClient, Box<dyn Error>> + 'a>;

/// A private `yi acp` over the rig's stand-in model, with `more` flags.
fn private(rig: &Rig) -> Spawn<'_> {
    Box::new(move |more: &[&str]| {
        let flags = [&["--model", "loop/m1", "--here", "--confirm"][..], more].concat();
        let home = rig.dir.join("home");
        crate::acp_protocol::AcpClient::spawn_in(
            crate::yi_bin::yi_command(&home),
            &rig.root,
            &flags,
        )
    })
}

/// A launcher's reopen of `session`: the run's idle frame, with its turn record, and whether the
/// model was asked.
fn reopened(rig: &Rig, flags: &[&str], session: &str) -> Result<(String, bool), Box<dyn Error>> {
    let mut acp = private(rig)(flags)?;
    acp.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let cwd = rig.root.display().to_string();
    let resume = json!({"sessionId": session, "cwd": cwd, "_meta": {"yi": {"turns": true}}});
    acp.request("r", "session/resume", resume)?;
    let before = rig.asked();
    let ran = crate::acp_protocol::prompt_until_idle(&mut acp, "p", session, "once more")?;
    let asked = rig.asked() > before;
    acp.finish()?;
    Ok((ran.last().map(Value::to_string).unwrap_or_default(), asked))
}

/// Dies with a launcher's reopen ended by a deadline a past launch set: a deadline is per launch,
/// so the reopen runs with the one it names, or none. The journaled instant is in the past.
#[test]
fn a_reopen_runs_with_its_own_deadline_never_a_journaled_past_one() -> TestResult {
    let rig = rig("yi-acp-deadline")?;
    let mut acp = private(&rig)(&[])?;
    acp.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let cwd = rig.root.display().to_string();
    let new = json!({"cwd": cwd, "_meta": {"yi": {"launch": {"deadlineS": 600}}}});
    let made = acp.request("n", "session/new", new)?;
    let session = made
        .last()
        .and_then(|f| f["result"]["sessionId"].as_str())
        .ok_or("no session")?
        .to_owned();
    acp.finish()?;
    // Yesterday's launch: the record's instant moved into the past, every other byte as written.
    for file in rig.sessions()? {
        let text = std::fs::read_to_string(&file)?;
        let mut lines = Vec::new();
        for line in text.lines() {
            let mut entry: Value = serde_json::from_str(line)?;
            if entry["customType"] == "launch_limits" {
                entry["data"]["deadlineMs"] = json!(1);
            }
            lines.push(entry.to_string());
        }
        std::fs::write(&file, lines.join("\n") + "\n")?;
    }
    assert!(
        rig.journal(&session)?.contains(r#""deadlineMs":1"#),
        "the instant was not moved to the past"
    );
    for flags in [&[][..], &["--deadline", "600"][..]] {
        let (_, asked) = reopened(&rig, flags, &session)?;
        let aborted = rig.journal(&session)?.contains(r#""stopReason":"aborted""#);
        assert!(
            asked && !aborted,
            "{flags:?}: the reopen was ended by yesterday's deadline"
        );
    }
    Ok(())
}

/// Dies with a private session's budget lapsing on a reopen that names none, its refusal not
/// saying how to give more, or a reopen's own larger `--tokens` refused.
#[test]
fn a_private_sessions_budget_holds_on_a_reopen_and_a_larger_one_runs() -> TestResult {
    use crate::acp_protocol::{AcpClient, prompt_until_idle};
    let rig = rig("yi-acp-limits")?;
    let home = rig.dir.join("home");
    let spawn = |more: &[&str]| {
        let flags = [&["--model", "loop/m1", "--here", "--confirm"][..], more].concat();
        AcpClient::spawn_in(crate::yi_bin::yi_command(&home), &rig.root, &flags)
    };
    let cwd = rig.root.display().to_string();
    let mut first = spawn(&["--tokens", "1000"])?;
    first.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let made = first.request("n", "session/new", json!({"cwd": cwd}))?;
    let session = made
        .last()
        .and_then(|f| f["result"]["sessionId"].as_str())
        .ok_or("no session")?
        .to_owned();
    prompt_until_idle(&mut first, "p1", &session, "hello")?;
    prompt_until_idle(&mut first, "p2", &session, "again")?;
    first.finish()?;
    let (refused, asked) = reopened(&rig, &[], &session)?;
    assert!(
        !asked,
        "the reopen asked the model past the budget: {refused}"
    );
    let remedy = "it spent its 1000 token limit (--tokens): no tool call or model request past it runs; reopen it with --tokens N (yi-sdk: tokens=N) to give it more";
    assert!(refused.contains(remedy), "{refused}");
    let (raised, asked) = reopened(&rig, &["--tokens", "5000"], &session)?;
    assert!(
        asked,
        "a reopen that gave a larger budget did not run: {raised}"
    );
    Ok(())
}
