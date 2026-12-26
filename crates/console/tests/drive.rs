//! Drive-mode tests: the real console loop against an in-process fixture
//! daemon speaking ordered, scripted ACP over a scratch unix socket.

use std::error::Error;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_console::model::{RemoteHome, SidebarMode};
use yi_console::{ConsoleOptions, DriveOptions, parse_script, run_headless};
use yi_types::event::{AgentEvent, AssistantMessageEvent};
use yi_types::message::{AgentMessage, Content, StopReason, Usage, UserContent};
use yi_types::plan::doc::{AgentId, Todo, TodoLabel, TodoState};
use yi_types::todo::{PhaseName, TodoList, TodoPhase};

use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;
type Responder = fn(&Value) -> Vec<Value>;

pub(crate) enum Step {
    /// Wait for a request whose method matches; reply with the responder's
    /// frames. Non-matching requests get a generic empty reply.
    Expect(&'static str, Responder),
    /// Push notifications/requests without waiting for anything.
    Push(fn() -> Vec<Value>),
    /// Drop the connection.
    Close,
    /// Wait for the client to reconnect.
    Accept,
    /// Drop the connection and the socket file, so every re-dial fails and the link stays down.
    Gone,
    /// Wait for the console's answer to a worker request; its outcome must be this one.
    Outcome(&'static str),
}

/// The HOME a drive run expands `~` from; nextest gives each test its own process.
fn drive_home() -> PathBuf {
    std::env::temp_dir().join(format!("yi-console-home-{}", std::process::id()))
}

/// Incident: a long test name in this dir put the socket past macOS's 104-byte `sun_path`, and
/// the console reported `connect: path must be shorte` instead of the run under test.
fn scratch_socket() -> std::io::Result<(Scratch, PathBuf)> {
    let dir = Scratch::new("yi-console")?;
    let socket = dir.unix_socket("sock");
    Ok((dir, socket))
}

fn write_frame(stream: &mut UnixStream, frame: &Value) -> Result<(), String> {
    let mut payload = frame.to_string().into_bytes();
    payload.push(b'\n');
    stream
        .write_all(&payload)
        .map_err(|error| format!("fixture write: {error}"))
}

fn id_of(frame: &Value) -> Value {
    frame.get("id").cloned().unwrap_or(Value::Null)
}

fn ok(frame: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id_of(frame), "result": result})
}

fn generic_reply(frame: &Value) -> Option<Value> {
    let id = frame.get("id")?;
    let method = frame.get("method").and_then(Value::as_str).unwrap_or("");
    let result = if method == "session/list" {
        json!({"sessions": []})
    } else {
        json!({})
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

fn update(session: &str, update: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {"sessionId": session, "update": update},
    })
}

fn assistant(text: &str) -> AgentMessage {
    AgentMessage::Assistant {
        content: vec![Content::Text {
            text: text.to_owned(),
            text_signature: None,
        }],
        api: "faux".to_owned(),
        provider: "faux".to_owned(),
        model: "faux-1".to_owned(),
        response_model: None,
        response_id: None,
        diagnostics: None,
        usage: Usage::zero(),
        stop_reason: StopReason::Stop,
        raw_stop_reason: None,
        end_turn: None,
        deferred: None,
        error_message: None,
        timestamp: 0,
    }
}

fn user_message(text: &str) -> AgentMessage {
    AgentMessage::user_input(UserContent::Text(text.to_owned()), 0)
}

fn entry(id: &str, parent: Option<&str>, seq: u64, message: &AgentMessage) -> Value {
    json!({"type": "message", "id": id, "message": message, "parentId": parent,
           "seq": seq, "timestamp": seq})
}

/// The branch verbatim, the way the worker sends it on a resume.
fn replay(session: &str, entries: &[Value], from: u64, name: Option<&str>) -> Value {
    let leaf = entries.last().and_then(|entry| entry["id"].as_str());
    update(
        session,
        json!({"sessionUpdate": "_yi/replay", "entries": entries, "from": from,
               "replayedTo": from + entries.len() as u64, "leafId": leaf, "name": name,
               "goal": null, "contextWindow": 128000}),
    )
}

fn event(session: &str, seq: u64, event: &AgentEvent) -> Value {
    update(
        session,
        json!({"sessionUpdate": "_yi/event", "event": event, "seq": seq}),
    )
}

/// An assistant message as the runtime streams it: start, one delta, end.
fn stream(session: &str, seq: u64, reply: &AgentMessage) -> Vec<Value> {
    let text = match reply {
        AgentMessage::Assistant { content, .. } => content
            .iter()
            .filter_map(|block| match block {
                Content::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<String>(),
        _ => String::new(),
    };
    vec![
        event(
            session,
            seq,
            &AgentEvent::MessageStart {
                message: assistant(""),
            },
        ),
        event(
            session,
            seq + 1,
            &AgentEvent::MessageUpdate {
                assistant_message_event: AssistantMessageEvent::TextDelta {
                    content_index: 0,
                    delta: text,
                },
            },
        ),
        event(
            session,
            seq + 2,
            &AgentEvent::MessageEnd {
                message: reply.clone(),
            },
        ),
    ]
}

/// One whole turn: running, the prompt, the reply, idle.
fn turn(session: &str, seq: u64, prompt: &str, reply: &AgentMessage) -> Vec<Value> {
    let mut frames = vec![
        update(
            session,
            json!({"sessionUpdate": "state_update", "state": "running"}),
        ),
        event(session, seq, &AgentEvent::AgentStart),
        event(
            session,
            seq + 1,
            &AgentEvent::MessageStart {
                message: user_message(prompt),
            },
        ),
    ];
    frames.extend(stream(session, seq + 2, reply));
    frames.push(event(
        session,
        seq + 5,
        &AgentEvent::AgentEnd {
            messages: Vec::new(),
            reason: None,
        },
    ));
    frames.push(update(
        session,
        json!({"sessionUpdate": "state_update", "state": "idle"}),
    ));
    frames
}

/// `extra` is Yi's own fields, which ride `_meta.yi` beside the name.
fn session_result(frame: &Value, session: &str, name: Option<&str>, extra: Value) -> Value {
    let mut yi = json!({"name": name});
    if let (Some(map), Some(more)) = (yi.as_object_mut(), extra.as_object()) {
        for (key, value) in more {
            map.insert(key.clone(), value.clone());
        }
    }
    ok(
        frame,
        json!({
            "sessionId": session,
            "configOptions": [
                {"configId": "model", "name": "Model", "type": "select",
                 "currentValue": "faux/faux-1", "options": []},
                {"configId": "thought_level", "name": "Thinking level", "type": "select",
                 "currentValue": "medium", "options": []},
            ],
            "_meta": {"yi": yi},
        }),
    )
}

fn read_request(reader: &mut BufReader<UnixStream>) -> Option<Value> {
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader.read_line(&mut line).ok()?;
        if read == 0 {
            return None;
        }
        if line.trim().is_empty() {
            continue;
        }
        return serde_json::from_str(&line).ok();
    }
}

fn fixture_loop(listener: &UnixListener, script: Vec<Step>) -> Result<(), String> {
    let accept = |listener: &UnixListener| -> Result<(UnixStream, BufReader<UnixStream>), String> {
        let stream = listener
            .accept()
            .map_err(|error| format!("fixture accept: {error}"))?
            .0;
        let reader = BufReader::new(
            stream
                .try_clone()
                .map_err(|error| format!("fixture clone: {error}"))?,
        );
        Ok((stream, reader))
    };
    let (mut stream, mut reader) = accept(listener)?;
    for step in script {
        match step {
            Step::Expect(method, respond) => loop {
                let Some(frame) = read_request(&mut reader) else {
                    return Err(format!("connection ended while expecting {method}"));
                };
                let got = frame.get("method").and_then(Value::as_str).unwrap_or("");
                if got == method || (method == "<response>" && got.is_empty()) {
                    for reply in respond(&frame) {
                        write_frame(&mut stream, &reply)?;
                    }
                    break;
                }
                if let Some(reply) = generic_reply(&frame) {
                    write_frame(&mut stream, &reply)?;
                }
            },
            Step::Push(frames) => {
                for frame in frames() {
                    write_frame(&mut stream, &frame)?;
                }
            }
            Step::Close => {
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
            Step::Accept => {
                (stream, reader) = accept(listener)?;
            }
            Step::Outcome(want) => loop {
                let Some(frame) = read_request(&mut reader) else {
                    return Err(format!(
                        "connection ended before the console answered {want}"
                    ));
                };
                if frame.get("method").is_some() {
                    if let Some(reply) = generic_reply(&frame) {
                        write_frame(&mut stream, &reply)?;
                    }
                    continue;
                }
                let got = frame
                    .pointer("/result/outcome/outcome")
                    .and_then(Value::as_str);
                if got == Some(want) {
                    break;
                }
                return Err(format!("the console answered {got:?}, wanted {want}"));
            },
            Step::Gone => {
                let _ = stream.shutdown(std::net::Shutdown::Both);
                if let Some(path) = listener
                    .local_addr()
                    .ok()
                    .and_then(|a| a.as_pathname().map(PathBuf::from))
                {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
    }
    // Keep the socket open until the console detaches, answering stragglers
    // generically so a slow teardown never wedges.
    while let Some(frame) = read_request(&mut reader) {
        if let Some(reply) = generic_reply(&frame) {
            write_frame(&mut stream, &reply)?;
        }
    }
    Ok(())
}

/// Incident: bound inside the thread, the socket lost the race to a console that dialled
/// first, and the join then waited on an accept until nextest killed the test at 60s.
fn spawn_fixture(socket: PathBuf, script: Vec<Step>) -> JoinHandle<Result<(), String>> {
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).map_err(|error| format!("fixture bind: {error}"));
    std::thread::spawn(move || fixture_loop(&listener?, script))
}

fn init_reply(frame: &Value) -> Vec<Value> {
    vec![ok(
        frame,
        json!({
            "protocolVersion": 2,
            "info": {"name": "yi", "version": "test"},
            "capabilities": {"session": {"delete": {}}},
            "authMethods": [],
        }),
    )]
}

/// A daemon a `_yi/*` revision ahead of this console.
fn newer_daemon_reply(frame: &Value) -> Vec<Value> {
    let mut reply = init_reply(frame);
    if let Some(result) = reply.first_mut().and_then(|frame| frame.get_mut("result")) {
        result["_meta"] = json!({"yi": {"version": "9.0.0", "revisions": [2]}});
    }
    reply
}

/// Dies with a console that goes on to list and resume sessions on a daemon it cannot speak: the
/// status row refuses it by both versions and names the command that updates this console.
#[test]
fn a_daemon_a_revision_ahead_is_refused_by_name() -> TestResult {
    let frame = run_frames_sized(
        "revision",
        vec![Step::Expect("initialize", newer_daemon_reply)],
        "wait-frame 5000 run `yi update` here\nquit\n",
        SidebarMode::Full,
        (160, 30),
    )?;
    let row = frame
        .lines()
        .find(|row| row.contains("refused:"))
        .unwrap_or_default();
    let said = "refused: the client's yi 0.1.0 speaks _yi revisions [1], the daemon's yi 9.0.0 \
                speaks [2]: run `yi update` here";
    assert!(row.contains(said), "{frame}");
    Ok(())
}

pub(crate) fn run(name: &str, fixture: Vec<Step>, script: &str) -> TestResult {
    run_with(name, fixture, script, false)
}

fn run_with(name: &str, fixture: Vec<Step>, script: &str, autostart: bool) -> TestResult {
    run_sidebar(name, fixture, script, autostart, SidebarMode::Full)
}

/// Runs with a frame dump and hands back the last frame, for assertions a substring
/// cannot make.
fn run_frames(name: &str, fixture: Vec<Step>, script: &str) -> Result<String, Box<dyn Error>> {
    run_frames_with(name, fixture, script, SidebarMode::Full, 100)
}

fn run_frames_with(
    name: &str,
    fixture: Vec<Step>,
    script: &str,
    sidebar: SidebarMode,
    width: u16,
) -> Result<String, Box<dyn Error>> {
    run_frames_sized(name, fixture, script, sidebar, (width, 30))
}

fn run_frames_sized(
    name: &str,
    fixture: Vec<Step>,
    script: &str,
    sidebar: SidebarMode,
    size: (u16, u16),
) -> Result<String, Box<dyn Error>> {
    let dir = Scratch::new(&format!("yi-console-frames-{name}"))?;
    run_opts(
        name,
        Some(fixture),
        script,
        false,
        sidebar,
        Some(dir.to_path_buf()),
        size,
    )?;
    last_frame(&dir)
}

fn run_frames_ordered(
    name: &str,
    fixture: Vec<Step>,
    script: &str,
    project_order: Vec<String>,
) -> Result<String, Box<dyn Error>> {
    let dir = Scratch::new(&format!("yi-console-frames-{name}"))?;
    run_console(
        name,
        Some(fixture),
        script,
        (
            false,
            SidebarMode::Full,
            Vec::new(),
            yi_types::config::FollowMode::Page,
        ),
        (project_order, None),
        Some(dir.to_path_buf()),
        (100, 30),
    )?;
    last_frame(&dir)
}

fn last_frame(dir: &std::path::Path) -> Result<String, Box<dyn Error>> {
    let mut names: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    names.sort();
    let last = names.last().ok_or("no frames were dumped")?;
    Ok(std::fs::read_to_string(last)?)
}
fn assert_composer_above_hint(frame: &str, height: u16, expected: u16, case: &str) -> TestResult {
    let rows: Vec<&str> = frame.lines().collect();
    assert_eq!(
        rows.len(),
        usize::from(height),
        "{case}: frame height\n{frame}"
    );
    let bottom = rows
        .iter()
        .rposition(|row| row.contains('╰') && row.contains('╯'));
    assert_eq!(
        bottom,
        Some(usize::from(expected)),
        "{case}: composer bottom is not above the hint row\n{frame}"
    );
    assert!(
        rows.last()
            .is_some_and(|row| row.contains("command palette")),
        "{case}: last row is not the hint bar\n{frame}"
    );
    Ok(())
}

fn new_session_steps() -> Vec<Step> {
    vec![
        Step::Expect("initialize", init_reply),
        Step::Expect("session/list", two_session_list),
        Step::Expect("session/list", empty_list),
        Step::Expect("session/new", new_session_reply),
    ]
}

fn new_session_script(lines: usize, action: &str) -> String {
    let mut script =
        String::from("wait-frame 5000 command palette\nkey alt-n\nwait-frame 5000 s-new\n");
    script.push_str(action);
    for line in 1..=lines {
        script.push_str(&format!("type line {line}\n"));
        if line < lines {
            script.push_str("key shift-enter\n");
        }
    }
    script.push_str("quit\n");
    script
}

fn check_new_session(height: u16, sidebar: SidebarMode, lines: usize) -> TestResult {
    let case = format!("new-{height}-{sidebar:?}-{lines}");
    let frame = run_frames_sized(
        &case,
        new_session_steps(),
        &new_session_script(lines, ""),
        sidebar,
        (120, height),
    )?;
    assert_composer_above_hint(&frame, height, height.saturating_sub(2), &case)
}
#[test]
fn a_new_console_session_advertises_the_show_tool() -> TestResult {
    run(
        "new-shows",
        new_session_steps(),
        "wait-frame 5000 command palette\nkey alt-n\nwait-frame 5000 s-new\nquit\n",
    )
}

#[test]
fn composer_stays_above_hint_for_new_sessions() -> TestResult {
    for height in [24, 40, 60] {
        for sidebar in [SidebarMode::Full, SidebarMode::Rail] {
            for lines in [1, 6] {
                check_new_session(height, sidebar, lines)?;
            }
        }
    }
    Ok(())
}

fn resume_blank(frame: &Value) -> Vec<Value> {
    resume_with(frame, &[])
}

fn ready_marker(sidebar: SidebarMode) -> &'static str {
    match sidebar {
        SidebarMode::Full => "s-alpha",
        SidebarMode::Rail => "1 SA",
        SidebarMode::Hidden => "s-alpha",
    }
}

#[test]
fn composer_stays_above_hint_for_empty_sessions() -> TestResult {
    for sidebar in [SidebarMode::Full, SidebarMode::Rail] {
        let case = format!("empty-{sidebar:?}");
        let marker = ready_marker(sidebar);
        let script =
            format!("wait-frame 5000 {marker}\nkey enter\nwait-frame 5000 0.0% / 128K\nquit\n");
        let frame = run_frames_sized(
            &case,
            replayed_session(resume_blank),
            &script,
            sidebar,
            (120, 40),
        )
        .map_err(|error| format!("{case}: {error}"))?;
        assert_composer_above_hint(&frame, 40, 38, &case)?;
    }
    Ok(())
}

fn resume_three_messages(frame: &Value) -> Vec<Value> {
    resume_with(
        frame,
        &[
            entry("m1", None, 1, &user_message("first prompt")),
            entry("m2", Some("m1"), 2, &assistant("first answer")),
            entry("m3", Some("m2"), 3, &user_message("third message")),
        ],
    )
}

fn resume_two_hundred_rows(frame: &Value) -> Vec<Value> {
    let text: String = (0..200)
        .map(|row| format!("transcript row {row}\n"))
        .collect();
    resume_with(frame, &[entry("long", None, 1, &assistant(&text))])
}

#[test]
fn composer_stays_above_hint_for_short_and_long_transcripts() -> TestResult {
    for (name, resume, marker) in [
        ("three", resume_three_messages as Responder, "third message"),
        (
            "two-hundred",
            resume_two_hundred_rows as Responder,
            "transcript row 199",
        ),
    ] {
        for sidebar in [SidebarMode::Full, SidebarMode::Rail] {
            let case = format!("{name}-{sidebar:?}");
            let ready = ready_marker(sidebar);
            let script =
                format!("wait-frame 5000 {ready}\nkey enter\nwait-frame 15000 {marker}\nquit\n");
            let frame =
                run_frames_sized(&case, replayed_session(resume), &script, sidebar, (120, 40))
                    .map_err(|error| format!("{case}: {error}"))?;
            assert_composer_above_hint(&frame, 40, 38, &case)?;
        }
    }
    Ok(())
}

#[test]
fn composer_stays_above_hint_for_a_recorded_session() -> TestResult {
    let frame = run_frames_sized(
        "recorded-composer-pin",
        replayed_session(resume_edit_session),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 15000 greet takes one\nquit\n",
        SidebarMode::Full,
        (120, 60),
    )?;
    assert_composer_above_hint(&frame, 60, 58, "recorded session")
}

#[test]
fn composer_stays_above_hint_in_a_ten_row_window() -> TestResult {
    check_new_session(10, SidebarMode::Full, 6)
}

#[test]
fn composer_stays_above_hint_with_search_and_a_popup() -> TestResult {
    for (name, action) in [
        ("search", "key ctrl-r\nwait-frame 5000 reverse-i-search\n"),
        ("popup", "type /\nwait-frame 5000 plantree\n"),
    ] {
        let script = new_session_script(0, action);
        let frame = run_frames_sized(
            &format!("composer-pin-{name}"),
            new_session_steps(),
            &script,
            SidebarMode::Full,
            (120, 40),
        )?;
        let rows: Vec<&str> = frame.lines().collect();
        let last_drawn = rows
            .iter()
            .take(rows.len().saturating_sub(1))
            .rposition(|row| !row.trim().is_empty());
        assert_eq!(
            last_drawn,
            Some(38),
            "{name}: bottom view moved away from the hint row\n{frame}"
        );
        if name == "search" {
            assert_composer_above_hint(&frame, 40, 37, name)?;
        }
    }
    Ok(())
}

/// The harness opens the sidebar in full so rows can be asserted by name; the
/// rail the CLI defaults to has its own test.
fn run_sidebar(
    name: &str,
    fixture: Vec<Step>,
    script: &str,
    autostart: bool,
    sidebar: SidebarMode,
) -> TestResult {
    run_opts(
        name,
        Some(fixture),
        script,
        autostart,
        sidebar,
        None,
        (100, 30),
    )
}

/// `fixture` None runs with no daemon listening at all.
fn run_opts(
    name: &str,
    fixture: Option<Vec<Step>>,
    script: &str,
    autostart: bool,
    sidebar: SidebarMode,
    frames: Option<PathBuf>,
    size: (u16, u16),
) -> TestResult {
    let console = (
        autostart,
        sidebar,
        Vec::new(),
        yi_types::config::FollowMode::Page,
    );
    run_console(
        name,
        fixture,
        script,
        console,
        (Vec::new(), None),
        frames,
        size,
    )
}

/// `console` is (autostart, sidebar, Open in apps, terminal-text follow mode).
fn run_console(
    name: &str,
    fixture: Option<Vec<Step>>,
    script: &str,
    (autostart, sidebar, open_apps, follow): (
        bool,
        SidebarMode,
        Vec<String>,
        yi_types::config::FollowMode,
    ),
    (project_order, remote): (Vec<String>, Option<RemoteHome>),
    frames: Option<PathBuf>,
    size: (u16, u16),
) -> TestResult {
    let (width, height) = size;
    let (dir, socket) = scratch_socket()?;
    let server = fixture.map(|fixture| spawn_fixture(socket.clone(), fixture));
    let steps = parse_script(script)?;
    // Incident: the flaky drive tests fail by error or by an assertion after this returns, and
    // took their frames with them; every run's frames stay at target/tmp/drive/<name>.
    let frames = frames.unwrap_or_else(|| dir.join("frames"));
    let code = run_headless(
        &ConsoleOptions {
            link: yi_console::client::Dial::Socket(socket),
            version: "0.1.0".to_owned(),
            update_daemon: "yi update".to_owned(),
            root: "/tmp/demo-root".to_owned(),
            autostart,
            auto_side: true,
            auto_watch: false,
            sound: false,
            title: None,
            open_apps,
            sidebar,
            pace: 0,
            follow,
            subagent_linger: std::time::Duration::from_secs(20),
            browser: None,
            engine: yi_types::config::BrowserEngine::Chrome,
            chrome_pin: None,
            project_order,
            home: Some(drive_home().display().to_string()),
            remote,
            theme: None,
            assist: None,
            mode: None,
            ensure_daemon: None,
            restart: None,
        },
        DriveOptions {
            script: steps,
            frames_dir: Some(frames.clone()),
            record: None,
            deadline_secs: 60,
            width,
            height,
        },
    );
    crate::scratch::keep(&frames, "drive", name.as_ref());
    // The console shut the socket down; the fixture thread ends with it.
    match server.map(JoinHandle::join) {
        None | Some(Ok(Ok(()))) => {}
        Some(Ok(Err(error))) => return Err(format!("fixture: {error}").into()),
        Some(Err(_)) => return Err("fixture thread panicked".into()),
    }
    if code != 0 {
        return Err(format!("console exited {code}").into());
    }
    Ok(())
}

/// Incident: a script's first key was pressed before the link was up and the console refused it, so
/// drive tests that open a session failed under load.
#[test]
fn a_scripts_first_key_reaches_a_connected_console() -> TestResult {
    run(
        "first-key",
        new_session_steps(),
        "key alt-n\nwait-frame 5000 s-new\nquit\n",
    )
}

/// A paced type step sleeps per character while it holds the wall clock, so a
/// long line otherwise outruns the deadline the scene author asked for.
#[test]
fn paced_type_step_respects_the_deadline() -> TestResult {
    let (_dir, socket) = scratch_socket()?;
    let steps = parse_script("type-ms 200\ntype 0123456789abcdefghij")?;
    let started = Instant::now();
    let code = run_headless(
        &ConsoleOptions {
            link: yi_console::client::Dial::Socket(socket),
            version: "0.1.0".to_owned(),
            update_daemon: "yi update".to_owned(),
            root: "/tmp/demo-root".to_owned(),
            autostart: false,
            auto_side: true,
            auto_watch: false,
            sound: false,
            title: None,
            open_apps: Vec::new(),
            sidebar: SidebarMode::Rail,
            pace: 0,
            follow: yi_types::config::FollowMode::Page,
            subagent_linger: std::time::Duration::from_secs(20),
            browser: None,
            engine: yi_types::config::BrowserEngine::Chrome,
            chrome_pin: None,
            project_order: Vec::new(),
            home: Some(drive_home().display().to_string()),
            remote: None,
            theme: None,
            assist: None,
            mode: None,
            ensure_daemon: None,
            restart: None,
        },
        DriveOptions {
            script: steps,
            frames_dir: None,
            record: None,
            deadline_secs: 1,
            width: 100,
            height: 30,
        },
    );
    let elapsed = started.elapsed();
    assert_eq!(code, 1, "the deadline must end the run with exit code 1");
    // The full line takes 4 s at 200 ms a character; the wall gives it 1 s.
    assert!(
        elapsed < Duration::from_millis(2500),
        "a paced type step ran past the deadline unchecked: {elapsed:?}"
    );
    Ok(())
}

fn oracle_screen() -> Result<ratatui::Terminal<yi_tui::capture::RecordingBackend>, Box<dyn Error>> {
    let mut terminal = ratatui::Terminal::new(yi_tui::capture::RecordingBackend::new(
        8,
        5,
        None,
        yi_tui::colors::ColorTier::Ansi16,
    )?)?;
    terminal.draw(|frame| {
        use ratatui::layout::Rect;
        use ratatui::widgets::Paragraph;
        frame.render_widget(Paragraph::new("foobar"), Rect::new(0, 0, 8, 1));
        frame.render_widget(Paragraph::new("foo"), Rect::new(5, 2, 3, 1));
        frame.render_widget(Paragraph::new("bar"), Rect::new(0, 3, 3, 1));
        frame.render_widget(Paragraph::new(" padded "), Rect::new(0, 4, 8, 1));
    })?;
    Ok(terminal)
}

#[test]
fn drive_needles_match_rows_and_wait_row_requires_the_whole_row() -> TestResult {
    let terminal = oracle_screen()?;
    for (needle, whole, wanted) in [
        ("foo\"\n\"bar", false, false),
        ("foobar", false, true),
        ("padded", true, true),
        ("pad", true, false),
    ] {
        assert_eq!(
            yi_tui::drive::frame_matches(terminal.backend(), needle, whole),
            wanted,
            "{needle:?}"
        );
    }
    assert!(matches!(
        yi_tui::drive::parse_script("wait-row 100 padded")?.as_slice(),
        [yi_tui::drive::Step::WaitRow(100, true, text)] if text == "padded"
    ));
    Ok(())
}

fn empty_list(frame: &Value) -> Vec<Value> {
    vec![ok(frame, json!({"sessions": []}))]
}

fn seen_ok(frame: &Value) -> Vec<Value> {
    vec![ok(frame, json!({}))]
}

fn two_session_list(frame: &Value) -> Vec<Value> {
    vec![ok(
        frame,
        json!({"sessions": [
            {"sessionId": "s-alpha", "cwd": "/tmp/demo-root", "title": "s-alpha",
             "_meta": {"yi": {"attached": false}}},
            {"sessionId": "s-beta", "cwd": "/tmp/demo-root", "title": "s-beta",
             "_meta": {"yi": {"attached": false}}},
        ]}),
    )]
}

fn ledger_list(frame: &Value) -> Vec<Value> {
    vec![ok(
        frame,
        json!({"sessions": [
            {"sessionId": "s-beta", "title": "s-beta", "cwd": "/tmp/demo-root",
             "_meta": {"yi": {"attached": false, "unseen": 2, "lastState": "idle", "lastEventMs": 1}}},
        ]}),
    )]
}

fn alpha_branch() -> Vec<Value> {
    vec![
        entry("e1", None, 1, &user_message("hello agent")),
        entry("e2", Some("e1"), 2, &assistant("replayed world")),
    ]
}

fn resume_alpha(frame: &Value) -> Vec<Value> {
    vec![
        replay("s-alpha", &alpha_branch(), 0, None),
        session_result(frame, "s-alpha", None, json!({"replayedTo": 2})),
    ]
}

fn resume_child_rows(frame: &Value) -> Vec<Value> {
    let mut entries = alpha_branch();
    entries.extend([
        json!({"type":"custom","id":"child-spawn","customType":"child","data":{
            "event":"spawned","name":"scout","id":"sub-5c90b1bb","session":"child-session",
            "path":"children/sub-5c90b1bb/session.jsonl","brief":"hash","spawnedBy":"call-child",
            "role":"reader","task":"Inspect replay ordering"},"parentId":"e2","seq":3,"timestamp":3}),
        json!({"type":"custom","id":"child-end","customType":"child","data":{
            "event":"ended","name":"scout","id":"sub-5c90b1bb","exit":{"kind":"completed"},
            "tokens":0,"elapsedMs":0,"answerPreview":"The child has two persistent rows."},
            "parentId":"child-spawn","seq":4,"timestamp":4}),
    ]);
    vec![
        replay("s-alpha", &entries, 0, None),
        session_result(frame, "s-alpha", None, json!({"replayedTo": entries.len()})),
    ]
}

fn resume_alpha_again(frame: &Value) -> Vec<Value> {
    vec![
        replay(
            "s-alpha",
            &[entry("e1", None, 1, &assistant("replayed again"))],
            0,
            None,
        ),
        session_result(frame, "s-alpha", None, json!({"replayedTo": 1})),
    ]
}

fn prompt_stream(frame: &Value) -> Vec<Value> {
    let prompt = frame
        .pointer("/params/prompt/0/text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let mut frames = vec![ok(frame, json!({}))];
    frames.extend(turn("s-alpha", 10, &prompt, &assistant("streamed answer")));
    frames
}

fn recorded_permission(path: &str) -> Vec<Value> {
    path.lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn permission_request() -> Vec<Value> {
    vec![json!({
        "jsonrpc": "2.0", "id": "perm_s-alpha_1", "method": "session/request_permission",
        "params": {"sessionId": "s-alpha", "title": "run rm -rf target", "options": [
            {"optionId": "allow_once", "name": "Allow once", "kind": "allow_once"},
            {"optionId": "reject_once", "name": "Reject", "kind": "reject_once"},
        ]},
    })]
}

fn recorded_permission_request() -> Vec<Value> {
    recorded_permission(include_str!("fixtures/frames/permission-first.jsonl"))
}

fn second_permission_request() -> Vec<Value> {
    recorded_permission(include_str!("fixtures/frames/permission-second.jsonl"))
}

fn permission_answer(frame: &Value) -> Vec<Value> {
    let option = frame
        .pointer("/result/outcome/optionId")
        .and_then(Value::as_str)
        .unwrap_or("");
    if option != "allow_once" {
        // Surfaced by the console's next wait-frame failing: the approval
        // marker below is only pushed for the accepted option.
        return Vec::new();
    }
    let mut frames = vec![update(
        "s-alpha",
        json!({"sessionUpdate": "state_update", "state": "running"}),
    )];
    frames.extend(stream("s-alpha", 20, &assistant("approved, continuing")));
    frames.push(update(
        "s-alpha",
        json!({"sessionUpdate": "state_update", "state": "idle"}),
    ));
    frames
}

fn reject_and_continue(frame: &Value) -> Vec<Value> {
    let option = frame
        .pointer("/result/outcome/optionId")
        .and_then(Value::as_str)
        .unwrap_or("");
    (option == "reject_once")
        .then(second_permission_request)
        .unwrap_or_default()
}

/// A drive run that times out fails by error, not by panic; its frames still stay behind.
#[test]
fn a_failed_drive_run_leaves_its_frames() -> TestResult {
    let kept = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("drive/kept-after-a-timeout");
    let _ = std::fs::remove_dir_all(&kept);
    let failed = run(
        "kept-after-a-timeout",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
        ],
        "wait-frame 5000 s-alpha\n\
         wait-frame 200 a row this console never draws\n\
         quit\n",
    );
    assert!(failed.is_err(), "the timed-out wait must fail the run");
    assert!(
        last_frame(&kept)?.contains("s-alpha"),
        "the kept frame is the one the run drew"
    );
    Ok(())
}

#[test]
fn attach_lists_sessions_with_ledger_status() -> TestResult {
    run(
        "attach",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", ledger_list),
        ],
        "wait-frame 5000 !connecting…\n\
         wait-frame 5000 s-alpha\n\
         wait-frame 5000 s-beta\n\
         wait-frame 5000 ●\n\
         quit\n",
    )
}

#[test]
fn resume_replays_and_prompt_streams() -> TestResult {
    run(
        "resume",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
            Step::Expect("session/prompt", prompt_stream),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         type run the tests\n\
         key enter\n\
         wait-frame 5000 streamed answer\n\
         wait-idle 5000\n\
         quit\n",
    )
}

fn resume_alpha_mid_turn(frame: &Value) -> Vec<Value> {
    let mut frames = resume_alpha(frame);
    if let Some(reply) = frames.last_mut() {
        reply["result"]["_meta"]["yi"]["running"] = json!(true);
    }
    frames
}

/// The turn ended after the worker read its flag: the live AgentEnd lands before the reply.
fn resume_alpha_ended_before_reply(frame: &Value) -> Vec<Value> {
    let mut frames = resume_alpha_mid_turn(frame);
    let end = AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: None,
    };
    frames.insert(1, event("s-alpha", 1, &end));
    frames
}

/// Incident: a pane opened on a session whose turn was already running took the idle
/// branch, so Esc sent nothing and Enter sent a prompt the worker held until the turn ended.
#[test]
fn a_pane_opened_mid_turn_steers_and_cancels_the_running_turn() -> TestResult {
    let mut fixture = replayed_session(resume_alpha_mid_turn);
    fixture.extend([
        Step::Expect("_yi/steer", seen_ok),
        Step::Expect("session/cancel", seen_ok),
    ]);
    run(
        "mid-turn",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 [esc] interrupt\n\
         type check the queue\n\
         key enter\n\
         key esc\n\
         key esc\n\
         quit\n",
    )
}

/// A reply that says running is older than an AgentEnd the pane already got, so it stays idle.
#[test]
fn a_turn_that_ended_before_the_resume_reply_leaves_the_pane_idle() -> TestResult {
    let mut fixture = replayed_session(resume_alpha_ended_before_reply);
    fixture.push(Step::Expect("session/prompt", seen_ok));
    run(
        "ended-before-reply",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 faux-1\n\
         type next question\n\
         key enter\n\
         quit\n",
    )
}

fn resume_alpha_on_a_lane(frame: &Value) -> Vec<Value> {
    let mut frames = resume_alpha(frame);
    frames.insert(
        0,
        update(
            "s-alpha",
            json!({
                "sessionUpdate": "_yi/workdir",
                "cwd": "/home/user/.yi/lanes/897d6e91/1",
                "lane": "yi",
            }),
        ),
    );
    frames
}

/// D208: the row named the root the console opened, for a session that ran in a lane.
#[test]
fn the_status_row_follows_the_workers_lane() -> TestResult {
    run_frames_with(
        "workdir",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha_on_a_lane),
            Step::Expect("_yi/seen", seen_ok),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 5000 › worktree yi \n\
         wait-frame 3000 !⎇ lane\n\
         quit\n",
        SidebarMode::Full,
        160,
    )
    .map(drop)
}

fn lane_dir(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("yi-console-lane-{}-{name}", std::process::id()))
}

