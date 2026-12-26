//! What the desktop does that the console did not, each driven from the keys to the screen.

use yi_types::event::RunEnd;
use yi_types::todo::{CheckLast, RowCheck};

use super::*;

/// s-alpha's chat with its Review open beside it, the review focused.
const IN_REVIEW: &str = "wait-frame 5000 s-alpha\n\
     key enter\n\
     wait-frame 5000 replayed world\n\
     wait-frame 5000 Review · session · 1 file +1 −0\n\
     key alt-right\n";

fn reviewed(then: Vec<Step>) -> Vec<Step> {
    let mut steps = vec![
        Step::Expect("initialize", init_reply),
        Step::Expect("session/list", two_session_list),
        Step::Expect("session/list", empty_list),
        Step::Expect("session/resume", resume_alpha),
        Step::Expect("_yi/seen", seen_ok),
        Step::Push(edit_push),
        Step::Expect("_yi/tracked", tracked_yes),
    ];
    steps.extend(then);
    steps
}

/// A comment typed on a changed line is drawn under it, waits in the draft as one mark, and the
/// prompt carries its words and its place.
#[test]
fn a_comment_on_a_changed_line_goes_out_with_the_next_prompt() -> TestResult {
    let sent = run_frames_sized(
        "review-comment",
        reviewed(vec![Step::Expect("session/prompt", prompt_stream)]),
        &format!(
            "{IN_REVIEW}key enter\n\
             wait-frame 3000 ▸ +  2 │ brand new line\n\
             key enter\n\
             wait-frame 3000 › ▌Comment on this line\n\
             type naïve — say why\n\
             key enter\n\
             wait-frame 3000 You · naïve — say why\n\
             wait-frame 3000 1 comment in the draft\n\
             wait-frame 3000 [lib.rs:2 #1]\n\
             key alt-left\n\
             type please\n\
             key enter\n\
             wait-frame 5000 streamed answer\n\
             wait-frame 3000 !in the draft\n\
             key alt-right\n\
             key esc\n\
             wait-frame 3000 s scope\n\
             key alt-left\n\
             key alt-/\n\
             type comment on a\n\
             wait-frame 3000 comment on a changed line\n\
             key enter\n\
             wait-frame 3000 ↑/↓ line · ↵ comment on it\n\
             quit\n"
        ),
        SidebarMode::Full,
        (180, 40),
    )?;
    for needle in [
        "src/lib.rs#L2",
        "My review comment on lib.rs line 2: \"naïve — say why\"",
        "brand new line",
        "please",
    ] {
        assert!(sent.contains(needle), "{needle}\n{sent}");
    }
    assert_eq!(sent.matches("Review · session").count(), 1, "{sent}");
    Ok(())
}

/// A press on a line's number opens the comment, and deleting its mark takes it off the review.
#[test]
fn a_comments_mark_deleted_from_the_draft_leaves_the_review() -> TestResult {
    let last = run_frames_sized(
        "review-comment-undone",
        reviewed(Vec::new()),
        &format!(
            "{IN_REVIEW}mouse down 104 8\n\
             mouse up 104 8\n\
             wait-frame 3000 ▸    1 │ old\n\
             type too long\n\
             key enter\n\
             wait-frame 3000 You · too long\n\
             key alt-left\n\
             key backspace\n\
             key backspace\n\
             wait-frame 3000 !You · too long\n\
             quit\n"
        ),
        SidebarMode::Full,
        (180, 40),
    )?;
    assert!(!last.contains("lib.rs:1 #"), "{last}");
    Ok(())
}

fn folders(frame: &Value) -> Vec<Value> {
    let result = match frame.pointer("/params/path").and_then(Value::as_str) {
        None => json!({"path": "/Users/me", "folders": ["code", "Bücher"], "more": 7}),
        Some("/Users/me/Bücher/") => json!({"path": "/Users/me/Bücher", "folders": []}),
        Some(other) => json!({"path": other, "folders": ["asked for the wrong folder"]}),
    };
    vec![ok(frame, result)]
}

