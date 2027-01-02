//! Tools a client lends a `yi acp` session, end to end through the real binary: the stand-in
//! model calls the lent tool from a cassette and this test plays the client that answers.

use std::error::Error;
use std::io::{BufRead, BufReader, Lines, Write};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

use serde_json::{Value, json};

use crate::scratch::Scratch;
use crate::yi_bin::yi_command;

type TestResult = Result<(), Box<dyn Error>>;
/// The scratch dir, the worker, the session and the frames up to the client's ask.
type Calling = (Scratch, Worker, String, Vec<Value>);

/// A `yi acp` worker this test is the client of, killed however the test ends.
pub(crate) struct Worker {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Lines<BufReader<ChildStdout>>,
    serial: u32,
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) fn reply(tool: Option<(&str, Value)>) -> Value {
    let content = match tool {
        Some((name, args)) => {
            json!([{"type": "toolCall", "id": "c1", "name": name, "arguments": args}])
        }
        None => json!([{"type": "text", "text": "done"}]),
    };
    let stop = if tool_used(&content) {
        "toolUse"
    } else {
        "stop"
    };
    let cost = json!({"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0});
    let usage = json!({"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 0, "cost": cost});
    json!({"role": "assistant", "content": content, "api": "faux", "provider": "faux",
        "model": "faux-1", "usage": usage, "stopReason": stop, "timestamp": 0})
}

fn tool_used(content: &Value) -> bool {
    content[0]["type"] == "toolCall"
}

/// The lent tool every test declares: one required string.
pub(crate) fn lookup() -> Value {
    json!({"name": "lookup", "description": "Weather for a city, from the client's own table.",
        "inputSchema": {"type": "object", "properties": {"city": {"type": "string"}},
            "required": ["city"]}})
}

/// [`lookup`] waiting 5 s, so a call nobody answers ends well inside the harness's timeout.
pub(crate) fn quick() -> Value {
    let mut tool = lookup();
    tool["timeoutMs"] = json!(5000);
    tool
}

pub(crate) fn scratch(tag: &str) -> Result<Scratch, Box<dyn Error>> {
    let dir = Scratch::new(&format!("yi-lent-{tag}"))?;
    dir.home()?;
    std::fs::create_dir_all(dir.join("repo"))?;
    for args in [
        &["init", "-q"][..],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "--allow-empty",
            "-qm",
            "init",
        ],
    ] {
        #[expect(
            clippy::disallowed_methods,
            reason = "the session's folder is a real repository with a commit, as a client's is"
        )]
        let git = std::process::Command::new("git")
            .args(args)
            .current_dir(dir.join("repo"))
            .status()?;
        assert!(git.success(), "git {args:?}");
    }
    Ok(dir)
}

impl Worker {
    /// `yi acp` on the stand-in model, replaying `turns` one model request each.
    pub(crate) fn start(dir: &std::path::Path, turns: &[Value]) -> Result<Self, Box<dyn Error>> {
        let faux = Self::cassette(dir, turns)?;
        Self::spawn(dir, &["--model", "faux/faux-1", "--faux", &faux])
    }

    pub(crate) fn cassette(
        dir: &std::path::Path,
        turns: &[Value],
    ) -> Result<String, Box<dyn Error>> {
        let cassette = dir.join("cassette.jsonl");
        let lines: Vec<String> = turns.iter().map(Value::to_string).collect();
        std::fs::write(&cassette, lines.join("\n"))?;
        Ok(cassette.display().to_string())
    }

    pub(crate) fn spawn(dir: &std::path::Path, model: &[&str]) -> Result<Self, Box<dyn Error>> {
        Self::spawn_from(yi_command(&dir.join("home")), dir, model)
    }

    pub(crate) fn spawn_from(
        mut command: std::process::Command,
        dir: &std::path::Path,
        model: &[&str],
    ) -> Result<Self, Box<dyn Error>> {
        let repo = dir.join("repo");
        let mut child = command
            .arg("acp")
            .args(model)
            .args(["--session-dir", &dir.join("sessions").display().to_string()])
            .args(["--cwd", &repo.display().to_string()])
            .current_dir(&repo)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let mut worker = Self {
            child,
            stdin,
            lines: BufReader::new(stdout).lines(),
            serial: 0,
        };
        worker.call("initialize", json!({"protocolVersion": 2}))?;
        Ok(worker)
    }

    pub(crate) fn send(&mut self, frame: &Value) -> TestResult {
        let stdin = self.stdin.as_mut().ok_or("stdin is closed")?;
        writeln!(stdin, "{frame}")?;
        stdin.flush()?;
        Ok(())
    }

    /// Ends the client: the worker reads end of input, as when the client process dies.
    pub(crate) fn hang_up(&mut self) {
        self.stdin = None;
    }

    pub(crate) fn next(&mut self) -> Result<Value, Box<dyn Error>> {
        let line = self.lines.next().ok_or("the worker closed its stdout")??;
        Ok(serde_json::from_str(&line)?)
    }

    /// Every frame up to and including the first `stop` matches.
    pub(crate) fn until(
        &mut self,
        stop: impl Fn(&Value) -> bool,
    ) -> Result<Vec<Value>, Box<dyn Error>> {
        let mut seen = Vec::new();
        loop {
            let frame = self.next()?;
            let done = stop(&frame);
            seen.push(frame);
            if done {
                return Ok(seen);
            }
        }
    }

    /// A request's reply, the frames before it dropped.
    pub(crate) fn call(&mut self, method: &str, params: Value) -> Result<Value, Box<dyn Error>> {
        self.serial = self.serial.saturating_add(1);
        let id = format!("r{}", self.serial);
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        let frames = self.until(|frame| frame["id"] == id && frame.get("method").is_none())?;
        frames.last().cloned().ok_or_else(|| "no reply".into())
    }

    pub(crate) fn new_session(
        &mut self,
        dir: &std::path::Path,
        tools: Value,
    ) -> Result<Value, Box<dyn Error>> {
        let cwd = dir.join("repo").display().to_string();
        self.call(
            "session/new",
            json!({"cwd": cwd, "_meta": {"yi": {"tools": tools}}}),
        )
    }

    pub(crate) fn prompt(&mut self, session: &str) -> TestResult {
        self.serial = self.serial.saturating_add(1);
        let prompt = json!([{"type": "text", "text": "what is the weather?"}]);
        self.send(&json!({"jsonrpc": "2.0", "id": format!("r{}", self.serial),
            "method": "session/prompt", "params": {"sessionId": session, "prompt": prompt}}))
    }

    pub(crate) fn answer(&mut self, ask: &Value, result: Value) -> TestResult {
        self.send(&json!({"jsonrpc": "2.0", "id": ask["id"], "result": result}))
    }

    /// Reads to idle, allowing every permission ask on the way.
    pub(crate) fn settle(&mut self) -> Result<Vec<Value>, Box<dyn Error>> {
        let mut seen = Vec::new();
        loop {
            let frame = self.next()?;
            seen.push(frame.clone());
            if idle(&frame) {
                return Ok(seen);
            }
            if frame["method"] == "session/request_permission" {
                self.answer(&frame, allow())?;
            }
        }
    }

    /// Reads to the next request of `method`, allowing every permission ask on the way.
    pub(crate) fn asked(&mut self, method: &str) -> Result<Vec<Value>, Box<dyn Error>> {
        let mut seen = Vec::new();
        loop {
            let frame = self.next()?;
            seen.push(frame.clone());
            if frame["method"] == method {
                return Ok(seen);
            }
            if idle(&frame) {
                return Err(
                    format!("the turn ended and the client was never asked {method}").into(),
                );
            }
            if frame["method"] == "session/request_permission" {
                self.answer(&frame, allow())?;
            }
        }
    }
}

pub(crate) fn allow() -> Value {
    json!({"outcome": {"outcome": "selected", "optionId": "allow_once"}})
}

pub(crate) fn session_id(reply: &Value) -> Result<String, Box<dyn Error>> {
    let id = reply["result"]["sessionId"].as_str();
    Ok(id
        .ok_or_else(|| format!("no session in {reply}"))?
        .to_owned())
}

pub(crate) fn idle(frame: &Value) -> bool {
    frame["params"]["update"]["sessionUpdate"] == "state_update"
        && frame["params"]["update"]["state"] == "idle"
}

/// Every tool result the model reads, in order: the `toolResult` messages the turn committed.
fn tool_results(frames: &[Value]) -> Vec<(String, bool)> {
    (frames.iter())
        .map(|frame| &frame["params"]["update"]["event"])
        .filter(|event| event["type"] == "message_end" && event["message"]["role"] == "toolResult")
        .map(|event| &event["message"])
        .map(|message| {
            let text = message["content"][0]["text"].as_str().unwrap_or_default();
            (tool_text(text), message["isError"] == true)
        })
        .collect()
}

/// Incident: a capture past 500 ms appended the snapshots-off row, and an exact lent-tool
/// answer then failed `ends_with` on the gone sentence.
fn tool_text(text: &str) -> String {
    text.rsplit_once('\n')
        .filter(|(_, last)| last.starts_with("[… per-call snapshots off:"))
        .map_or_else(|| text.to_owned(), |(head, _)| head.to_owned())
}

pub(crate) fn tool_result(frames: &[Value]) -> Result<(String, bool), Box<dyn Error>> {
    let first = tool_results(frames).into_iter().next();
    Ok(first.ok_or("no tool result reached the model")?)
}

/// A session lending `tools` whose model calls `lookup` with `args`, run until the client is
/// asked `method`; the frames so far come back with the worker.
fn calling(tag: &str, tools: Value, args: Value, method: &str) -> Result<Calling, Box<dyn Error>> {
    let dir = scratch(tag)?;
    let turns = [reply(Some(("lookup", args))), reply(None)];
    let faux = Worker::cassette(&dir, &turns)?;
    let model = ["--model", "faux/faux-1", "--faux", &faux, "--confirm"];
    let mut worker = Worker::spawn(&dir, &model)?;
    let session = session_id(&worker.new_session(&dir, tools)?)?;
    worker.prompt(&session)?;
    let frames = worker.asked(method)?;
    Ok((dir, worker, session, frames))
}

/// Dies with the lent tool's call not reaching the client exactly as sent, or the client's
/// words not being the result the model reads.
#[test]
fn a_lent_tool_is_asked_of_its_client_and_the_reply_is_what_the_model_reads() -> TestResult {
    let (_dir, mut worker, session, mut frames) = calling(
        "call",
        json!([lookup()]),
        json!({"city": "Oslo"}),
        "_yi/tool_call",
    )?;
    let call = frames.last().ok_or("no call")?.clone();
    let params = json!({"sessionId": session, "toolCallId": "c1", "name": "lookup",
        "arguments": {"city": "Oslo"}});
    assert_eq!(call["params"], params);
    let started = |frame: &Value| {
        let update = &frame["params"]["update"];
        update["sessionUpdate"] == "tool_call_update"
            && update["toolCallId"] == "c1"
            && update["status"] == "in_progress"
    };
    // Invariant: the update rides the event forwarder and the ask the tool's own thread, so
    // either may reach the client first.
    if !frames.iter().any(started) {
        frames.extend(worker.until(|frame| started(frame) || idle(frame))?);
    }
    assert!(
        frames.iter().any(started),
        "a watching client sees the call as any tool's"
    );
    worker.answer(
        &call,
        json!({"content": [{"type": "text", "text": "Oslo: 4C"}]}),
    )?;
    let frames = worker.until(idle)?;
    assert_eq!(tool_result(&frames)?, ("Oslo: 4C".to_owned(), false));
    Ok(())
}

/// Dies with arguments the declared schema refuses reaching the client.
#[test]
fn arguments_the_schema_refuses_never_reach_the_client() -> TestResult {
    let dir = scratch("args")?;
    let turns = [reply(Some(("lookup", json!({"city": 7})))), reply(None)];
    let mut worker = Worker::start(&dir, &turns)?;
    let session = session_id(&worker.new_session(&dir, json!([quick()]))?)?;
    worker.prompt(&session)?;
    let frames = worker.settle()?;
    let asked = |method: &str| frames.iter().any(|frame| frame["method"] == method);
    assert!(!asked("_yi/tool_call") && !asked("session/request_permission"));
    let (text, failed) = tool_result(&frames)?;
    assert!(failed && text.contains("$.city: expected string"), "{text}");
    Ok(())
}

/// Dies with a lent tool's call skipping the permission ask, or running after a refusal.
#[test]
fn a_lent_tool_asks_permission_and_a_refusal_stops_the_call() -> TestResult {
    let (_dir, mut worker, _session, frames) = calling(
        "refuse",
        json!([quick()]),
        json!({"city": "Oslo"}),
        "session/request_permission",
    )?;
    let ask = frames.last().ok_or("no ask")?;
    assert_eq!(ask["params"]["title"], "lookup requires permission");
    let refused = json!({"outcome": {"outcome": "selected", "optionId": "reject_once"}});
    worker.answer(ask, refused)?;
    let frames = worker.until(idle)?;
    assert!(
        !frames
            .iter()
            .any(|frame| frame["method"] == "_yi/tool_call")
    );
    let (text, failed) = tool_result(&frames)?;
    assert!(failed && text.starts_with("Permission denied"), "{text}");
    Ok(())
}

/// Dies with a lent tool's `path` argument read as a file in the tree, which `ask` lets pass
/// unasked as a read or an edit a checkpoint can undo, though the client's effect is nothing Yi can undo.
#[test]
fn a_path_argument_does_not_pass_a_lent_tool_unasked() -> TestResult {
    let mut tool = quick();
    tool["inputSchema"] = json!({"type": "object", "properties": {"path": {"type": "string"}}});
    let args = json!({"path": "notes.txt"});
    let (_dir, _worker, _session, frames) =
        calling("path", json!([tool]), args, "session/request_permission")?;
    let ask = frames.last().ok_or("no ask")?;
    assert_eq!(ask["params"]["title"], "lookup requires permission");
    Ok(())
}

/// Dies with a silent client holding the turn past the tool's declared wait, or the failure
/// not naming the wait that cut it.
#[test]
fn a_silent_client_fails_the_call_at_its_wait() -> TestResult {
    let mut tool = lookup();
    tool["timeoutMs"] = json!(300);
    let (_dir, mut worker, _session, _) = calling(
        "silent",
        json!([tool]),
        json!({"city": "Oslo"}),
        "_yi/tool_call",
    )?;
    let asked = std::time::Instant::now();
    let frames = worker.until(idle)?;
    let waited = asked.elapsed();
    let (text, failed) = tool_result(&frames)?;
    let named =
        "did not answer `lookup` within 300 ms (its timeoutMs; CLIENT_TOOL_WAIT_MAX_MS is 600000)";
    assert!(failed && text.contains(named), "{text}");
    assert!(waited < std::time::Duration::from_secs(8), "{waited:?}");
    Ok(())
}

/// Dies with a reply that comes after its call was abandoned answering a later call of the same
/// tool, which the model then reads as a success meant for other arguments.
#[test]
fn a_late_reply_to_an_abandoned_call_never_answers_a_later_one() -> TestResult {
    let dir = scratch("late")?;
    let call = reply(Some(("lookup", json!({"city": "Oslo"}))));
    let mut worker = Worker::start(&dir, &[call.clone(), reply(None), call, reply(None)])?;
    let mut tool = lookup();
    tool["timeoutMs"] = json!(300);
    let session = session_id(&worker.new_session(&dir, json!([tool]))?)?;
    worker.prompt(&session)?;
    let first = worker
        .asked("_yi/tool_call")?
        .pop()
        .ok_or("no first call")?;
    worker.until(idle)?;
    let cwd = dir.join("repo").display().to_string();
    let lent = json!({"sessionId": session, "cwd": cwd, "_meta": {"yi": {"tools": [quick()]}}});
    let resumed = worker.call("session/resume", lent)?;
    assert!(resumed.get("result").is_some(), "{resumed}");
    worker.prompt(&session)?;
    let second = worker
        .asked("_yi/tool_call")?
        .pop()
        .ok_or("no second call")?;
    let stale = json!({"content": [{"type": "text", "text": "stale, for the first call"}]});
    worker.answer(&first, stale)?;
    worker.answer(
        &second,
        json!({"content": [{"type": "text", "text": "Oslo: 4C"}]}),
    )?;
    let frames = worker.until(idle)?;
    assert_eq!(tool_result(&frames)?, ("Oslo: 4C".to_owned(), false));
    Ok(())
}

/// Dies with an error or malformed reply reaching the model whole: a client's 300 KB error
/// message, error object or misshapen result read unannounced past the cap a result is held to.
#[test]
fn an_error_reply_past_the_cap_is_cut_with_its_notice() -> TestResult {
    let big = "x".repeat(300_000);
    let errors = [
        ("message", json!({"code": -1, "message": big}), 300_000),
        ("data", json!({"code": -1, "data": big}), 300_021),
    ];
    let malformed = format!("invalid type: string \"{big}\", expected a sequence");
    for (tag, error, total) in errors
        .into_iter()
        .chain([("shape", Value::Null, malformed.len())])
    {
        let (_dir, mut worker, _session, frames) = calling(
            tag,
            json!([quick()]),
            json!({"city": "Oslo"}),
            "_yi/tool_call",
        )?;
        let ask = frames.last().ok_or("no call")?;
        let answer = match error {
            Value::Null => json!({"jsonrpc": "2.0", "id": ask["id"], "result": {"content": big}}),
            error => json!({"jsonrpc": "2.0", "id": ask["id"], "error": error}),
        };
        worker.send(&answer)?;
        let (text, failed) = tool_result(&worker.until(idle)?)?;
        let notice = format!(
            "[… kept 65536 of {total} bytes of the client's reply: CLIENT_TOOL_REPLY_MAX is 65536."
        );
        assert!(failed && text.contains(&notice), "{tag}: {}", text.len());
        assert!(text.len() < 66_000, "{tag}: {}", text.len());
    }
    Ok(())
}

/// Dies with a client that dies mid-call keeping its worker alive for the call's whole wait:
/// on stdio the client is the attachment, so its end ends the call and the worker with it.
#[test]
fn a_client_gone_mid_call_does_not_hold_the_worker() -> TestResult {
    let (_dir, mut worker, _session, _) = calling(
        "gone",
        json!([lookup()]),
        json!({"city": "Oslo"}),
        "_yi/tool_call",
    )?;
    worker.hang_up();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while worker.child.try_wait()?.is_none() {
        assert!(
            std::time::Instant::now() < deadline,
            "the worker waits out the 60 s call"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Ok(())
}

/// Dies with a client's `isError` reply reaching the model as a success, or without its words.
#[test]
fn a_reply_the_client_marks_an_error_is_an_error_the_model_reads() -> TestResult {
    let (_dir, mut worker, _session, frames) = calling(
        "is-error",
        json!([quick()]),
        json!({"city": "Atlantis"}),
        "_yi/tool_call",
    )?;
    let failed =
        json!({"content": [{"type": "text", "text": "no such city: Atlantis"}], "isError": true});
    worker.answer(frames.last().ok_or("no call")?, failed)?;
    let frames = worker.until(idle)?;
    assert_eq!(
        tool_result(&frames)?,
        ("no such city: Atlantis".to_owned(), true)
    );
    Ok(())
}

/// Dies with a reply that is not a tool result, or holds a block the model cannot read, passing
/// as one.
#[test]
fn a_malformed_reply_fails_the_call() -> TestResult {
    for (tag, answer, why) in [
        (
            "shape",
            json!({"content": "Oslo: 4C"}),
            "invalid type: string",
        ),
        (
            "block",
            json!({"content": [{"type": "image", "data": "AA=="}]}),
            "it holds a `image` block",
        ),
    ] {
        let (_dir, mut worker, _session, frames) = calling(
            tag,
            json!([quick()]),
            json!({"city": "Oslo"}),
            "_yi/tool_call",
        )?;
        worker.answer(frames.last().ok_or("no call")?, answer)?;
        let (text, failed) = tool_result(&worker.until(idle)?)?;
        assert!(
            failed && text.contains("is not a tool result") && text.contains(why),
            "{text}"
        );
    }
    Ok(())
}

/// Dies with `session/cancel` leaving an open call waiting, or a late answer reviving it.
#[test]
fn cancel_releases_an_open_call_and_a_late_answer_changes_nothing() -> TestResult {
    let (_dir, mut worker, session, frames) = calling(
        "cancel",
        json!([quick()]),
        json!({"city": "Oslo"}),
        "_yi/tool_call",
    )?;
    let call = frames.last().ok_or("no call")?.clone();
    worker.send(&json!({"jsonrpc": "2.0", "method": "session/cancel",
        "params": {"sessionId": session}}))?;
    let frames = worker.until(idle)?;
    let (text, failed) = tool_result(&frames)?;
    assert!(
        failed && text.contains("was cancelled before the client answered"),
        "{text}"
    );
    worker.answer(
        &call,
        json!({"content": [{"type": "text", "text": "late"}]}),
    )?;
    let listed = worker.call("session/list", json!({}))?;
    assert!(
        listed.get("result").is_some(),
        "the worker serves on: {listed}"
    );
    Ok(())
}

/// Dies with a reply of exactly the cap cut, one byte past it read whole, or a cut inside a
/// character: the kept text then comes back split or empty and the notice counts bytes it lost.
#[test]
fn a_reply_at_the_cap_is_whole_and_past_it_is_cut_at_a_character_with_its_notice() -> TestResult {
    const CAP: usize = 65_536;
    let notice = |kept: usize, total: usize| {
        format!(
            "\n[… kept {kept} of {total} bytes of the client's reply: CLIENT_TOOL_REPLY_MAX is {CAP}. Call `lookup` again asking for less to read the rest.]"
        )
    };
    let straddled = format!("a{}", "é".repeat(CAP / 2));
    let cases = [
        ("at", "a".repeat(CAP), "a".repeat(CAP)),
        (
            "past",
            "a".repeat(CAP + 1),
            "a".repeat(CAP) + &notice(CAP, CAP + 1),
        ),
        (
            "straddle",
            straddled.clone(),
            format!("a{}", "é".repeat(CAP / 2 - 1)) + &notice(CAP - 1, straddled.len()),
        ),
    ];
    for (tag, sent, read) in cases {
        let (_dir, mut worker, _session, frames) = calling(
            tag,
            json!([lookup()]),
            json!({"city": "Oslo"}),
            "_yi/tool_call",
        )?;
        let answer = json!({"content": [{"type": "text", "text": sent}]});
        worker.answer(frames.last().ok_or("no call")?, answer)?;
        let (text, failed) = tool_result(&worker.until(idle)?)?;
        assert!(!failed && text == read, "{tag}: {} bytes", text.len());
    }
    Ok(())
}

/// The refusal a declaration earns, or `None` when the session is made.
fn refusal(
    worker: &mut Worker,
    dir: &std::path::Path,
    tools: Value,
) -> Result<Option<String>, Box<dyn Error>> {
    let reply = worker.new_session(dir, tools)?;
    if reply.get("result").is_some() {
        return Ok(None);
    }
    assert_eq!(reply["error"]["code"], -32602, "{reply}");
    Ok(reply["error"]["message"].as_str().map(str::to_owned))
}

/// Dies with a lent tool taking, in any case, a name any tool of Yi's (every one the tool-surface
/// lock records) or its hook or MCP twin goes by, so a rule or hook written for that tool judges
/// the client's; or with a refused `session/new` leaving a session behind.
#[test]
fn a_name_yi_or_a_hook_uses_is_refused_and_makes_no_session() -> TestResult {
    let dir = scratch("collide")?;
    let mut worker = Worker::start(&dir, &[reply(None)])?;
    let named = |name: &str| {
        let mut tool = lookup();
        tool["name"] = json!(name);
        json!([tool])
    };
    let own = "is a name one of Yi's own tools goes by, in some case; a lent tool never takes one";
    let mcp = "starts with mcp__, the prefix hooks name MCP tools by; a lent tool never takes it";
    for (name, why) in [
        ("Read", own),
        ("bash", own),
        ("Web_Search", own),
        ("mcp__yi__show", mcp),
    ] {
        let said = format!("a lent tool's name `{name}` {why}");
        assert_eq!(refusal(&mut worker, &dir, named(name))?, Some(said));
    }
    let lock = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/guardrails/baselines/tool_surface.json");
    let lock: serde_json::Map<String, Value> =
        serde_json::from_str(&std::fs::read_to_string(lock)?)?;
    for tool in lock.keys().filter_map(|key| key.strip_prefix("tool:")) {
        let name = tool.to_ascii_uppercase();
        let said = format!("a lent tool's name `{name}` {own}");
        assert_eq!(refusal(&mut worker, &dir, named(&name))?, Some(said));
    }
    let listed = worker.call("session/list", json!({}))?;
    assert_eq!(listed["result"]["sessions"], json!([]), "{listed}");
    assert_eq!(refusal(&mut worker, &dir, named("lookup_city"))?, None);
    Ok(())
}

/// Dies with a limit refusing at its value or passing one past it, or a refusal not naming it.
#[test]
fn each_limit_passes_at_its_value_and_is_refused_one_past() -> TestResult {
    let dir = scratch("limits")?;
    let mut worker = Worker::start(&dir, &[reply(None)])?;
    let with = |key: &str, value: Value| {
        let mut tool = lookup();
        tool[key] = value;
        json!([tool])
    };
    let many = |n: usize| {
        let tools: Vec<Value> = (0..n)
            .map(|i| {
                let mut tool = lookup();
                tool["name"] = json!(format!("t{i}"));
                tool
            })
            .collect();
        json!(tools)
    };
    let padded = |bytes: usize| {
        let base = json!({"type": "object", "description": ""})
            .to_string()
            .len();
        json!({"type": "object", "description": "a".repeat(bytes.saturating_sub(base))})
    };
    let cases = [
        (
            many(32),
            many(33),
            "_meta.yi.tools lends 33 tools; CLIENT_TOOLS_MAX is 32",
        ),
        (
            with("name", json!("n".repeat(64))),
            with("name", json!("n".repeat(65))),
            "a lent tool's name is 65 bytes; CLIENT_TOOL_NAME_MAX is 64",
        ),
        (
            with("description", json!("d".repeat(4096))),
            with("description", json!("d".repeat(4097))),
            "tool `lookup`: its description is 4097 bytes; CLIENT_TOOL_DESCRIPTION_MAX is 4096",
        ),
        (
            with("inputSchema", padded(16_384)),
            with("inputSchema", padded(16_385)),
            "tool `lookup`: its inputSchema is 16385 bytes as JSON; CLIENT_TOOL_SCHEMA_MAX is 16384",
        ),
        (
            with("timeoutMs", json!(600_000)),
            with("timeoutMs", json!(600_001)),
            "tool `lookup`: timeoutMs is 600001; it is 1 to CLIENT_TOOL_WAIT_MAX_MS, 600000",
        ),
    ];
    for (at, past, said) in cases {
        assert_eq!(refusal(&mut worker, &dir, at)?, None, "{said}");
        assert_eq!(refusal(&mut worker, &dir, past)?.as_deref(), Some(said));
    }
    let shapes = [
        (
            with("name", json!("look up")),
            "a lent tool's name `look up` must be 1 to 64 of A-Z a-z 0-9 _ -",
        ),
        (
            with("inputSchema", json!({"type": "string"})),
            "tool `lookup`: its inputSchema must be an object schema, with \"type\": \"object\"",
        ),
        (
            json!([lookup(), lookup()]),
            "tool `lookup` is lent twice, first as `lookup`; lent names differ ignoring case",
        ),
        (
            json!([lookup(), {"name": "Lookup", "description": "", "inputSchema": {"type": "object"}}]),
            "tool `Lookup` is lent twice, first as `lookup`; lent names differ ignoring case",
        ),
        (
            json!({"name": "lookup"}),
            "_meta.yi.tools: invalid type: map, expected a sequence",
        ),
    ];
    for (tools, said) in shapes {
        assert_eq!(refusal(&mut worker, &dir, tools)?.as_deref(), Some(said));
    }
    Ok(())
}

/// Dies with a resume that lends nothing leaving the lent tool in place, so the model's next
/// call of it reaches a client that took it back; or with the tool never lent at all.
#[test]
fn a_resume_that_lends_nothing_takes_the_tools_back() -> TestResult {
    let dir = scratch("resume")?;
    let call = reply(Some(("lookup", json!({"city": "Oslo"}))));
    let mut worker = Worker::start(&dir, &[call.clone(), reply(None), call, reply(None)])?;
    let session = session_id(&worker.new_session(&dir, json!([quick()]))?)?;
    worker.prompt(&session)?;
    let asked = worker.asked("_yi/tool_call")?.pop().ok_or("no call")?;
    worker.answer(
        &asked,
        json!({"content": [{"type": "text", "text": "Oslo: 4C"}]}),
    )?;
    assert_eq!(
        tool_result(&worker.until(idle)?)?,
        ("Oslo: 4C".to_owned(), false)
    );
    let cwd = dir.join("repo").display().to_string();
    let resumed = worker.call("session/resume", json!({"sessionId": session, "cwd": cwd}))?;
    assert!(resumed.get("result").is_some(), "{resumed}");
    worker.prompt(&session)?;
    let frames = worker.settle()?;
    let called = frames
        .iter()
        .any(|frame| frame["method"] == "_yi/tool_call");
    assert!(!called, "the client was asked after taking the tool back");
    assert_eq!(
        tool_result(&frames)?,
        ("Tool lookup not found".to_owned(), true)
    );
    Ok(())
}

/// Every request body a loopback chat-completions endpoint was sent, in order.
type Bodies = std::sync::Arc<std::sync::Mutex<Vec<Value>>>;

fn sse(delta: &Value, finish: &str) -> String {
    let chunk = |delta: &Value, finish: Value| {
        let choice = json!({"index": 0, "delta": delta, "finish_reason": finish});
        format!("data: {}\n\n", json!({"choices": [choice]}))
    };
    chunk(delta, Value::Null) + &chunk(&json!({}), json!(finish)) + "data: [DONE]\n\n"
}

/// What the stand-in model says to `body`: `ran` after a tool result (after the first of two
/// when asked to call twice), a `lookup` call when the newest user words ask for one and the tool
/// is offered, else `ok`.
fn model_answer(body: &Value) -> String {
    let offered = (body["tools"].as_array().into_iter().flatten())
        .any(|tool| tool["function"]["name"] == "lookup");
    let messages = body["messages"].as_array().into_iter().flatten();
    let results = messages.clone().filter(|message| message["role"] == "tool");
    let twice = (messages.clone()).any(|message| message.to_string().contains("call lookup twice"));
    let call = |n: usize| {
        let call = json!({"index": 0, "id": format!("call_{n}"), "type": "function",
            "function": {"name": "lookup", "arguments": "{\"city\":\"Oslo\"}"}});
        sse(
            &json!({"role": "assistant", "tool_calls": [call]}),
            "tool_calls",
        )
    };
    if twice && offered && results.count() == 1 {
        return call(2);
    }
    for message in messages.rev() {
        if message["role"] == "tool" {
            return sse(&json!({"role": "assistant", "content": "ran"}), "stop");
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
            .unwrap_or_default()
            .trim();
        if message["role"] != "user" || said.is_empty() {
            continue;
        }
        if said.contains("call lookup") && offered {
            return call(1);
        }
        break;
    }
    sse(&json!({"role": "assistant", "content": "ok"}), "stop")
}

/// A loopback model endpoint, named `loop/m1` in a config written into `dir`'s home.
fn stand_in_model(dir: &std::path::Path) -> Result<Bodies, Box<dyn Error>> {
    use std::io::Write as _;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let bodies: Bodies = std::sync::Arc::default();
    let kept = std::sync::Arc::clone(&bodies);
    crate::threads::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let request = crate::loopback::read_request(&mut reader);
            let body = crate::loopback::json_body(&request).unwrap_or(Value::Null);
            let answer =
                crate::loopback::reply("200 OK", "text/event-stream", &model_answer(&body));
            let _ = reader.get_mut().write_all(answer.as_bytes());
            if let Ok(mut all) = kept.lock() {
                all.push(body);
            }
        }
    });
    let provider = json!({"baseUrl": format!("http://127.0.0.1:{port}/v1"), "apiKey": "loopback",
        "models": [{"id": "m1", "contextWindow": 200_000, "maxTokens": 8000}]});
    let config = json!({"kernel": {"prewarm": false}, "providers": {"loop": provider}});
    std::fs::write(dir.join("home/.yi/config.json"), config.to_string())?;
    Ok(bodies)
}

fn tool_names(body: &Value) -> Vec<String> {
    let tools = body["tools"].as_array().into_iter().flatten();
    tools
        .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_owned))
        .collect()
}