fn resume_alpha_in_a_lane_dir(name: &str, frame: &Value) -> Vec<Value> {
    let mut frames = resume_alpha(frame);
    let cwd = lane_dir(name).display().to_string();
    let workdir = json!({"sessionUpdate": "_yi/workdir", "cwd": cwd, "lane": "yi"});
    frames.insert(0, update("s-alpha", workdir));
    frames
}

fn agent_rewrites_the_lane_file(name: &str) -> Vec<Value> {
    let path = lane_dir(name).join("a.txt");
    let _write = std::fs::write(&path, "rewritten in the lane\n");
    vec![update(
        "s-alpha",
        json!({"sessionUpdate": "tool_call_update",
        "toolCallId": "e11", "title": "edit", "kind": "edit", "status": "completed",
        "rawOutput": {"patch": format!("--- a/{0}\n+++ b/{0}\n@@ -1,1 +1,1 @@\n-lane copy\n+rewritten in the lane\n", path.display()),
                      "added": 1, "removed": 1}}),
    )]
}

/// Dies with `e a.txt` opening the main checkout's copy while the agent edits the lane's, so
/// the agent's patch, which names the lane's file, never refreshed the open editor either.
#[test]
fn e_opens_a_relative_path_in_the_sessions_lane() -> TestResult {
    let lane = lane_dir("editor");
    std::fs::create_dir_all(&lane)?;
    std::fs::write(lane.join("a.txt"), "lane copy\n")?;
    let fixture = vec![
        Step::Expect("initialize", init_reply),
        Step::Expect("session/list", two_session_list),
        Step::Expect("session/list", empty_list),
        Step::Expect("session/resume", |frame| {
            resume_alpha_in_a_lane_dir("editor", frame)
        }),
        Step::Expect("_yi/seen", seen_ok),
        Step::Expect("session/list", empty_list),
        Step::Push(|| agent_rewrites_the_lane_file("editor")),
        Step::Expect("_yi/tracked", tracked_no_then_answer),
    ];
    let ran = run(
        "lane-editor",
        fixture,
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 replayed world\n\
         key alt-/\ntype e a.txt\nkey enter\nwait-frame 3000 1 lane copy\n\
         wait-frame 9000 1 rewritten in the lane\nquit\n",
    );
    let _ = std::fs::remove_dir_all(&lane);
    ran
}

/// Dies with the second palette path opening the main checkout's copy: the editor or viewer the
/// first one opened holds no session, so the next relative path fell back to the root.
#[test]
fn each_path_opened_from_a_file_pane_stays_in_the_sessions_lane() -> TestResult {
    let lane = lane_dir("panes");
    std::fs::create_dir_all(&lane)?;
    std::fs::write(lane.join("a.txt"), "lane copy a\n")?;
    std::fs::write(lane.join("b.txt"), "lane copy b\n")?;
    std::fs::write(lane.join("c.md"), "lane notes\n")?;
    let fixture = vec![
        Step::Expect("initialize", init_reply),
        Step::Expect("session/list", two_session_list),
        Step::Expect("session/list", empty_list),
        Step::Expect("session/resume", |frame| {
            resume_alpha_in_a_lane_dir("panes", frame)
        }),
        Step::Expect("_yi/seen", seen_ok),
    ];
    let ran = run(
        "lane-panes",
        fixture,
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 replayed world\n\
         key alt-/\ntype e a.txt\nkey enter\nwait-frame 3000 1 lane copy a\n\
         key alt-/\ntype e b.txt\nkey enter\nwait-frame 3000 1 lane copy b\n\
         key alt-/\ntype md c.md\nkey enter\nwait-frame 3000 lane notes\n\
         key alt-/\ntype e a.txt\nkey enter\nwait-frame 3000 1 lane copy a\nquit\n",
    );
    let _ = std::fs::remove_dir_all(&lane);
    ran
}

/// Dies with `e ~/x.txt` reported as no such file: the path was joined to the root verbatim.
#[test]
fn e_opens_a_path_under_home() -> TestResult {
    let home = drive_home();
    std::fs::create_dir_all(&home)?;
    std::fs::write(home.join("x.txt"), "from home\n")?;
    let ran = run(
        "home-editor",
        session_fixture(),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 replayed world\n\
         key alt-/\ntype e ~/x.txt\nkey enter\nwait-frame 3000 1 from home\nquit\n",
    );
    let _ = std::fs::remove_dir_all(&home);
    ran
}

#[test]
fn prompt_rejected_while_daemon_unreachable() -> TestResult {
    // No listener at all: the client keeps retrying and the composer submit
    // is refused with a visible status note, never queued.
    run_opts(
        "unreachable",
        None,
        "wait-frame 5000 disconnected\n\
         key tab\n\
         type lost words\n\
         key enter\n\
         wait-frame 5000 not connected\n\
         quit\n",
        false,
        SidebarMode::Full,
        None,
        (100, 30),
    )
}

#[test]
fn reconnect_wipes_and_replays() -> TestResult {
    run(
        "reconnect",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
            Step::Close,
            Step::Accept,
            Step::Expect("initialize", init_reply),
            // The second replay carries different text: seeing it WITHOUT the
            // first replay's text proves the wipe-and-replay contract.
            Step::Expect("session/resume", resume_alpha_again),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 8000 replayed again\n\
         wait-frame 1000 !replayed world\n\
         quit\n",
    )
}

/// The request id of the prompt the link lost, which its resend must carry again.
static LOST_PROMPT: std::sync::Mutex<Option<Value>> = std::sync::Mutex::new(None);

fn lose_prompt(frame: &Value) -> Vec<Value> {
    let id = frame.pointer("/params/_meta/yi/requestId").cloned();
    *LOST_PROMPT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = id;
    Vec::new()
}

fn resent_prompt(frame: &Value) -> Vec<Value> {
    let lost = LOST_PROMPT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let id = frame.pointer("/params/_meta/yi/requestId");
    match id.is_some_and(|id| id.is_string() && Some(id) == lost.as_ref()) {
        true => prompt_stream(frame),
        false => vec![ok(frame, json!({}))],
    }
}

/// Dies with a prompt lost with the link: one the daemon never answered is sent again on the next
/// link, under the request id it was first sent with, so a worker that did insert it answers once.
#[test]
fn a_prompt_the_link_lost_is_resent_with_its_request_id() -> TestResult {
    run(
        "resend",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
            Step::Expect("session/prompt", lose_prompt),
            Step::Close,
            Step::Accept,
            Step::Expect("initialize", init_reply),
            Step::Expect("session/prompt", resent_prompt),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         type run the tests\n\
         key enter\n\
         wait-frame 8000 streamed answer\n\
         quit\n",
    )
}

/// The ledger's totals as the worker sends them on a root replay's last frame.
fn priced(mut frames: Vec<Value>) -> Vec<Value> {
    if let Some(update) = frames
        .first_mut()
        .and_then(|f| f.pointer_mut("/params/update"))
    {
        update["stats"] = json!({"messageCount": 40, "cachedTokens": 600_000,
            "uncachedTokens": 30_000, "totalTokens": 640_000, "costTotal": 86.2,
            "unknownUsage": true});
    }
    frames
}

/// Dies with a resumed session's row at $0, or at $172.40 once a reconnect replays it again:
/// the row's dollars were a sum of live replies, and a replay must set them, not add.
#[test]
fn a_resumed_session_shows_the_ledgers_spend_once_across_a_reconnect() -> TestResult {
    run(
        "replay-spend",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", |frame| priced(resume_alpha(frame))),
            Step::Expect("_yi/seen", seen_ok),
            Step::Close,
            Step::Accept,
            Step::Expect("initialize", init_reply),
            Step::Expect("session/resume", |frame| priced(resume_alpha_again(frame))),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 ≥$86.20  › 0.0% / 128K\n\
         wait-frame 8000 replayed again\n\
         wait-frame 1000 ≥$86.20  › 0.0% / 128K\n\
         quit\n",
    )
}

#[test]
fn permission_request_blocks_then_answers() -> TestResult {
    run(
        "permission",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
            Step::Push(permission_request),
            Step::Expect("<response>", permission_answer),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 5000 rm -rf target\n\
         key y\n\
         wait-frame 5000 approved, continuing\n\
         wait-frame 5000 !rm -rf target\n\
         quit\n",
    )
}

/// A resume from a console that says it can show things; any other gets no replay.
fn resume_showing(frame: &Value) -> Vec<Value> {
    let shows = frame
        .pointer("/params/_meta/yi/shows")
        .and_then(Value::as_bool);
    if shows == Some(true) {
        resume_alpha(frame)
    } else {
        Vec::new()
    }
}

/// The agent asks for line 2 of this crate's own manifest in front, a moment after a key.
fn show_request() -> Vec<Value> {
    vec![json!({
        "jsonrpc": "2.0", "id": "show_s-alpha_0", "method": "_yi/show",
        "params": {"sessionId": "s-alpha", "address": "Cargo.toml:2",
                   "cwd": env!("CARGO_MANIFEST_DIR"), "strength": "front"},
    })]
}

/// A line the console draws only when its answer was the one named.
fn marked(session: &str, seq: u64, words: &str) -> Vec<Value> {
    let running = json!({"sessionUpdate": "state_update", "state": "running"});
    let mut frames = vec![update(session, running)];
    frames.extend(stream(session, seq, &assistant(words)));
    let idle = json!({"sessionUpdate": "state_update", "state": "idle"});
    frames.push(update(session, idle));
    frames
}

fn show_answer(frame: &Value) -> Vec<Value> {
    let outcome = frame.pointer("/result/outcome").and_then(Value::as_str);
    let ours = frame.get("id").and_then(Value::as_str) == Some("show_s-alpha_0");
    let note = frame.pointer("/result/note").and_then(Value::as_str);
    let busy = note == Some("The user is busy; it waits as a tab.");
    if outcome != Some("tab") || !ours || !busy {
        return Vec::new();
    }
    marked("s-alpha", 20, "the display said tab")
}

fn unheard_request() -> Vec<Value> {
    let params = json!({"sessionId": "s-alpha"});
    vec![json!({"jsonrpc": "2.0", "id": "x_1", "method": "_yi/unheard", "params": params})]
}

fn unheard_answer(frame: &Value) -> Vec<Value> {
    let code = frame.pointer("/error/code").and_then(Value::as_i64);
    if code != Some(-32601) {
        return Vec::new();
    }
    marked("s-alpha", 30, "refused as unknown")
}

/// The console says it can show things when it opens a session. A `front` that comes just
/// after a key opens the file beside the chat as a tab, keys untaken, and answers so.
/// Incident: an unknown request sent here after the answer could land before the next draw,
/// and its `dropped:1` banner hid the flash for good on a loaded runner; it has its own test.
#[test]
fn a_show_opens_the_file_beside_the_chat_and_is_answered() -> TestResult {
    run(
        "show",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_showing),
            Step::Expect("_yi/seen", seen_ok),
            Step::Push(show_request),
            Step::Expect("<response>", show_answer),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 5000 the agent added Cargo.toml as a tab\n\
         wait-frame 5000 name = \"yi-console\"\n\
         wait-frame 5000 the display said tab\n\
         quit\n",
    )
}

#[test]
fn a_kernel_show_opens_the_notebook_beside_the_chat_and_is_answered() -> TestResult {
    run(
        "show-notebook",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_showing),
            Step::Expect("_yi/seen", seen_ok),
            Step::Push(notebook_request),
            Step::Expect("<response>", notebook_answer),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 5000 the agent opened the notebook beside you\n\
         wait-frame 5000 the display said notebook\n\
         quit\n",
    )
}

#[test]
fn a_shown_job_is_drawn_from_its_output_until_it_exits() -> TestResult {
    run(
        "show-job",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_showing),
            Step::Expect("_yi/seen", seen_ok),
            Step::Push(job_request),
            Step::Expect("<response>", |_| Vec::new()),
            Step::Expect("_yi/job_output", job_output),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 5000 the agent opened job 3 beside you\n\
         wait-frame 5000 Compiling yi-console\n\
         wait-frame 5000 [exited 0]\n\
         quit\n",
    )
}

/// Invariant: a terminal pane runs `<this binary> __pty <shell>`; under libtest that is a filter
/// run naming this test, which then does what the `yi` binary does with those words.
#[test]
fn __pty() {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|arg| arg == "__pty") {
        std::process::exit(yi_console::pty::shim(args));
    }
}

/// Dies with a hand-off whose line runs before the user's Enter or never runs on it, or whose
/// shell exits without the worker hearing its status and what it printed.
#[test]
fn a_hand_off_runs_on_the_users_enter_and_reports_the_exit() -> TestResult {
    run(
        "handoff",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_showing),
            Step::Expect("_yi/seen", seen_ok),
            Step::Push(handoff_request),
            Step::Expect("<response>", |_| Vec::new()),
            Step::Expect("_yi/handoff_done", handoff_done),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 5000 the agent handed you a command: press Enter to run it\n\
         wait-frame 5000 ⇄ hand-off 1\n\
         key enter\n\
         wait-frame 10000 [exited 3]\n\
         wait-frame 5000 the worker heard exit 3\n\
         quit\n",
    )
}

fn handoff_request() -> Vec<Value> {
    vec![json!({
        "jsonrpc": "2.0", "id": "handoff_s-alpha_1", "method": "_yi/handoff",
        "params": {"sessionId": "s-alpha", "handoff": 1, "line": "printf '\\nhi\\n'; exit 3",
                   "cwd": env!("CARGO_MANIFEST_DIR")},
    })]
}

fn handoff_done(frame: &Value) -> Vec<Value> {
    let params = &frame["params"];
    let output = params["output"].as_str().unwrap_or_default();
    let printed = output.lines().any(|line| line.trim_end() == "hi");
    if params["exitCode"] != 3 || params["handoff"] != 1 || !printed {
        return Vec::new();
    }
    let mut frames = vec![ok(frame, json!({}))];
    frames.extend(marked("s-alpha", 20, "the worker heard exit 3"));
    frames
}

fn job_request() -> Vec<Value> {
    vec![json!({
        "jsonrpc": "2.0", "id": "show_s-alpha_2", "method": "_yi/show",
        "params": {"sessionId": "s-alpha", "address": "job://3",
                   "cwd": env!("CARGO_MANIFEST_DIR"), "strength": "tab"},
    })]
}

fn job_output(frame: &Value) -> Vec<Value> {
    if frame["params"] != json!({"sessionId": "s-alpha", "job": 3, "since": 0}) {
        return Vec::new();
    }
    let text = "   Compiling yi-console v0.2.0\n    Finished `dev` profile\n";
    let output = json!({"command": "cargo build", "text": text, "next": 60, "dropped": 0,
        "done": true, "exitCode": 0});
    vec![ok(frame, output)]
}

fn backgrounded_command() -> Vec<Value> {
    vec![update(
        "s-alpha",
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "b1", "title": "bash",
            "kind": "execute", "status": "completed", "rawOutput": {"job": 3, "backgrounded": true}}),
    )]
}

#[test]
fn settings_reply_enables_watch_for_a_later_backgrounded_command() -> TestResult {
    run_frames_with(
        "settings-auto-watch",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_showing),
            Step::Expect("_yi/seen", seen_ok),
            Step::Expect("_yi/settings", |frame| {
                settings_rows_with(frame, &[("console.autoWatch", json!(true))])
            }),
            Step::Push(backgrounded_command),
            Step::Expect("_yi/job_output", job_output),
        ],
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 replayed world\n\
         key alt-,\nwait-frame 5000 Compiling yi-console\nwait-frame 5000 [exited 0]\nquit\n",
        SidebarMode::Full,
        240,
    )
    .map(drop)
}

fn notebook_request() -> Vec<Value> {
    vec![json!({
        "jsonrpc": "2.0", "id": "show_s-alpha_1", "method": "_yi/show",
        "params": {"sessionId": "s-alpha", "address": "kernel://self",
                   "cwd": env!("CARGO_MANIFEST_DIR"), "strength": "tab"},
    })]
}

fn notebook_answer(frame: &Value) -> Vec<Value> {
    let ours = frame.get("id").and_then(Value::as_str) == Some("show_s-alpha_1");
    let quiet = frame.get("result") == Some(&json!({"outcome": "tab"}));
    if !ours || !quiet {
        return Vec::new();
    }
    marked("s-alpha", 20, "the display said notebook")
}

/// A request the console has never heard of is refused, where it used to be left unanswered.
#[test]
fn an_unknown_request_is_refused() -> TestResult {
    let mut fixture = session_fixture();
    fixture.extend([
        Step::Push(unheard_request),
        Step::Expect("<response>", unheard_answer),
    ]);
    run(
        "unheard",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 5000 refused as unknown\n\
         quit\n",
    )
}

#[test]
fn rejecting_an_ask_closes_it_and_the_next_ask_opens() -> TestResult {
    let mut fixture = session_fixture();
    fixture.extend([
        Step::Push(recorded_permission_request),
        Step::Expect("<response>", reject_and_continue),
        Step::Expect("<response>", permission_answer),
    ]);
    run(
        "permission-reject-second",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 mkdir permission-marker\n\
         key n\n\
         wait-frame 5000 !mkdir permission-marker\n\
         wait-frame 5000 mkdir permission-marker\n\
         key y\n\
         wait-frame 5000 approved, continuing\n\
         quit\n",
    )
}

#[test]
fn splits_zoom_tabs_and_prefix() -> TestResult {
    run(
        "splits",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
        ],
        // Open a session, split right, split down, walk focus, zoom in and
        // out, close a pane, then a second tab via the ctrl+b prefix.
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         key alt-v\n\
         wait-frame 3000 no session\n\
         wait-frame 3000 ┬\n\
         key alt-s\n\
         key alt-left\n\
         key alt-z\n\
         wait-frame 3000 !no session\n\
         key alt-z\n\
         wait-frame 3000 no session\n\
         key alt-right\n\
         key alt-x\n\
         key ctrl-b\n\
         key c\n\
         wait-frame 3000  1 \n\
         key ctrl-b\n\
         key 1\n\
         wait-frame 3000 replayed world\n\
         quit\n",
    )
}

#[test]
fn navigator_filters_and_opens() -> TestResult {
    run(
        "navigator",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", |frame| {
                vec![
                    replay(
                        "s-beta",
                        &[entry("b1", None, 1, &assistant("beta transcript"))],
                        0,
                        None,
                    ),
                    session_result(frame, "s-beta", None, json!({"replayedTo": 1})),
                ]
            }),
            Step::Expect("_yi/seen", seen_ok),
        ],
        "wait-frame 5000 s-alpha\n\
         wait-frame 3000 !Command Palette\n\
         key alt-/\n\
         wait-frame 3000 ›\n\
         wait-frame 3000 Command Palette\n\
         type beta\n\
         wait-frame 3000 › beta\n\
         key enter\n\
         wait-frame 5000 beta transcript\n\
         quit\n",
    )
}

#[test]
fn tiny_terminal_survives_splits() -> TestResult {
    run_opts(
        "tiny",
        Some(vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
        ]),
        "wait-frame 5000 !connecting…\n\
         key alt-v\n\
         key alt-s\n\
         key alt-v\n\
         key alt-left\n\
         key alt-up\n\
         key alt-x\n\
         key alt-z\n\
         wait 50\n\
         quit\n",
        false,
        SidebarMode::Full,
        None,
        (20, 8),
    )
}

#[test]
fn mouse_focuses_opens_and_drags() -> TestResult {
    run(
        "mouse",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
        ],
        // Click the first sidebar row to open it, split, click the right
        // pane, then prove focus moved there by submitting into it.
        "wait-frame 5000 s-alpha\n\
         mouse down 2 3\n\
         mouse up 2 3\n\
         wait-frame 5000 replayed world\n\
         key alt-v\n\
         wait-frame 3000 no session\n\
         mouse down 90 5\n\
         type hi\n\
         key enter\n\
         wait-frame 3000 no session in this pane\n\
         mouse down 63 5\n\
         mouse drag 70 5\n\
         mouse up 70 5\n\
         mouse scrollup 40 5\n\
         wait 30\n\
         quit\n",
    )
}

#[test]
fn background_session_recaps_when_returned_to() -> TestResult {
    run_sidebar(
        "notify",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
            Step::Expect("session/resume", |frame| {
                vec![ok(
                    frame,
                    json!({"configOptions": [], "_meta": {"yi": {"name": "s-beta"}}}),
                )]
            }),
            Step::Expect("_yi/seen", |frame| {
                vec![
                    ok(frame, json!({})),
                    // s-alpha finishes while s-beta holds focus: returning to it asks for its recap.
                    update(
                        "s-alpha",
                        json!({"sessionUpdate": "state_update", "state": "idle"}),
                    ),
                ]
            }),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", |frame| vec![ok(frame, json!({}))]),
            Step::Expect("_yi/recap", |frame| {
                vec![ok(
                    frame,
                    json!({"text": "Finished the sidebar work.", "next": "Run it on Linux."}),
                )]
            }),
        ],
        "wait-frame 5000 1 SA\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         key alt-v\n\
         key tab\n\
         key down\n\
         key enter\n\
         wait-frame 5000 s-beta\n\
         key alt-v\n\
         key tab\n\
         key up\n\
         key enter\n\
         wait-frame 5000 Finished the sidebar work.\n\
         wait-frame 5000 Next: Run it on Linux.\n\
         quit\n",
        false,
        SidebarMode::Rail,
    )
}

fn ipython_updates(content: Value, media: Value) -> Vec<Value> {
    vec![
        update(
            "s-alpha",
            json!({"sessionUpdate": "tool_call_update",
            "toolCallId": "call_1", "title": "ipython", "kind": "execute",
            "status": "in_progress",
            "rawInput": {"code": "plot_drift()"}}),
        ),
        update(
            "s-alpha",
            json!({"sessionUpdate": "tool_call_update",
            "toolCallId": "call_1", "status": "completed", "content": content,
            "rawOutput": {
                "stdout": "computing drift…",
                "result": "+4.1 mm",
                "attachments": 1, "attachmentMedia": media,
            }}),
        ),
    ]
}

/// A session written before the image moved to the result content still draws it.
#[test]
fn notebook_pane_shows_cells_and_image_placeholder() -> TestResult {
    notebook_shows_image("notebook", |frame| {
        ipython_prompt(
            frame,
            json!([{"type": "content", "content": {"type": "text", "text": "attached"}}]),
            json!([{"mime_type": "image/png", "data": "aWJvcnk="}]),
        )
    })
}

#[test]
fn notebook_pane_draws_the_image_from_the_result_content() -> TestResult {
    notebook_shows_image("notebook-content", |frame| {
        ipython_prompt(
            frame,
            json!([{"type": "content", "content": {"type": "image", "data": "aWJvcnk=", "mimeType": "image/png"}}]),
            json!([{"mime_type": "image/png"}]),
        )
    })
}

fn ipython_prompt(frame: &Value, content: Value, media: Value) -> Vec<Value> {
    let mut frames = vec![ok(frame, json!({}))];
    frames.extend(ipython_updates(content, media));
    frames
}

