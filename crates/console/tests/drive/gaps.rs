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
            "{IN_REVIEW}mouse down 104 9\n\
             mouse up 104 9\n\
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

/// Drives the console wide enough for a chat and its review; the frames it drew.
fn wide(name: &str, steps: Vec<Step>, script: &str) -> Result<Scratch, Box<dyn Error>> {
    let dir = Scratch::new(&format!("yi-console-frames-{name}"))?;
    let frames = Some(dir.to_path_buf());
    let size = (180, 40);
    run_opts(
        name,
        Some(steps),
        script,
        false,
        SidebarMode::Full,
        frames,
        size,
    )?;
    Ok(dir)
}

fn snapped(dir: &Scratch, name: &str) -> std::io::Result<String> {
    std::fs::read_to_string(dir.join(format!("snap-{name}.txt")))
}

/// The frames of another edit to lib.rs, the `nth` after the first, that leaves `patch`.
fn edited(nth: u64, patch: &str) -> Vec<Value> {
    let mut frames = edit_push();
    for frame in &mut frames {
        let update = &mut frame["params"]["update"];
        if let Some(seq) = update["seq"].as_u64() {
            update["seq"] = json!(seq + 100 * nth);
        }
        let head = "--- a//tmp/demo-root/src/lib.rs\n+++ b//tmp/demo-root/src/lib.rs\n";
        for at in ["/event/toolCallId", "/toolCallId"] {
            if let Some(call) = update.pointer_mut(at) {
                *call = json!(format!("again{nth}"));
            }
        }
        for at in ["/event/result/details/patch", "/rawOutput/patch"] {
            if let Some(was) = update.pointer_mut(at) {
                *was = json!(format!("{head}{patch}"));
            }
        }
    }
    frames
}

fn moves_it(frame: &Value) -> Vec<Value> {
    let mut frames = prompt_stream(frame);
    frames.extend(edited(
        1,
        "@@ -1,2 +1,3 @@\n+first now\n old\n brand new line\n",
    ));
    frames
}

fn cuts_it(frame: &Value) -> Vec<Value> {
    let mut frames = vec![ok(frame, json!({}))];
    if frame["method"] == "session/prompt" {
        frames = prompt_stream(frame);
    }
    frames.extend(edited(
        2,
        "@@ -1,2 +1,2 @@\n old\n-brand new line\n+another line\n",
    ));
    frames
}

/// Dies with a comment sent about, or drawn under, whatever line an edit gave its number to.
#[test]
fn a_comment_keeps_the_line_it_was_opened_on_through_edits() -> TestResult {
    let dir = wide(
        "review-comment-moved",
        reviewed(vec![
            Step::Expect("session/prompt", moves_it),
            Step::Expect("_yi/tracked", tracked_yes),
            Step::Expect("_yi/why", cuts_it),
            Step::Expect("_yi/tracked", tracked_yes),
            Step::Expect("session/prompt", prompt_stream),
        ]),
        &format!(
            "{IN_REVIEW}key enter\n\
             key enter\n\
             type why\n\
             wait-frame 3000 › why▌\n\
             key alt-left\n\
             type go\n\
             key enter\n\
             wait-frame 5000 +  1 │ first now\n\
             key alt-right\n\
             paste  naïve\rand\u{202e} new\n\
             wait-frame 3000 › why naïve and new▌\n\
             snap open\n\
             key enter\n\
             wait-frame 3000 [lib.rs:3 #1]\n\
             snap placed\n\
             key w\n\
             wait-frame 3000 another line\n\
             wait-frame 3000 You · lib.rs:3, not here now · why naïve and new\n\
             key alt-left\n\
             type please\n\
             key enter\n\
             wait-frame 5000 src/lib.rs#L3\n\
             snap sent\n\
             quit\n"
        ),
    )?;
    let sent = snapped(&dir, "sent")?;
    let after = sent.split("as the review shows it:").nth(1);
    let after: String = after.unwrap_or_default().chars().take(400).collect();
    assert!(after.contains("brand new line"), "{sent}");
    for (snap, row) in [
        ("open", "› why naïve and new▌"),
        ("placed", "You · why naïve and new"),
    ] {
        let drawn = snapped(&dir, snap)?;
        let rows: Vec<&str> = drawn.lines().collect();
        let at = rows.iter().position(|line| line.contains(row)).ok_or(row)?;
        let above = at.checked_sub(1).and_then(|at| rows.get(at));
        assert!(
            above.is_some_and(|line| line.contains("3 │ brand new line")),
            "{drawn}"
        );
    }
    Ok(())
}