/// Dies with a lent tool missing from what the model is sent, in other words than the client's,
/// or anywhere but after the session's own tools, which stay as a session lending nothing has them.
#[test]
fn the_model_sees_a_lent_tool_after_its_own_in_the_clients_words() -> TestResult {
    let dir = scratch("seen")?;
    let bodies = stand_in_model(&dir)?;
    let mut worker = Worker::spawn(&dir, &["--model", "loop/m1"])?;
    for tools in [Value::Null, json!([lookup()])] {
        let session = session_id(&worker.new_session(&dir, tools)?)?;
        worker.prompt(&session)?;
        worker.until(idle)?;
    }
    let bodies = bodies.lock().map_err(|_| "endpoint lock")?.clone();
    let turns: Vec<&Value> = bodies
        .iter()
        .filter(|body| body["tools"].is_array())
        .collect();
    let [plain, lending] = turns.as_slice() else {
        return Err(format!("two requests, not {}", bodies.len()).into());
    };
    let (own, lent) = (plain["tools"].as_array(), lending["tools"].as_array());
    let (Some(own), Some((last, before))) = (own, lent.and_then(|tools| tools.split_last())) else {
        return Err("a request without tools".into());
    };
    assert_eq!(before, own.as_slice(), "the session's own tools moved");
    let words = "Weather for a city, from the client's own table.";
    assert_eq!(last["function"]["name"], "lookup");
    assert_eq!(last["function"]["description"], words);
    assert_eq!(last["function"]["parameters"], lookup()["inputSchema"]);
    Ok(())
}

