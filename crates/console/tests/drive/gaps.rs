//! What the desktop does that the console did not, each driven from the keys to the screen.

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