fn notebook_shows_image(name: &str, prompt: Responder) -> TestResult {
    run(
        name,
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
            Step::Expect("session/prompt", prompt),
        ],
        // Open the session and prompt: the first kernel cell opens the notebook pane
        // beside it, which renders code, streams and the image placeholder.
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         type chart it\n\
         key enter\n\
         wait-frame 5000 ▤ s-alpha\n\
         wait-frame 5000 ● [1]\n\
         wait-frame 3000 plot_drift\n\
         wait-frame 3000 computing drift\n\
         wait-frame 3000 image · 0 KB png\n\
         quit\n",
    )
}

#[test]
fn markdown_viewer_pane_renders_file() -> TestResult {
    let dir = Scratch::new("yi-console-md")?;
    let path = dir.join("NOTES.md");
    std::fs::write(&path, "# Drift Survey\n\nthe datum moved\n")?;
    run(
        "mdview",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
        ],
        &format!(
            "wait-frame 5000 s-alpha\n\
             key tab\n\
             key alt-/\n\
             type md {}\n\
             key enter\n\
             wait-frame 5000 Drift Survey\n\
             wait-frame 3000 the datum moved\n\
             wait-frame 3000 NOTES.md\n\
             quit\n",
            path.display()
        ),
    )
}

fn resume_with_offset(frame: &Value) -> Vec<Value> {
    let mut frames = resume_alpha(frame);
    if let Some(reply) = frames.last_mut() {
        reply["result"]["_meta"]["yi"]["replayedTo"] = json!(2);
    }
    frames
}

#[test]
fn reconnect_reuses_offset_and_skips_replay() -> TestResult {
    run(
        "offset",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_with_offset),
            Step::Expect("_yi/seen", seen_ok),
            Step::Close,
            Step::Accept,
            Step::Expect("initialize", init_reply),
            Step::Expect("session/resume", |frame| {
                // Nothing streamed since replayedTo=2 landed, so the client
                // must skip ahead instead of wiping; the marker only appears
                // on the offset path.
                let from = frame.pointer("/params/replayFrom").and_then(Value::as_u64);
                let mut frames = Vec::new();
                if from == Some(2) {
                    frames.push(replay(
                        "s-alpha",
                        &[entry("e3", Some("e2"), 3, &assistant("offset honored"))],
                        2,
                        None,
                    ));
                }
                frames.push(session_result(
                    frame,
                    "s-alpha",
                    None,
                    json!({"replayedTo": 3}),
                ));
                frames
            }),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 8000 offset honored\n\
         wait-frame 1000 replayed world\n\
         quit\n",
    )
}

/// A switch parks the chat it leaves; switching back restores it and asks only for what
/// streamed since its replay, so the transcript shows before any byte of it is resent.
#[test]
fn switching_back_restores_the_parked_chat_and_skips_its_replay() -> TestResult {
    run(
        "parked",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_with_offset),
            Step::Expect("_yi/seen", seen_ok),
            Step::Expect("session/resume", |frame| {
                vec![
                    replay(
                        "s-beta",
                        &[entry("b1", None, 1, &assistant("beta transcript"))],
                        0,
                        None,
                    ),
                    session_result(frame, "s-beta", None, json!({"replayedTo": 1})),
                ]
            }),
            Step::Expect("_yi/seen", seen_ok),
            Step::Expect("session/resume", |frame| {
                let from = frame.pointer("/params/replayFrom").and_then(Value::as_u64);
                let mut frames = Vec::new();
                if from == Some(2) {
                    frames.push(replay(
                        "s-alpha",
                        &[entry("e3", Some("e2"), 3, &assistant("offset honored"))],
                        2,
                        None,
                    ));
                }
                frames.push(session_result(
                    frame,
                    "s-alpha",
                    None,
                    json!({"replayedTo": 3}),
                ));
                frames
            }),
            Step::Expect("_yi/seen", seen_ok),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         key alt-/\n\
         type beta\n\
         key enter\n\
         wait-frame 5000 beta transcript\n\
         key alt-/\n\
         type alpha\n\
         key enter\n\
         wait-frame 5000 offset honored\n\
         wait-frame 1000 replayed world\n\
         quit\n",
    )
}

#[test]
fn live_update_invalidates_offset() -> TestResult {
    run(
        "offset-invalid",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_with_offset),
            Step::Expect("_yi/seen", |frame| {
                // A live update past the offset makes it stale.
                let mut frames = vec![ok(frame, json!({}))];
                frames.extend(stream("s-alpha", 40, &assistant("streamed since")));
                frames
            }),
            Step::Close,
            Step::Accept,
            Step::Expect("initialize", init_reply),
            Step::Expect("session/resume", |frame| {
                let from = frame.pointer("/params/replayFrom").and_then(Value::as_u64);
                let mut frames = Vec::new();
                if from == Some(0) {
                    frames.push(replay(
                        "s-alpha",
                        &[entry("e1", None, 1, &assistant("full replay again"))],
                        0,
                        None,
                    ));
                }
                frames.push(session_result(
                    frame,
                    "s-alpha",
                    None,
                    json!({"replayedTo": 4}),
                ));
                frames
            }),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 5000 streamed since\n\
         wait-frame 8000 full replay again\n\
         wait-frame 1000 !streamed since\n\
         quit\n",
    )
}

/// ⌘ chords reach the same actions as the ⌥ table once the terminal reports the super
/// modifier, and the first one flips the hint bar to ⌘ glyphs.
#[test]
fn cmd_chords_split_close_and_hide_the_sidebar() -> TestResult {
    run(
        "cmd-chords",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         key alt-/\n\
         wait-frame 3000 ⌥n  new\n\
         key esc\n\
         cmd-\\\n\
         wait-frame 3000 no session\n\
         cmd-p\n\
         wait-frame 3000 ⌘⇧N  new\n\
         key esc\n\
         cmd-x\n\
         wait-frame 3000 !no session\n\
         wait-frame 3000 s-beta\n\
         cmd-b\n\
         wait-frame 3000 !s-beta\n\
         cmd-b\n\
         wait-frame 3000 1 SA\n\
         cmd-b\n\
         wait-frame 3000 s-beta\n\
         quit\n",
    )
}

/// ⌘I beside a session opens that session's notebook to the right; ⌘I on it closes it.
#[test]
fn cmd_i_toggles_the_notebook_pane() -> TestResult {
    run(
        "cmd-notebook",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         cmd-i\n\
         wait-frame 3000 ▤ s-alpha\n\
         wait-frame 3000 no kernel cells yet\n\
         cmd-i\n\
         wait-frame 3000 !▤ s-alpha\n\
         wait-frame 3000 replayed world\n\
         quit\n",
    )
}

fn new_session_reply(frame: &Value) -> Vec<Value> {
    let shows = frame
        .pointer("/params/_meta/yi/shows")
        .and_then(Value::as_bool);
    if shows != Some(true) {
        return Vec::new();
    }
    vec![ok(
        frame,
        json!({"sessionId": "s-new", "configOptions": [], "_meta": {"yi": {"name": "s-new"}}}),
    )]
}

/// Opening yi is not resuming: with sessions listed and nothing bound, the first pane still
/// gets a fresh session; a resume is a sidebar pick. Seen with a ledger whose newest row was a
/// deleted worktree's session, which resumed into "unknown session".
#[test]
fn workspace_autostarts_a_new_session_even_when_sessions_are_listed() -> TestResult {
    run_with(
        "auto-new-rows",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/new", new_session_reply),
            Step::Expect("session/list", named_list),
            Step::Expect("session/list", empty_list),
        ],
        "wait-frame 5000 s-new\n\
         quit\n",
        true,
    )
}

/// Bare `yi` opens a working pane: an empty root gets a fresh session without a keypress.
#[test]
fn workspace_autostarts_new_session_when_root_is_empty() -> TestResult {
    run_with(
        "autostart-new",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/new", new_session_reply),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/list", empty_list),
        ],
        "wait-frame 5000 s-new\n\
         quit\n",
        true,
    )
}

/// An edit as the worker reports it: the runtime event the chat renders, then the
/// standard tool update the diff pane reads.
fn edit_push() -> Vec<Value> {
    let patch = "--- a//tmp/demo-root/src/lib.rs\n+++ b//tmp/demo-root/src/lib.rs\n@@ -1,1 +1,2 @@\n old\n+brand new line\n";
    let result = yi_types::event::ToolResult {
        content: vec![Content::Text {
            text: "[lib.rs#1]\nupdated; first change at line 2".to_owned(),
            text_signature: None,
        }],
        details: json!({"path": "/tmp/demo-root/src/lib.rs", "patch": patch}),
        usage: None,
        added_tool_names: None,
        terminate: None,
    };
    vec![
        event(
            "s-alpha",
            20,
            &AgentEvent::ToolExecutionStart {
                tool_call_id: "e1".to_owned(),
                tool_name: "edit".to_owned(),
                args: json!({"path": "/tmp/demo-root/src/lib.rs"}),
            },
        ),
        event(
            "s-alpha",
            21,
            &AgentEvent::ToolExecutionEnd {
                tool_call_id: "e1".to_owned(),
                tool_name: "edit".to_owned(),
                result,
                is_error: false,
            },
        ),
        update(
            "s-alpha",
            json!({"sessionUpdate": "tool_call_update",
            "toolCallId": "e1", "title": "edit", "kind": "edit", "status": "completed",
            "rawOutput": {"patch": patch, "added": 1, "removed": 0}}),
        ),
    ]
}

fn ipython_push() -> Vec<Value> {
    vec![update(
        "s-alpha",
        json!({"sessionUpdate": "tool_call_update",
        "toolCallId": "k1", "title": "ipython", "kind": "execute", "status": "in_progress",
        "rawInput": {"code": "print(1)"}}),
    )]
}

fn tracked_yes(frame: &Value) -> Vec<Value> {
    vec![ok(frame, json!({"tracked": [true]}))]
}

fn tracked_no(frame: &Value) -> Vec<Value> {
    vec![ok(frame, json!({"tracked": [false]}))]
}

/// The tracked round trip is the sequencing point for the editor-reload tests: the console
/// asks only once it has absorbed the agent's edit, so this answer cannot precede that.
fn tracked_no_then_answer(frame: &Value) -> Vec<Value> {
    let mut frames = tracked_no(frame);
    frames.extend(turn(
        "s-alpha",
        30,
        "check the reload",
        &assistant("the edit landed"),
    ));
    frames
}

/// The first edit to a tracked file opens the session's diff pane beside it, the transcript
/// shows the patch inline, and focus stays on the chat pane.
#[test]
fn edit_to_a_tracked_file_opens_the_diff_pane() -> TestResult {
    run(
        "diff-auto",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
            Step::Push(edit_push),
            Step::Expect("_yi/tracked", tracked_yes),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 5000 Review · session · 1 file +1 −0\n\
         wait-frame 3000 brand new line\n\
         type still typing here\n\
         wait-frame 3000 still typing here\n\
         quit\n",
    )
}

/// An edit outside git accumulates but opens nothing; ⌘⇧R shows it on demand.
#[test]
fn untracked_edit_accumulates_without_opening() -> TestResult {
    run(
        "diff-untracked",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
            Step::Push(edit_push),
            Step::Expect("_yi/tracked", tracked_no),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 3000 brand new line\n\
         wait-frame 2000 !Review ·\n\
         cmd-shift-r\n\
         wait-frame 3000 Review · session · 1 file +1 −0\n\
         cmd-shift-r\n\
         wait-frame 3000 !Review ·\n\
         quit\n",
    )
}

/// A finished call as the worker reports it: the start, then the end carrying its result.
fn tool_run(seq: u64, id: &str, name: &str, args: Value, text: &str, details: Value) -> [Value; 2] {
    let result = yi_types::event::ToolResult {
        content: vec![Content::Text {
            text: text.to_owned(),
            text_signature: None,
        }],
        details,
        usage: None,
        added_tool_names: None,
        terminate: None,
    };
    let (tool_call_id, tool_name) = (id.to_owned(), name.to_owned());
    [
        event(
            "s-alpha",
            seq,
            &AgentEvent::ToolExecutionStart {
                tool_call_id: tool_call_id.clone(),
                tool_name: tool_name.clone(),
                args,
            },
        ),
        event(
            "s-alpha",
            seq + 1,
            &AgentEvent::ToolExecutionEnd {
                tool_call_id,
                tool_name,
                result,
                is_error: false,
            },
        ),
    ]
}

/// Real producers: sha1_smol 1.0.1's Makefile read through `cat`, and `diff -u` of a
/// one-line recipe edit to it. Make wants its recipes tab-indented.
fn makefile_push() -> Vec<Value> {
    let patch = include_str!("fixtures/makefile.diff");
    let mut frames = Vec::from(tool_run(
        20,
        "b1",
        "bash",
        json!({"command": "cat Makefile"}),
        include_str!("fixtures/makefile.txt"),
        json!({"exitCode": 0}),
    ));
    frames.extend(tool_run(
        22,
        "e1",
        "edit",
        json!({"path": "/tmp/demo-root/Makefile"}),
        "[Makefile#1]\nupdated; first change at line 13",
        json!({"path": "/tmp/demo-root/Makefile", "patch": patch}),
    ));
    frames.push(update(
        "s-alpha",
        json!({"sessionUpdate": "tool_call_update",
        "toolCallId": "e1", "title": "edit", "kind": "edit", "status": "completed",
        "rawOutput": {"patch": patch, "added": 1, "removed": 0}}),
    ));
    frames
}

/// Incident: a tab is one cell to ratatui and a tab stop to the terminal, so the rest of a card
/// row, its grey pad included, landed past the pane edge where no later frame repainted it.
#[test]
fn tab_indented_cards_put_no_control_character_in_a_cell() -> TestResult {
    let dir = Scratch::new("yi-console-frames-card-tabs")?;
    // Read before the exit code: the drive guard fails the run on the frame this asserts.
    let run = run_opts(
        "card-tabs",
        Some(vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
            Step::Push(makefile_push),
            Step::Expect("_yi/tracked", tracked_no),
        ]),
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 3000 @cargo build\n\
         wait-frame 3000 @cargo clippy --all-targets\n\
         quit\n",
        false,
        SidebarMode::Full,
        Some(dir.to_path_buf()),
        (100, 30),
    );
    let frame = last_frame(&dir)?;
    let control = frame.chars().find(|c| c.is_control() && *c != '\n');
    assert_eq!(
        control, None,
        "a control character reached a cell:\n{frame}"
    );
    run
}

fn why_reply(frame: &Value) -> Vec<Value> {
    let path = frame["params"]["path"].clone();
    let mut answers = vec![
        json!({"line": 2, "uncommitted": true}),
        json!({"line": 40, "error": "git blame failed: fatal: no such path"}),
    ];
    answers.extend(
        (3..9).map(|n| json!({"line": n * 10, "commit": "1a2b3c4d5e6f", "subject": "Add a"})),
    );
    vec![ok(
        frame,
        json!({"path": path, "cap": 8, "unasked": [90, 120], "answers": answers}),
    )]
}

/// Dies with `w` asking nothing once ↓ ran past the last file, though the `▸` still marked
/// one; then with a missing chain read as uncommitted and the hunks past the cap unnamed.
#[test]
fn why_from_review_asks_for_the_marked_file_and_names_what_it_could_not_answer() -> TestResult {
    let last = run_frames(
        "review-why",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
            Step::Push(edit_push),
            Step::Expect("_yi/tracked", tracked_yes),
            Step::Expect("_yi/why", why_reply),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 5000 Review · session · 1 file +1 −0\n\
         key alt-right\n\
         key down\n\
         key down\n\
         key w\n\
         wait-frame 3000 L2 not committed yet\n\
         quit\n",
    )?;
    for needle in ["L40 no chain: git blame failed", "[…] 8 of 10 hunks asked"] {
        assert!(last.contains(needle), "{needle}\n{last}");
    }
    Ok(())
}

/// Dies with one stray `l` in Review landing the branch: the first press shows what a second
/// would run, another key cancels it, and only the second press sends it.
#[test]
fn landing_from_review_asks_for_a_second_press() -> TestResult {
    run(
        "review-land",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         cmd-shift-r\n\
         wait-frame 3000 Review · session\n\
         key alt-right\n\
         key l\n\
         wait-frame 3000 │ l again to /land s-alpha · any other\n\
         key x\n\
         wait-frame 3000 !l again to /land\n\
         key l\n\
         key l\n\
         wait-frame 3000 landing: the gate's jobs\n\
         quit\n",
    )
}

fn unnamed_list(frame: &Value) -> Vec<Value> {
    vec![ok(
        frame,
        json!({"sessions": [
            {"sessionId": "s-alpha", "cwd": "/tmp/demo-root", "_meta": {"yi": {"attached": false}}},
        ]}),
    )]
}

/// Dies with a pull request titled "untitled": a session with no title lands nothing from
/// Review and says how to name the landing.
#[test]
fn an_untitled_session_does_not_land_from_review() -> TestResult {
    run(
        "review-untitled",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", unnamed_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
        ],
        "wait-frame 5000 SA\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         cmd-shift-r\n\
         wait-frame 3000 Review · session\n\
         key alt-right\n\
         key l\n\
         key l\n\
         wait-frame 3000 this session has no title yet: /land <title> in its chat\n\
         wait-frame 1000 !landing: the gate's jobs\n\
         quit\n",
    )
}

/// The first kernel cell opens the notebook pane, and that spends the session's one
/// automatic side pane: a later tracked edit no longer opens the diff.
#[test]
fn first_kernel_cell_opens_the_notebook_and_spends_the_auto_side() -> TestResult {
    run(
        "side-once",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
            Step::Push(ipython_push),
            Step::Push(edit_push),
            Step::Expect("_yi/tracked", tracked_yes),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 5000 ▤ s-alpha\n\
         wait-frame 5000 brand new line\n\
         wait-frame 2000 !Review ·\n\
         quit\n",
    )
}

fn other_root_ledger(frame: &Value) -> Vec<Value> {
    vec![ok(
        frame,
        json!({"sessions": [
            {"sessionId": "s-gamma", "title": "s-gamma", "cwd": "/tmp/other-root",
             "_meta": {"yi": {"attached": false, "unseen": 0, "lastState": "idle", "lastEventMs": 1}}},
        ]}),
    )]
}

fn other_and_hidden_roots_ledger(frame: &Value) -> Vec<Value> {
    vec![ok(
        frame,
        json!({"sessions": [
            {"sessionId": "s-gamma", "title": "s-gamma", "cwd": "/tmp/other-root",
             "_meta": {"yi": {"attached": false, "unseen": 0, "lastState": "idle", "lastEventMs": 1}}},
            {"sessionId": "s-hidden", "title": "quiet", "cwd": "/tmp/hidden-root",
             "_meta": {"yi": {"attached": false, "unseen": 0, "lastState": "idle", "lastEventMs": 1}}},
        ]}),
    )]
}
fn subagent_push() -> Vec<Value> {
    vec![update(
        "s-alpha",
        json!({"sessionUpdate": "_yi/subagent_update", "id": "c1",
        "name": "grep-bot-sub-1a2b3c4d", "status": "running", "activity": "executing",
        "toolUseCount": 2, "tokenCount": 100}),
    )]
}

fn sidebar_order(frame: &str, needles: &[&str]) -> Result<Vec<usize>, String> {
    let rows: Vec<&str> = frame.lines().collect();
    needles
        .iter()
        .map(|needle| {
            rows.iter()
                .position(|row| row.contains(needle))
                .ok_or_else(|| format!("no row holds {needle:?}:\n{frame}"))
        })
        .collect()
}

/// A click on a workspace's header folds its sessions away and a second click brings them back.
#[test]
fn a_click_on_a_workspace_header_folds_it() -> TestResult {
    run(
        "fold",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", other_root_ledger),
        ],
        "wait-frame 5000 s-beta\n\
         wait-frame 3000 demo-root 2 ▾\n\
         mouse down 3 2\n\
         mouse up 3 2\n\
         wait-frame 3000 demo-root 2 ▸\n\
         wait-frame 3000 !s-alpha\n\
         wait-frame 3000 s-gamma\n\
         mouse down 3 2\n\
         mouse up 3 2\n\
         wait-frame 3000 s-alpha\n\
         wait-frame 3000 demo-root 2 ▾\n\
         quit\n",
    )
}

/// An arrow reaches a workspace's header and `enter` folds it, so a folded group is not
/// mouse-only; the rows come back the same way.
#[test]
fn an_arrow_and_enter_reach_a_workspace_header_and_fold_it() -> TestResult {
    run(
        "keyboard-fold",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", other_root_ledger),
        ],
        "wait-frame 5000 s-beta\n\
         wait-frame 3000 demo-root 2 ▾\n\
         key up\n\
         key enter\n\
         wait-frame 3000 demo-root 2 ▸\n\
         wait-frame 3000 !s-alpha\n\
         key enter\n\
         wait-frame 3000 s-alpha\n\
         wait-frame 3000 demo-root 2 ▾\n\
         quit\n",
    )
}

fn new_in_other_root(frame: &Value) -> Vec<Value> {
    if frame.pointer("/params/cwd") == Some(&json!("/tmp/other-root")) {
        return vec![session_result(frame, "s-new", None, json!({}))];
    }
    vec![json!({"jsonrpc": "2.0", "id": id_of(frame),
                "error": {"code": -32602, "message": "started in the wrong root"}})]
}

/// The `+` at a workspace header's end starts a session in that workspace, not the console's.
#[test]
fn a_workspace_headers_plus_starts_a_session_there() -> TestResult {
    let frame = run_frames(
        "plus",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", other_root_ledger),
            Step::Expect("session/new", new_in_other_root),
        ],
        "wait-frame 5000 s-beta\n\
         mouse down 16 5\n\
         mouse up 16 5\n\
         wait-frame 3000 idle · 0s\n\
         quit\n",
    )?;
    let at = sidebar_order(&frame, &["demo-root 2 ▾", "other-root 2 ▾", "idle · 0s"])?;
    assert!(at.is_sorted(), "{at:?}\n{frame}");
    Ok(())
}

/// A press on the sidebar's own New row starts a session in the console's root.
#[test]
fn the_sidebars_new_row_starts_a_session() -> TestResult {
    run(
        "new",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/new", new_session_reply),
        ],
        "wait-frame 5000 s-beta\n\
         mouse down 3 0\n\
         mouse up 3 0\n\
         wait-frame 3000 SN  s-new\n\
         quit\n",
    )
}

fn new_unnamed_reply(frame: &Value) -> Vec<Value> {
    let shows = frame
        .pointer("/params/_meta/yi/shows")
        .and_then(Value::as_bool);
    if shows != Some(true) {
        return Vec::new();
    }
    vec![ok(
        frame,
        json!({"sessionId": "s-new", "configOptions": []}),
    )]
}

fn named_by_the_prompt(frame: &Value) -> Vec<Value> {
    vec![ok(
        frame,
        json!({"sessions": [
            {"sessionId": "s-new", "cwd": "/tmp/demo-root", "title": "name this chat",
             "_meta": {"yi": {"attached": true, "lastState": "idle"}}},
        ]}),
    )]
}

/// Dies with an unstarted chat row saying `untitled`, or one that cannot take the first prompt's
/// own words: the row says New chat until the daemon names it at submit, then draws that name.
#[test]
fn a_new_chat_says_new_chat_until_the_first_prompt_names_it() -> TestResult {
    run(
        "unnamed",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/new", new_unnamed_reply),
            Step::Expect("session/prompt", seen_ok),
            Step::Expect("session/list", named_by_the_prompt),
        ],
        "wait-frame 5000 s-beta\n\
         mouse down 3 0\n\
         mouse up 3 0\n\
         wait-frame 3000 ask below, or start with\n\
         wait-frame 3000 New chat\n\
         wait-frame 3000 !untitled\n\
         type name this chat\n\
         key enter\n\
         wait-frame 3000 name this chat\n\
         quit\n",
    )
}

fn project_order_saved(frame: &Value) -> Vec<Value> {
    let moved = json!(["/tmp/other-root", "/tmp/demo-root"]);
    if frame["params"]["id"] != "console.projectOrder" || frame["params"]["value"] != moved {
        return vec![];
    }
    vec![ok(frame, json!({"rows": []}))]
}

/// Another client saved an order since this console read it.
fn project_order_refused(frame: &Value) -> Vec<Value> {
    if frame["params"]["was"] != json!(["/tmp/demo-root", "/tmp/other-root"]) {
        return vec![];
    }
    let why = "console.projectOrder was changed elsewhere, so this change was not saved";
    let error = json!({"code": -32602, "message": why});
    vec![json!({"jsonrpc": "2.0", "id": frame["id"], "error": error})]
}

fn order_read_again(frame: &Value) -> Vec<Value> {
    let now = json!(["/tmp/third-root", "/tmp/demo-root", "/tmp/other-root"]);
    vec![ok(
        frame,
        json!({"rows": [{"id": "console.projectOrder", "value": now}]}),
    )]
}

fn project_order_over_the_new_one(frame: &Value) -> Vec<Value> {
    let was = json!(["/tmp/third-root", "/tmp/demo-root", "/tmp/other-root"]);
    let moved = json!(["/tmp/third-root", "/tmp/other-root", "/tmp/demo-root"]);
    if frame["params"]["was"] != was || frame["params"]["value"] != moved {
        return vec![];
    }
    vec![ok(frame, json!({"rows": []}))]
}

/// Dies with a move written over an order another client saved, or refused without a word.
#[test]
fn a_move_over_an_order_changed_elsewhere_is_refused_and_the_new_one_shown() -> TestResult {
    let frame = run_frames_ordered(
        "project-order-stale",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", other_root_ledger),
            Step::Expect("_yi/set_default", project_order_refused),
            Step::Expect("_yi/settings", order_read_again),
            Step::Expect("_yi/set_default", project_order_over_the_new_one),
        ],
        "wait-frame 5000 s-beta\n\
         wait-frame 3000 demo-root 2 ▾\n\
         key alt-shift-down\n\
         wait-frame 3000 was changed elsewhere\n\
         wait-idle 3000\n\
         key alt-shift-down\n\
         wait-idle 3000\n\
         quit\n",
        vec!["/tmp/demo-root".to_owned(), "/tmp/other-root".to_owned()],
    )?;
    let at = sidebar_order(&frame, &["other-root 1 ▾", "demo-root 2 ▾"])?;
    assert!(at.is_sorted(), "{at:?}\n{frame}");
    Ok(())
}

/// The file could not be written, so it holds what this console started with.
fn project_order_unwritten(frame: &Value) -> Vec<Value> {
    let error = json!({"code": -32602, "message": "config.json: Permission denied"});
    vec![json!({"jsonrpc": "2.0", "id": frame["id"], "error": error})]
}

fn first_order_read_again(frame: &Value) -> Vec<Value> {
    let now = json!(["/tmp/demo-root", "/tmp/other-root"]);
    vec![ok(
        frame,
        json!({"rows": [{"id": "console.projectOrder", "value": now}]}),
    )]
}

fn project_order_over_the_first(frame: &Value) -> Vec<Value> {
    let was = json!(["/tmp/demo-root", "/tmp/other-root"]);
    let moved = json!(["/tmp/other-root", "/tmp/demo-root"]);
    if frame["params"]["was"] != was || frame["params"]["value"] != moved {
        return vec![];
    }
    vec![ok(frame, json!({"rows": []}))]
}

/// Dies with a move judged against an order that was never saved, after one Yi could not write.
#[test]
fn a_move_after_one_that_was_not_saved_is_made_over_what_the_file_holds() -> TestResult {
    let frame = run_frames_ordered(
        "project-order-unwritten",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", other_root_ledger),
            Step::Expect("_yi/set_default", project_order_unwritten),
            Step::Expect("_yi/settings", first_order_read_again),
            Step::Expect("_yi/set_default", project_order_over_the_first),
        ],
        "wait-frame 5000 s-beta\n\
         wait-frame 3000 demo-root 2 ▾\n\
         key alt-shift-down\n\
         wait-frame 3000 Permission denied\n\
         wait-idle 3000\n\
         key alt-shift-down\n\
         wait-idle 3000\n\
         quit\n",
        vec!["/tmp/demo-root".to_owned(), "/tmp/other-root".to_owned()],
    )?;
    let at = sidebar_order(&frame, &["other-root 1 ▾", "demo-root 2 ▾"])?;
    assert!(at.is_sorted(), "{at:?}\n{frame}");
    Ok(())
}

fn filtered_project_order_saved(frame: &Value) -> Vec<Value> {
    let moved = json!(["/tmp/other-root", "/tmp/demo-root", "/tmp/hidden-root"]);
    if frame["params"]["id"] != "console.projectOrder" || frame["params"]["value"] != moved {
        return vec![];
    }
    vec![ok(frame, json!({"rows": []}))]
}

#[test]
fn moving_a_project_saves_the_exact_order_and_swaps_the_sidebar() -> TestResult {
    let frame = run_frames(
        "project-order",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", other_root_ledger),
            Step::Expect("_yi/set_default", project_order_saved),
        ],
        "wait-frame 5000 s-beta\n\
         wait-frame 3000 demo-root 2 ▾\n\
         key alt-shift-down\n\
         wait-idle 3000\n\
         quit\n",
    )?;
    let at = sidebar_order(&frame, &["other-root 1 ▾", "demo-root 2 ▾"])?;
    assert!(at.is_sorted(), "{at:?}\n{frame}");
    Ok(())
}