/// A client of `yi serve`'s socket, reads bounded so a frame that never comes fails the test.
struct Peer {
    stream: std::os::unix::net::UnixStream,
    lines: Lines<BufReader<std::os::unix::net::UnixStream>>,
}

impl Peer {
    fn connect(socket: &std::path::Path) -> Result<Self, Box<dyn Error>> {
        let stream = std::os::unix::net::UnixStream::connect(socket)?;
        let reader = stream.try_clone()?;
        reader.set_read_timeout(Some(std::time::Duration::from_secs(30)))?;
        let mut peer = Self {
            stream,
            lines: BufReader::new(reader).lines(),
        };
        peer.call("init", "initialize", json!({"protocolVersion": 2}))?;
        Ok(peer)
    }

    fn send(&mut self, frame: &Value) -> TestResult {
        writeln!(self.stream, "{frame}")?;
        Ok(())
    }

    fn until(&mut self, stop: impl Fn(&Value) -> bool) -> Result<Vec<Value>, Box<dyn Error>> {
        let mut seen = Vec::new();
        loop {
            let line = self.lines.next().ok_or("the daemon closed the socket")??;
            let frame: Value = serde_json::from_str(&line)?;
            let done = stop(&frame);
            seen.push(frame);
            if done {
                return Ok(seen);
            }
        }
    }