/// Refuses in words the screen shows when the session was not asked for in the folder picked.
fn new_in_folder(frame: &Value) -> Vec<Value> {
    if frame["params"]["cwd"] != "/Users/me/Bücher" {
        let said = format!("started in {}", frame["params"]["cwd"]);
        return vec![json!({"jsonrpc": "2.0", "id": id_of(frame), "error": {"message": said}})];
    }
    vec![session_result(frame, "s-elsewhere", None, json!({}))]
}

/// ⌥⇧N walks the host's folders and starts a chat in the one picked, and a folder list the host
/// cut says so.
#[test]
fn a_chat_starts_in_a_folder_picked_in_the_palette() -> TestResult {
    run(
        "elsewhere-folder",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("_yi/folders", folders),
            Step::Expect("_yi/folders", folders),
            Step::Expect("session/new", new_in_folder),
        ],
        "wait-frame 5000 s-alpha\n\
         key alt-shift-n\n\
         wait-frame 3000 /tmp/demo-root\n\
         type choose\n\
         key enter\n\
         wait-frame 3000 Start a chat in me\n\
         wait-frame 3000 [… 2 of 9 folders: the host lists 2 at most; type the path]\n\
         type büch\n\
         wait-frame 3000 !code/\n\
         key enter\n\
         wait-frame 3000 Start a chat in Bücher\n\
         key enter\n\
         wait-frame 5000 ask below, or start with\n\
         wait-frame 3000 Bücher 1 ▾\n\
         quit\n",
    )
}

