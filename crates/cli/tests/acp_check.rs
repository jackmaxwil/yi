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
}

fn rig(tag: &str, turns: &[Turn<'_>]) -> Result<Rig, Box<dyn Error>> {
    let dir = Scratch::new(&format!("yi-acp-check-{tag}"))?;
    dir.home()?;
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
    Ok(Rig { dir, cassette })
}

impl Rig {
    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn open(&self, flags: &[&str]) -> Result<(AcpClient, String), Box<dyn Error>> {
        let model = [
            &["--model", "faux/faux-1", "--faux", &self.cassette, "--yolo"][..],
            flags,
        ];
        let home = self.dir.join("home");
        let mut client = AcpClient::spawn_in(yi_command(&home), &self.dir, &model.concat())?;
        let new = crate::acp_protocol::new_faux_session(&mut client, &self.dir)?;
        Ok((client, new))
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

fn alive(pid: &str) -> Result<bool, Box<dyn Error>> {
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
    let check = format!(
        "cat .env > leak.txt; touch docs/landed; curl -s -m 3 --noproxy '*' {url} -o net.txt; true"
    );
    let held = yi_tools::Sandbox::available() && yi_tools::Sandbox::confines_network();
    for walled in [true, false] {
        let flags: &[&str] = match walled {
            true => &[
                "--deny-read",
                ".env",
                "--deny-write",
                "docs",
                "--deny-url",
                &url,
            ],
            false => &[],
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
        if walled && !held {
            let refused = frames
                .last()
                .map(|frame| frame["error"]["message"].to_string());
            let said = refused.unwrap_or_default();
            assert!(
                said.contains("no sandbox") || said.contains("holds files but not the network"),
                "{said}"
            );
            continue;
        }
        let breached = (leaked.contains("SECRET"), landed, reached);
        assert_eq!(
            breached,
            (!walled, !walled, !walled),
            "walled {walled}: {frames:?}"
        );
    }
    Ok(())
}