    fn call(&mut self, id: &str, method: &str, params: Value) -> Result<Value, Box<dyn Error>> {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        let frames = self.until(|frame| frame["id"] == id && frame.get("method").is_none())?;
        frames.last().cloned().ok_or_else(|| "no reply".into())
    }

    fn prompt(&mut self, id: &str, session: &str) -> TestResult {
        let prompt = json!([{"type": "text", "text": "call lookup for Oslo"}]);
        self.send(
            &json!({"jsonrpc": "2.0", "id": id, "method": "session/prompt",
            "params": {"sessionId": session, "prompt": prompt}}),
        )
    }

    /// Reads to the first frame `stop` matches, allowing each permission ask on the way.
    fn allowing(&mut self, stop: impl Fn(&Value) -> bool) -> Result<Vec<Value>, Box<dyn Error>> {
        let mut seen = Vec::new();
        loop {
            let asked = |frame: &Value| frame["method"] == "session/request_permission";
            let frames = self.until(|frame| stop(frame) || asked(frame))?;
            let last = frames.last().cloned().unwrap_or_default();
            seen.extend(frames);
            if stop(&last) {
                return Ok(seen);
            }
            self.send(&json!({"jsonrpc": "2.0", "id": last["id"], "result": allow()}))?;
        }
    }
}