/// Dies with the box gone, and typing into it unseen, once an edit takes its line away; and with an
/// empty line sent as the one the comment is about.
#[test]
fn a_comment_whose_line_an_edit_took_is_still_typed_seen_and_sent_whole() -> TestResult {
    let dir = wide(
        "review-comment-lost",
        reviewed(vec![
            Step::Expect("session/prompt", cuts_it),
            Step::Expect("_yi/tracked", tracked_yes),
            Step::Expect("session/prompt", prompt_stream),
        ]),
        &format!(
            "{IN_REVIEW}key enter\n\
             key enter\n\
             type why\n\
             key alt-left\n\
             type go\n\
             key enter\n\
             wait-frame 5000 › lib.rs:2, not here now · why▌\n\
             key alt-right\n\
             type  not\n\
             wait-frame 3000 · why not▌\n\
             key enter\n\
             wait-frame 3000 [lib.rs:2 #1]\n\
             key alt-left\n\
             key enter\n\
             wait-frame 5000 src/lib.rs#L2\n\
             quit\n"
        ),
    )?;
    let sent = last_frame(&dir)?;
    let after = sent.split("as the review shows it:").nth(1);
    let after: String = after.unwrap_or_default().chars().take(400).collect();
    assert!(after.contains("brand new line"), "{sent}");
    Ok(())
}

/// A branch that moves `"version"` in the package at the root and in one beside it, or in that only.
fn bumped(frame: &Value, root: bool) -> Vec<Value> {
    let bump = |path: &str, at: u32| {
        format!(
            "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -{at} +{at} @@\n\
             -  \"version\": \"1.0.0\",\n+  \"version\": \"1.1.0\",\n"
        )
    };
    let mut files = vec![json!(["app/package.json", 1, 1])];
    let mut patch = bump("app/package.json", 9);
    if root {
        files.push(json!(["package.json", 1, 1]));
        patch.push_str(&bump("package.json", 5));
    }
    let branch = json!({"base": "main", "files": files, "patch": patch, "untracked": 0});
    vec![ok(frame, branch)]
}

/// Dies with a comment sent with the number the same words have in another file whose path ends in
/// the same name, or drawn in both files, or in that one once its own has left the branch.
#[test]
fn a_comment_stays_in_its_file_when_another_ends_in_its_name() -> TestResult {
    let alone = |frame: &Value| bumped(frame, false);
    let dir = wide(
        "review-comment-twins",
        reviewed(vec![
            Step::Expect("_yi/branch_diff", |frame| bumped(frame, true)),
            Step::Expect("_yi/branch_diff", alone),
            Step::Expect("_yi/branch_diff", alone),
            Step::Expect("_yi/branch_diff", alone),
            Step::Expect("session/prompt", prompt_stream),
        ]),
        "wait-frame 5000 s-alpha\n\
         key enter\n\
         wait-frame 5000 Review · branch · 2 files\n\
         key alt-right\n\
         key down\n\
         key enter\n\
         wait-frame 3000 ▸ +    │\n\
         key enter\n\
         type why\n\
         key enter\n\
         wait-frame 3000 [package.json:5 #1]\n\
         snap both\n\
         key s\n\
         key s\n\
         key s\n\
         wait-frame 3000 You · package.json:5, not here now · why\n\
         key alt-left\n\
         key enter\n\
         wait-frame 5000 package.json#L5\n\
         snap sent\n\
         quit\n",
    )?;
    let both = snapped(&dir, "both")?;
    assert_eq!(both.matches("You · why").count(), 1, "{both}");
    let sent = snapped(&dir, "sent")?;
    assert!(!sent.contains("app/package.json#L"), "{sent}");
    Ok(())
}

/// Dies with typed words dropped by a press on another line or moved by the palette, and with a
/// comment past the cap taken and cut: at the cap it goes in, one byte over it stays in its box.
#[test]
fn an_open_comments_words_stay_until_its_own_keys_end_it() -> TestResult {
    let own = "/tmp/demo-root/src/lib.rs#L2\nMy review comment on lib.rs line 2: \"\"\n\
        The line it is about, as the review shows it:\n";
    let over = "x".repeat(8 * 1024 - own.len() - "kept".len() + 1);
    wide(
        "review-comment-held",
        reviewed(Vec::new()),
        &format!(
            "{IN_REVIEW}key enter\n\
             key enter\n\
             type kept\n\
             mouse down 104 9\n\
             mouse up 104 9\n\
             wait-frame 3000 a comment is open: ↵ adds it, esc drops it\n\
             wait-frame 3000 › kept▌\n\
             wait-frame 3000 ▸ +  2 │ brand new line\n\
             key alt-left\n\
             key alt-/\n\
             type comment on a\n\
             wait-frame 3000 comment on a changed line\n\
             key enter\n\
             wait-frame 3000 › kept▌\n\
             paste {over}\n\
             key enter\n\
             wait-frame 3000 this comment is 8193 bytes with its place, over the cap of 8192 (MAX_THING)\n\
             wait-frame 3000 ![lib.rs:2 #1]\n\
             key backspace\n\
             key enter\n\
             wait-frame 3000 [lib.rs:2 #1]\n\
             quit\n"
        ),
    )
    .map(|_| ())
}