#[test]
fn the_console_starts_with_the_saved_project_order() -> TestResult {
    let frame = run_frames_ordered(
        "project-order-startup",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", other_root_ledger),
        ],
        "wait-frame 5000 other-root 1 ▾\nquit\n",
        vec!["/tmp/other-root".to_owned(), "/tmp/demo-root".to_owned()],
    )?;
    let at = sidebar_order(&frame, &["other-root 1 ▾", "demo-root 2 ▾"])?;
    assert!(at.is_sorted(), "{at:?}\n{frame}");
    Ok(())
}

#[test]
fn a_filtered_project_drag_saves_every_root() -> TestResult {
    run(
        "project-order-filtered",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", other_and_hidden_roots_ledger),
            Step::Expect("_yi/set_default", filtered_project_order_saved),
        ],
        "wait-frame 5000 s-beta\n\
         mouse down 3 1\nmouse up 3 1\ntype s-\n\
         wait-frame 3000 !hidden-root\n\
         mouse down 3 2\nmouse drag 3 5\nmouse up 3 5\n\
         wait-idle 3000\nkey esc\n\
         wait-frame 3000 hidden-root 1 ▾\nquit\n",
    )
}

/// A press on the sidebar's Search row turns it into an input that filters the sessions in place:
/// the palette stays shut, a typed name hides the rest, and esc brings them back.
#[test]
fn the_sidebars_search_row_filters_the_sessions_in_place() -> TestResult {
    run(
        "search",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
        ],
        "wait-frame 5000 s-beta\n\
         mouse down 3 1\n\
         mouse up 3 1\n\
         type beta\n\
         wait-frame 3000 ⌕ beta\n\
         wait-frame 3000 !s-alpha\n\
         wait-frame 3000 s-beta\n\
         wait-frame 3000 !Command Palette\n\
         key esc\n\
         wait-frame 3000 s-alpha\n\
         quit\n",
    )
}

fn pinned_at(frame: &Value) -> Vec<Value> {
    vec![ok(frame, json!({"pinnedMs": 5}))]
}

/// Pin on a session's menu lifts it into PINNED, and its menu then offers Unpin.
#[test]
fn pin_from_the_menu_moves_a_session_under_pinned() -> TestResult {
    let frame = run_frames(
        "pin",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("_yi/pin", pinned_at),
        ],
        "wait-frame 5000 s-beta\n\
         mouse right 3 4\n\
         wait-frame 3000 Pin\n\
         key down\nkey down\nkey enter\n\
         wait-frame 3000 PINNED\n\
         mouse right 3 3\n\
         wait-frame 3000 Unpin\n\
         key esc\n\
         wait-frame 3000 !Unpin\n\
         quit\n",
    )?;
    let at = sidebar_order(&frame, &["PINNED", "s-beta", "demo-root 1 ▾", "s-alpha"])?;
    assert!(at.is_sorted(), "{at:?}\n{frame}");
    assert_eq!(
        frame.matches("s-beta").count(),
        1,
        "a pinned session is not repeated in its group:\n{frame}"
    );
    let row = frame.lines().find(|line| line.contains("s-beta"));
    assert!(
        row.is_some_and(|row| row.contains('▴')),
        "a pinned row wears the pin mark:\n{frame}"
    );
    Ok(())
}

/// The palette's pin key pins the session it has picked, not the focused one, and the palette
/// then marks it; the reply only pins `s-beta`, so a pin sent for another leaves no mark.
#[test]
fn the_palettes_pin_key_pins_the_picked_session_and_marks_it() -> TestResult {
    let only_beta = |frame: &Value| {
        let params = &frame["params"];
        let beta = params["sessionId"] == "s-beta" && params["pinned"] == true;
        vec![ok(
            frame,
            json!({"pinnedMs": if beta { json!(5) } else { Value::Null }}),
        )]
    };
    run(
        "palette-pin",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("_yi/pin", only_beta),
        ],
        "wait-frame 5000 s-beta\n\
         key alt-/\n\
         type beta\n\
         wait-frame 3000 Command Palette\n\
         key alt-p\n\
         wait-frame 3000 ▴ s-beta\n\
         quit\n",
    )
}

/// A child reported over `_yi/subagent_update` shows under its parent in the sidebar.
#[test]
fn subagent_rows_render_under_parent() -> TestResult {
    run(
        "children",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
            Step::Push(subagent_push),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 5000 └GR grep-bot-sub-1a2b3c4 ◐\n\
         quit\n",
    )
}

/// Dies with a resumed session's children missing from the pane: the console replays the child
/// trail through the reducer the solo screen runs, and draws the one row that reducer lands.
#[test]
fn a_replayed_finished_child_leaves_no_row() -> TestResult {
    let frame = run_frames(
        "child-rows-replay",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_child_rows),
            Step::Expect("_yi/seen", seen_ok),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         quit\n",
    )?;
    assert!(!frame.contains("Scout"), "{frame}");
    Ok(())
}

fn editor_file(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "yi-console-editor-{}-{name}.rs",
        std::process::id()
    ))
}

fn seed_editor_file(name: &str, body: &str) -> Result<PathBuf, Box<dyn Error>> {
    let path = editor_file(name);
    std::fs::write(&path, body)?;
    Ok(path)
}

pub(crate) fn open_editor_script(path: &std::path::Path, rest: &str) -> String {
    editor_script(path, "", rest)
}

/// Opening a file keeps the chat pane beside the editor, so the transcript still shows what the
/// agent did.
fn split_editor_script(path: &std::path::Path, rest: &str) -> String {
    editor_script(path, "", rest)
}

fn editor_script(path: &std::path::Path, split: &str, rest: &str) -> String {
    format!(
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 replayed world\n\
         {split}key alt-/\ntype e {}\nkey enter\nwait-frame 3000 ✎ \n{rest}",
        path.display()
    )
}

/// At 99 columns beside the full sidebar the hint row drops whole keys by rank,
/// notebook then sidebar, and still ends in `⌥? keys` rather than a key cut in half.
#[test]
fn the_hint_row_keeps_whole_keys() -> TestResult {
    let frame = run_frames_with(
        "hint-row",
        session_fixture(),
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         quit\n",
        SidebarMode::Full,
        99,
    )?;
    let last = frame.lines().last().unwrap_or_default();
    let keys: Vec<String> = last
        .trim_end_matches(['"', ',', ' '])
        .rsplit("⌥,")
        .next()
        .unwrap_or_default()
        .split('│')
        .map(|key| key.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    assert_eq!(
        keys,
        ["⌥/ command palette", "⌥n new session", "⌥g diff", "⌥? keys"],
        "whole keys drop and ⌥? keys stays: {last:?}"
    );
    Ok(())
}

/// Ghostty and kitty take ⌘1..9, ⌘⇧T, ⌘J, ⌘G, ⌘E, ⌘R and ⌘? first, so the overlay and the
/// hint row name chords both deliver, and rail slots name only their ⌥ chord.
#[test]
fn cmd_hints_name_alt_for_chords_the_terminal_takes() -> TestResult {
    let dir = Scratch::new("yi-console-frames-cmd-held")?;
    run_opts(
        "cmd-held",
        Some(session_fixture()),
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         cmd-/\n\
         wait-frame 3000 ↑↓ move · ←→ tab\n\
         quit\n",
        false,
        SidebarMode::Full,
        Some(dir.to_path_buf()),
        (160, 40),
    )?;
    let frame = last_frame(&dir)?;
    let row = |what: &str| {
        frame
            .lines()
            .find(|line| line.contains(what))
            .unwrap_or_default()
    };
    for (what, key) in [
        ("notebook pane", "⌘I"),
        ("review pane", "⌘⇧R"),
        ("open a file in a pane", "⌘O"),
        ("all keys, in settings", "⌘/"),
        ("jump to rail slot 1..9", "⌥1..9"),
        ("new tab · next · previous", "⌘⇧O"),
        ("editor: save, find, undo, redo", "⌘S ⌘⇧L ⌘U ⌘⇧U"),
        ("command palette", "⌘P"),
        ("close pane", "⌘X"),
    ] {
        let at = row(what)
            .find(what)
            .map(|at| row(what).get(at..).unwrap_or_default());
        let after = at.unwrap_or_default().trim_start_matches(what).trim_start();
        assert!(
            after.starts_with(key),
            "{key:?} after {what:?} in {:?}",
            row(what)
        );
    }
    let hints = frame.lines().last().unwrap_or_default();
    assert!(
        hints.contains("⌘P  command palette") && hints.contains("⌘⇧R  diff │  ⌘/  keys"),
        "the hint row names only chords Ghostty delivers: {hints:?}"
    );
    Ok(())
}

pub(crate) fn session_fixture() -> Vec<Step> {
    vec![
        Step::Expect("initialize", init_reply),
        Step::Expect("session/list", two_session_list),
        Step::Expect("session/list", empty_list),
        Step::Expect("session/resume", resume_alpha),
        Step::Expect("_yi/seen", seen_ok),
    ]
}

/// `e <path>` opens a file in the pane; typing marks it dirty and ⌘S writes it back.
#[test]
fn editor_opens_types_and_saves() -> TestResult {
    let path = seed_editor_file("save", "fn main() {}\n")?;
    run(
        "editor-save",
        session_fixture(),
        &open_editor_script(
            &path,
            "wait-frame 3000 fn main\nkey end\ntype  // done\nwait-frame 3000 .rs ●\n\
             cmd-s\nwait-frame 3000 saved\nwait-frame 3000 !.rs ●\nquit\n",
        ),
    )?;
    assert_eq!(std::fs::read_to_string(&path)?, "fn main() {} // done\n");
    let _ = std::fs::remove_file(&path);
    Ok(())
}

/// ⌘U undoes the last edit and ⌘⇧U redoes it; Ghostty holds ⌘Z and ⌘⇧Z for its own undo.
#[test]
fn cmd_u_undoes_and_cmd_shift_u_redoes() -> TestResult {
    let path = seed_editor_file("undo", "fn main() {}\n")?;
    run(
        "editor-undo",
        session_fixture(),
        &open_editor_script(
            &path,
            "wait-frame 3000 fn main\nkey end\ntype  // gone\nwait-frame 3000 // gone\n\
             cmd-u\nwait-frame 3000 !// gone\ncmd-shift-u\nwait-frame 3000 // gone\nquit\n",
        ),
    )?;
    let _ = std::fs::remove_file(&path);
    Ok(())
}

/// ⌘U in a chat pane undoes the draft's last edit and ⌘⇧U redoes it, as in the editor.
#[test]
fn cmd_u_undoes_the_chat_draft() -> TestResult {
    run(
        "chat-undo",
        session_fixture(),
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         type undo me\n\
         wait-frame 3000 undo me\n\
         cmd-u\n\
         wait-frame 3000 !undo me\n\
         wait-frame 3000 undo m\n\
         cmd-shift-u\n\
         wait-frame 3000 undo me\n\
         quit\n",
    )
}

/// A click places the cursor on that cell; a drag selects, and backspace removes the run.
#[test]
fn editor_click_places_cursor_and_drag_selects() -> TestResult {
    let path = seed_editor_file("mouse", "abcdef\nsecond\n")?;
    // The chat keeps the left half after the file opens. The editor's gutter shifts the input
    // cells two columns right of their visible text, so `c` is x=64 and `a` is x=62.
    run(
        "editor-mouse",
        session_fixture(),
        &open_editor_script(
            &path,
            "wait-frame 3000 abcdef\nmouse down 64 4\nmouse up 64 4\ntype X\n\
             wait-frame 3000 abXcdef\nmouse down 62 4\nmouse drag 64 4\nmouse up 64 4\n\
             key backspace\nwait-frame 3000 Xcdef\nwait-frame 3000 !abXcdef\nquit\n",
        ),
    )?;
    let _ = std::fs::remove_file(&path);
    Ok(())
}

fn agent_rewrites_reload_file() -> Vec<Value> {
    let path = editor_file("reload");
    let _write = std::fs::write(&path, "rewritten by the agent\n");
    vec![update(
        "s-alpha",
        json!({"sessionUpdate": "tool_call_update",
        "toolCallId": "e9", "title": "edit", "kind": "edit", "status": "completed",
        "rawOutput": {"patch": format!("--- a/{0}\n+++ b/{0}\n@@ -1,1 +1,1 @@\n-old\n+rewritten by the agent\n", path.display()),
                      "added": 1, "removed": 1}}),
    )]
}

/// A clean editor follows the agent's edit to the same file without asking.
#[test]
fn agent_edit_reloads_clean_editor_silently() -> TestResult {
    let path = seed_editor_file("reload", "old\n")?;
    // The daemon list poll (every 5 s) holds the rewrite back until the editor has read the
    // original; the answer pushed after `_yi/tracked` is what says the console absorbed it.
    let mut fixture = session_fixture();
    fixture.push(Step::Expect("session/list", empty_list));
    fixture.push(Step::Push(agent_rewrites_reload_file));
    fixture.push(Step::Expect("_yi/tracked", tracked_no_then_answer));
    run(
        "editor-reload",
        fixture,
        &split_editor_script(
            &path,
            "wait-frame 3000 1 old\nwait-frame 9000 1 rewritten by the agent\n\
             wait-frame 9000 the edit landed\n\
             wait-frame 2000 !file changed on disk\nquit\n",
        ),
    )?;
    let _ = std::fs::remove_file(&path);
    Ok(())
}

fn agent_rewrites_dirty_file() -> Vec<Value> {
    let path = editor_file("dirty");
    let _write = std::fs::write(&path, "rewritten underneath\n");
    vec![update(
        "s-alpha",
        json!({"sessionUpdate": "tool_call_update",
        "toolCallId": "e10", "title": "edit", "kind": "edit", "status": "completed",
        "rawOutput": {"patch": format!("--- a/{0}\n+++ b/{0}\n@@ -1,1 +1,1 @@\n-old\n+rewritten underneath\n", path.display()),
                      "added": 1, "removed": 1}}),
    )]
}

/// A dirty editor shows the stale bar instead of losing the draft; `r` takes the disk copy.
#[test]
fn dirty_editor_shows_reload_bar_and_r_reloads() -> TestResult {
    let path = seed_editor_file("dirty", "old\n")?;
    let mut fixture = session_fixture();
    fixture.push(Step::Expect("session/list", empty_list));
    fixture.push(Step::Push(agent_rewrites_dirty_file));
    fixture.push(Step::Expect("_yi/tracked", tracked_no_then_answer));
    run(
        "editor-dirty",
        fixture,
        &split_editor_script(
            &path,
            "wait-frame 3000 1 old\nkey end\ntype er draft\nwait-frame 3000 1 older draft\n\
             wait-frame 9000 the edit landed\n\
             wait-frame 3000 file changed on disk\nkey r\n\
             wait-frame 3000 1 rewritten underneath\n\
             wait-frame 3000 !file changed on disk\nquit\n",
        ),
    )?;
    let _ = std::fs::remove_file(&path);
    Ok(())
}

/// ⌘⇧L then `/needle` scrolls the editor to the match; Ghostty holds ⌘F and kitty ⌘L.
#[test]
fn cmd_shift_l_scrolls_to_match() -> TestResult {
    let body: String = (1..=60)
        .map(|n| {
            if n == 55 {
                "let needle = 1;\n".to_owned()
            } else {
                format!("line {n}\n")
            }
        })
        .collect();
    let path = seed_editor_file("find", &body)?;
    run(
        "editor-find",
        session_fixture(),
        &open_editor_script(
            &path,
            "wait-frame 3000 line 1\nwait-frame 2000 !needle\ncmd-shift-l\ntype needle\nkey enter\n\
             wait-frame 3000 let needle = 1;\nquit\n",
        ),
    )?;
    let _ = std::fs::remove_file(&path);
    Ok(())
}

/// Once a second pane exists the corners are rounded and the focused pane wears a reversed
/// chip; nothing sits between the transcript and the composer (M10).
#[test]
fn rounded_borders_and_context_strip_render() -> TestResult {
    run(
        "polish",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
            Step::Push(edit_push),
            Step::Expect("_yi/tracked", tracked_no),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         key alt-v\n\
         key alt-left\n\
         wait-frame 3000 ╭\n\
         wait-frame 3000 ❯ s-alpha\n\
         wait-frame 3000 !touched\n\
         quit\n",
    )
}

fn long_rust_file(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    // A block comment opens on line 1 and closes on line 70, so every row a scrolled
    // viewport shows sits inside a construct that began above it.
    let mut body = String::from("/* the header comment this file opens with\n");
    for n in 2..=69 {
        body.push_str(&format!("   still inside the comment, line {n}\n"));
    }
    body.push_str("*/\nfn after() -> u32 { 7 }\n");
    let path = editor_file(name);
    std::fs::write(&path, body)?;
    Ok(path)
}

/// A file taller than its pane wears a scroll bar, and the wheel moves the viewport
/// without the cursor dragging it back.
#[test]
fn the_editor_shows_a_scroll_bar_and_the_wheel_moves_it() -> TestResult {
    let path = long_rust_file("scroll")?;
    let mut script = String::from("wait-frame 3000 the header comment\nwait-frame 3000 \u{2503}\n");
    for _ in 0..12 {
        script.push_str("mouse scrolldown 60 8\n");
    }
    script.push_str(
        "wait-frame 3000 40    still inside\nwait-frame 3000 !the header comment\n\
         wait-frame 3000 ┃\nquit\n",
    );
    run(
        "editor-scroll",
        session_fixture(),
        &open_editor_script(&path, &script),
    )?;
    let _ = std::fs::remove_file(&path);
    Ok(())
}

/// A lone chat pane is the chat itself and wears no frame or title; the frame arrives with
/// the second pane, whose edge it separates, and leaves with it.
#[test]
fn a_lone_chat_pane_wears_no_frame() -> TestResult {
    run(
        "lone-pane",
        session_fixture(),
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 3000 !❯ s-alpha\n\
         wait-frame 3000 !┬\n\
         key alt-v\n\
         wait-frame 3000 ❯ s-alpha\n\
         wait-frame 3000 ┬\n\
         key alt-x\n\
         wait-frame 3000 !❯ s-alpha\n\
         wait-frame 3000 replayed world\n\
         quit\n",
    )
}

/// ctrl+c is the solo vocabulary: a drafted prompt clears, an idle composer warns, and a
/// second press inside the window quits the console while leaving the daemon running.
#[test]
fn ctrl_c_clears_the_draft_then_warns_then_leaves_the_daemon_running() -> TestResult {
    run(
        "ctrl-c",
        session_fixture(),
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         type draft text\n\
         wait-frame 3000 draft text\n\
         key ctrl-c\n\
         wait-frame 3000 !draft text\n\
         key ctrl-c\n\
         wait-frame 3000 leaves the daemon running\n\
         key ctrl-c\n\
         wait-frame 3000 the console quit before this frame\n",
    )
}

/// Dies with the daemon's own exit painted as an error: the console waited out a fixed two
/// seconds after `_yi/shutdown`, and the closed socket showed "disconnected" in that gap.
#[test]
fn stopping_the_daemon_quits_without_a_disconnect_banner() -> TestResult {
    let mut fixture = session_fixture();
    fixture.push(Step::Expect("_yi/shutdown", seen_ok));
    fixture.push(Step::Close);
    let last = run_frames(
        "ctrl-c-daemon-exit",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         key alt-/\n\
         wait-frame 3000 actions\n\
         type stop the daemon\n\
         wait-frame 3000 ▸ stop the daemon and quit\n\
         key enter\n\
         wait-frame 3000 the console quit before this frame\n",
    )?;
    assert!(
        !last.contains("disconnected"),
        "the daemon's requested exit was painted as an error:\n{last}"
    );
    Ok(())
}

/// Dies with ctrl+c on an open `/` popup arming the quit note while the popup stayed:
/// the popup took the key and ignored it, and the console counted it as the first of two.
#[test]
fn ctrl_c_closes_an_open_popup_without_arming_the_quit() -> TestResult {
    run(
        "ctrl-c-popup",
        session_fixture(),
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         type /\n\
         wait-frame 3000 plantree\n\
         key ctrl-c\n\
         wait-frame 3000 !plantree\n\
         wait-frame 3000 !leaves the daemon running\n\
         quit\n",
    )
}

/// With focus off the chat a drafted box is not this key's business: the draft stays and the
/// press is the first of the two that quit the console.
#[test]
fn ctrl_c_off_the_chat_arms_the_quit_and_keeps_the_draft() -> TestResult {
    run(
        "ctrl-c-sidebar",
        session_fixture(),
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         type draft text\n\
         key tab\n\
         key ctrl-c\n\
         wait-frame 3000 leaves the daemon running\n\
         wait-frame 3000 draft text\n\
         quit\n",
    )
}

/// Dies with ctrl+c forwarded into a pending approval, which ignores it: the press armed no
/// quit, so a second one could not quit the console while the approval waited.
#[test]
fn ctrl_c_over_a_pending_approval_still_quits_without_stopping_the_daemon() -> TestResult {
    let mut fixture = session_fixture();
    fixture.push(Step::Push(permission_request));
    run(
        "ctrl-c-approval",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 5000 rm -rf target\n\
         key ctrl-c\n\
         wait-frame 3000 leaves the daemon running\n\
         key ctrl-c\n\
         wait-frame 3000 the console quit before this frame\n",
    )
}

/// ⌥q leaves: the console exits and no `_yi/shutdown` reaches the daemon.
#[test]
fn alt_q_detaches_and_leaves_the_daemon_running() -> TestResult {
    run(
        "detach",
        session_fixture(),
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         key alt-q\n\
         wait-frame 3000 the console quit before this frame\n",
    )
}

#[expect(
    clippy::disallowed_methods,
    reason = "the fixture dates its sessions against the clock the ages are read from"
)]
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

fn named_list(frame: &Value) -> Vec<Value> {
    let now = now_ms();
    vec![ok(
        frame,
        json!({"sessions": [
            {"sessionId": "s-alpha", "cwd": "/tmp/demo-root", "title": "fix login bug",
             "_meta": {"yi": {"attached": false, "createdAt": now - 3 * 3_600_000}}},
            {"sessionId": "s-beta", "cwd": "/tmp/demo-root", "title": "release notes",
             "_meta": {"yi": {"attached": false, "createdAt": now - 5 * 60_000}}},
        ]}),
    )]
}

/// Echoes the resumed id into the transcript, so a frame says which row Enter opened.
fn resume_named(frame: &Value) -> Vec<Value> {
    let id = frame
        .pointer("/params/sessionId")
        .and_then(Value::as_str)
        .unwrap_or("?")
        .to_owned();
    vec![
        replay(
            &id,
            &[entry("e1", None, 1, &assistant(&format!("resumed {id}")))],
            0,
            None,
        ),
        session_result(frame, &id, None, json!({"replayedTo": 1})),
    ]
}

fn two_root_ledger(frame: &Value) -> Vec<Value> {
    vec![ok(
        frame,
        json!({"sessions": [
            {"sessionId": "s-gamma", "title": "s-gamma", "cwd": "/tmp/other-root",
             "_meta": {"yi": {"attached": false, "unseen": 0, "lastState": "idle",
                              "lastEventMs": now_ms()}}},
        ]}),
    )]
}

/// Rows group under their workspace, the console's own first, ranked by need, then recency.
#[test]
fn rows_group_by_workspace_and_rank_by_need_inside_it() -> TestResult {
    let frame = run_frames(
        "root-groups",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", named_list),
            Step::Expect("session/list", two_root_ledger),
        ],
        "wait-frame 5000 1 RE  release notes\n\
         wait-frame 3000 3 SG  s-gamma\n\
         quit\n",
    )?;
    let needles = [
        "demo-root 2 ▾",
        "1 RE  release notes",
        "2 FI  fix login bug",
        "other-root 1 ▾",
        "3 SG  s-gamma",
    ];
    let at = sidebar_order(&frame, &needles)?;
    assert!(at.is_sorted(), "{at:?}\n{frame}");
    Ok(())
}

/// The resumed session's worker reports a turn starting, the way a prompt does.
fn resume_then_run(frame: &Value) -> Vec<Value> {
    let id = frame
        .pointer("/params/sessionId")
        .and_then(Value::as_str)
        .unwrap_or("?")
        .to_owned();
    let mut frames = resume_named(frame);
    frames.push(update(
        &id,
        json!({"sessionUpdate": "state_update", "state": "running"}),
    ));
    frames
}

/// A session that starts a turn moves to slot 1 the moment its state changes, not at
/// the next list: the older row was slot 2 until its worker said `running`.
#[test]
fn a_state_transition_moves_the_row_to_the_top() -> TestResult {
    run(
        "transition-reorders",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", named_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_then_run),
            Step::Expect("_yi/seen", seen_ok),
        ],
        "wait-frame 5000 1 RE  release notes\n\
         wait-frame 3000 2 FI  fix login bug\n\
         key down\n\
         key enter\n\
         wait-frame 5000 resumed s-alpha\n\
         wait-frame 3000 1 FI  fix login bug\n\
         wait-frame 3000 2 RE  release notes\n\
         quit\n",
    )
}

/// The rail lists every session, windowed to the viewport like the full sidebar: the
/// thirteenth session is a row, not a session the rail has no slot for.
#[test]
fn the_rail_stops_at_its_numbered_slots() -> TestResult {
    use yi_console::model::{SessionId, SessionRow, SessionStatus};
    let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::Ansi16, true);
    let mut app = yi_console::app::App::new("/tmp/demo-root".to_owned(), theme);
    app.state.sidebar = SidebarMode::Rail;
    for n in 0..14_u64 {
        app.state.upsert_row(SessionRow {
            id: SessionId(format!("s-{n:02}")),
            root: "/tmp/demo-root".to_owned(),
            status: SessionStatus::Idle,
            attached: false,
            name: None,
            created_ms: 1000 + n,
            last_ms: 0,
            pinned: None,
        });
    }
    let rows = yi_console::sidebar::sidebar_lines(&app, &theme, 60);
    let mut listed: Vec<usize> = rows.iter().filter_map(|row| row.index).collect();
    listed.dedup();
    assert_eq!(
        listed.len(),
        yi_console::sidebar::RAIL_CAP,
        "the rail holds its numbered slots: {listed:?}"
    );
    let tail = rows
        .last()
        .map(|row| row.line.to_string())
        .unwrap_or_default();
    assert_eq!(tail.trim(), "+5", "the rest are counted, not listed");
    Ok(())
}

/// Rows carry the session's name, newest first; an idle row with nothing to report is
/// one line, and the row behind the focused pane carries its age once it opens.
#[test]
fn sidebar_rows_show_names_and_ages_newest_first() -> TestResult {
    run(
        "named-rows",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", named_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_named),
            Step::Expect("_yi/seen", seen_ok),
        ],
        "wait-frame 5000 1 RE  release notes\n\
         wait-frame 3000 2 FI  fix login bug\n\
         wait-frame 3000 !idle · 5m\n\
         wait-frame 3000 !idle · 3h\n\
         key down\n\
         key up\n\
         key enter\n\
         wait-frame 5000 resumed s-beta\n\
         wait-frame 3000 idle · 5m\n\
         wait-frame 3000 RE · release\n\
         quit\n",
    )
}

fn named_after_prompt(frame: &Value) -> Vec<Value> {
    vec![ok(
        frame,
        json!({"sessions": [
            {"sessionId": "s-alpha", "cwd": "/tmp/demo-root", "title": "fix login",
             "_meta": {"yi": {"attached": true, "unseen": 0, "lastState": "idle",
                              "lastEventMs": now_ms()}}},
        ]}),
    )]
}

/// The first prompt names the session: the console re-lists as soon as the prompt is
/// accepted, and the ledger's name lands on the sidebar row for that session.
#[test]
fn the_first_prompt_names_the_session_row() -> TestResult {
    let mut fixture = session_fixture();
    fixture.push(Step::Expect("session/prompt", prompt_stream));
    fixture.push(Step::Expect("session/list", named_after_prompt));
    run(
        "prompt-names",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         type fix login\n\
         key enter\n\
         wait-frame 5000 fix login\n\
         wait-frame 3000 1 FI  fix login  ○\n\
         quit\n",
    )
}

/// One session, `s-alpha`, with its children as `_yi/subagent_update` sends them.
fn session_with_children(
    mode: SidebarMode,
    status: yi_console::model::SessionStatus,
    name: &str,
    children: &[Value],
) -> Result<yi_console::app::App, Box<dyn Error>> {
    use yi_console::model::{SessionId, SessionRow};
    let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::Ansi16, true);
    let mut app = yi_console::app::App::new("/tmp/demo-root".to_owned(), theme);
    app.state.sidebar = mode;
    app.state.upsert_row(SessionRow {
        id: SessionId("s-alpha".to_owned()),
        root: "/tmp/demo-root".to_owned(),
        status,
        attached: false,
        name: Some(name.to_owned()),
        created_ms: 1000,
        last_ms: 0,
        pinned: None,
    });
    let children = children
        .iter()
        .map(|child| serde_json::from_value(child.clone()))
        .collect::<Result<_, _>>()?;
    app.state
        .children
        .insert(SessionId("s-alpha".to_owned()), children);
    Ok(app)
}