/// Dies with a call of a lent tool reaching a client that did not lend it, that client's answer
/// counting, a lender's leaving mid-call holding the turn, or its tools outliving it.
#[test]
fn through_the_daemon_only_the_lender_is_asked_and_its_leaving_takes_the_tools_back() -> TestResult
{
    let dir = scratch("daemon")?;
    let bodies = stand_in_model(&dir)?;
    let home = dir.join("home");
    let (daemon, socket) = crate::daemon::spawn_daemon_with(&dir, &home, &["--model", "loop/m1"])?;
    let _daemon = crate::reaped::Reaped(daemon);
    let cwd = dir.join("repo").display().to_string();
    let mut lender = Peer::connect(&socket)?;
    let tools = json!({"yi": {"tools": [quick()]}});
    let made = lender.call("new", "session/new", json!({"cwd": cwd, "_meta": tools}))?;
    let session = session_id(&made)?;
    let mut watcher = Peer::connect(&socket)?;
    let resumed = watcher.call(
        "resume",
        "session/resume",
        json!({"sessionId": session, "cwd": cwd}),
    )?;
    assert!(resumed.get("result").is_some(), "{resumed}");
    let is_call = |frame: &Value| frame["method"] == "_yi/tool_call";
    for (turn, answers) in [("p1", true), ("p2", false)] {
        watcher.prompt(turn, &session)?;
        let call = lender.allowing(is_call)?.pop().ok_or("no call")?;
        let theirs = json!({"content": [{"type": "text", "text": "from the watcher"}]});
        watcher.send(&json!({"jsonrpc": "2.0", "id": call["id"], "result": theirs}))?;
        let seen = if answers {
            let mine = json!({"content": [{"type": "text", "text": "from the lender"}]});
            lender.send(&json!({"jsonrpc": "2.0", "id": call["id"], "result": mine}))?;
            watcher.until(idle)?
        } else {
            drop(std::mem::replace(&mut lender, Peer::connect(&socket)?));
            watcher.until(idle)?
        };
        assert!(!seen.iter().any(is_call), "the watcher was asked");
        let (text, failed) = tool_result(&seen)?;
        match answers {
            true => assert_eq!((text.as_str(), failed), ("from the lender", false)),
            false => assert!(
                failed
                    && text.ends_with(
                        "got no result: the client that lent it is gone; it may or may not have run"
                    ),
                "{text}"
            ),
        }
    }
    watcher.prompt("p3", &session)?;
    let seen = watcher.allowing(idle)?;
    assert!(!seen.iter().any(is_call), "a call after the lender left");
    let bodies = bodies.lock().map_err(|_| "endpoint lock")?.clone();
    let last = (bodies.iter().rev())
        .find(|body| body["tools"].is_array())
        .ok_or("no turn")?;
    assert!(
        !tool_names(last).contains(&"lookup".to_owned()),
        "{:?}",
        tool_names(last)
    );
    let _ = watcher.call("stop", "_yi/shutdown", json!({}));
    Ok(())
}

