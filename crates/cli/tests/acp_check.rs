//! A prompt's `_meta.yi.check` through `yi acp` on the stand-in model: the loop `yi ask --check`
//! runs, held as one turn whose one record says how it ended.
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_runtime::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_types::message::StopReason;

use crate::acp_protocol::AcpClient;
use crate::scratch::Scratch;
use crate::yi_bin::yi_command;

type TestResult = Result<(), Box<dyn Error>>;

/// A scripted reply: a sentence, or one bash command followed by `ran it`.
enum Turn<'a> {
    Say(&'a str),
    Run(&'a str),
}

struct Rig {
    dir: Scratch,
    cassette: String,
    unloading: bool,
}

fn rig(tag: &str, turns: &[Turn<'_>]) -> Result<Rig, Box<dyn Error>> {
    let dir = Scratch::new(&format!("yi-acp-check-{tag}"))?;
    dir.home()?;
    // Invariant: the session's tree sits beside HOME, never around it, as a sandbox expects.
    std::fs::create_dir_all(dir.join("repo"))?;
    let mut lines = Vec::new();
    for (at, turn) in turns.iter().enumerate() {
        let said = |text: &str| faux_assistant_message(vec![faux_text(text)], StopReason::Stop);
        match turn {
            Turn::Say(text) => lines.push(serde_json::to_string(&said(text))?),
            Turn::Run(command) => {
                let args = json!({"command": command}).as_object().cloned();
                let call = faux_tool_call(&format!("c{at}"), "bash", args.ok_or("args")?);
                let asked = faux_assistant_message(vec![call], StopReason::ToolUse);
                lines.push(serde_json::to_string(&asked)?);
                lines.push(serde_json::to_string(&said("ran it"))?);
            }
        }
    }
    let cassette = dir.join("cassette.jsonl");
    std::fs::write(&cassette, lines.join("\n"))?;
    let cassette = cassette.display().to_string();
    Ok(Rig {
        dir,
        cassette,
        unloading: false,
    })
}

impl Rig {
    fn path(&self, name: &str) -> PathBuf {
        self.dir.join("repo").join(name)
    }

    fn open(&self, flags: &[&str]) -> Result<(AcpClient, String), Box<dyn Error>> {
        self.open_with(flags, json!({"yi": {"turns": true}}))
    }

    /// A session opened with `meta` as its `_meta`, as a client's `session/new` sends it.
    fn open_with(
        &self,
        flags: &[&str],
        meta: Value,
    ) -> Result<(AcpClient, String), Box<dyn Error>> {
        let model = [
            &["--model", "faux/faux-1", "--faux", &self.cassette, "--yolo"][..],
            flags,
        ];
        let home = self.dir.join("home");
        let mut command = yi_command(&home);
        if self.unloading {
            command.env(yi_types::IDLE_UNLOAD_VAR, "0");
        }
        let mut client = AcpClient::spawn_in(command, &self.path(""), &model.concat())?;
        client.request("1", "initialize", json!({"protocolVersion": 2}))?;
        let cwd = self.path("").display().to_string();
        let new = client.request("2", "session/new", json!({"cwd": cwd, "_meta": meta}))?;
        let id = new
            .last()
            .and_then(|frame| frame["result"]["sessionId"].as_str());
        Ok((client, id.ok_or("no sessionId")?.to_owned()))
    }
}

fn send_checked(client: &mut AcpClient, session: &str, checks: &[&str]) -> TestResult {
    client.send(&json!({
        "jsonrpc": "2.0", "id": "p", "method": "session/prompt",
        "params": {"sessionId": session, "prompt": [{"type": "text", "text": "go"}],
                   "_meta": {"yi": {"check": checks}}},
    }))
}

/// Every frame through the prompt's end: its refusal, or the idle that ends its turn.
fn checked(
    client: &mut AcpClient,
    session: &str,
    checks: &[&str],
) -> Result<Vec<Value>, Box<dyn Error>> {
    send_checked(client, session, checks)?;
    client.read_until(|frame| (frame["id"] == "p" && frame.get("error").is_some()) || idle(frame))
}

fn idle(frame: &Value) -> bool {
    frame["params"]["update"]["state"] == "idle"
}

fn record(frames: &[Value]) -> Value {
    let last = frames
        .last()
        .map(|frame| frame["params"]["update"]["_meta"]["yi"]["turn"].clone());
    last.unwrap_or_default()
}

fn runs(log: &Path) -> usize {
    std::fs::read_to_string(log).map_or(0, |text| text.lines().count())
}

/// Dies with a re-prompt's run ending the client's turn: an idle before the check went green,
/// or a record per run, reads as an answer the check never passed.
#[test]
fn a_check_red_once_reprompts_once_and_its_one_record_says_green() -> TestResult {
    let rig = rig(
        "green",
        &[Turn::Say("it is done"), Turn::Run("touch done.txt")],
    )?;
    let log = rig.path("runs.log");
    let check = format!("echo run >> {}; test -f done.txt", log.display());
    let (mut client, session) = rig.open(&[])?;
    let frames = checked(&mut client, &session, &[&check])?;
    client.finish()?;
    let idles = frames.iter().filter(|frame| idle(frame)).count();
    let turn = record(&frames);
    assert_eq!(idles, 1, "one turn, one idle: {frames:?}");
    assert_eq!(turn["check"]["kind"], "green", "{turn}");
    assert_eq!(
        (
            turn["check"]["reds"].clone(),
            turn["check"]["reprompts"].clone()
        ),
        (json!(1), json!(1)),
        "{turn}"
    );
    assert_eq!(turn["check"]["cap"], 3, "{turn}");
    assert_eq!(runs(&log), 2, "one red run, one green");
    Ok(())
}

/// Dies with the cap off by one: a check that passes on the run the last re-prompt bought is
/// released red, or one that never passes earns a fifth run.
#[test]
fn a_check_that_never_passes_releases_at_the_cap_and_one_under_it_goes_green() -> TestResult {
    let says = [
        Turn::Say("a"),
        Turn::Say("b"),
        Turn::Say("c"),
        Turn::Say("d"),
        Turn::Say("e"),
    ];
    for (passes_at, kind, reds) in [(4, "green", 3), (5, "cap", 4)] {
        let rig = rig(&format!("cap-{passes_at}"), &says)?;
        let log = rig.path("runs.log");
        let check = format!(
            "echo run >> {log}; test $(wc -l < {log}) -ge {passes_at}",
            log = log.display()
        );
        let (mut client, session) = rig.open(&[])?;
        let frames = checked(&mut client, &session, &[&check])?;
        client.finish()?;
        let turn = record(&frames);
        assert_eq!(turn["check"]["kind"], kind, "{turn}");
        assert_eq!(turn["check"]["reds"], reds, "{turn}");
        assert_eq!(turn["check"]["reprompts"], 3, "{turn}");
        assert_eq!(runs(&log), 4, "no fifth check: {turn}");
    }
    Ok(())
}

/// Dies with an unstartable check met only after the model spent a run: the prompt is refused
/// before anything runs, naming the word that cannot start.
#[test]
fn a_check_that_cannot_start_is_refused_before_any_model_call() -> TestResult {
    let rig = rig("jsut", &[Turn::Run("touch ran.txt")])?;
    let (mut client, session) = rig.open(&[])?;
    let frames = checked(&mut client, &session, &["jsut check"])?;
    client.finish()?;
    let refused = frames
        .last()
        .map(|frame| frame["error"]["message"].to_string());
    assert!(
        refused
            .as_deref()
            .unwrap_or_default()
            .contains("`jsut` is not runnable"),
        "{frames:?}"
    );
    let ran = frames
        .iter()
        .any(|frame| frame["params"]["update"]["state"] == "running");
    assert!(
        !ran && !rig.path("ran.txt").exists(),
        "a run started: {frames:?}"
    );
    Ok(())
}

/// Dies with a cancel during a checked prompt's model run ending the turn before the run
/// stopped: a second idle with an empty record followed, and the next prompt found the session
/// still running. One idle names the prompt, and a plain prompt sent on it runs and answers.
#[test]
fn a_cancel_during_the_checked_run_sends_one_end_after_the_run_stops() -> TestResult {
    let started = |rig: &Rig| rig.path("started");
    let rig = rig("cancel-run", &[Turn::Run("touch started; sleep 5")])?;
    let (mut client, session) = rig.open(&[])?;
    send_checked(&mut client, &session, &["true"])?;
    wait_for(&started(&rig))?;
    client.send(
        &json!({"jsonrpc": "2.0", "id": "c", "method": "session/cancel",
                        "params": {"sessionId": session}}),
    )?;
    let cancelled = client.read_until(idle)?;
    let next = json!({"sessionId": session, "prompt": [{"type": "text", "text": "next"}]});
    client
        .send(&json!({"jsonrpc": "2.0", "id": "n", "method": "session/prompt", "params": next}))?;
    let answered = client.read_until(idle)?;
    client.finish()?;
    let (first, second) = (record(&cancelled), record(&answered));
    assert_eq!(
        (
            first["messageIds"].clone(),
            first["end"].clone(),
            first["check"]["kind"].clone()
        ),
        (json!(["msg_p1"]), json!("aborted"), json!("ended")),
        "{first}"
    );
    assert_eq!(
        (second["messageIds"].clone(), second["kind"].clone()),
        (json!(["msg_p2"]), json!("stop")),
        "{second}"
    );
    Ok(())
}

/// Dies with a cancel that ends the turn but leaves the check, or what it started, running: the
/// check's own pid and its background child are both gone once the turn's record is read.
#[test]
fn a_cancel_mid_check_ends_the_turn_and_leaves_no_process() -> TestResult {
    let rig = rig("cancel", &[Turn::Say("done")])?;
    let pids = rig.path("pids");
    let check = format!(
        "sleep 300 & echo $! >> {pids}; echo $$ >> {pids}; sleep 300",
        pids = pids.display()
    );
    let (mut client, session) = rig.open(&[])?;
    send_checked(&mut client, &session, &[&check])?;
    let started = Instant::now();
    while runs(&pids) < 2 {
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "the check never started"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    client.send(
        &json!({"jsonrpc": "2.0", "id": "c", "method": "session/cancel",
                        "params": {"sessionId": session}}),
    )?;
    let frames = client.read_until(idle)?;
    client.finish()?;
    let turn = record(&frames);
    assert_eq!(turn["check"]["kind"], "ended", "{turn}");
    assert_eq!(
        (turn["end"].clone(), turn["kind"].clone()),
        (json!("aborted"), json!("no_answer")),
        "{turn}"
    );
    let stop = frames
        .last()
        .map(|frame| frame["params"]["update"]["stopReason"].clone());
    assert_eq!(
        stop,
        Some(json!("cancelled")),
        "a cancelled plain turn's stop reason"
    );
    let text = std::fs::read_to_string(&pids)?;
    for pid in text.lines() {
        let gone = Instant::now();
        while alive(pid)? {
            assert!(
                gone.elapsed() < Duration::from_secs(10),
                "pid {pid} outlived the cancel"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    Ok(())
}

/// Incident: on a Linux runner whose pid 1 is `tail`, the killed orphan `sleep` stayed a zombie
/// nobody reaps, and `kill -0` reads a zombie as alive. Where `/proc` exists, state Z is dead.
pub(crate) fn alive(pid: &str) -> Result<bool, Box<dyn Error>> {
    if std::path::Path::new("/proc/self/stat").exists() {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        let state = stat.rsplit_once(')').map(|(_, rest)| rest.trim_start());
        return Ok(state.is_some_and(|state| !state.starts_with('Z')));
    }
    Ok(yi_tools::keyless_command("kill")
        .args(["-0", pid])
        .output()?
        .status
        .success())
}

/// Dies with a check outside the launch wall: under `--deny-read .env --deny-write docs
/// --deny-url` a check reads the walled file, writes the walled folder and reaches the walled
/// host. With no sandbox that holds it, the checked prompt is refused naming the sandbox.
#[test]
fn a_launch_walled_sessions_check_reaches_nothing_its_wall_names() -> TestResult {
    let says = [
        Turn::Say("a"),
        Turn::Say("b"),
        Turn::Say("c"),
        Turn::Say("d"),
    ];
    let rig = rig("walled", &says)?;
    std::fs::create_dir_all(rig.path("docs"))?;
    std::fs::write(rig.path(".env"), "KEY=SECRET\n")?;
    let host = std::net::TcpListener::bind("127.0.0.1:0")?;
    host.set_nonblocking(true)?;
    let url = format!("http://127.0.0.1:{}/", host.local_addr()?.port());
    let curl = format!("curl -s -m 3 --noproxy '*' {url} -o net.txt");
    for walled in [true, false] {
        // Walled, green only when all three were refused; bare, each step runs in turn.
        let (flags, check): (&[&str], String) = match walled {
            true => (
                &[
                    "--deny-read",
                    ".env",
                    "--deny-write",
                    "docs",
                    "--deny-url",
                    &url,
                ],
                format!("! cat .env > leak.txt && ! touch docs/landed && ! {curl}"),
            ),
            false => (
                &[],
                format!("cat .env > leak.txt && touch docs/landed && {curl}; true"),
            ),
        };
        let (mut client, session) = rig.open(flags)?;
        let frames = checked(&mut client, &session, &[&check])?;
        client.finish()?;
        let leaked = std::fs::read_to_string(rig.path("leak.txt")).unwrap_or_default();
        let landed = rig.path("docs/landed").exists();
        let reached = host.accept().is_ok();
        for name in ["leak.txt", "docs/landed", "net.txt"] {
            let _absent = std::fs::remove_file(rig.path(name));
        }
        let said = frames
            .last()
            .map(|frame| frame["error"]["message"].to_string());
        let said = said.unwrap_or_default();
        let refused =
            said.contains("no sandbox") || said.contains("holds files but not the network");
        let green = record(&frames)["check"]["kind"] == "green";
        assert!(
            !walled || refused || green,
            "walled, neither refused nor held: {frames:?}"
        );
        let breached = (leaked.contains("SECRET"), landed, reached);
        assert_eq!(
            breached,
            (!walled, !walled, !walled),
            "walled {walled}: {frames:?}"
        );
    }
    Ok(())
}

/// A checked prompt whose first check blocks until `go` exists, then is red once and green after.
fn blocked(rig: &Rig) -> Result<(String, PathBuf, PathBuf), Box<dyn Error>> {
    let (log, started, go) = (rig.path("runs.log"), rig.path("started"), rig.path("go"));
    let check = format!(
        "echo run >> {log}; [ $(wc -l < {log}) -ge 2 ] && exit 0; touch {started}; \
         while [ ! -e {go} ]; do sleep 0.05; done; exit 1",
        log = log.display(),
        started = started.display(),
        go = go.display()
    );
    Ok((check, started, go))
}

fn wait_for(path: &Path) -> TestResult {
    let begun = Instant::now();
    while !path.exists() {
        assert!(
            begun.elapsed() < Duration::from_secs(60),
            "the check never started"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Dies with a prompt answered by a loop it did not start: a plain prompt sent while the check
/// ran started a run beside it and was answered with the loop's text and check. Every prompt and
/// an idle steer are refused naming the check, and the loop ends green as if none had come.
#[test]
fn every_prompt_sent_while_a_check_runs_is_refused_naming_it() -> TestResult {
    let rig = rig("refused", &[Turn::Say("a"), Turn::Say("b")])?;
    let (check, started, go) = blocked(&rig)?;
    let (mut client, session) = rig.open(&[])?;
    send_checked(&mut client, &session, &[&check])?;
    wait_for(&started)?;
    let text = |text: &str| json!([{"type": "text", "text": text}]);
    let schema = json!({"yi": {"schema": {"type": "object"}}});
    let asks = [
        (
            "o",
            "session/prompt",
            json!({"sessionId": session, "prompt": text("meanwhile")}),
        ),
        (
            "j",
            "session/prompt",
            json!({"sessionId": session, "prompt": text("give n"), "_meta": schema}),
        ),
        (
            "c",
            "session/prompt",
            json!({"sessionId": session, "prompt": text("go"),
                                       "_meta": {"yi": {"check": ["true"]}}}),
        ),
        (
            "q",
            "_yi/queue",
            json!({"sessionId": session, "prompt": text("after")}),
        ),
        (
            "s",
            "_yi/steer",
            json!({"sessionId": session, "text": "and this"}),
        ),
    ];
    let mut said = Vec::new();
    for (id, method, params) in asks {
        let frames = client.request(id, method, params)?;
        let message = frames
            .last()
            .map(|frame| frame["error"]["message"].to_string());
        let message = message.unwrap_or_default();
        // The command text is the launcher's, and another client on the session reads this.
        said.push(
            message.contains("running the check of prompt msg_p1") && !message.contains("echo run"),
        );
    }
    std::fs::write(&go, "")?;
    assert_eq!(
        said, [true; 5],
        "a prompt, a queue or a steer got past the open check"
    );
    let frames = client.read_until(idle)?;
    client.finish()?;
    let turn = record(&frames);
    assert_eq!(turn["check"]["kind"], "green", "{turn}");
    assert_eq!(
        (
            turn["check"]["reprompts"].clone(),
            turn["messageIds"].clone()
        ),
        (json!(1), json!(["msg_p1"])),
        "{turn}"
    );
    Ok(())
}

/// Dies with a checked prompt sharing the session with a queued one: sent while a run ran and
/// a `_yi/queue` prompt waited, its loop held that queued run's end and claimed its id.
#[test]
fn a_checked_prompt_behind_a_queued_one_is_refused_and_the_queue_runs_as_its_own() -> TestResult {
    let rig = rig("queued", &[Turn::Run("sleep 2"), Turn::Say("queued done")])?;
    let (mut client, session) = rig.open(&[])?;
    let text = |text: &str| json!([{"type": "text", "text": text}]);
    let first = json!({"sessionId": session, "prompt": text("first")});
    client
        .send(&json!({"jsonrpc": "2.0", "id": "f", "method": "session/prompt", "params": first}))?;
    let update = |frame: &Value| frame["params"]["update"].clone();
    client.read_until(|frame| {
        update(frame)["sessionUpdate"] == "tool_call_update"
            && update(frame)["status"] == "in_progress"
    })?;
    client.request(
        "q",
        "_yi/queue",
        json!({"sessionId": session, "prompt": text("after")}),
    )?;
    let refused = checked(&mut client, &session, &["true"])?;
    let said = refused
        .last()
        .map(|frame| frame["error"]["message"].to_string());
    let mut ids = Vec::new();
    while ids.len() < 2 {
        let frames = client.read_until(idle)?;
        ids.push(record(&frames)["messageIds"].clone());
    }
    client.finish()?;
    assert!(
        said.unwrap_or_default().contains("has prompts waiting"),
        "{refused:?}"
    );
    assert_eq!(ids, [json!(["msg_p1"]), json!(["msg_p2"])]);
    Ok(())
}

/// Dies with a re-prompt run that spends past a `--tokens` root's limit: the first answer is
/// kept past it, the re-prompt makes no model call, and the record says `lease_spent`.
#[test]
fn a_checked_prompt_past_its_token_limit_ends_the_loop_lease_spent() -> TestResult {
    let rig = rig("tokens", &[Turn::Say("a")])?;
    let mut answer = serde_json::to_value(faux_assistant_message(
        vec![faux_text("done")],
        StopReason::Stop,
    ))?;
    answer["usage"]["input"] = 50.into();
    answer["usage"]["output"] = 50.into();
    answer["usage"]["totalTokens"] = 100.into();
    std::fs::write(&rig.cassette, serde_json::to_string(&answer)?)?;
    let (mut client, session) = rig.open(&["--tokens", "99"])?;
    let frames = checked(&mut client, &session, &["false"])?;
    client.finish()?;
    let turn = record(&frames);
    let check = &turn["check"];
    assert_eq!(
        (
            turn["kind"].clone(),
            check["kind"].clone(),
            check["reds"].clone(),
            check["reprompts"].clone()
        ),
        (json!("lease_spent"), json!("ended"), json!(1), json!(1)),
        "{turn}"
    );
    Ok(())
}

/// Dies with a session evicted mid-check: idle while its check ran, it was unloaded as another
/// session loaded and its client read a cancel it never sent.
#[test]
fn a_session_checking_a_prompt_is_never_the_one_evicted() -> TestResult {
    let rig = Rig {
        unloading: true,
        ..rig("pinned", &[Turn::Say("a"), Turn::Say("b")])?
    };
    let (check, started, go) = blocked(&rig)?;
    let (mut client, session) = rig.open(&[])?;
    send_checked(&mut client, &session, &[&check])?;
    wait_for(&started)?;
    let cwd = rig.path("").display().to_string();
    client.request("new", "session/new", json!({"cwd": cwd}))?;
    let loaded = crate::acp_protocol::attached(&mut client, "list")?;
    std::fs::write(&go, "")?;
    assert!(loaded.contains(&session), "evicted mid-check: {loaded:?}");
    let frames = client.read_until(idle)?;
    client.finish()?;
    assert_eq!(record(&frames)["check"]["kind"], "green");
    Ok(())
}

/// Dies with one malformed `check` resetting the whole `_meta.yi`: a null dropped the prompt's
/// schema, so no answer came back. Null and an empty list run unchecked; a wrong type is refused.
#[test]
fn a_malformed_check_loses_no_other_meta_word() -> TestResult {
    let says = [Turn::Say(r#"{"n": 3}"#), Turn::Say(r#"{"n": 3}"#)];
    let rig = rig("lenient", &says)?;
    let schema = json!({"type": "object", "required": ["n"]});
    let (mut client, session) = rig.open_with(&[], json!({"yi": {"turns": true, "check": 5}}))?;
    for (at, check) in [Value::Null, json!([])].into_iter().enumerate() {
        let params = json!({"sessionId": session, "prompt": [{"type": "text", "text": "go"}],
                            "_meta": {"yi": {"schema": schema, "check": check}}});
        client.send(&json!({"jsonrpc": "2.0", "id": format!("p{at}"), "method": "session/prompt", "params": params}))?;
        let frames = client.read_until(idle)?;
        let turn = record(&frames);
        assert_eq!(
            (turn["answer"].clone(), turn.get("check")),
            (json!({"n": 3}), None),
            "{check}: {turn}"
        );
    }
    let params = json!({"sessionId": session, "prompt": [{"type": "text", "text": "go"}],
                        "_meta": {"yi": {"schema": schema, "check": "cargo test"}}});
    let refused = client.request("w", "session/prompt", params)?;
    client.finish()?;
    let said = refused
        .last()
        .map(|frame| frame["error"]["message"].to_string());
    assert!(
        said.unwrap_or_default()
            .contains("takes a list of commands"),
        "{refused:?}"
    );
    Ok(())
}

/// Dies with a record sent to a client that never asked for one: a checked prompt's idle then
/// carried `_meta.yi.turn` all the same.
#[test]
fn a_client_that_asked_for_no_records_gets_none_for_a_checked_prompt() -> TestResult {
    let rig = rig("unasked", &[Turn::Say("done")])?;
    let (mut client, session) = rig.open_with(&[], json!({}))?;
    let frames = checked(&mut client, &session, &["true"])?;
    client.finish()?;
    let idles = frames.iter().filter(|frame| idle(frame)).count();
    assert_eq!((idles, record(&frames)), (1, Value::Null), "{frames:?}");
    Ok(())
}

/// Dies with a caller told only the failure's header: the record's evidence carries what the
/// command printed, and the model read the whole of it.
#[test]
fn a_red_checks_record_says_what_failed() -> TestResult {
    let says = [
        Turn::Say("a"),
        Turn::Say("b"),
        Turn::Say("c"),
        Turn::Say("d"),
    ];
    let rig = rig("evidence", &says)?;
    let (mut client, session) = rig.open(&[])?;
    let frames = checked(
        &mut client,
        &session,
        &["printf 'error[E%s]: mismatched types\\n' 0308; false"],
    )?;
    client.finish()?;
    let turn = record(&frames);
    let evidence = turn["check"]["evidence"].as_str().unwrap_or_default();
    assert!(
        evidence.contains("error[E0308]: mismatched types"),
        "{turn}"
    );
    Ok(())
}