/// Incident: `l`, a comment typed and sent, and `l` landed the branch, though the screen had said any
/// other key takes the first one back.
#[test]
fn a_comment_typed_between_takes_the_first_press_of_land_back() -> TestResult {
    let dir = wide(
        "review-land-comment",
        reviewed(Vec::new()),
        &format!(
            "{IN_REVIEW}key l\n\
             wait-frame 3000 l again to /land s-alpha\n\
             key enter\n\
             wait-frame 3000 !l again to /land\n\
             key l\n\
             wait-frame 3000 l again to /land s-alpha\n\
             key alt-left\n\
             wait-frame 3000 !l again to /land\n\
             key alt-right\n\
             key enter\n\
             key enter\n\
             type late\n\
             key enter\n\
             wait-frame 3000 You · late\n\
             key l\n\
             wait-frame 3000 l again to /land s-alpha\n\
             quit\n"
        ),
    )?;
    let last = last_frame(&dir)?;
    assert!(!last.contains("landing: the gate"), "{last}");
    Ok(())
}

fn resume_beta(frame: &Value) -> Vec<Value> {
    let said = entry("b1", None, 1, &assistant("beta transcript"));
    let mut frames = vec![
        replay("s-beta", &[said], 0, None),
        session_result(frame, "s-beta", None, json!({"replayedTo": 1})),
    ];
    let mut edits = edit_push();
    for frame in &mut edits {
        frame["params"]["sessionId"] = json!("s-beta");
    }
    frames.extend(edits);
    frames
}

fn resume_alpha_again(frame: &Value) -> Vec<Value> {
    vec![session_result(
        frame,
        "s-alpha",
        None,
        json!({"replayedTo": 2}),
    )]
}

/// Dies with one chat's comment drawn on, or sent with, the other's, or lost while the other shows.
#[test]
fn two_chats_hold_their_own_comments_across_a_switch() -> TestResult {
    let dir = wide(
        "review-two-chats",
        reviewed(vec![
            Step::Expect("session/resume", resume_beta),
            Step::Expect("session/resume", resume_alpha_again),
            Step::Expect("session/prompt", prompt_stream),
        ]),
        &format!(
            "{IN_REVIEW}key enter\n\
             key enter\n\
             type for älpha\n\
             key enter\n\
             wait-frame 3000 [lib.rs:2 #1]\n\
             key alt-left\n\
             key alt-/\n\
             type beta\n\
             key enter\n\
             wait-frame 5000 beta transcript\n\
             wait-frame 3000 ![lib.rs:2 #1]\n\
             key alt-right\n\
             key enter\n\
             type late\n\
             key enter\n\
             wait-frame 3000 in the draft of s-alpha, not of the chat shown\n\
             wait-frame 3000 2 comments in the draft\n\
             key alt-left\n\
             key alt-/\n\
             type comment on a\n\
             key enter\n\
             wait-frame 3000 1 file +1 −0 ── ✕ ┬─ Review · session\n\
             key enter\n\
             type for bëta\n\
             key enter\n\
             wait-frame 3000 [lib.rs:2 #1]\n\
             snap beta\n\
             key alt-left\n\
             key alt-/\n\
             type alpha\n\
             key enter\n\
             wait-frame 5000 [lib.rs:2 #1] [lib.rs:2 #2]\n\
             key enter\n\
             wait-frame 5000 streamed answer\n\
             snap alpha\n\
             quit\n"
        ),
    )?;
    let alpha = snapped(&dir, "alpha")?;
    for (words, times) in [("for älpha", 1), ("late", 1), ("for bëta", 0)] {
        let sent = format!("line 2: \"{words}\"");
        assert_eq!(alpha.matches(&sent).count(), times, "{words}\n{alpha}");
    }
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
         key a\n\
         wait-frame 3000 this list is empty; there is nothing to attach\n\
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
            arguments: json!({"question": "\nNeap or spring?\n1. neap\n2. spring"})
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
            "flag": {"state": "needs_you", "note": "asks r1: which port?\n80 or 443"}}),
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

/// Dies with an ending the user is told of while they look at the console, a terminal that never
/// says they came back included, or not told of while they are in another program; the terminal's notice is the one thing that reaches them there.
#[test]
fn a_console_in_the_background_says_what_ended_and_one_in_front_does_not() -> TestResult {
    let dir = Scratch::new("yi-console-frames-notices")?;
    // A key says the user is here, so each prompt is left after it is sent.
    let sent = |text: &str, then: &str| {
        format!(
            "type {text}\nkey enter\n{then}wait-frame 5000 reply to {text}\nwait-idle 5000\n\
             tick 1200\n"
        )
    };
    let away = "window away\n";
    let script = format!(
        "wait-frame 5000 s-alpha\nkey enter\nwait-frame 5000 replayed world\n\
         {}{}{}{}{}{}{}window away\ntick 1200\nquit\n",
        sent("a", ""),
        sent("bb", away),
        sent("ccc", away),
        sent("dddd", away),
        sent("eeeee", away),
        sent("ffffff", ""),
        sent("ggggggg", "window away\nwindow front\n"),
    );
    let mut steps = in_alpha();
    for reply in [finishes, finishes, fails, asks, stops, finishes, finishes] {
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