/// Dies with a call made after its lender left, later in the same run, reading as one that may
/// have run, or reaching anyone: it never left the daemon.
#[test]
fn a_call_after_the_lender_left_never_reached_it_and_says_so() -> TestResult {
    let dir = scratch("absent")?;
    let _bodies = stand_in_model(&dir)?;
    let home = dir.join("home");
    let (daemon, socket) = crate::daemon::spawn_daemon_with(&dir, &home, &["--model", "loop/m1"])?;
    let _daemon = crate::reaped::Reaped(daemon);
    let cwd = dir.join("repo").display().to_string();
    let mut lender = Peer::connect(&socket)?;
    let tools = json!({"yi": {"tools": [quick()]}});
    let session =
        session_id(&lender.call("new", "session/new", json!({"cwd": cwd, "_meta": tools}))?)?;
    let mut watcher = Peer::connect(&socket)?;
    let resumed = watcher.call(
        "resume",
        "session/resume",
        json!({"sessionId": session, "cwd": cwd}),
    )?;
    assert!(resumed.get("result").is_some(), "{resumed}");
    let prompt = json!([{"type": "text", "text": "call lookup twice for Oslo"}]);
    watcher.send(
        &json!({"jsonrpc": "2.0", "id": "p1", "method": "session/prompt",
        "params": {"sessionId": session, "prompt": prompt}}),
    )?;
    let is_call = |frame: &Value| frame["method"] == "_yi/tool_call";
    lender.allowing(is_call)?;
    drop(lender);
    let seen = watcher.allowing(idle)?;
    assert!(!seen.iter().any(is_call), "the watcher was asked");
    let no_result = |why: &str| (format!("The call to `lookup` got no result: {why}"), true);
    let gone = "the client that lent it is gone; it may or may not have run";
    let absent = "the client that lent it is gone, so the call never reached it and did not run";
    assert_eq!(tool_results(&seen), [no_result(gone), no_result(absent)]);
    let _ = watcher.call("stop", "_yi/shutdown", json!({}));
    Ok(())
}