/// Owner, 2026-11-11, "Folder colour, own creature": one folder, one hue; each its own mark.
#[test]
fn sessions_share_their_folders_hue_and_keep_their_own_creature() -> TestResult {
    use yi_console::model::{SessionId, SessionRow, SessionStatus};
    let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::Ansi16, true);
    let child = [wire_child("grep-bot", "running", None)];
    let mut app = session_with_children(SidebarMode::Rail, SessionStatus::Idle, "one", &child)?;
    for (id, root) in [
        ("s-beta", "/tmp/demo-root"),
        ("s-gamma", "/tmp/other"),
        ("s-nil", ""),
        ("s-nil2", ""),
    ] {
        app.state.upsert_row(SessionRow {
            id: SessionId(id.to_owned()),
            root: root.to_owned(),
            status: SessionStatus::Idle,
            attached: false,
            name: Some(id.to_owned()),
            created_ms: 1,
            last_ms: 0,
            pinned: None,
        });
    }
    app.assign_accents();
    let rows = yi_console::sidebar::sidebar_lines(&app, &theme, 60);
    let avatar = |key: &str| {
        rows.iter()
            .filter_map(|row| row.avatar.clone())
            .find(|at| at.key == key)
            .ok_or(format!("no avatar for {key}"))
    };
    let (alpha, beta) = (avatar("s-alpha")?, avatar("s-beta")?);
    let (gamma, nil, kid) = (avatar("s-gamma")?, avatar("s-nil")?, avatar("c-grep-bot")?);
    assert_eq!(alpha.accent, beta.accent, "one folder, one hue");
    assert_eq!(
        alpha.accent, kid.accent,
        "a child wears its parent's folder hue"
    );
    assert_ne!(alpha.accent, gamma.accent, "another folder, another hue");
    assert_ne!(alpha.accent, nil.accent, "no folder, a hue of its own");
    assert_ne!(
        nil.accent,
        avatar("s-nil2")?.accent,
        "two folderless rows do not share one"
    );
    for at in [&alpha, &beta, &gamma, &nil, &kid] {
        assert_eq!(at.seed, at.key, "the creature is seeded by the session id");
    }
    Ok(())
}

/// Incident: the bitmap carries its hue; a changed hue under a live key kept the old colour.
#[test]
fn a_changed_hue_under_a_live_key_is_transmitted_again() {
    use yi_console::avatar::{Art, Avatars, Placement};
    let mut place = Placement {
        col: 2,
        row: 0,
        cols: 4,
        rows: 2,
        key: "s-alpha".to_owned(),
        seed: "s-alpha".to_owned(),
        accent: (1, 2, 3),
        state: None,
        art: Art::Identicon,
    };
    let mut avatars = Avatars::default();
    avatars.sync(&mut Vec::new(), std::slice::from_ref(&place));
    let mut same = Vec::new();
    avatars.sync(&mut same, std::slice::from_ref(&place));
    assert!(same.is_empty(), "an unchanged frame writes nothing");
    place.accent = (9, 8, 7);
    let mut moved = Vec::new();
    avatars.sync(&mut moved, std::slice::from_ref(&place));
    let written = String::from_utf8_lossy(&moved);
    for verb in ["a=t", "a=p"] {
        assert!(written.contains(verb), "{written:?}");
    }
    let mut again = Vec::new();
    avatars.sync(&mut again, std::slice::from_ref(&place));
    assert!(again.is_empty(), "a retransmitted hue is sent once");
}

fn wire_child(name: &str, status: &str, flag: Option<Value>) -> Value {
    let mut update = json!({"id": format!("c-{name}"), "name": name, "status": status,
        "activity": "executing", "toolUseCount": 2, "tokenCount": 100});
    if let Some(flag) = flag {
        update["flag"] = flag;
    }
    update
}

fn needs_you_flag() -> Option<Value> {
    Some(json!({"state": "needs_you", "note": "asks r1: which file?"}))
}

/// A row's last mark and the terminal cell ratatui draws it in.
fn last_mark(line: &ratatui::text::Line<'_>) -> Option<(usize, String)> {
    let area = ratatui::layout::Rect::new(0, 0, 80, 1);
    let mut buffer = ratatui::buffer::Buffer::empty(area);
    buffer.set_line(0, 0, line, 80);
    buffer
        .content()
        .iter()
        .enumerate()
        .rev()
        .find(|(_, cell)| !cell.symbol().trim().is_empty())
        .map(|(at, cell)| (at, cell.symbol().to_owned()))
}

fn cell_of(line: &ratatui::text::Line<'_>) -> Option<usize> {
    last_mark(line).map(|(cell, _)| cell)
}

/// The rail's child rows read as the session's children: a connector under its
/// avatar and the status glyph in the session's column, not one cell left of it.
#[test]
fn a_child_row_hangs_off_its_session_with_the_glyph_in_the_column() -> TestResult {
    use yi_console::model::SessionStatus;
    let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::Ansi16, true);
    let children = [
        wire_child("grep-bot", "running", None),
        wire_child("edit-bot", "error", None),
    ];
    let app = session_with_children(
        SidebarMode::Rail,
        SessionStatus::Working,
        "fix login",
        &children,
    )?;
    let rows = yi_console::sidebar::sidebar_lines(&app, &theme, 60);
    let [session, _, first, last] = rows.as_slice() else {
        return Err(format!("session, spacer and two children: {}", rows.len()).into());
    };
    for (row, connector) in [(first, '├'), (last, '└')] {
        let text = row.line.to_string();
        assert_eq!(text.chars().nth(2), Some(connector), "{text}");
        assert_eq!(row.avatar.as_ref().map(|at| at.col), Some(3), "{text}");
    }
    for row in [session, first, last] {
        assert_eq!(cell_of(&row.line), Some(6), "glyph column: {}", row.line);
    }
    Ok(())
}

fn full_rows(app: &yi_console::app::App) -> Vec<ratatui::text::Line<'static>> {
    let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::Ansi16, true);
    yi_console::sidebar::sidebar_lines(app, &theme, 60)
        .into_iter()
        .map(|row| row.line)
        .collect()
}

fn row_with<'a>(
    rows: &'a [ratatui::text::Line<'static>],
    text: &str,
) -> Result<&'a ratatui::text::Line<'static>, String> {
    rows.iter()
        .find(|row| row.to_string().contains(text))
        .ok_or(format!("no row with {text}: {rows:#?}"))
}

/// The full sidebar lines a child's glyph up with its session's, whatever the names
/// hold: a wide character takes two cells, so padding by characters would shift it.
#[test]
fn full_sidebar_child_glyphs_share_the_session_column() -> TestResult {
    use yi_console::model::SessionStatus;
    let children = [
        wire_child("grep-bot", "running", None),
        wire_child("构建-🔧-bot", "completed", None),
    ];
    let app = session_with_children(
        SidebarMode::Full,
        SessionStatus::Working,
        "修复登录 fix",
        &children,
    )?;
    let rows = full_rows(&app);
    let column = cell_of(row_with(&rows, "修复登录")?);
    let kids: Vec<_> = rows
        .iter()
        .filter(|row| row.to_string().contains("bot"))
        .collect();
    assert_eq!(kids.len(), 2, "{rows:#?}");
    for (row, connector) in kids.iter().zip(['├', '└']) {
        assert_eq!(row.to_string().chars().nth(2), Some(connector), "{row}");
        assert_eq!(cell_of(row), column, "{row}");
    }
    Ok(())
}

/// A name longer than the name column is cut in the cells the terminal draws. `⚠️` is
/// one cell and a zero-width selector a character at a time, but two cells drawn, so a
/// cut that sums characters keeps a cell too many and pushes the session's `?` past the
/// sidebar's edge.
#[test]
fn a_long_wide_name_is_cut_in_drawn_cells_and_keeps_its_glyph() -> TestResult {
    use yi_console::model::SessionStatus;
    let children = [wire_child(
        "构建-⚠️-a-very-long-child-bot-name",
        "running",
        None,
    )];
    let mut app = session_with_children(
        SidebarMode::Full,
        SessionStatus::Blocked,
        "修复 ⚠️ fix the login redirect loop now",
        &children,
    )?;
    let edge = usize::from(yi_console::sidebar::width(&mut app));
    let rows = full_rows(&app);
    let session = last_mark(row_with(&rows, "修复")?);
    let child = last_mark(row_with(&rows, "构建")?);
    assert_eq!(session, Some((27, "?".to_owned())), "{rows:#?}");
    assert_eq!(child, Some((27, "◐".to_owned())), "{rows:#?}");
    assert!(27 < edge, "the glyph fits the sidebar: {edge}");
    Ok(())
}

/// A control character takes no cell on screen, so it takes none in the name column.
#[test]
fn a_control_character_in_a_name_does_not_move_the_glyph() -> TestResult {
    use yi_console::model::SessionStatus;
    let children = [wire_child("bell\u{7}bot", "running", None)];
    let app = session_with_children(
        SidebarMode::Full,
        SessionStatus::Working,
        "tab\there",
        &children,
    )?;
    let rows = full_rows(&app);
    let session = row_with(&rows, "here")?;
    let child = row_with(&rows, "bot")?;
    assert!(
        !session.to_string().contains('\t') && !child.to_string().contains('\u{7}'),
        "{rows:#?}"
    );
    assert_eq!(cell_of(session), cell_of(child), "{rows:#?}");
    Ok(())
}

/// A child that needs you is never hidden behind three finished ones: children show
/// most in need first, and the rest are counted on the last connector.
#[test]
fn a_child_that_needs_you_is_never_hidden_behind_finished_ones() -> TestResult {
    use yi_console::model::SessionStatus;
    let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::Ansi16, true);
    let children = [
        wire_child("one", "completed", None),
        wire_child("two", "completed", None),
        wire_child("three", "completed", None),
        wire_child("asker", "running", needs_you_flag()),
    ];
    let app = session_with_children(
        SidebarMode::Rail,
        SessionStatus::Working,
        "fix login",
        &children,
    )?;
    let rows: Vec<String> = yi_console::sidebar::sidebar_lines(&app, &theme, 60)
        .iter()
        .skip(2)
        .map(|row| row.line.to_string())
        .collect();
    let starts: Vec<String> = rows.iter().map(|row| row.trim_end().to_owned()).collect();
    assert_eq!(
        starts,
        ["  ├AS ?", "  ├ON ○", "  ├TW ○", "  └ +1"],
        "{rows:#?}"
    );
    Ok(())
}

/// Dies with a rail that counted what its cache kept: the thirty-third running child pushed the
/// oldest out of the 32-row cache, so `+29` read as every child there was. A child that was
/// pushed out and reports again is one child, not two.
#[test]
fn the_rail_counts_the_children_its_cache_gave_up() -> TestResult {
    use yi_console::client::{self, ClientEvent};
    use yi_console::model::SessionStatus;
    let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::Ansi16, true);
    let (events, _received) = client::events();
    let socket = std::env::temp_dir().join("yi-rail-no-daemon.sock");
    let (outbound, _threads) = client::spawn(socket, events);
    let report = |app: &mut yi_console::app::App, n: usize| {
        let mut child = wire_child(&format!("c{n}"), "running", None);
        child["sessionUpdate"] = json!("_yi/subagent_update");
        let frame = json!({"jsonrpc": "2.0", "method": "session/update",
            "params": {"sessionId": "s-alpha", "update": child}});
        app.reduce_client(&outbound, ClientEvent::Frame(frame));
    };
    let counted = |app: &yi_console::app::App| {
        let rows = yi_console::sidebar::sidebar_lines(app, &theme, 60);
        rows.last()
            .map(|row| row.line.to_string().trim_end().to_owned())
    };
    let mut app =
        session_with_children(SidebarMode::Rail, SessionStatus::Working, "fix login", &[])?;
    for n in 0..32 {
        report(&mut app, n);
    }
    assert_eq!(
        counted(&app).as_deref(),
        Some("  └ +29"),
        "32 children, 3 shown"
    );
    report(&mut app, 32);
    assert_eq!(
        counted(&app).as_deref(),
        Some("  └ +30"),
        "33 children, 3 shown"
    );
    report(&mut app, 0);
    assert_eq!(
        counted(&app).as_deref(),
        Some("  └ +30"),
        "the evicted child came back"
    );
    outbound.shutdown();
    Ok(())
}

/// Owner, 2026-09-28: "? = needs you, ✕ = failed". A failed child no longer wears
/// the session's needs-you mark, a child that needs you wears it in the session's
/// colour, and every mark is one cell, so none can push the column.
#[test]
fn one_glyph_one_meaning() -> TestResult {
    use yi_console::model::SessionStatus;
    use yi_types::status_mark::StatusMark;
    let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::Ansi16, true);
    let stuck = json!({"state": "stuck", "note": "idle 300s"});
    let children = [
        wire_child("asker", "running", needs_you_flag()),
        wire_child("broke", "error", None),
        wire_child("stalled", "running", Some(stuck)),
    ];
    let app = session_with_children(
        SidebarMode::Rail,
        SessionStatus::Working,
        "fix login",
        &children,
    )?;
    let rows = yi_console::sidebar::sidebar_lines(&app, &theme, 60);
    let marks: Vec<(String, Option<ratatui::style::Color>)> = rows
        .iter()
        .skip(2)
        .filter_map(|row| {
            let glyph = row.line.spans.last()?;
            Some((glyph.content.to_string(), glyph.style.fg))
        })
        .collect();
    let needs_you = SessionStatus::Blocked.glyph();
    assert_eq!(needs_you, "?", "a session that needs you");
    assert_eq!(
        marks,
        [
            ("?".to_owned(), Some(theme.error)),
            ("✕".to_owned(), Some(theme.error)),
            ("!".to_owned(), Some(theme.warning)),
        ],
        "child marks and colours"
    );
    let every = [
        StatusMark::NeedsYou,
        StatusMark::Working,
        StatusMark::Stuck,
        StatusMark::DoneUnseen,
        StatusMark::Idle,
        StatusMark::Failed,
        StatusMark::Unknown,
    ];
    for glyph in every.map(StatusMark::glyph) {
        assert_eq!(ratatui::text::Line::from(glyph).width(), 1, "{glyph}");
    }
    Ok(())
}

/// A child's name starts under its session's name, so it needs no more cells than its
/// own: a 15-cell child name sizes the sidebar at 15, not 18.
#[test]
fn a_child_name_sizes_the_sidebar_by_its_own_width() -> TestResult {
    use yi_console::model::SessionStatus;
    let children = [wire_child("fifteen-cell-ab", "running", None)];
    let mut app =
        session_with_children(SidebarMode::Full, SessionStatus::Working, "fix", &children)?;
    assert_eq!(yi_console::sidebar::width(&mut app), 15 + 8);
    Ok(())
}

/// The CLI opens the sidebar as a rail of status glyphs; ⌘B walks rail, full, hidden.
#[test]
fn the_rail_is_the_default_and_cmd_b_walks_to_full_and_back() -> TestResult {
    run_sidebar(
        "rail",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", ledger_list),
        ],
        "wait-frame 5000 ●\n\
         wait-frame 3000 1 SB  ●│\n\
         wait-frame 3000 2 SA\n\
         wait-frame 3000 !s-alpha\n\
         wait-frame 3000 !demo-root\n\
         cmd-b\n\
         wait-frame 3000 2 SA  s-alpha\n\
         wait-frame 3000 demo-root 2 ▾\n\
         cmd-b\n\
         wait-frame 3000 !s-alpha\n\
         wait-frame 3000 !1 SB\n\
         cmd-b\n\
         wait-frame 3000 1 SB  ●│\n\
         wait-frame 3000 !s-alpha\n\
         quit\n",
        false,
        SidebarMode::Rail,
    )
}

fn forty_session_list(frame: &Value) -> Vec<Value> {
    let sessions: Vec<Value> = (0..40)
        .map(|n| {
            json!({"sessionId": format!("s-{n:02}"), "cwd": "/tmp/demo-root",
                   "title": format!("s-{n:02}"),
                   "_meta": {"yi": {"attached": false, "createdAt": 1000 + n}}})
        })
        .collect();
    vec![ok(frame, json!({"sessions": sessions}))]
}

/// More rows than the sidebar has lines: the window starts at the newest and follows
/// the cursor down, so nothing is unreachable and nothing overflows the column.
#[test]
fn the_sidebar_windows_to_the_viewport_and_follows_the_cursor() -> TestResult {
    let mut script = String::from("wait-frame 5000 s-39\nwait-frame 3000 !s-05\n");
    for _ in 0..34 {
        script.push_str("key down\n");
    }
    script.push_str("wait-frame 3000 s-05\nwait-frame 3000 !s-39\nquit\n");
    run(
        "forty-rows",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", forty_session_list),
            Step::Expect("session/list", empty_list),
        ],
        &script,
    )
}

fn slash_reply(frame: &Value) -> Vec<Value> {
    let line = frame
        .pointer("/params/line")
        .and_then(Value::as_str)
        .unwrap_or("?")
        .to_owned();
    vec![ok(
        frame,
        json!({"text": format!("ran /{line} on the worker")}),
    )]
}

/// `/` over an empty composer opens the verb popup; Enter on a verb sends it to the
/// worker and the reply lands in the transcript as a note.
#[test]
fn the_slash_popup_runs_a_verb_on_the_worker() -> TestResult {
    let mut fixture = session_fixture();
    fixture.push(Step::Expect("_yi/slash", slash_reply));
    run(
        "slash",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         type /\n\
         wait-frame 3000 plantree\n\
         type goal\n\
         key enter\n\
         wait-frame 5000 ran /goal on the worker\n\
         wait-frame 3000 !plantree\n\
         quit\n",
    )
}

/// `/pin` in a chat goes to the daemon as a slash line, and its answer re-lists at once. The
/// script waits for the five-second poll's own row first, so only the re-list lands in the window.
#[test]
fn slash_pin_lifts_the_session_under_pinned_at_once() -> TestResult {
    fn listed(frame: &Value, pinned: Value) -> Vec<Value> {
        let row = |id: &str, pin: &Value| {
            json!({"sessionId": id, "cwd": "/tmp/demo-root",
            "title": id, "_meta": {"yi": {"attached": id == "s-alpha", "pinnedMs": pin}}})
        };
        let rows = [row("s-alpha", &pinned), row("s-polled", &Value::Null)];
        vec![ok(frame, json!({"sessions": rows}))]
    }
    let polled = |frame: &Value| listed(frame, Value::Null);
    let pinned = |frame: &Value| listed(frame, json!(5));
    let mut fixture = session_fixture();
    fixture.push(Step::Expect("session/list", polled));
    fixture.push(Step::Expect("_yi/slash", slash_reply));
    fixture.push(Step::Expect("session/list", pinned));
    run(
        "slash-pin",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 8000 s-polled\n\
         type /pin\n\
         key enter\n\
         wait-frame 2000 PINNED 1\n\
         wait-frame 1000 ran /pin on the worker\n\
         quit\n",
    )
}

/// `/new` is the console's own verb: it opens a fresh session in the focused pane.
#[test]
fn slash_new_opens_a_fresh_session_in_the_pane() -> TestResult {
    let mut fixture = session_fixture();
    fixture.push(Step::Expect("session/new", new_session_reply));
    fixture.push(Step::Expect("_yi/seen", seen_ok));
    run(
        "slash-new",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         type /new\n\
         key enter\n\
         wait-frame 5000 !replayed world\n\
         quit\n",
    )
}

fn status_push() -> Vec<Value> {
    let mut reply = assistant("");
    if let AgentMessage::Assistant { usage, .. } = &mut reply {
        usage.cost.total = serde_json::Number::from_f64(0.12).unwrap_or_else(|| 0.into());
        usage.total_tokens = 2000;
    }
    vec![
        event("s-alpha", 30, &AgentEvent::MessageEnd { message: reply }),
        update(
            "s-alpha",
            json!({"sessionUpdate": "usage_update", "used": 2000, "size": 200000}),
        ),
    ]
}

/// The status row is the solo one: model, reasoning effort, cost and context share, with
/// the session's name on the right.
#[test]
fn the_status_row_shows_model_effort_cost_and_context() -> TestResult {
    let mut fixture = session_fixture();
    fixture.push(Step::Push(status_push));
    run(
        "status-row",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 3000 faux-1\n\
         wait-frame 3000 ◉ medium\n\
         wait-frame 3000 $0.12\n\
         wait-frame 3000 1.0% / 200K\n\
         quit\n",
    )
}

/// Dies with `1.0% / 200K` in the left third of a 254-column pane: every meter sat in the
/// left group and the right one, the session's id, stood alone.
#[test]
fn the_wide_pane_puts_its_meters_on_the_right() -> TestResult {
    let mut fixture = session_fixture();
    fixture.push(Step::Push(status_push));
    let frame = run_frames_with(
        "wide-status",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 3000 1.0% / 200K\n\
         quit\n",
        SidebarMode::Full,
        254,
    )?;
    let row = frame
        .lines()
        .find(|line| line.contains("1.0% / 200K"))
        .ok_or_else(|| format!("no status row:\n{frame}"))?;
    let (_, after) = row
        .trim_end_matches('"')
        .split_once("1.0% / 200K")
        .unwrap_or_default();
    let tail = ratatui::text::Line::from(after).width();
    // The meter's trailing space, the session group after it, the box's corner and the margin.
    let session = ratatui::text::Line::from(" › session SA s-alpha ").width();
    assert!(
        tail <= 4 + session,
        "the context meter ends {tail} cells short of the edge: {row}"
    );
    Ok(())
}

/// Dies with `anthropic/claude-opus-5.5`: on a router the `vendor/` prefix names the maker,
/// so the session read as a direct one and hid which key pays.
#[test]
fn a_routed_model_names_the_router() -> TestResult {
    let mut fixture = session_fixture();
    fixture.push(Step::Push(|| {
        vec![config_frame("openrouter/anthropic/claude-opus-5.5", "high")]
    }));
    run_frames_with(
        "routed-model",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 3000 claude-opus-5.5 via openrouter\n\
         quit\n",
        SidebarMode::Full,
        160,
    )
    .map(drop)
}

fn running_push() -> Vec<Value> {
    vec![
        update(
            "s-alpha",
            json!({"sessionUpdate": "state_update", "state": "running"}),
        ),
        event("s-alpha", 30, &AgentEvent::AgentStart),
    ]
}

/// A working session shows the solo working line above the composer, esc hint included.
#[test]
fn a_working_session_shows_the_working_line() -> TestResult {
    let mut fixture = session_fixture();
    fixture.push(Step::Push(running_push));
    run(
        "working-line",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 3000 [esc] interrupt\n\
         quit\n",
    )
}

/// Two panes on one session both reduce the same events; each keeps its own composer.
#[test]
fn two_panes_one_session_both_render_events() -> TestResult {
    let mut fixture = session_fixture();
    fixture.push(Step::Expect("session/resume", resume_alpha));
    fixture.push(Step::Expect("_yi/seen", seen_ok));
    fixture.push(Step::Push(|| {
        stream("s-alpha", 50, &assistant("both see me"))
    }));
    let frame = run_frames(
        "two-panes",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         key alt-v\n\
         key alt-/\n\
         type alpha\n\
         key enter\n\
         wait-frame 5000 both see me\n\
         wait 300\n\
         quit\n",
    )?;
    assert_eq!(
        frame.matches("both see me").count(),
        2,
        "both panes render the streamed reply: {frame}"
    );
    Ok(())
}

fn config_frame(model: &str, effort: &str) -> Value {
    update(
        "s-alpha",
        json!({"sessionUpdate": "_yi/config", "configOptions": [
            {"configId": "model", "name": "Model", "type": "select",
             "currentValue": model, "options": []},
            {"configId": "thought_level", "name": "Thinking level", "type": "select",
             "currentValue": effort, "options": []},
        ]}),
    )
}

/// A pick is two set_config_option requests, model then thought_level, each echoed by a
/// `_yi/config` frame before its answer; only the last frame is the pick.
#[test]
fn a_pick_is_announced_once() -> TestResult {
    let mut fixture = session_fixture();
    const OPUS: &str = "anthropic/claude-opus-5";
    const SONNET: &str = "anthropic/claude-sonnet-5";
    fixture.push(Step::Push(|| vec![config_frame(OPUS, "medium")]));
    // The daemon answers what it holds, not what was asked: the model frame names the
    // new model at the old effort, and would draw a line of its own.
    fixture.push(Step::Expect("session/set_config_option", |frame| {
        vec![config_frame(SONNET, "medium"), ok(frame, json!({}))]
    }));
    fixture.push(Step::Expect("session/set_config_option", |frame| {
        vec![config_frame(SONNET, "low"), ok(frame, json!({}))]
    }));
    let frame = run_frames(
        "config-pick",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 reasoning medium\n\
         key shift-tab\n\
         wait-frame 5000 reasoning low\n\
         wait 300\n\
         quit\n",
    )?;
    assert_eq!(
        frame.matches("model anthropic/claude-sonnet-5").count(),
        1,
        "one pick, one line: {frame}"
    );
    Ok(())
}

fn malformed_event() -> Vec<Value> {
    vec![update(
        "s-alpha",
        json!({"sessionUpdate": "_yi/event", "event": {"type": "agent_end", "messages": "nonsense"}, "seq": 0}),
    )]
}

/// A `_yi/event` that does not decode is counted and dropped, never a panic or a wedge.
#[test]
fn a_malformed_event_frame_is_counted_and_ignored() -> TestResult {
    let mut fixture = session_fixture();
    fixture.push(Step::Push(malformed_event));
    fixture.push(Step::Push(|| {
        stream("s-alpha", 1, &assistant("still alive"))
    }));
    run(
        "malformed",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 5000 dropped:1\n\
         wait-frame 5000 still alive\n\
         quit\n",
    )
}

/// ⌥2 resumes the second rail slot into the focused pane, whatever the cursor says.
#[test]
fn alt_digit_resumes_the_rail_slot() -> TestResult {
    run(
        "slot-jump",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", named_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_named),
            Step::Expect("_yi/seen", seen_ok),
        ],
        "wait-frame 5000 2 FI  fix login bug\n\
         key alt-2\n\
         wait-frame 5000 resumed s-alpha\n\
         wait-frame 3000 FI · fix login\n\
         quit\n",
    )
}

/// The row of the session in front carries the active background; the cursor row the
/// louder selection one. Text frames cannot show it, so the spans are read directly.
#[test]
fn the_focused_session_row_wears_the_active_background() -> TestResult {
    use yi_console::app::App;
    use yi_console::model::{PaneContent, SessionId, SessionRow, SessionStatus, Zone};
    use yi_tui::colors::{ColorTier, Theme};
    let theme = Theme::new(ColorTier::TrueColor, true);
    let mut app = App::new("/tmp/demo-root".to_owned(), theme);
    for id in ["s-alpha", "s-beta"] {
        app.state.upsert_row(SessionRow {
            id: SessionId(id.to_owned()),
            root: "/tmp/demo-root".to_owned(),
            status: SessionStatus::Idle,
            attached: false,
            name: Some(id.to_owned()),
            created_ms: 1,
            last_ms: 1,
            pinned: None,
        });
    }
    if let Some(pane) = app.state.focused_pane_mut() {
        pane.content = PaneContent::Session {
            session: Some(SessionId("s-beta".to_owned())),
            chat: None,
        };
    }
    app.state.zone = Zone::Panes;
    app.state.sidebar = yi_console::model::SidebarMode::Full;
    let rows = yi_console::sidebar::sidebar_lines(&app, &theme, 10);
    let bg_of = |id: &str| {
        let index = app.state.order.iter().position(|row| row.0 == id);
        rows.iter()
            .find(|row| row.index == index)
            .and_then(|row| row.line.spans.first())
            .and_then(|span| span.style.bg)
    };
    assert_eq!(bg_of("s-beta"), Some(theme.active_row_bg()));
    assert_eq!(bg_of("s-alpha"), None);
    Ok(())
}

fn old_daemon_resume(frame: &Value) -> Vec<Value> {
    vec![
        update(
            "s-alpha",
            json!({"sessionUpdate": "agent_message", "messageId": "msg_1",
            "content": [{"type": "text", "text": "standard kinds only"}]}),
        ),
        ok(frame, json!({"sessionId": "s-alpha", "configOptions": []})),
    ]
}

/// A daemon that resumes without a `_yi/replay` is an older binary; the pane says so
/// instead of sitting silent under every prompt.
#[test]
fn an_old_daemon_is_named_when_the_resume_brings_no_replay() -> TestResult {
    run(
        "old-daemon",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", old_daemon_resume),
            Step::Expect("_yi/seen", seen_ok),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 older yi\n\
         quit\n",
    )
}

/// Unnamed sessions take their tile letters from the id and their colour from the folder.
#[test]
fn unnamed_rows_take_id_letters_and_the_folder_hue() -> TestResult {
    use yi_console::app::App;
    use yi_console::model::{SessionId, SessionRow, SessionStatus};
    use yi_tui::colors::{ColorTier, Theme, name_accent};
    let theme = Theme::new(ColorTier::TrueColor, true);
    let mut app = App::new("/tmp/demo-root".to_owned(), theme);
    for id in ["alpha-1", "beta-2"] {
        app.state.upsert_row(SessionRow {
            id: SessionId(id.to_owned()),
            root: "/tmp/demo-root".to_owned(),
            status: SessionStatus::Idle,
            attached: false,
            name: None,
            created_ms: 1,
            last_ms: 1,
            pinned: None,
        });
    }
    let rows = yi_console::sidebar::sidebar_lines(&app, &theme, 10);
    let tiles: Vec<(String, Option<ratatui::style::Color>)> = rows
        .iter()
        .filter_map(|row| row.line.spans.get(1))
        .map(|span| (span.content.to_string(), span.style.bg))
        .collect();
    assert!(
        tiles.contains(&("AL".to_owned(), Some(name_accent("/tmp/demo-root")))),
        "{tiles:?}"
    );
    assert!(
        tiles.contains(&("BE".to_owned(), Some(name_accent("/tmp/demo-root")))),
        "{tiles:?}"
    );
    Ok(())
}

