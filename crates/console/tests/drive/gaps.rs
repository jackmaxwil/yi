//! What the desktop does that the console did not, each driven from the keys to the screen.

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