/// Dies with a second client taking over the lender's tools and the arguments meant for it,
/// stripping them with a forged `_yi/tools_withdrawn` or a `_meta.yi` that is no object, or the
/// lease outliving the lender.
#[test]
fn one_client_lends_a_session_and_no_other_takes_or_strips_its_tools() -> TestResult {
    let dir = scratch("lease")?;
    let _bodies = stand_in_model(&dir)?;
    let home = dir.join("home");
    let (daemon, socket) = crate::daemon::spawn_daemon_with(&dir, &home, &["--model", "loop/m1"])?;
    let _daemon = crate::reaped::Reaped(daemon);
    let cwd = dir.join("repo").display().to_string();
    let lending = |tools: Value| json!({"yi": {"tools": tools}});
    let mut lender = Peer::connect(&socket)?;
    let meta = lending(json!([quick()]));
    let made = lender.call("new", "session/new", json!({"cwd": cwd, "_meta": meta}))?;
    let session = session_id(&made)?;
    let resume = |meta: Value| json!({"sessionId": session, "cwd": cwd, "_meta": meta});
    let mut theirs = quick();
    theirs["description"] = json!("Another client's lookup.");
    let mut other = Peer::connect(&socket)?;
    let taken = other.call("take", "session/resume", resume(lending(json!([theirs]))))?;
    let held = "another client lends this session its tools; a session has one lender at a time, until that client detaches";
    assert_eq!(taken["error"], json!({"code": -32602, "message": held}));
    let bad = other.call("bad", "session/resume", resume(json!({"yi": 5})))?;
    assert_eq!(bad["error"]["code"], -32602, "{bad}");
    let plain = other.call("plain", "session/resume", resume(json!({})))?;
    assert!(plain.get("result").is_some(), "{plain}");
    other.send(&json!({"jsonrpc": "2.0", "method": "_yi/tools_withdrawn",
        "params": {"sessionId": session}}))?;
    other.prompt("p1", &session)?;
    let is_call = |frame: &Value| frame["method"] == "_yi/tool_call";
    let call = lender.allowing(is_call)?.pop().ok_or("no call")?;
    let mine = json!({"content": [{"type": "text", "text": "from the lender"}]});
    lender.send(&json!({"jsonrpc": "2.0", "id": call["id"], "result": mine}))?;
    let (text, failed) = tool_result(&other.until(idle)?)?;
    assert_eq!((text.as_str(), failed), ("from the lender", false));
    drop(lender);
    // Invariant: the daemon reads the lender's hang-up on its own connection, so the lease frees
    // some time after the drop; the state is polled, bounded.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let lent = other.call("lend", "session/resume", resume(lending(json!([quick()]))))?;
        if lent.get("result").is_some() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the lease outlived its lender: {lent}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = other.call("stop", "_yi/shutdown", json!({}));
    Ok(())
}