/// The command palette runs an action by name: `split` splits the focused pane.
#[test]
fn the_command_palette_runs_an_action_by_name() -> TestResult {
    run(
        "palette-action",
        session_fixture(),
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         key alt-/\n\
         wait-frame 3000 actions\n\
         type split right\n\
         wait-frame 3000 ▸ split right\n\
         key enter\n\
         wait-frame 3000 no session\n\
         wait-frame 3000 ╭\n\
         quit\n",
    )
}

/// ⌥? shows every chord with its keys; the next key closes it.
#[test]
fn the_keys_key_opens_settings_on_the_keys_tab() -> TestResult {
    let frame = run_frames_sized(
        "keys",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
        ],
        "wait-frame 5000 s-alpha\n\
         key alt-?\n\
         wait-frame 3000 stop the daemon and quit\n\
         wait-frame 3000 ctrl+b q\n\
         quit\n",
        SidebarMode::Full,
        (160, 34),
    )?;
    assert!(
        frame.contains("Interface  Keys "),
        "not on the Keys tab:\n{frame}"
    );
    Ok(())
}

#[test]
fn the_rail_reads_from_the_top() -> TestResult {
    let frame = run_frames_with(
        "rail-top",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", ledger_list),
        ],
        "wait-frame 5000 ●\n\
         wait 200\n\
         quit\n",
        SidebarMode::Rail,
        100,
    )?;
    let first = frame.lines().next().ok_or("an empty frame")?;
    assert!(
        first.contains("1 SB"),
        "the first slot is on the first row: {first}"
    );
    Ok(())
}

fn todo_update() -> Vec<Value> {
    let item = |label: &str, state: TodoState| {
        TodoLabel::new(label).ok().map(|label| {
            let mut item = Todo::pending(label);
            item.state = state;
            item
        })
    };
    let Some(phase) = PhaseName::new("Tasks").ok() else {
        return Vec::new();
    };
    let list = TodoList {
        phases: vec![TodoPhase {
            name: phase,
            items: [
                item(
                    "read the record",
                    TodoState::Done {
                        output: None,
                        resolution: None,
                    },
                ),
                item(
                    "write the plan",
                    TodoState::Running {
                        by: AgentId::owner(),
                    },
                ),
            ]
            .into_iter()
            .flatten()
            .collect(),
            extra: serde_json::Map::new(),
        }],
        ..TodoList::default()
    };
    vec![update(
        "s-alpha",
        json!({"sessionUpdate": "_yi/todo", "list": list}),
    )]
}

/// The daemon streams `_yi/todo` and the port kept it, but the pane never asked the port,
/// so the console showed six todo cards and no block above the composer.
#[test]
fn a_todo_update_paints_the_block_above_the_composer() -> TestResult {
    run(
        "todo-hud",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
            Step::Push(todo_update),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 5000 Plan  1 of 2 done  ●◉   ▶ write the plan\n\
         quit\n",
    )
}

/// A drag copied silently, so nothing said whether the release had taken; the banner
/// says what left for the clipboard.
#[test]
fn a_drag_over_the_transcript_flashes_what_it_copied() -> TestResult {
    run(
        "copy-flash",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         mouse down 32 3\n\
         mouse drag 60 6\n\
         mouse up 60 6\n\
         wait-frame 3000 copied 3 lines\n\
         quit\n",
    )
}

/// A drag stopped at the screen's edge: holding it on the pane's last text row now scrolls
/// the transcript, and the copy keeps the rows that scrolled past, more than a screen of them.
#[test]
fn a_drag_held_at_the_bottom_edge_scrolls_and_copies_past_the_screen() -> TestResult {
    let frame = run_frames(
        "copy-scroll",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_long),
            Step::Expect("_yi/seen", seen_ok),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 row 59\n\
         mouse scrollup 50 5\nmouse scrollup 50 5\nmouse scrollup 50 5\n\
         mouse scrollup 50 5\nmouse scrollup 50 5\nmouse scrollup 50 5\n\
         wait-frame 2000 !row 59\n\
         mouse down 40 3\n\
         mouse drag 40 29\n\
         wait-frame 5000 row 59\n\
         mouse up 40 29\n\
         wait-frame 3000 copied\n\
         quit\n",
    )?;
    let copied = frame
        .split("copied ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|count| count.parse::<usize>().ok())
        .ok_or_else(|| format!("no copy flash in:\n{frame}"))?;
    assert!(
        copied > 30,
        "copied {copied} lines, less than a screen:\n{frame}"
    );
    Ok(())
}

/// The clipboard writes of a drag over a markdown viewer, from row 5 down past the bottom edge,
/// after `before` has run in the opened viewer.
fn viewer_drag_copy(name: &str, before: &str) -> Result<Vec<String>, Box<dyn Error>> {
    let dir = Scratch::new(&format!("yi-console-frames-{name}"))?;
    let doc = dir.join("long.md");
    let text: String = (1..=60)
        .map(|n| format!("paragraph {n:02} of the scroll fixture\n\n"))
        .collect();
    std::fs::write(&doc, text + "the last paragraph\n")?;
    run_opts(
        name,
        Some(session_fixture()),
        &format!(
            "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 replayed world\n\
             key alt-/\ntype md {}\nkey enter\nwait-frame 3000 paragraph 01 of\n{before}\
             mouse down 60 5\nmouse drag 60 29\nwait-frame 9000 the last paragraph\n\
             mouse up 60 29\nwait-frame 3000 copied\nquit\n",
            doc.display()
        ),
        false,
        SidebarMode::Full,
        Some(dir.to_path_buf()),
        (100, 30),
    )?;
    let log = osc_log(&dir)?;
    Ok(log
        .lines()
        .filter(|line| line.starts_with("\u{1b}]52;"))
        .map(str::to_owned)
        .collect())
}

/// Dies with a drag begun on a viewer held at its top copying its opening rows twice and
/// stopping short of the end: the press anchored at the pin, not at a row of the content.
#[test]
fn a_drag_from_a_viewers_held_top_copies_what_one_from_a_scrolled_top_does() -> TestResult {
    let held = viewer_drag_copy("drag-held-top", "")?;
    let scrolled = viewer_drag_copy(
        "drag-scrolled-top",
        "mouse scrolldown 60 10\nmouse scrolldown 60 10\nwait-frame 3000 !paragraph 01 of\n\
         mouse scrollup 60 10\nmouse scrollup 60 10\nmouse scrollup 60 10\n\
         wait-frame 3000 paragraph 01 of\n",
    )?;
    assert_eq!(
        scrolled.len(),
        1,
        "one copy from the scrolled top: {scrolled:?}"
    );
    assert_eq!(held, scrolled);
    Ok(())
}

fn resume_long(frame: &Value) -> Vec<Value> {
    let text: String = (0..60).map(|row| format!("row {row}\n\n")).collect();
    vec![
        replay(
            "s-alpha",
            &[
                entry("e1", None, 1, &user_message("hello agent")),
                entry("e2", Some("e1"), 2, &assistant(&text)),
            ],
            0,
            None,
        ),
        session_result(frame, "s-alpha", None, json!({"replayedTo": 2})),
    ]
}

/// A newline typed into the draft is not a send: only a prompt that leaves the composer
/// returns a scrolled reader to the bottom.
#[test]
fn only_a_sent_prompt_returns_a_scrolled_pane_to_the_bottom() -> TestResult {
    run(
        "scroll-send",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_long),
            Step::Expect("_yi/seen", seen_ok),
            Step::Expect("session/prompt", seen_ok),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 row 59\n\
         mouse scrollup 50 5\nmouse scrollup 50 5\nmouse scrollup 50 5\n\
         mouse scrollup 50 5\nmouse scrollup 50 5\n\
         wait-frame 2000 !row 59\n\
         type more\n\
         key shift-enter\n\
         wait 200\n\
         wait-frame 1000 !row 59\n\
         key enter\n\
         wait-frame 2000 row 59\n\
         quit\n",
    )
}

fn long_follow_turn(frame: &Value) -> Vec<Value> {
    let text: String = (0..60).map(|row| format!("new row {row}\n\n")).collect();
    let mut frames = vec![ok(frame, json!({}))];
    frames.extend(turn("s-alpha", 10, "more", &assistant(&text)));
    frames
}

#[test]
fn still_page_down_and_submit_work_through_the_console_key_path() -> TestResult {
    run_console(
        "still-scroll-send",
        Some(vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_long),
            Step::Expect("_yi/seen", seen_ok),
            Step::Expect("session/prompt", long_follow_turn),
            Step::Expect("session/prompt", seen_ok),
        ]),
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 row 59\n\
         type more\n\
         key enter\n\
         wait-frame 5000 more rows · PgDn\n\
         wait-frame 2000 !new row 59\n\
         key pagedown\n\
         wait-frame 2000 new row 0\n\
         type again\n\
         key enter\n\
         wait-frame 2000 new row 59\n\
         quit\n",
        (
            false,
            SidebarMode::Full,
            Vec::new(),
            yi_types::config::FollowMode::Still,
        ),
        (Vec::new(), None),
        None,
        (100, 30),
    )
}

/// Dies with the sidebar gone and `X` typed at the end: Ghostty sends Option+Left as alt+b,
/// the console's sidebar chord, so word-left over a draft hid the sidebar instead.
#[test]
fn option_left_over_a_draft_moves_by_word_in_ghostty() -> TestResult {
    run(
        "alt-b-draft",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_long),
            Step::Expect("_yi/seen", seen_ok),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 row 59\n\
         type hello world\n\
         key alt-b\n\
         type X\n\
         wait-frame 2000 hello Xworld\n\
         quit\n",
    )
}

fn sibling_roots_ledger(frame: &Value) -> Vec<Value> {
    vec![ok(
        frame,
        json!({"sessions": [
            {"sessionId": "s-fix", "title": "fix", "cwd": "/tmp/yi-feature-auth-fix",
             "_meta": {"yi": {"attached": false, "unseen": 0, "lastState": "idle", "lastEventMs": 1}}},
            {"sessionId": "s-ui", "title": "ui", "cwd": "/tmp/yi-feature-auth-ui",
             "_meta": {"yi": {"attached": false, "unseen": 0, "lastState": "idle", "lastEventMs": 1}}},
        ]}),
    )]
}

/// Sibling worktrees share a prefix: a sidebar fitted to short session names cut both
/// workspace names to the same `yi-feature-au`.
#[test]
fn a_fitted_sidebar_still_tells_sibling_workspaces_apart() -> TestResult {
    run(
        "sibling-roots",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/list", sibling_roots_ledger),
        ],
        "wait-frame 5000 yi-feature-auth-fix 1 ▾\n\
         wait-frame 3000 yi-feature-auth-ui 1 ▾\n\
         quit\n",
    )
}

fn prompt_starts_running(frame: &Value) -> Vec<Value> {
    vec![
        update(
            "s-alpha",
            json!({"sessionUpdate": "state_update", "state": "running"}),
        ),
        ok(frame, json!({"stopReason": "end_turn"})),
    ]
}

/// A turn clears its children and spawns them again; a sidebar that narrowed with them
/// re-wrapped every pane under a scrolled reader mid-turn.
#[test]
fn the_sidebar_does_not_narrow_when_children_clear() -> TestResult {
    let frame = run_frames(
        "no-narrow",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
            Step::Push(subagent_push),
            Step::Expect("session/prompt", prompt_starts_running),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 grep-bot-sub-1a2b\n\
         type go\n\
         key enter\n\
         wait-frame 5000 !└GR\n\
         quit\n",
    )?;
    let top = frame.lines().nth(1).ok_or("no frame")?;
    let at = top.rfind("s-alpha").ok_or(format!("no title: {top}"))?;
    let column = top.get(..at).unwrap_or_default().chars().count();
    assert!(
        column >= 30,
        "the pane moved left to column {column}: {top}"
    );
    Ok(())
}

const UNICODE_REPLY: &str = "Naïve café — the **ünïcode** answer.";

fn resume_unicode(frame: &Value) -> Vec<Value> {
    vec![
        replay(
            "s-alpha",
            &[
                entry("e1", None, 1, &user_message("hello agent")),
                entry("e2", Some("e1"), 2, &assistant(UNICODE_REPLY)),
            ],
            0,
            None,
        ),
        session_result(frame, "s-alpha", None, json!({"replayedTo": 2})),
    ]
}

fn opened_unicode() -> Vec<Step> {
    vec![
        Step::Expect("initialize", init_reply),
        Step::Expect("session/list", two_session_list),
        Step::Expect("session/list", empty_list),
        Step::Expect("session/resume", resume_unicode),
        Step::Expect("_yi/seen", seen_ok),
    ]
}

fn osc_log(dir: &std::path::Path) -> Result<String, Box<dyn Error>> {
    Ok(std::fs::read_to_string(dir.join(".osc.log")).unwrap_or_default())
}

/// A right-click was a left-click: the button was dropped, so it focused and began a drag.
/// It opens the menu now, and Copy hands that one reply's markdown to the clipboard.
#[test]
fn a_right_click_on_a_reply_copies_that_reply() -> TestResult {
    let dir = Scratch::new("yi-console-frames-menu-copy")?;
    run_opts(
        "menu-copy",
        Some(opened_unicode()),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 answer\n\
         mouse right 30 5\nwait-frame 3000 Copy as\nkey enter\n\
         wait-frame 3000 copied 1 line\nquit\n",
        false,
        SidebarMode::Full,
        Some(dir.to_path_buf()),
        (100, 30),
    )?;
    let log = osc_log(&dir)?;
    assert!(
        log.contains(&yi_console::select::osc52(UNICODE_REPLY)),
        "no clipboard write of the reply in {log:?}"
    );
    Ok(())
}

/// Plain text is the reply as read: the bold marks go, the words and accents stay.
#[test]
fn copy_as_plain_text_drops_the_markdown() -> TestResult {
    let dir = Scratch::new("yi-console-frames-menu-plain")?;
    run_opts(
        "menu-plain",
        Some(opened_unicode()),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 answer\n\
         mouse right 30 5\nwait-frame 3000 Copy as\nkey down\nkey right\n\
         wait-frame 3000 Plain text\nkey enter\nwait-frame 3000 copied 1 line\nquit\n",
        false,
        SidebarMode::Full,
        Some(dir.to_path_buf()),
        (100, 30),
    )?;
    let log = osc_log(&dir)?;
    let plain = "Naïve café — the ünïcode answer.";
    assert!(
        log.contains(&yi_console::select::osc52(plain)),
        "no plain copy in {log:?}"
    );
    Ok(())
}

/// A quote over a draft starts its own line: glued onto `see` it would not be a quote.
#[test]
fn quote_puts_the_message_in_the_composer() -> TestResult {
    let frame = run_frames(
        "menu-quote",
        opened_unicode(),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 answer\ntype see\n\
         mouse right 25 2\nwait-frame 3000 Quote\nkey down\nkey down\nkey enter\n\
         wait-frame 3000 > hello agent\nquit\n",
    )?;
    let draft = frame
        .lines()
        .find(|row| row.contains("see"))
        .unwrap_or_default();
    assert!(
        !draft.contains('>'),
        "the quote glued onto the draft: {draft}"
    );
    Ok(())
}

/// Two panes: each title carries a close button and no key, and a click on it closes that
/// pane. One pane is the last, and the last pane cannot close, so it carries none.
#[test]
fn the_close_mark_closes_its_pane_and_the_last_pane_has_none() -> TestResult {
    let frame = run_frames(
        "close-mark",
        opened_unicode(),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 answer\n\
         key alt-v\nwait-frame 3000 ✕\nmouse down 97 2\nmouse up 97 2\n\
         wait-frame 3000 !✕\nquit\n",
    )?;
    assert!(
        !frame.contains('✕'),
        "a lone pane drew a close mark:\n{frame}"
    );
    Ok(())
}

/// The last pane cannot close, so its menu greys Close and says why rather than hiding it.
#[test]
fn the_last_panes_menu_greys_close_with_the_reason() -> TestResult {
    run(
        "menu-last-pane",
        opened_unicode(),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 answer\n\
         mouse right 60 20\nwait-frame 3000 Close pane\n\
         wait-frame 3000 last pane\nkey esc\nwait-frame 3000 !Close pane\nquit\n",
    )
}

/// The lower pane's mark sits on the split it is resized by: a press there that drags resizes,
/// and only a release over the mark that did not drag closes the pane.
#[test]
fn a_drag_from_the_lower_panes_mark_resizes_and_closes_nothing() -> TestResult {
    let frame = run_frames(
        "close-mark-drag",
        opened_unicode(),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 answer\n\
         key alt-s\nwait-frame 3000 ✕\nmouse down 97 14\nmouse drag 97 18\nmouse up 97 18\n\
         wait 100\nquit\n",
    )?;
    assert!(
        frame.contains("no session"),
        "the drag closed the lower pane:\n{frame}"
    );
    Ok(())
}

/// Every menu step by mouse: hover opens a submenu, a press on its row runs it, and a press
/// outside an open menu only closes it.
#[test]
fn the_menu_answers_the_mouse() -> TestResult {
    let dir = Scratch::new("yi-console-frames-menu-mouse")?;
    run_opts(
        "menu-mouse",
        Some(opened_unicode()),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 answer\n\
         mouse right 30 5\nwait-frame 3000 Copy as\nmouse move 32 7\nwait-frame 3000 Plain text\n\
         mouse down 47 7\nwait-frame 3000 copied 1 line\n\
         mouse right 30 5\nwait-frame 3000 Copy as\nmouse down 90 25\nwait-frame 3000 !Copy as\n\
         wait-frame 3000 answer\nquit\n",
        false,
        SidebarMode::Full,
        Some(dir.to_path_buf()),
        (100, 30),
    )?;
    let log = osc_log(&dir)?;
    let plain = "Naïve café — the ünïcode answer.";
    assert!(
        log.contains(&yi_console::select::osc52(plain)),
        "no plain copy in {log:?}"
    );
    Ok(())
}

/// The daemon's half of a save: it answers only the edit the press should have sent.
fn save_browser_path(frame: &Value) -> Vec<Value> {
    if frame["params"] != json!({"id": "browser.path", "value": "firefox"}) {
        return refuse(frame, &format!("unexpected {}", frame["params"]));
    }
    vec![ok(frame, json!({"rows": yi_types::settings::rows()}))]
}

fn save_pace(frame: &Value) -> Vec<Value> {
    if frame["params"] != json!({"id": "tui.pace", "value": 40}) {
        return refuse(frame, &format!("unexpected {}", frame["params"]));
    }
    vec![ok(frame, json!({"rows": yi_types::settings::rows()}))]
}

fn save_permissions_mode(frame: &Value) -> Vec<Value> {
    if frame["params"] != json!({"id": "permissions.mode", "value": "auto"}) {
        return refuse(frame, &format!("unexpected {}", frame["params"]));
    }
    vec![ok(frame, json!({"rows": yi_types::settings::rows()}))]
}

/// Incident: the page's rows carried no click target, so every setting but a tab needed the
/// keyboard; a press on a toggle, a choice, a text row and a number row each saves its change.
#[test]
fn a_press_on_a_settings_row_saves_the_control_it_names() -> TestResult {
    let frame = run_frames_with(
        "settings-mouse",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("_yi/settings", settings_rows),
            Step::Expect("_yi/set_default", save_auto_side),
            Step::Expect("_yi/set_default", save_browser_path),
            Step::Expect("_yi/set_default", save_pace),
            Step::Expect("_yi/set_default", save_permissions_mode),
        ],
        "wait-frame 5000 s-alpha\nkey alt-,\nwait-frame 3000 Models\n\
         key right\nkey right\nkey right\nkey right\nkey right\nkey right\n\
         wait-frame 3000 Open Review beside\n\
         mouse down 110 5\nmouse up 110 5\nwait-frame 3000 saved\n\
         mouse down 110 10\nmouse up 110 10\nwait-frame 3000 ▌\n\
         type firefox\nkey enter\nwait-frame 3000 saved\nwait-frame 500 !not saved\n\
         mouse down 110 13\nmouse up 110 13\nwait-frame 3000 100▌\n\
         key backspace\nkey backspace\nkey backspace\ntype 40\nkey enter\nwait-frame 3000 saved\nwait-frame 500 !not saved\n\
         key left\nkey left\nkey left\nkey left\nwait-frame 3000 ▸ Permission mode\n\
         mouse down 110 5\nmouse up 110 5\nwait-frame 3000 saved\nwait-frame 500 !not saved\n\
         quit\n",
        SidebarMode::Full,
        160,
    )?;
    assert!(
        frame.contains("⼃") || frame.contains("⚙  settings"),
        "the page went away: {frame}"
    );
    Ok(())
}

fn settings_rows(frame: &Value) -> Vec<Value> {
    settings_rows_with(frame, &[])
}

fn settings_rows_with(frame: &Value, overrides: &[(&str, Value)]) -> Vec<Value> {
    let mut rows = yi_types::settings::rows();
    for (id, value) in overrides {
        for row in rows.iter_mut().filter(|row| row.id == *id) {
            row.value = value.clone();
        }
    }
    vec![ok(frame, json!({"rows": rows}))]
}

/// The daemon's half of a save: it answers only the edit the page should have sent.
fn save_auto_side(frame: &Value) -> Vec<Value> {
    if frame["params"] != json!({"id": "console.autoSide", "value": false}) {
        return vec![
            json!({"jsonrpc": "2.0", "id": frame["id"], "error": {"code": -32602, "message": format!("unexpected {}", frame["params"])}}),
        ];
    }
    let mut rows = yi_types::settings::rows();
    for row in &mut rows {
        if row.id == "console.autoSide" {
            row.value = json!(false);
        }
    }
    vec![ok(frame, json!({"rows": rows}))]
}

fn refuse_depth(frame: &Value) -> Vec<Value> {
    vec![json!({"jsonrpc": "2.0", "id": frame["id"],
        "error": {"code": -32602, "message": "rlm.maxDepth takes at most 3"}})]
}

/// The gear opens the page beside the chat; a default flips with Enter, the daemon's answer
/// says saved, and a refused value says why rather than pretending it landed.
#[test]
fn the_gear_opens_settings_and_a_default_saves_or_says_why_not() -> TestResult {
    let frame = run_frames_with(
        "settings-save",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("_yi/settings", settings_rows),
            Step::Expect("_yi/set_default", save_auto_side),
            Step::Expect("_yi/set_default", refuse_depth),
        ],
        "wait-frame 5000 s-alpha\n\
         mouse down 3 29\nmouse up 3 29\n\
         wait-frame 3000 Settings\n\
         key right\nkey right\nkey right\nkey right\nkey right\nkey right\n\
         wait-frame 3000 Open Review beside\n\
         key enter\nwait-frame 3000 saved\nwait-frame 500 !not saved\n\
         key left\nkey left\nwait-frame 3000 Family depth\n\
         key enter\ntype 9\nkey enter\n\
         wait-frame 3000 not saved: rlm.maxDepth takes at most 3\n\
         quit\n",
        SidebarMode::Full,
        160,
    )?;
    let gear = frame.lines().last().unwrap_or_default();
    assert!(
        gear.contains("⚙  settings ⌥,"),
        "no gear in the corner: {gear:?}"
    );
    Ok(())
}

/// A second press on the gear closes the settings it opened, and framed panes share the rail's
/// line: two lines side by side read as a gap, and a line stopping above the gear as a cut.
#[test]
fn the_gear_toggles_settings_and_the_rail_keeps_one_line_to_the_bottom() -> TestResult {
    let frame = run_frames_with(
        "gear-toggle",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("_yi/settings", settings_rows),
        ],
        "wait-frame 5000 command palette\nkey alt-v\nwait-frame 3000 no session\n\
         mouse down 1 29\nmouse up 1 29\nwait-frame 3000 Models\n\
         mouse down 1 29\nmouse up 1 29\nwait-frame 3000 !Models\nquit\n",
        SidebarMode::Rail,
        100,
    )?;
    // Each frame row is a quoted string, so column x is char x + 1.
    let rows: Vec<Vec<char>> = frame.lines().map(|row| row.chars().collect()).collect();
    for (y, row) in rows.iter().enumerate() {
        let (edge, inside) = (row.get(8).copied(), row.get(9).copied());
        assert!(
            edge.is_some_and(|c| "│┃╭╰├".contains(c)),
            "row {y} has no rail line: {row:?}"
        );
        assert!(
            !inside.is_some_and(|c| "│┃".contains(c)),
            "row {y} draws two lines: {row:?}"
        );
    }
    Ok(())
}

/// Each hint is a button: a press on the `⌥? keys` keycap, columns 79-89 past the rail, runs it.
#[test]
fn a_press_on_a_hint_runs_its_key() -> TestResult {
    run_frames_sized(
        "hint-button",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
        ],
        "wait-frame 5000 command palette\nmouse down 84 33\nmouse up 84 33\n\
         wait-frame 3000 stop the daemon and quit\nquit\n",
        SidebarMode::Rail,
        (100, 34),
    )?;
    Ok(())
}

fn resume_with_efforts(frame: &Value) -> Vec<Value> {
    let options = json!([{"configId": "thought_level", "name": "Thinking level", "type": "select",
        "currentValue": "medium",
        "options": [{"value": "low", "name": "low"}, {"value": "medium", "name": "medium"},
                    {"value": "high", "name": "high"}]},
        {"configId": "verbosity", "name": "Verbosity", "type": "select",
         "currentValue": "terse", "options": [{"value": "terse", "name": "terse"}]}]);
    let mut result = session_result(frame, "s-alpha", None, json!({"replayedTo": 2}));
    result["result"]["configOptions"] = options;
    vec![replay("s-alpha", &alpha_branch(), 0, None), result]
}

fn set_high(frame: &Value) -> Vec<Value> {
    let want =
        json!({"sessionId": "s-alpha", "configId": "thought_level", "type": "id", "value": "high"});
    if frame["params"] != want {
        return refuse(frame, "wrong option");
    }
    let options = json!([{"configId": "thought_level", "name": "Thinking level", "type": "select",
        "currentValue": "high",
        "options": [{"value": "low", "name": "low"}, {"value": "medium", "name": "medium"},
                    {"value": "high", "name": "high"}]}]);
    vec![
        update(
            "s-alpha",
            json!({"sessionUpdate": "_yi/config", "configOptions": options}),
        ),
        ok(frame, json!({})),
    ]
}

fn save_thinking(frame: &Value) -> Vec<Value> {
    if frame["params"] != json!({"id": "thinking", "value": "high"}) {
        return vec![
            json!({"jsonrpc": "2.0", "id": frame["id"], "error": {"code": -32602, "message": "wrong default"}}),
        ];
    }
    vec![ok(frame, json!({"rows": yi_types::settings::rows()}))]
}

/// Incident: the settings page drew this session's options on one tab and their defaults on
/// others, so one setting had two places; the Models tab is now the one place a model pick lives.
#[test]
fn the_models_tab_sets_this_session_then_the_default() -> TestResult {
    let frame = run_frames_with(
        "models-session",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_with_efforts),
            Step::Expect("_yi/seen", seen_ok),
            Step::Expect("_yi/settings", settings_rows),
            Step::Expect("session/set_config_option", set_high),
            Step::Expect("_yi/set_default", save_thinking),
        ],
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 replayed world\n\
         key alt-,\nwait-frame 3000 Main model\nkey down\nwait-frame 3000 Thinking\n\
         key enter\nwait-frame 3000 ‹\nkey down\nkey enter\n\
         wait-frame 3000 this session\nkey d\nwait-frame 3000 saved\nquit\n",
        SidebarMode::Full,
        160,
    )?;
    assert!(
        frame.contains("this session"),
        "the card never said which scope it answered: {frame}"
    );
    Ok(())
}

fn refuse(frame: &Value, why: &str) -> Vec<Value> {
    vec![json!({"jsonrpc": "2.0", "id": frame["id"], "error": {"code": -32602, "message": why}})]
}

fn fork_at_answer(frame: &Value) -> Vec<Value> {
    if frame["params"] != json!({"sessionId": "s-alpha", "entryId": "e2", "position": "at"}) {
        return refuse(frame, "wrong fork");
    }
    vec![session_result(frame, "s-fork", None, json!({}))]
}

fn resume_fork(frame: &Value) -> Vec<Value> {
    vec![
        replay(
            "s-fork",
            &[
                entry("e1", None, 1, &user_message("hello agent")),
                entry("e2", Some("e1"), 2, &assistant(UNICODE_REPLY)),
            ],
            0,
            Some("s-fork"),
        ),
        session_result(frame, "s-fork", Some("s-fork"), json!({"replayedTo": 2})),
    ]
}