/// ⌥⇧A offers the other chats, never this one, and the prompt carries the picked one's address.
#[test]
fn a_chat_attached_to_a_prompt_goes_out_as_its_address() -> TestResult {
    let sent = run_frames(
        "attach-chat",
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
         type go on from\n\
         key alt-shift-a\n\
         wait-frame 3000 › attach ▌\n\
         type s-\n\
         key enter\n\
         wait-frame 3000 go on from [chat · s-beta #1]\n\
         key enter\n\
         wait-frame 5000 streamed answer\n\
         quit\n",
    )?;
    for needle in [
        "Attached: chat · s-beta",
        "read(\"history://s-beta\") is its transcript",
    ] {
        assert!(sent.contains(needle), "{needle}\n{sent}");
    }
    Ok(())
}

/// The sidebar's menu attaches the session under the click, and refuses the one already open.
#[test]
fn a_sessions_menu_attaches_it_and_refuses_the_open_chat() -> TestResult {
    run(
        "attach-menu",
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
         mouse right 5 3\n\
         wait-frame 3000 Attach to the prompt\n\
         key up\n\
         key enter\n\
         wait-frame 3000 that is the chat this prompt is in\n\
         mouse right 5 5\n\
         wait-frame 3000 Attach to the prompt\n\
         key up\n\
         key enter\n\
         wait-frame 3000 [chat · s-beta #1]\n\
         quit\n",
    )
}

/// Two todos, one check red and one never run; a goal whose discovery breaks a check; and a claim no
/// todo carries.
fn found() -> Vec<Value> {
    let todo = |label: &str, command: &str, last: CheckLast| {
        let mut todo = Todo::pending(TodoLabel::new(label).ok()?);
        let command = command.to_owned();
        RowCheck { command, last }.put(&mut todo);
        Some(todo)
    };
    let red = CheckLast::red("9f");
    let items = [
        todo("keep the café list sorted", "cargo test sorted", red),
        todo("write the plan", "just plan", CheckLast::default()),
    ];
    let phases = PhaseName::new("Tasks").map(|name| TodoPhase {
        name,
        items: items.into_iter().flatten().collect(),
        extra: serde_json::Map::new(),
    });
    let list = TodoList {
        phases: phases.into_iter().collect(),
        ..TodoList::default()
    };
    let goal = json!({"objective": "ship", "status": "active", "tokensUsed": 41_200,
        "tokenBudget": 90_000, "timeUsedSeconds": 1, "created": 1, "updated": 1, "check": "just check",
        "discoveries": [{"text": "the lock is never freed", "violatesCheckOf": "T-1",
            "fingerprint": "f1"}]});
    let claims = json!([{"label": "the docs are updated", "observed": "call-7"}]);
    vec![
        update(
            "s-alpha",
            json!({"sessionUpdate": "_yi/todo", "list": list}),
        ),
        update(
            "s-alpha",
            json!({"sessionUpdate": "_yi/goal", "goal": goal}),
        ),
        update(
            "s-alpha",
            json!({"sessionUpdate": "_yi/claims", "claims": claims}),
        ),
    ]
}

/// The findings read as the Mac's do, a red check first told by its mark; the opened row names the
/// check, and `a` carries the finding to the chat's next prompt.
#[test]
fn a_finding_is_read_and_goes_out_with_the_next_prompt() -> TestResult {
    let sent = run_frames_sized(
        "findings",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_alpha),
            Step::Expect("_yi/seen", seen_ok),
            Step::Push(found),
            Step::Expect("session/prompt", prompt_stream),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 replayed world\n\
         key alt-shift-f\n\
         wait-frame 3000 ≡ findings · s-alpha\n\
         wait-frame 3000 ▸ high  keep the café list sorted\n\
         wait-frame 3000 Goal ship · active · 41k/90k\n\
         wait-frame 3000 ▸ low   write the plan\n\
         wait-frame 3000 ▸ low   the docs are\n\
         wait-frame 3000 ▸ high  the lock is never\n\
         key enter\n\
         wait-frame 3000 check: cargo test sorted\n\
         wait-frame 3000 (failing)\n\
         key a\n\
         wait-frame 3000 [finding · keep the café list sorte… #1] is in the chat's draft\n\
         key alt-left\n\
         key enter\n\
         wait-frame 5000 streamed answer\n\
         quit\n",
        SidebarMode::Full,
        (180, 40),
    )?;
    for needle in [
        "Attached: finding · keep the café list sorted",
        "severity: high",
        "check: cargo test sorted (failing)",
    ] {
        assert!(sent.contains(needle), "{needle}\n{sent}");
    }
    Ok(())
}

fn resume_child_session(frame: &Value) -> Vec<Value> {
    resume_with(frame, &recorded(CHILD_SESSION))
}

const CHILD_SESSION: &str = include_str!("../../../tui/tests/fixtures/sessions/01a13357.jsonl");

fn log_reply(frame: &Value) -> Vec<Value> {
    vec![ok(
        frame,
        json!({"text": "log worker · daemon.worker.log · 70 bytes\n\
            [… last 60 of 70 bytes shown · unpaged log cap 65536 bytes · read log://worker]\n\
            warning: the key naïve is unknown\nthread 'main' panicked at src/lib.rs:3\n"}),
    )]
}

fn log_refused(frame: &Value) -> Vec<Value> {
    vec![json!({"jsonrpc": "2.0", "id": frame["id"],
        "error": {"code": -32602, "message": "Permission denied by deny_read"}})]
}

/// The recorded turn's steps are timed from its entries: 14.2 s, a kernel cell of 2.5 s and the
/// child it ran. Its log lists the calls, then the worker's lines, and says why when refused.
#[test]
fn the_last_turn_and_the_workers_log_are_read_beside_the_chat() -> TestResult {
    run_frames_sized(
        "trace-logs",
        vec![
            Step::Expect("initialize", init_reply),
            Step::Expect("session/list", two_session_list),
            Step::Expect("session/list", empty_list),
            Step::Expect("session/resume", resume_child_session),
            Step::Expect("_yi/seen", seen_ok),
            Step::Expect("_yi/read", log_reply),
            Step::Expect("_yi/read", log_refused),
        ],
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 complex usage\n\
         key alt-shift-f\n\
         wait-frame 3000 No findings yet\n\
         key s\n\
         wait-frame 3000 0      Turn 1 · Show me a complex\n\
         wait-frame 3000 +7.9     child · guardrail-scout\n\
         wait-frame 3000 304 ms\n\
         key enter\n\
         wait-frame 3000 steps: 8\n\
         wait-frame 3000 agents: 1\n\
         wait-frame 3000 cost: $0.01\n\
         wait-frame 3000 tokens: 102.0K\n\
         key enter\n\
         wait-frame 3000 !tokens: 102.0K\n\
         key down\n\
         key down\n\
         key down\n\
         key down\n\
         key down\n\
         key down\n\
         key down\n\
         key enter\n\
         wait-frame 3000 state: completed\n\
         mouse down 118 3\n\
         mouse up 118 3\n\
         wait-frame 3000 INFO  ipython\n\
         mouse down 118 6\n\
         mouse up 118 6\n\
         wait-frame 3000 88848 lines of cargo tree\n\
         mouse down 118 6\n\
         mouse up 118 6\n\
         wait-frame 3000 INFO  ipython import subprocess, json lines=\n\
         wait-frame 3000 worker WARN\n\
         wait-frame 3000 the key naïve is unknown\n\
         wait-frame 3000 worker ERROR\n\
         wait-frame 3000 [… last 60 of 70 bytes shown\n\
         key r\n\
         wait-frame 3000 the worker's log was not read: Permission denied by deny_read\n\
         quit\n",
        SidebarMode::Full,
        (180, 40),
    )
    .map(|_| ())
}

/// A prompt's whole run, ending on `rest` for `reason`, as the daemon sends it.
fn ends_on(frame: &Value, rest: Vec<AgentMessage>, reason: Option<RunEnd>) -> Vec<Value> {
    let said = frame
        .pointer("/params/prompt/0/text")
        .and_then(Value::as_str);
    let said = said.unwrap_or_default();
    let seq = 10 + 10 * u64::try_from(said.len()).unwrap_or(0);
    let mut messages = vec![user_message(said)];
    messages.extend(rest);
    let mut frames = vec![ok(frame, json!({}))];
    let shown = format!("reply to {said}");
    frames.extend(turn("s-alpha", seq, said, &assistant(&shown)));
    for frame in &mut frames {
        if frame.pointer("/params/update/event/type") == Some(&json!("agent_end")) {
            let end = AgentEvent::AgentEnd {
                messages: messages.clone(),
                reason: reason.clone(),
            };
            frame["params"]["update"]["event"] = json!(end);
        }
    }
    frames
}

fn finishes(frame: &Value) -> Vec<Value> {
    ends_on(
        frame,
        vec![assistant("\nThe naïve tide is in.\nMore.")],
        None,
    )
}

fn fails(frame: &Value) -> Vec<Value> {
    let mut reply = assistant("half a");
    if let AgentMessage::Assistant { error_message, .. } = &mut reply {
        *error_message = Some("429 slow down".to_owned());
    }
    ends_on(frame, vec![reply], Some(RunEnd::Error))
}

fn asks(frame: &Value) -> Vec<Value> {
    let mut call = assistant("");
    if let AgentMessage::Assistant { content, .. } = &mut call {
        content.push(Content::ToolCall {
            id: "q1".to_owned(),
            name: "ask_user".to_owned(),
            arguments: json!({"question": "Neap or spring?"})
                .as_object()
                .cloned()
                .unwrap_or_default(),
            thought_signature: None,
            namespace: None,
        });
    }
    let answer = AgentMessage::ToolResult {
        tool_call_id: "q1".to_owned(),
        tool_name: "ask_user".to_owned(),
        content: Vec::new(),
        details: None,
        usage: None,
        added_tool_names: None,
        is_error: false,
        timestamp: 0,
    };
    ends_on(frame, vec![call, answer], None)
}

fn stops(frame: &Value) -> Vec<Value> {
    ends_on(frame, vec![assistant("cut")], Some(RunEnd::Aborted))
}

fn child_asks() -> Vec<Value> {
    vec![update(
        "s-alpha",
        json!({"sessionUpdate": "_yi/subagent_update", "id": "c1", "name": "scout",
            "status": "running", "activity": "executing", "toolUseCount": 2, "tokenCount": 100,
            "flag": {"state": "needs_you", "note": "asks r1: which port?"}}),
    )]
}

fn in_alpha() -> Vec<Step> {
    vec![
        Step::Expect("initialize", init_reply),
        Step::Expect("session/list", two_session_list),
        Step::Expect("session/list", empty_list),
        Step::Expect("session/resume", resume_alpha),
        Step::Expect("_yi/seen", seen_ok),
    ]
}

/// The notices a run handed its terminal, in the order it did.
fn told(dir: &std::path::Path) -> Result<Vec<String>, Box<dyn Error>> {
    let log = osc_log(dir)?;
    let notices = log.lines().filter(|line| line.contains("]9;"));
    let bare = notices.map(|line| line.trim_matches(|c: char| c.is_control()).to_owned());
    Ok(bare.collect())
}

/// Dies with a console in the background silent about the one thing its open chat waits for.
#[test]
fn a_console_in_the_background_says_what_its_open_chat_waits_for() -> TestResult {
    let dir = Scratch::new("yi-console-frames-waits")?;
    let mut steps = in_alpha();
    steps.push(Step::Push(child_asks));
    steps.push(Step::Push(permission_request));
    run_opts(
        "waits",
        Some(steps),
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 replayed world\n\
         wait-frame 5000 scout\nwait-frame 5000 rm -rf target\nwindow away\n\
         tick 900\ntick 200\ntick 2000\nquit\n",
        false,
        SidebarMode::Full,
        Some(dir.to_path_buf()),
        (100, 30),
    )?;
    let mut told = told(&dir)?;
    told.sort();
    assert_eq!(
        told,
        [
            "]9;yi: s-alpha: asks: scout · which port?",
            "]9;yi: s-alpha: needs your approval",
        ]
    );
    Ok(())
}

/// Dies with an ending the user is told of while they look at the console, or not told of while
/// they are in another program; the terminal's notice is the one thing that reaches them there.
#[test]
fn a_console_in_the_background_says_what_ended_and_one_in_front_does_not() -> TestResult {
    let dir = Scratch::new("yi-console-frames-notices")?;
    let sent = |text: &str| {
        format!(
            "type {text}\nkey enter\nwait-frame 5000 reply to {text}\nwait-idle 5000\n\
             tick 1100\n"
        )
    };
    let script = format!(
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 replayed world\n\
         {}window away\n{}{}{}{}window front\n{}window away\ntick 1100\nquit\n",
        sent("a"),
        sent("bb"),
        sent("ccc"),
        sent("dddd"),
        sent("eeeee"),
        sent("ffffff"),
    );
    let mut steps = in_alpha();
    for reply in [finishes, finishes, fails, asks, stops, finishes] {
        steps.push(Step::Expect("session/prompt", reply));
    }
    run_opts(
        "notices",
        Some(steps),
        &script,
        false,
        SidebarMode::Full,
        Some(dir.to_path_buf()),
        (100, 30),
    )?;
    let told = told(&dir)?;
    assert_eq!(
        told,
        [
            "]9;yi: s-alpha: finished: The naïve tide is in.",
            "]9;yi: s-alpha: failed: 429 slow down",
            "]9;yi: s-alpha: asks: Neap or spring?",
        ]
    );
    Ok(())
}