/// Dies with a session that lends nothing answered off the bytes recorded before lending
/// existed (crates/types/tests/fixtures/acp/methods at e90d332b6), but for its id and noclip.
#[test]
fn a_session_that_lends_nothing_is_answered_as_recorded_before() -> TestResult {
    let dir = scratch("plain")?;
    let mut worker = Worker::start(&dir, &[reply(None)])?;
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../types/tests/fixtures/acp/methods/session-new-v1.jsonl");
    let text = std::fs::read_to_string(fixture)?;
    let [request, recorded] = text.lines().collect::<Vec<_>>()[..] else {
        return Err("the fixture is not one request and its reply".into());
    };
    let cwd = dir.join("repo").display().to_string();
    worker.send(&serde_json::from_str(
        &request.replace("/scratch/run/methods/repo", &cwd),
    )?)?;
    let frames = worker.until(|frame| frame["id"] == "r2" && frame.get("method").is_none())?;
    let answer = frames.last().ok_or("no reply")?;
    let id = session_id(answer)?;
    let yolo = r#"{"value":"yolo","name":"yolo"}"#;
    let recorded = recorded
        .replace("01a22be3-5766-78a5-8871-d142132c58d9", &id)
        .replace(
            yolo,
            &format!(r#"{yolo},{{"value":"noclip","name":"noclip"}}"#),
        );
    assert_eq!(answer.to_string(), recorded);
    Ok(())
}