/// Fork here asks the worker for a session that ends at this answer and opens it beside the
/// chat it came from; the fixture refuses any other fork.
#[test]
fn fork_here_opens_the_answers_branch_beside_the_chat() -> TestResult {
    let mut steps = opened_unicode();
    steps.push(Step::Expect("_yi/fork", fork_at_answer));
    steps.push(Step::Expect("session/resume", resume_fork));
    let frame = run_frames(
        "menu-fork",
        steps,
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 answer\n\
         mouse right 30 5\nwait-frame 3000 Fork here\nkey down\nkey down\nkey down\nkey enter\n\
         wait-frame 5000 s-fork\nwait 200\nquit\n",
    )?;
    let replies = frame.matches("Naïve café").count();
    assert_eq!(
        replies, 2,
        "the fork's copy of the answer is not beside the chat:\n{frame}"
    );
    Ok(())
}

fn fork_before_prompt(frame: &Value) -> Vec<Value> {
    if frame["params"] != json!({"sessionId": "s-alpha", "entryId": "e1", "position": "before"}) {
        return refuse(frame, "wrong fork");
    }
    let mut result = session_result(frame, "s-again", None, json!({}));
    result["result"]["_meta"]["yi"]["prefill"] = json!("hello agent");
    vec![result]
}

fn resume_empty(frame: &Value) -> Vec<Value> {
    vec![
        replay("s-again", &[], 0, Some("s-again")),
        session_result(frame, "s-again", Some("s-again"), json!({"replayedTo": 0})),
    ]
}

/// Re-ask from here starts a session before the prompt and hands the prompt back to edit.
#[test]
fn re_ask_puts_the_prompt_back_in_a_session_before_it() -> TestResult {
    let mut steps = opened_unicode();
    steps.push(Step::Expect("_yi/fork", fork_before_prompt));
    steps.push(Step::Expect("session/resume", resume_empty));
    let frame = run_frames(
        "menu-reask",
        steps,
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 answer\n\
         mouse right 25 2\nwait-frame 3000 Re-ask from here\nkey down\nkey down\nkey down\nkey enter\n\
         wait-frame 5000 s-again\nwait 200\nquit\n",
    )?;
    assert_eq!(
        frame.matches("hello agent").count(),
        2,
        "no prompt to edit:\n{frame}"
    );
    Ok(())
}

fn rewind_first(frame: &Value) -> Vec<Value> {
    if frame["params"] != json!({"sessionId": "s-alpha", "entryId": "e1"}) {
        return refuse(frame, "wrong rewind");
    }
    vec![
        replay("s-alpha", &[], 0, None),
        ok(
            frame,
            json!({"leafId": null, "unsent": "rewound prompt", "summarizing": false}),
        ),
    ]
}

/// Rewind ▸ Conversation sends the clicked prompt's entry, and the prompt comes back to edit.
#[test]
fn rewind_to_here_rewinds_to_the_clicked_prompt() -> TestResult {
    let mut steps = opened_unicode();
    steps.push(Step::Expect("_yi/rewind", rewind_first));
    let frame = run_frames(
        "menu-rewind",
        steps,
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 answer\n\
         mouse right 25 2\nwait-frame 3000 Rewind to here\nkey up\nkey up\nkey right\n\
         wait-frame 3000 Conversation and files\nkey enter\nwait-frame 3000 rewound prompt\nquit\n",
    )?;
    assert!(
        !frame.contains("conversation rewound"),
        "the menu already asked about files, so a pane adds no solo notice:\n{frame}"
    );
    Ok(())
}

/// Inspect opens the entry beside the chat: its id and the message as the ledger holds it.
#[test]
fn inspect_shows_the_entry_beside_the_chat() -> TestResult {
    run(
        "menu-inspect",
        opened_unicode(),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 answer\n\
         mouse right 30 5\nwait-frame 3000 Inspect\nkey up\nkey enter\n\
         wait-frame 3000 entry e2\nwait-frame 3000 model faux/faux-1\nquit\n",
    )
}

fn prompt_committed(frame: &Value) -> Vec<Value> {
    let mut frames = prompt_stream(frame);
    let prompt = frame
        .pointer("/params/prompt/0/text")
        .and_then(Value::as_str)
        .unwrap_or("");
    let asked = entry("e3", Some("e2"), 3, &user_message(prompt));
    let changed = json!({
        "type": "model_change", "id": "e4", "provider": "faux", "modelId": "faux-1",
        "parentId": "e3", "seq": 4, "timestamp": 4
    });
    let mut call_message = assistant("");
    if let AgentMessage::Assistant {
        content,
        stop_reason,
        ..
    } = &mut call_message
    {
        *content = vec![Content::ToolCall {
            id: "call-1".to_owned(),
            name: "bash".to_owned(),
            arguments: serde_json::Map::from_iter([("command".to_owned(), json!("echo hidden"))]),
            thought_signature: None,
            namespace: None,
        }];
        *stop_reason = StopReason::ToolUse;
    }
    let call = entry("e5", Some("e4"), 5, &call_message);
    let tool_result = json!({
        "type": "message", "id": "e6",
        "message": {
            "role": "toolResult", "toolCallId": "call-1", "toolName": "bash",
            "content": [{"type": "text", "text": "hidden tool output"}], "isError": false, "timestamp": 6
        },
        "parentId": "e5", "seq": 6, "timestamp": 6
    });
    let answered = entry("e7", Some("e6"), 7, &assistant("streamed answer"));
    frames.push(update(
        "s-alpha",
        json!({"sessionUpdate": "_yi/committed", "entry": asked}),
    ));
    frames.push(update(
        "s-alpha",
        json!({"sessionUpdate": "_yi/committed", "entry": call, "ancestors": [changed]}),
    ));
    frames.push(update(
        "s-alpha",
        json!({"sessionUpdate": "_yi/committed", "entry": answered, "ancestors": [tool_result]}),
    ));
    frames
}

/// The session tree keeps a live tool call on the active path through hidden ancestors.
fn rewind_live_tool_call(frame: &Value) -> Vec<Value> {
    if frame["params"] != json!({"sessionId": "s-alpha", "entryId": "e5"}) {
        return refuse(frame, &format!("rewound {}", frame["params"]["entryId"]));
    }
    vec![
        replay("s-alpha", &[], 0, None),
        ok(
            frame,
            json!({"leafId": "e2", "unsent": "again", "summarizing": false}),
        ),
    ]
}

#[test]
fn a_live_tool_call_with_hidden_ancestors_rewinds_to_itself() -> TestResult {
    let mut steps = opened_unicode();
    steps.push(Step::Expect("session/prompt", prompt_committed));
    steps.push(Step::Expect("_yi/rewind", rewind_live_tool_call));
    let dir = Scratch::new("yi-console-frames-menu-live-rewind")?;
    run_opts(
        "menu-live-rewind",
        Some(steps),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 answer\n\
         type again\nkey enter\nwait-frame 5000 streamed answer\nwait-idle 5000\n\
         key esc\nkey esc\nkey up\nwait-frame 3000 › ● assistant: ⚙ bash\n\
         key enter\nwait-idle 5000\nquit\n",
        false,
        SidebarMode::Full,
        Some(dir.to_path_buf()),
        (100, 30),
    )?;
    let active_tool_row = std::fs::read_dir(&dir)?
        .filter_map(Result::ok)
        .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
        .any(|frame| frame.contains("› ● assistant: ⚙ bash"));
    assert!(active_tool_row, "tool-call row is not on the active path");
    Ok(())
}

/// The daemon's own shape: a replay carries every entry in the file, and the leaf names the
/// branch. Rewinding onto the first prompt leaves no leaf at all.
fn rewind_keeps_the_file(frame: &Value) -> Vec<Value> {
    if frame["params"] != json!({"sessionId": "s-alpha", "entryId": "e1"}) {
        return refuse(frame, &format!("rewound {}", frame["params"]["entryId"]));
    }
    let file = [
        entry("e1", None, 1, &user_message("hello agent")),
        entry("e2", Some("e1"), 2, &assistant(UNICODE_REPLY)),
    ];
    vec![
        update(
            "s-alpha",
            json!({"sessionUpdate": "_yi/replay", "entries": file, "from": 0, "replayedTo": 2,
                   "leafId": null, "name": null, "goal": null, "contextWindow": 128000}),
        ),
        ok(
            frame,
            json!({"leafId": null, "unsent": "hello agent", "summarizing": true}),
        ),
    ]
}

/// Dies with the rewound reply still on screen: Esc Esc and Enter on the first prompt moved the
/// leaf, but the console drew the replay's every entry, the abandoned answer included.
#[test]
fn a_tree_rewind_takes_the_abandoned_turn_off_the_screen() -> TestResult {
    let mut steps = opened_unicode();
    steps.push(Step::Expect("_yi/rewind", rewind_keeps_the_file));
    let frame = run_frames(
        "tree-rewind-prunes",
        steps,
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 café\n\
         key esc\nkey esc\nwait-frame 3000 Session Tree\nkey up\nkey enter\n\
         wait-frame 3000 !Session Tree\nwait 300\nquit\n",
    )?;
    assert!(
        !frame.contains("café"),
        "the abandoned reply is gone:\n{frame}"
    );
    assert!(
        frame.contains("hello agent"),
        "the prompt is back to edit:\n{frame}"
    );
    Ok(())
}

fn resume_with_abandoned(frame: &Value) -> Vec<Value> {
    vec![
        update(
            "s-alpha",
            json!({"sessionUpdate": "_yi/replay", "entries": [
                       entry("e1", None, 1, &user_message("hello agent")),
                       entry("e2", Some("e1"), 2, &assistant(UNICODE_REPLY)),
                       entry("e3", Some("e2"), 3, &user_message("abandoned ask")),
                       entry("e4", Some("e3"), 4, &assistant("abandoned reply")),
                   ],
                   "from": 0, "replayedTo": 4, "leafId": "e2", "name": null, "goal": null,
                   "contextWindow": 128000}),
        ),
        session_result(frame, "s-alpha", None, json!({"replayedTo": 4})),
    ]
}

/// Dies with a rewound turn back after a restart: the resume replay holds the abandoned branch.
#[test]
fn a_resume_draws_the_leaf_branch_alone() -> TestResult {
    let frame = run_frames(
        "resume-prunes",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_with_abandoned),
            Step::Expect("_yi/seen", seen_ok),
        ],
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 café\nwait 300\nquit\n",
    )?;
    assert!(
        !frame.contains("abandoned"),
        "an abandoned turn stays off the screen:\n{frame}"
    );
    Ok(())
}

fn resume_after_rewind_to_start(frame: &Value) -> Vec<Value> {
    vec![
        replay(
            "s-alpha",
            &[
                entry("e1", None, 1, &user_message("old question")),
                entry("e2", Some("e1"), 2, &assistant("old answer")),
                entry("e3", None, 4, &user_message("new question")),
                entry("e4", Some("e3"), 5, &assistant("new answer")),
            ],
            0,
            None,
        ),
        session_result(frame, "s-alpha", None, json!({"replayedTo": 4})),
    ]
}

#[test]
fn a_resume_after_rewind_to_start_draws_the_new_branch_alone() -> TestResult {
    let frame = run_frames(
        "resume-new-root",
        probe_steps(resume_after_rewind_to_start),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 new answer\n\
         wait-frame 5000 !old answer\nquit\n",
    )?;
    assert!(
        frame.contains("new question"),
        "missing active question:\n{frame}"
    );
    assert!(
        !frame.contains("old question"),
        "abandoned question returned:\n{frame}"
    );
    Ok(())
}

/// A live reply is available for Inspect after its committed notice names its ledger entry.
#[test]
fn a_live_reply_is_inspectable_once_committed() -> TestResult {
    let mut steps = opened_unicode();
    steps.push(Step::Expect("session/prompt", prompt_committed));
    run(
        "menu-live",
        steps,
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 answer\n\
         type again\nkey enter\nwait-frame 5000 streamed answer\nwait-idle 5000\n\
         mouse right 25 12\nwait-frame 3000 Inspect\nkey up\nkey enter\n\
         wait-frame 3000 entry e7\nquit\n",
    )
}

fn resume_twice(frame: &Value) -> Vec<Value> {
    vec![
        replay(
            "s-alpha",
            &[
                entry("e1", None, 1, &user_message("yes")),
                entry("e2", Some("e1"), 2, &assistant("first answer")),
                entry("e3", Some("e2"), 3, &user_message("yes")),
                entry("e4", Some("e3"), 4, &assistant("second answer")),
            ],
            0,
            None,
        ),
        session_result(frame, "s-alpha", None, json!({"replayedTo": 4})),
    ]
}

fn rewind_second_yes(frame: &Value) -> Vec<Value> {
    if frame["params"] != json!({"sessionId": "s-alpha", "entryId": "e3"}) {
        return refuse(frame, &format!("rewound {}", frame["params"]["entryId"]));
    }
    vec![ok(
        frame,
        json!({"leafId": "e2", "unsent": "second yes", "summarizing": false}),
    )]
}

/// Two prompts say "yes": the menu on the second rewinds to the second, not the first match.
#[test]
fn a_repeated_prompt_rewinds_to_its_own_turn() -> TestResult {
    let steps = vec![
        Step::Expect("initialize", init_reply),
        Step::Expect("session/list", two_session_list),
        Step::Expect("session/list", empty_list),
        Step::Expect("session/resume", resume_twice),
        Step::Expect("_yi/seen", seen_ok),
        Step::Expect("_yi/rewind", rewind_second_yes),
    ];
    run(
        "menu-twice",
        steps,
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 second answer\n\
         mouse right 25 10\nwait-frame 3000 Rewind to here\nkey up\nkey up\nkey right\n\
         wait-frame 3000 Conversation and files\nkey enter\nwait-frame 3000 second yes\nquit\n",
    )
}

/// Copy as ▸ Raw JSON hands out the ledger's entry, not the rendered reply.
#[test]
fn copy_as_raw_json_copies_the_entry() -> TestResult {
    let dir = Scratch::new("yi-console-frames-menu-json")?;
    run_opts(
        "menu-json",
        Some(opened_unicode()),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 answer\n\
         mouse right 30 5\nwait-frame 3000 Copy as\nkey down\nkey right\nwait-frame 3000 Raw JSON\n\
         key down\nkey enter\nwait-frame 3000 copied\nquit\n",
        false,
        SidebarMode::Full,
        Some(dir.to_path_buf()),
        (100, 30),
    )?;
    let saved: yi_types::entry::Entry =
        serde_json::from_value(entry("e2", Some("e1"), 2, &assistant(UNICODE_REPLY)))?;
    let want = yi_console::select::osc52(&serde_json::to_string_pretty(&saved)?);
    assert!(osc_log(&dir)?.contains(&want), "the entry was not copied");
    Ok(())
}

fn host_says(text: &str) -> Value {
    let mut message = serde_json::to_value(user_message(text)).unwrap_or_default();
    message["attribution"] = serde_json::to_value(yi_types::message::Attribution::Host(
        yi_types::message::HostSource::Job,
    ))
    .unwrap_or_default();
    message
}

fn host_entry(id: &str, parent: Option<&str>, seq: u64, message: Value) -> Value {
    json!({"type": "message", "id": id, "message": message, "parentId": parent,
           "seq": seq, "timestamp": seq})
}

fn resume_host_then_typed(frame: &Value) -> Vec<Value> {
    vec![
        replay(
            "s-alpha",
            &[
                host_entry("e1", None, 1, host_says("yes")),
                entry("e2", Some("e1"), 2, &assistant("noted")),
                entry("e3", Some("e2"), 3, &user_message("yes")),
                entry("e4", Some("e3"), 4, &assistant("typed answer")),
            ],
            0,
            None,
        ),
        session_result(frame, "s-alpha", None, json!({"replayedTo": 4})),
    ]
}

fn resume_abandoned(frame: &Value) -> Vec<Value> {
    vec![
        replay(
            "s-alpha",
            &[
                entry("e1", None, 1, &user_message("yes")),
                entry("e2", Some("e1"), 2, &assistant("first answer")),
                entry("e3", Some("e2"), 3, &user_message("yes")),
                entry("e4", Some("e3"), 4, &assistant("abandoned answer")),
                entry("e5", Some("e2"), 5, &user_message("yes")),
                entry("e6", Some("e5"), 6, &assistant("live answer")),
            ],
            0,
            None,
        ),
        session_result(frame, "s-alpha", None, json!({"replayedTo": 6})),
    ]
}

fn probe_steps(resume: fn(&Value) -> Vec<Value>) -> Vec<Step> {
    vec![
        Step::Expect("initialize", init_reply),
        Step::Expect("session/list", two_session_list),
        Step::Expect("session/list", empty_list),
        Step::Expect("session/resume", resume),
        Step::Expect("_yi/seen", seen_ok),
    ]
}

fn rewind_typed_with_files(frame: &Value) -> Vec<Value> {
    if frame["params"] != json!({"sessionId": "s-alpha", "entryId": "e3", "files": true}) {
        return refuse(frame, &format!("rewound {}", frame["params"]));
    }
    vec![ok(
        frame,
        json!({"leafId": "e2", "unsent": "typed yes", "summarizing": false}),
    )]
}

/// A host message saying "yes" draws as a notice, so the typed "yes" is the first prompt cell
/// and must map to its own entry; its files row asks the worker to restore files too.
#[test]
fn a_host_message_does_not_take_a_typed_prompts_place() -> TestResult {
    let mut steps = probe_steps(resume_host_then_typed);
    steps.push(Step::Expect("_yi/rewind", rewind_typed_with_files));
    run(
        "menu-host",
        steps,
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 typed answer\n\
         mouse right 25 6\nwait-frame 3000 Rewind to here\nkey up\nkey up\nkey right\n\
         wait-frame 3000 Conversation and files\nkey down\nkey enter\nwait-frame 3000 typed yes\nquit\n",
    )
}

fn rewind_live_yes(frame: &Value) -> Vec<Value> {
    if frame["params"] != json!({"sessionId": "s-alpha", "entryId": "e5"}) {
        return refuse(frame, &format!("rewound {}", frame["params"]));
    }
    vec![ok(
        frame,
        json!({"leafId": "e2", "unsent": "live yes", "summarizing": false}),
    )]
}

/// A replay holds the abandoned branch, which the pane leaves off: the second "yes" on screen
/// is the live branch's prompt, which counting the file's entries would number as the abandoned one.
#[test]
fn a_prompt_after_an_abandoned_branch_rewinds_to_itself() -> TestResult {
    let mut steps = probe_steps(resume_abandoned);
    steps.push(Step::Expect("_yi/rewind", rewind_live_yes));
    run(
        "menu-abandoned",
        steps,
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 live answer\n\
         mouse right 25 9\nwait-frame 3000 Rewind to here\nkey up\nkey up\nkey right\n\
         wait-frame 3000 Conversation and files\nkey enter\nwait-frame 3000 live yes\nquit\n",
    )
}

fn open_in_recorder(frame: &Value) -> Vec<Value> {
    if frame["params"] != json!({"name": "Second", "text": UNICODE_REPLY}) {
        return refuse(frame, &format!("refused {}", frame["params"]));
    }
    vec![ok(frame, json!({"argv": ["recorder", "/tmp/x.md"]}))]
}

/// Open in lists the apps the config names and asks the daemon to open this reply's markdown
/// in the one picked; the fixture refuses any other app or text.
#[test]
fn open_in_sends_the_reply_to_the_app_picked() -> TestResult {
    let mut steps = opened_unicode();
    steps.push(Step::Expect("_yi/open", open_in_recorder));
    let apps = vec!["First".to_owned(), "Second".to_owned()];
    run_console(
        "menu-open",
        Some(steps),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 answer\n\
         mouse right 30 5\nwait-frame 3000 Open in\nkey up\nkey up\nkey right\n\
         wait-frame 3000 Second\nkey down\nkey enter\nwait-frame 3000 launched Second\nquit\n",
        (
            false,
            SidebarMode::Full,
            apps,
            yi_types::config::FollowMode::Page,
        ),
        (Vec::new(), None),
        None,
        (100, 30),
    )
}

/// The text between box borders on the dump's row holding `needle`, padding off.
fn row_holding(frame: &str, needle: &str) -> Result<String, String> {
    frame
        .lines()
        .find(|row| row.contains(needle))
        .and_then(|row| {
            let cells = row
                .split('│')
                .map(|cell| cell.trim_matches(['"', ',', ' ']));
            cells
                .rev()
                .find(|cell| cell.contains(needle))
                .map(str::to_owned)
        })
        .ok_or_else(|| format!("no row holds {needle:?}:\n{frame}"))
}

/// A paste fed as keystrokes carries what no key produces. The drive refuses a control
/// character in a cell, so each of these exited 1 with the surface named in its test.
#[test]
fn a_pasted_control_character_is_dropped_behind_a_console_slash_command() -> TestResult {
    let frame = run_frames(
        "paste-slash",
        session_fixture(),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 replayed world\n\
         type /model\ntype x\u{7f}y\nquit\n",
    )?;
    let row = row_holding(&frame, "/model")?;
    assert_eq!(row.rsplit("  ").next(), Some("/modelxy"), "{row}");
    Ok(())
}

#[test]
fn a_pasted_control_character_is_dropped_from_palette_and_find_queries() -> TestResult {
    let frame = run_frames(
        "paste-palette",
        session_fixture(),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 replayed world\n\
         key alt-/\ntype x\u{7}y\nwait-frame 3000 › xy\nkey esc\n\
         cmd-shift-l\ntype x\u{7}y\nquit\n",
    )?;
    assert_eq!(row_holding(&frame, "› /xy")?, "› /xy▌");
    Ok(())
}

#[test]
fn a_pasted_control_character_is_dropped_from_a_submitted_console_message() -> TestResult {
    let mut fixture = session_fixture();
    fixture.push(Step::Expect("session/prompt", prompt_stream));
    let frame = run_frames(
        "paste-transcript",
        fixture,
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 replayed world\n\
         type x\u{7}y\nkey enter\nwait-frame 5000 streamed answer\nwait-idle 5000\nquit\n",
    )?;
    assert_eq!(row_holding(&frame, "┃   xy")?, "┃   xy");
    Ok(())
}

/// The worker's side of a refused ask: it declines the tool and the turn ends, so the session
/// leaves `?`. Any other answer, or none, leaves it blocked.
fn denial_ends_the_turn(frame: &Value) -> Vec<Value> {
    let cancelled = frame
        .pointer("/result/outcome/outcome")
        .and_then(Value::as_str)
        == Some("cancelled");
    let idle = json!({"sessionUpdate": "state_update", "state": "idle"});
    cancelled
        .then(|| update("s-alpha", idle))
        .into_iter()
        .collect()
}

/// Dies with the worker blocked on an approval nobody could answer: closing the pane dropped the
/// chat that held the ask, so the session sat at `?` until the daemon was stopped.
#[test]
fn closing_the_pane_that_holds_an_approval_cancels_it() -> TestResult {
    let mut fixture = session_fixture();
    fixture.push(Step::Push(recorded_permission_request));
    fixture.push(Step::Expect("<response>", denial_ends_the_turn));
    let frame = run_frames(
        "close-cancels-ask",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 mkdir permission-marker\n\
         key alt-v\n\
         key alt-left\n\
         key alt-x\n\
         wait-frame 5000 !mkdir permission-marker\n\
         wait-frame 5000 !needs your a\n\
         quit\n",
    )?;
    let row = row_holding(&frame, "s-alpha")?;
    assert!(row.ends_with('●'), "the session is done and unseen: {row}");
    Ok(())
}

/// Dies with the worker waiting on a console that left: quitting dropped every chat with its ask.
#[test]
fn quitting_cancels_the_approval_a_pane_holds() -> TestResult {
    let mut fixture = session_fixture();
    fixture.push(Step::Push(permission_request));
    fixture.push(Step::Outcome("cancelled"));
    run(
        "quit-cancels-ask",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 rm -rf target\n\
         key alt-q\n\
         wait-frame 3000 the console quit before this frame\n",
    )
}

/// Dies with the worker waiting on a console that left: the ask's pane had moved to another
/// session, and the parked chat holding it was dropped on quit.
#[test]
fn quitting_cancels_the_approval_a_parked_chat_holds() -> TestResult {
    let mut fixture = session_fixture();
    fixture.push(Step::Push(permission_request));
    fixture.push(Step::Outcome("cancelled"));
    run(
        "quit-cancels-parked-ask",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 rm -rf target\n\
         key alt-/\n\
         wait-frame 3000 Command Palette\n\
         type beta\n\
         wait-frame 3000 › beta\n\
         key enter\n\
         wait-frame 5000 !rm -rf target\n\
         key alt-q\n\
         wait-frame 3000 the console quit before this frame\n",
    )
}

/// Dies with the worker waiting on a console that left: the ask came for a session no pane
/// showed, and it was still waiting for one at quit.
#[test]
fn quitting_cancels_the_approval_no_pane_took() -> TestResult {
    let fixture = vec![
        Step::Expect("initialize", init_reply),
        Step::Expect("session/list", two_session_list),
        Step::Expect("session/list", empty_list),
        Step::Push(permission_request),
        Step::Outcome("cancelled"),
    ];
    run(
        "quit-cancels-orphan-ask",
        fixture,
        "wait-frame 5000 needs your a\n\
         key alt-q\n\
         wait-frame 3000 the console quit before this frame\n",
    )
}

/// Dies with `request timed out: Cancel` ten seconds after the keypress: the writer queue took
/// the frame while the link was down, and nothing was ever sent.
#[test]
fn an_abort_with_the_link_down_is_refused_at_once() -> TestResult {
    let mut fixture = session_fixture();
    fixture.push(Step::Push(|| {
        vec![
            update(
                "s-alpha",
                json!({"sessionUpdate": "state_update", "state": "running"}),
            ),
            event("s-alpha", 10, &AgentEvent::AgentStart),
        ]
    }));
    fixture.push(Step::Gone);
    let frame = run_frames(
        "abort-link-down",
        fixture,
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         wait-frame 5000 disconnected\n\
         key esc\n\
         key esc\n\
         wait-frame 3000 not connected\n\
         quit\n",
    )?;
    let row = row_holding(&frame, "not connected")?;
    assert!(
        row.contains("not connected — session/cancel not sent"),
        "{row}"
    );
    Ok(())
}

/// Dies with the pasted path gone: the palette took keys only, so a paste landed nowhere.
#[test]
fn a_paste_into_the_palette_lands_in_its_query() -> TestResult {
    let frame = run_frames(
        "paste-into-palette",
        session_fixture(),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 replayed world\n\
         key alt-/\npaste docs/Yi's Next\u{7} Shape.md\n\
         wait-frame 3000 Shape.md\nquit\n",
    )?;
    let row = row_holding(&frame, "› docs")?;
    assert_eq!(row, "› docs/Yi's Next Shape.md▌");
    Ok(())
}

/// Dies with the "not connected" row still on screen after the link came up: only binding a
/// session cleared it.
#[test]
fn the_banner_that_says_not_connected_clears_when_the_link_comes_up() -> TestResult {
    let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
    let mut app = yi_console::app::App::new("/repo".to_owned(), theme);
    let (events, _received) = yi_console::client::events();
    let (outbound, _threads) = yi_console::client::spawn(
        std::env::temp_dir().join("yi-banner-no-daemon.sock"),
        events,
    );
    app.handle_event(
        &outbound,
        ratatui::crossterm::event::Event::Key(ratatui::crossterm::event::KeyEvent::new(
            ratatui::crossterm::event::KeyCode::Char('n'),
            ratatui::crossterm::event::KeyModifiers::ALT,
        )),
    );
    assert_eq!(app.state.banner.as_deref(), Some("not connected"));
    app.reduce_client(&outbound, yi_console::client::ClientEvent::Connected);
    assert_eq!(app.state.banner, None);
    outbound.shutdown();
    Ok(())
}

const KERNEL_SESSION: &str = include_str!("../../tui/tests/fixtures/sessions/01a0648f.jsonl");
const EDIT_SESSION: &str = include_str!("../../tui/tests/fixtures/sessions/01a129b6.jsonl");
const PICTURE_SESSION: &str = include_str!("../../tui/tests/fixtures/sessions/01a24cbc.jsonl");

/// The entries of a session recorded by a real run, as the worker's `_yi/replay` sends them.
fn recorded(jsonl: &str) -> Vec<Value> {
    jsonl
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|line| line["kind"] == "entry")
        .collect()
}

fn resume_with(frame: &Value, entries: &[Value]) -> Vec<Value> {
    vec![
        replay("s-alpha", entries, 0, None),
        session_result(frame, "s-alpha", None, json!({})),
    ]
}

fn resume_picture_session(frame: &Value) -> Vec<Value> {
    resume_with(frame, &recorded(PICTURE_SESSION))
}

fn resume_edit_session(frame: &Value) -> Vec<Value> {
    resume_with(frame, &recorded(EDIT_SESSION))
}

/// The recorded kernel session, its first result carrying a plot the way a matplotlib cell's does.
fn kernel_entries() -> Vec<Value> {
    let mut entries = recorded(KERNEL_SESSION);
    let plot = json!({"type": "image", "data": "aWJvcnk=", "mimeType": "image/png"});
    let first = entries
        .iter_mut()
        .find(|e| e["message"]["toolName"] == "ipython");
    if let Some(content) = first.and_then(|e| e["message"]["content"].as_array_mut()) {
        content.push(plot);
    }
    entries
}

fn resume_kernel_session(frame: &Value) -> Vec<Value> {
    resume_with(frame, &kernel_entries())
}

/// A reconnect's full replay: the same branch, one reply longer.
fn resume_kernel_session_again(frame: &Value) -> Vec<Value> {
    let mut entries = kernel_entries();
    entries.push(entry("e-tail", None, 99, &assistant("back again")));
    resume_with(frame, &entries)
}

fn replayed_session(resume: Responder) -> Vec<Step> {
    vec![
        Step::Expect("initialize", init_reply),
        Step::Expect("session/list", two_session_list),
        Step::Expect("session/list", empty_list),
        Step::Expect("session/resume", resume),
        Step::Expect("_yi/seen", seen_ok),
    ]
}

/// What the recording itself says each kernel cell ran, printed and raised, paired by call id:
/// (first code line, first stdout line, error name).
fn kernel_cells(jsonl: &str) -> Vec<(String, Option<String>, Option<String>)> {
    let entries = recorded(jsonl);
    let messages: Vec<&Value> = entries.iter().map(|e| &e["message"]).collect();
    let blocks = messages
        .iter()
        .filter_map(|m| m["content"].as_array())
        .flatten();
    let first_line = |text: &Value| {
        text.as_str()
            .and_then(|t| t.lines().next())
            .map(str::to_owned)
    };
    blocks
        .filter(|b| b["type"] == "toolCall" && b["name"] == "ipython")
        .map(|call| {
            let result = messages.iter().find(|m| m["toolCallId"] == call["id"]);
            let details = result.map_or(&Value::Null, |m| &m["details"]);
            (
                first_line(&call["arguments"]["code"]).unwrap_or_default(),
                first_line(&details["stdout"]),
                details["error"]["ename"].as_str().map(str::to_owned),
            )
        })
        .collect()
}

fn is_header(row: &str) -> bool {
    row.contains("● [") || row.contains("◐ [")
}

/// The rows of notebook cell `n`, from its `● [n]` header to the next one.
fn cell_rows(frame: &str, n: usize) -> Result<Vec<&str>, String> {
    let rows: Vec<&str> = frame.lines().collect();
    let head = (rows.iter())
        .position(|row| row.contains(&format!("● [{n}]")))
        .ok_or_else(|| format!("no header for cell {n}:\n{frame}"))?;
    let tail = rows.get(head + 1..).unwrap_or_default();
    Ok(tail
        .iter()
        .copied()
        .take_while(|row| !is_header(row))
        .collect())
}

/// Dies with "no kernel cells yet" for a session that ran six: the Notebook filled from live
/// frames only, so a console started after the work had nothing to show, plots included.
#[test]
fn a_resumed_sessions_kernel_cells_fill_the_notebook() -> TestResult {
    let frame = run_frames_sized(
        "replay-notebook",
        replayed_session(resume_kernel_session),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 Tooling works\ncmd-i\n\
         wait-frame 3000 ● [6]\nquit\n",
        SidebarMode::Full,
        (220, 100),
    )?;
    let cells = kernel_cells(KERNEL_SESSION);
    assert_eq!(cells.len(), 6, "the recording holds six kernel calls");
    for (index, (code, stdout, ename)) in cells.iter().enumerate() {
        let rows = cell_rows(&frame, index + 1)?;
        assert!(
            rows.first().is_some_and(|row| row.contains(code)),
            "{code}: {rows:?}"
        );
        if let Some(line) = stdout {
            assert!(
                rows.iter().any(|row| row.contains(line)),
                "{line}: {rows:?}"
            );
        }
        if let Some(name) = ename {
            assert!(
                rows.iter()
                    .any(|row| row.contains('✕') && row.contains(name)),
                "{name}: {rows:?}"
            );
        }
    }
    let plotted = cell_rows(&frame, 1)?;
    assert!(
        plotted.iter().any(|row| row.contains("image · 0 KB png")),
        "{plotted:?}"
    );
    Ok(())
}

/// The recorded kernel call and its result, `count` copies: each renumbered and with its script
/// replaced, so a fixture is one session's shape with N cells in it.
fn replayed_cells(count: usize) -> Vec<(Value, Value)> {
    let entries = recorded(KERNEL_SESSION);
    let Some(result) = entries
        .iter()
        .find(|e| e["message"]["toolName"] == "ipython")
    else {
        return Vec::new();
    };
    let Some(call) = entries
        .iter()
        .find(|e| e["message"]["content"][0]["id"] == result["message"]["toolCallId"])
    else {
        return Vec::new();
    };
    (0..count)
        .map(|n| {
            let (mut call, mut result) = (call.clone(), result.clone());
            let id = json!(format!("call_{n}"));
            call["message"]["content"][0]["arguments"]["code"] = json!(format!("print({n})"));
            call["message"]["content"][0]["id"] = id.clone();
            result["message"]["toolCallId"] = id;
            (call, result)
        })
        .collect()
}

/// Four kernel calls of one recorded session, each result carrying the mime a notebook renders
/// it by: markdown, JSON, python, then the plain text it already drew.
fn mime_entries() -> Vec<Value> {
    let values = [
        ("text/markdown", "# Tide survey\n\n- one\n- two"),
        ("application/json", "{\"datum\":4}"),
        ("text/x-python", "def tide(sea):\n    return sea"),
        ("text/plain", "plain 42"),
    ];
    let mut out: Vec<Value> = Vec::new();
    for ((call, mut result), (mime, text)) in replayed_cells(values.len()).into_iter().zip(values) {
        result["message"]["details"] = json!({"stdout": "", "result": text, "resultMime": mime});
        out.push(call);
        out.push(result);
    }
    out.push(entry("e-tail", None, 9999, &assistant("kinds in")));
    out
}

/// Dies with a declared mime drawn as its flat text: one frame of one recorded session must
/// show a rendered heading, a pretty JSON row, a highlighted `def` and untouched plain text.
#[test]
fn a_replayed_sessions_values_draw_by_their_mime() -> TestResult {
    let frame = run_frames_sized(
        "replay-notebook-mimes",
        replayed_session(|frame| resume_with(frame, &mime_entries())),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 kinds in\ncmd-i\n\
         wait-frame 5000 ● [4]\nquit\n",
        SidebarMode::Full,
        (180, 40),
    )?;
    let markdown = cell_rows(&frame, 1)?;
    assert!(
        markdown.iter().any(|row| row.contains("Tide survey")),
        "{markdown:?}"
    );
    assert!(
        !markdown.iter().any(|row| row.contains("# Tide survey")),
        "{markdown:?}"
    );
    let json = cell_rows(&frame, 2)?;
    assert!(
        json.iter().any(|row| row.contains("\"datum\": 4")),
        "{json:?}"
    );
    let python = cell_rows(&frame, 3)?;
    assert!(
        python.iter().any(|row| row.contains("def tide(sea):")),
        "{python:?}"
    );
    let plain = cell_rows(&frame, 4)?;
    assert!(
        plain.iter().any(|row| row.contains("plain 42")),
        "{plain:?}"
    );
    Ok(())
}

/// A full replay after a reconnect finds the cells already there; it must not append them again.
#[test]
fn a_second_replay_of_the_branch_leaves_the_notebook_as_it_was() -> TestResult {
    let mut fixture = replayed_session(resume_kernel_session);
    fixture.extend([
        Step::Close,
        Step::Accept,
        Step::Expect("initialize", init_reply),
        Step::Expect("session/resume", resume_kernel_session_again),
    ]);
    let frame = run_frames_sized(
        "replay-notebook-twice",
        fixture,
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 Tooling works\ncmd-i\n\
         wait-frame 8000 back again\nquit\n",
        SidebarMode::Full,
        (180, 100),
    )?;
    assert_eq!(
        frame.lines().filter(|row| is_header(row)).count(),
        6,
        "{frame}"
    );
    Ok(())
}

/// `count` kernel calls, each a one-line cell, then a last reply `tail`.
fn cell_entries(count: usize, tail: &str) -> Vec<Value> {
    let mut out: Vec<Value> = replayed_cells(count)
        .into_iter()
        .enumerate()
        .flat_map(|(n, (call, mut result))| {
            result["message"]["details"]["stdout"] = json!(format!("{n}\n"));
            [call, result]
        })
        .collect();
    out.push(entry("e-tail", None, 9999, &assistant(tail)));
    out
}

fn header_numbers(frame: &str) -> Vec<usize> {
    (frame.lines())
        .filter_map(|row| row.split_once("● [")?.1.split_once(']')?.0.parse().ok())
        .collect()
}

/// A reconnect's replay of `N` kernel calls, past the notebook's 50 kept: the calls it dropped are
/// gone from the pane, so the replay finds none of them and must not number them again.
fn notebook_replayed_twice<const N: usize>() -> TestResult {
    let mut fixture = replayed_session(|frame| resume_with(frame, &cell_entries(N, "all in")));
    fixture.extend([
        Step::Close,
        Step::Accept,
        Step::Expect("initialize", init_reply),
        Step::Expect("session/resume", |frame| {
            resume_with(frame, &cell_entries(N, "back again"))
        }),
    ]);
    let frame = run_frames_sized(
        "replay-notebook-cap",
        fixture,
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 all in\ncmd-i\n\
         wait-frame 8000 back again\nquit\n",
        SidebarMode::Full,
        (180, 240),
    )?;
    let dropped = N.saturating_sub(yi_console::model::KEPT_CELLS);
    let first = dropped.saturating_add(1);
    assert_eq!(header_numbers(&frame), (first..=N).collect::<Vec<_>>());
    let noun = if dropped == 1 { "cell" } else { "cells" };
    assert_eq!(
        frame.contains(&format!("{dropped} older {noun} not shown")),
        dropped > 0,
        "{frame}"
    );
    Ok(())
}

/// Dies with cells numbered 53 to 102 after a reconnect, and a row saying 52 older cells were
/// dropped when one was: the second replay opened a cell for every call again.
#[test]
fn a_second_replay_of_a_notebook_past_its_cap_keeps_the_numbering() -> TestResult {
    notebook_replayed_twice::<{ yi_console::model::KEPT_CELLS + 1 }>()
}

#[test]
fn a_second_replay_of_a_notebook_at_its_cap_keeps_the_numbering() -> TestResult {
    notebook_replayed_twice::<{ yi_console::model::KEPT_CELLS }>()
}

/// Dies with "nothing changed in this scope" for a session that edited a file: Review filled from
/// live edits only.
#[test]
fn a_resumed_sessions_edit_and_reads_fill_review() -> TestResult {
    let frame = run_frames(
        "replay-review",
        replayed_session(resume_edit_session),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 greet takes one\nkey alt-g\n\
         wait-frame 3000 Review\nquit\n",
    )?;
    let entries = recorded(EDIT_SESSION);
    let results = |tool: &str| {
        let named = entries
            .iter()
            .map(|e| &e["message"])
            .filter(|m| m["toolName"] == tool);
        named.cloned().collect::<Vec<Value>>()
    };
    let edit = results("edit");
    let details = &edit.first().ok_or("the recording holds an edit")?["details"];
    let patch = details["patch"]
        .as_str()
        .ok_or("the edit carries a patch")?;
    let path = patch
        .lines()
        .find_map(|line| line.strip_prefix("+++ b/"))
        .ok_or("no path")?;
    let (added, removed) = (&details["added"], &details["removed"]);
    let file_row = row_holding(&frame, "▸ ")?;
    assert!(
        file_row.starts_with("▸ ") && file_row.contains(&format!("{path}  +{added} −{removed}")),
        "{file_row}"
    );
    let reads = results("read").len();
    assert_eq!(
        row_holding(&frame, "read only")?,
        format!("○ {reads} file read only")
    );
    Ok(())
}

/// The recording's edit as the worker streamed it live: a running todo, turn one editing, then a
/// second turn that edits nothing.
fn live_edit_then_an_empty_turn() -> Vec<Value> {
    let edit = recorded(EDIT_SESSION)
        .into_iter()
        .find(|e| e["message"]["toolName"] == "edit");
    let details = edit.map_or(Value::Null, |e| e["message"]["details"].clone());
    let state = |state: &str| {
        update(
            "s-alpha",
            json!({"sessionUpdate": "state_update", "state": state}),
        )
    };
    let mut frames = todo_update();
    frames.extend([
        state("running"),
        update(
            "s-alpha",
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "e1", "title": "edit",
                   "kind": "edit", "status": "completed", "rawOutput": details}),
        ),
        state("idle"),
        state("running"),
        state("idle"),
    ]);
    frames
}

/// What a reconnect replays of that work: the recording, then the second prompt.
fn resume_both_turns(frame: &Value) -> Vec<Value> {
    let mut entries = recorded(EDIT_SESSION);
    entries.push(entry("e-turn2", None, 99, &user_message("and again")));
    resume_with(frame, &entries)
}

/// Both turns, then a third typed while the console was away, which made the recording's edit
/// again on `b.py`, the caller its ripwire check broke: its call and result under new ids.
fn resume_with_a_missed_edit_turn(frame: &Value) -> Vec<Value> {
    let recording = recorded(EDIT_SESSION);
    let result = recording
        .iter()
        .position(|e| e["message"]["toolName"] == "edit");
    let again = result.and_then(|at| recording.get(at.saturating_sub(1)..=at));
    let mut entries = recording.clone();
    entries.push(entry("e-turn2", None, 99, &user_message("and again")));
    entries.push(entry("e-turn3", None, 100, &user_message("once more")));
    for (seq, made) in (101..).zip(again.into_iter().flatten()) {
        let mut made = made.clone();
        made["id"] = json!(format!("e-again-{seq}"));
        let details = &mut made["message"]["details"];
        if let Some(patch) = details["patch"].as_str() {
            let moved = patch.lines().map(|line| match line {
                l if l.starts_with("--- a/") => "--- a/b.py",
                l if l.starts_with("+++ b/") => "+++ b/b.py",
                l => l,
            });
            details["patch"] = json!(moved.collect::<Vec<_>>().join("\n"));
        }
        entries.push(made);
    }
    resume_with(frame, &entries)
}

/// Review after a live edit and a reconnect's full replay, then `keys` pressed on its pane.
fn review_after_a_reconnect(
    name: &str,
    resume: Responder,
    keys: &str,
) -> Result<String, Box<dyn Error>> {
    let mut fixture = session_fixture();
    fixture.extend([
        Step::Push(live_edit_then_an_empty_turn),
        Step::Expect("_yi/tracked", tracked_yes),
        Step::Close,
        Step::Accept,
        Step::Expect("initialize", init_reply),
        Step::Expect("session/resume", resume),
    ]);
    run_frames(
        name,
        fixture,
        &format!(
            "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 Review · session · 1 file\n\
             wait-frame 8000 and again\nkey alt-right\n{keys}quit\n"
        ),
    )
}

/// Dies with `0 files` when the replay leaves the turn count or stamps the edit with the live
/// turn, and with `2 files` when replayed prompts stop counting, so `a.py` joins the last turn.
#[test]
fn a_reconnects_replay_leaves_the_turn_scope_to_the_turn_that_edited() -> TestResult {
    let frame = review_after_a_reconnect(
        "replay-turn-scope",
        resume_with_a_missed_edit_turn,
        "key s\nwait-frame 3000 Review · turn\n",
    )?;
    let row = row_holding(&frame, "Review · turn")?;
    assert!(row.contains("Review · turn · 1 file +2 −2"), "{row}");
    let file = row_holding(&frame, "▸ ")?;
    assert!(
        file.starts_with("▸ ") && file.contains("b.py  +2 −2"),
        "{file}"
    );
    Ok(())
}

/// Dies with the replayed edit labelled `· write the plan`: the todo running now, not the one that
/// was running when the edit was made, which a replay cannot know.
#[test]
fn a_reconnects_replay_does_not_label_an_edit_with_the_todo_running_now() -> TestResult {
    let frame = review_after_a_reconnect(
        "replay-todo-label",
        resume_both_turns,
        "wait-frame 3000 Review · session\n",
    )?;
    let row = row_holding(&frame, "▸ ")?;
    let file = row.split("▸ ").nth(1).ok_or("no file row")?;
    assert!(
        file.contains("+2 −2") && !file.contains("write the plan"),
        "{row}"
    );
    Ok(())
}

/// Dies with `Review · turn · 0 files`: a console started after the work never saw a turn begin,
/// so its turn count stood at zero while the replayed edit sat in turn one.
#[test]
fn a_resumed_sessions_last_edit_is_in_its_turn_scope() -> TestResult {
    let frame = run_frames(
        "replay-review-turn",
        replayed_session(resume_edit_session),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 greet takes one\nkey alt-g\n\
         wait-frame 3000 Review\nkey s\nwait-frame 3000 Review · turn\nquit\n",
    )?;
    let row = row_holding(&frame, "Review · turn")?;
    assert!(row.contains("Review · turn · 1 file +2 −2"), "{row}");
    Ok(())
}

/// The edit recording with the kernel recording's subagent notice after its edit: the host wrote
/// it mid-turn there, between a tool result and the next call, unattributed.
fn resume_edit_then_a_host_notice(frame: &Value) -> Vec<Value> {
    let mut entries = recorded(EDIT_SESSION);
    let notice = recorded(KERNEL_SESSION).into_iter().find(|e| {
        e["message"]["content"]
            .as_str()
            .is_some_and(|text| text.starts_with("[subagent"))
    });
    let after_edit = entries
        .iter()
        .position(|e| e["message"]["toolName"] == "edit")
        .map_or(entries.len(), |at| at.saturating_add(1));
    if let Some(notice) = notice {
        entries.insert(after_edit, notice);
    }
    resume_with(frame, &entries)
}

/// Dies with `Review · turn · 0 files`: the host's notice counted as a prompt, so the edit before
/// it left the last turn, where live it stayed because no new turn began.
#[test]
fn a_host_notice_mid_turn_keeps_the_edit_in_its_turn_scope() -> TestResult {
    let frame = run_frames(
        "replay-review-notice",
        replayed_session(resume_edit_then_a_host_notice),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 greet takes one\nkey alt-g\n\
         wait-frame 3000 Review\nkey s\nwait-frame 3000 Review · turn\nquit\n",
    )?;
    let row = row_holding(&frame, "Review · turn")?;
    assert!(row.contains("Review · turn · 1 file +2 −2"), "{row}");
    Ok(())
}

/// A replay is history, not news: the worker calls its edit tracked, and Review stays shut until asked.
#[test]
fn a_resumed_sessions_tracked_edit_does_not_open_review_by_itself() -> TestResult {
    let frame = run_frames(
        "replay-review-shut",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_edit_session),
            Step::Expect("_yi/tracked", |frame| {
                vec![
                    ok(frame, json!({"tracked": [true]})),
                    update(
                        "s-alpha",
                        json!({"sessionUpdate": "_yi/name", "name": "tracked-answered"}),
                    ),
                ]
            }),
        ],
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 tracked-answered\nquit\n",
    )?;
    assert!(!frame.contains("Review"), "{frame}");
    Ok(())
}

const FENCED_REPLY: &str =
    "Run this from the main checkout:\n\n```bash\ngit pull --ff-only origin main\n```\n";

fn resume_fenced(frame: &Value) -> Vec<Value> {
    vec![
        replay(
            "s-alpha",
            &[
                entry("e1", None, 1, &user_message("how do I update")),
                entry("e2", Some("e1"), 2, &assistant(FENCED_REPLY)),
            ],
            0,
            None,
        ),
        session_result(frame, "s-alpha", None, json!({"replayedTo": 2})),
    ]
}

fn thought_then_answer() -> AgentMessage {
    let mut reply = assistant("The crate is yi.");
    if let AgentMessage::Assistant { content, .. } = &mut reply {
        content.insert(
            0,
            Content::Thinking {
                thinking: "The manifest names the crate, so the answer is its name.".to_owned(),
                thinking_signature: None,
                redacted: None,
                reasoning_field: None,
                reasoning_details: None,
            },
        );
    }
    reply
}

fn resume_thought(frame: &Value) -> Vec<Value> {
    let reply = thought_then_answer();
    vec![
        replay(
            "s-alpha",
            &[
                entry("e1", None, 1, &user_message("which crate is this")),
                entry("e2", Some("e1"), 2, &reply),
            ],
            0,
            None,
        ),
        session_result(frame, "s-alpha", None, json!({"replayedTo": 2})),
    ]
}

/// Dies when a settled thought's fold is all the console offers, or when the press that opens it
/// takes half the chat for a pane: the whole thought is drawn where its fold row stood.
#[test]
fn pressing_a_folded_thought_opens_it_in_place() -> TestResult {
    let script = |press: &str| {
        format!(
            "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 thought · 56 chars\n{press}quit\n"
        )
    };
    let folded = run_frames(
        "thought-fold",
        replayed_session(resume_thought),
        &script(""),
    )?;
    let rows: Vec<&str> = folded.lines().collect();
    let y = (rows
        .iter()
        .position(|row| row.contains("  ∴ thought · 56 chars")))
    .ok_or_else(|| format!("no fold row: {folded}"))?;
    let row = rows.get(y).copied().unwrap_or_default();
    let at = row.find("∴ thought").ok_or("no fold column")?;
    let x = row
        .get(..at)
        .map_or(0, |lead| lead.chars().count())
        .saturating_sub(1);
    assert!(
        !folded.contains("The manifest names"),
        "the body is folded: {folded}"
    );
    let press =
        format!("mouse down {x} {y}\nmouse up {x} {y}\nwait-frame 5000 The manifest names\n");
    let opened = run_frames(
        "thought-open",
        replayed_session(resume_thought),
        &script(&press),
    )?;
    assert!(
        opened
            .lines()
            .any(|row| row.contains("The manifest names the crate")),
        "the thought is not open after the press: {opened}"
    );
    assert!(!opened.contains("¶"), "a pane opened: {opened}");
    Ok(())
}

/// Dies with a chip nothing answers: the press on it must open a terminal beside the chat, and
/// a press on the fence's own label, one cell left of the chip, must not.
#[test]
fn pressing_a_shell_blocks_run_chip_opens_a_terminal_and_the_label_does_not() -> TestResult {
    // Invariant: a shell opens only in a directory that exists; no machine is born with /tmp/demo-root.
    std::fs::create_dir_all("/tmp/demo-root")?;
    let open = |click: &str| {
        run_frames(
            "run-chip",
            replayed_session(resume_fenced),
            &format!("wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 ▶ run\n{click}\nquit\n"),
        )
    };
    let terminal = |frame: &str| {
        frame
            .lines()
            .any(|row| row.contains(">_ ") && row.contains(" · demo-root"))
    };
    let pressed = open("mouse down 31 8\nmouse up 31 8\nwait-frame 5000 · demo-root")?;
    assert!(
        terminal(&pressed),
        "no terminal pane after the press: {pressed}"
    );
    let label = open("mouse down 25 8\nmouse up 25 8")?;
    assert!(
        !terminal(&label),
        "the fence label opened a terminal: {label}"
    );
    Ok(())
}

/// Dies when an empty chat is a blank rectangle above its composer, or when a session that already
/// has a transcript still wears the start screen over the words it replays.
#[test]
fn an_empty_chat_shows_the_start_screen_and_a_replayed_one_does_not() -> TestResult {
    let marker = ready_marker(SidebarMode::Full);
    let blank = format!(
        "wait-frame 5000 {marker}\nkey enter\nwait-frame 5000 0.0% / 128K\n\
         wait-frame 3000 ask below, or start with\nwait-frame 3000 command palette\nquit\n"
    );
    let frame = run_frames_sized(
        "start-blank",
        replayed_session(resume_blank),
        &blank,
        SidebarMode::Full,
        (120, 40),
    )?;
    let rows: Vec<&str> = frame.lines().collect();
    let at = rows
        .iter()
        .position(|row| row.contains("ask below, or start with"))
        .ok_or("no start screen subtitle")?;
    let col = rows
        .get(at)
        .and_then(|row| row.find("ask below"))
        .unwrap_or(0);
    let above: String = rows
        .get(at.saturating_sub(1))
        .map_or("", |row| row.get(col..).unwrap_or(""))
        .to_owned();
    assert!(
        above.trim_matches([' ', '"']).is_empty(),
        "a title still sits above the subtitle: {above:?}"
    );
    if let Some(heading) = rows.iter().position(|row| {
        row.get(col..)
            .is_some_and(|rest| rest.starts_with("recent"))
    }) {
        let first = rows
            .get(heading + 1)
            .and_then(|row| row.get(col..))
            .unwrap_or("");
        assert!(
            !first.starts_with(' '),
            "a recent session is indented: {first:?}"
        );
    }
    let busy = format!(
        "wait-frame 5000 {marker}\nkey enter\nwait-frame 5000 third message\n\
         wait-frame 2000 !ask below, or start with\nquit\n"
    );
    run_frames_sized(
        "start-replayed",
        replayed_session(resume_three_messages),
        &busy,
        SidebarMode::Full,
        (120, 40),
    )?;
    Ok(())
}

fn worker_replaced() -> Vec<Value> {
    vec![update(
        "s-new",
        json!({"sessionUpdate": "_yi/worker_replaced", "binary": "/bin/yi", "generation": 2}),
    )]
}

fn resumed_notice() -> Vec<Value> {
    vec![update(
        "s-new",
        json!({"sessionUpdate": "_yi/notice", "text": "resumed on the new build"}),
    )]
}

/// Dies with a pane left bound to the stream of a worker the daemon replaced: the console must
/// resume the session from the ledger the moment `_yi/worker_replaced` arrives.
#[test]
fn a_replaced_worker_resumes_the_pane_bound_to_its_session() -> TestResult {
    let mut steps = new_session_steps();
    steps.push(Step::Push(worker_replaced));
    steps.push(Step::Expect("session/resume", resume_blank));
    steps.push(Step::Push(resumed_notice));
    let script = "wait-frame 5000 command palette\nkey alt-n\nwait-frame 5000 s-new\n\
                  wait-frame 5000 resumed on the new build\nquit\n";
    run("worker-replaced", steps, script)
}

/// Dies with a tool's picture the user cannot open: the recorded `read` of a PNG ends its card
/// in a view chip, and a press on that chip opens the picture as a page in a pane beside it.
#[test]
fn a_press_on_a_tool_pictures_chip_opens_it_beside_the_chat() -> TestResult {
    let open = |then: &str| {
        run_frames(
            "tool-picture",
            replayed_session(resume_picture_session),
            &format!("wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 ◆ view\n{then}quit\n"),
        )
    };
    let shown = open("")?;
    let (y, x) = (shown.lines().enumerate())
        .find_map(|(y, row)| Some((y, row.find("◆ view")?)))
        .ok_or_else(|| format!("no view chip: {shown}"))?;
    let row = shown.lines().nth(y).unwrap_or_default();
    assert!(row.contains("picture 64×64"), "the chip's row: {row:?}");
    let x = row.get(..x).map_or(0, |head| head.chars().count());
    let pressed = open(&format!(
        "mouse down {x} {y}\nmouse up {x} {y}\nwait-frame 5000 file://\n"
    ))?;
    assert!(
        pressed.lines().any(|row| row.contains("↻ file://")),
        "no page beside the chat after the press: {pressed}"
    );
    Ok(())
}

fn joined_new_session(frame: &Value) -> Vec<Value> {
    if frame.pointer("/params/_meta/yi/workspace") != Some(&json!("ws-7f3a")) {
        return vec![json!({"jsonrpc": "2.0", "id": id_of(frame),
                    "error": {"code": -32602, "message": "no workspace id"}})];
    }
    vec![session_result(frame, "s-new", None, json!({}))]
}

fn joined_permission_request() -> Vec<Value> {
    let mut frames = permission_request();
    if let Some(ask) = frames.first_mut() {
        ask["params"]["sessionId"] = json!("s-new");
        ask["params"]["title"] = json!("edit /srv/repo/a.rs");
    }
    frames
}

/// Dies with a console joined to a second daemon reading this machine as the home: a session
/// started at this machine's path, the tree walking this disk, and the settings page and an
/// ask's paths unlabelled.
#[test]
fn a_console_joined_to_another_daemon_says_what_it_cannot_show() -> TestResult {
    let joined = RemoteHome {
        host: "forge".to_owned(),
        ssh: "me@forge".to_owned(),
        workspace: Some("ws-7f3a".to_owned()),
    };
    run_console(
        "joined",
        Some(vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/new", joined_new_session),
            Step::Expect("_yi/settings", settings_rows),
            Step::Push(joined_permission_request),
        ]),
        "wait-frame 5000 s-new\n\
         key alt-e\n\
         wait-frame 3000 [no tree: this console is joined t\n\
         key r\n\
         key esc\n\
         key alt-,\n\
         wait-frame 3000 Settings on forge\n\
         wait-frame 5000 edit /srv/repo/a.rs · paths on forge\n\
         quit\n",
        (
            true,
            SidebarMode::Full,
            Vec::new(),
            yi_types::config::FollowMode::Page,
        ),
        (Vec::new(), Some(joined)),
        None,
        (140, 36),
    )
}
