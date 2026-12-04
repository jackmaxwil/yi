//! The drive row: edits in a root session add a todo that closes only on output a tool printed
//! plus a picture of the running program, or a drop with a reason.

use std::error::Error;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use yi_ai::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_loop::TurnSnapshot;
use yi_runtime::todo::coupling::{Eager, Options, Own, coupling};
use yi_runtime::todo::done::{DRIVE_LABEL, is_drive};
use yi_runtime::todo::tool::TodoTool;
use yi_runtime::todo::{Op, TodoStore};
use yi_tools::{Tool, ToolContext};
use yi_types::message::{AgentMessage, Content, StopReason};
use yi_types::plan::doc::{Todo, TodoStateName};
use yi_types::todo::PhaseName;

use crate::todo_coupling::Rig;

type TestResult = Result<(), Box<dyn Error>>;

const CHECKER: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/documents/checker.png"
);

fn rig(name: &str) -> Result<Rig, Box<dyn Error>> {
    let r = crate::todo_coupling::rig(name)?;
    let first = vec![Todo::from_text("fix the header")?];
    let phases = vec![(PhaseName::new("Tasks")?, first)];
    r.todos.apply(Op::Init { phases }, None)?;
    Ok(r)
}

fn hooks(r: &Rig, drive: bool) -> yi_runtime::session::TurnCoupling {
    coupling(
        &r.session,
        Arc::clone(&r.todos),
        Options {
            moved: None,
            deadline: None,
            eager: Eager::Prelude,
            children_running: Arc::new(|| false),
            inner: None,
            drive: drive.then(|| Own {
                cwd: "/shop".into(),
                spills: "/shop/.state/spills".into(),
            }),
        },
    )
}

fn tool_result(id: &str, name: &str, content: Vec<Content>) -> AgentMessage {
    AgentMessage::ToolResult {
        tool_call_id: id.to_owned(),
        tool_name: name.to_owned(),
        content,
        details: None,
        usage: None,
        added_tool_names: None,
        is_error: false,
        timestamp: 0,
    }
}

fn edit_turn_at(hooks: &yi_runtime::session::TurnCoupling, id: &str, path: &str) {
    edit_with(hooks, id, json!({"path": path}));
}

/// One turn that edited with these arguments, as the loop hands it to the coupling.
fn edit_with(hooks: &yi_runtime::session::TurnCoupling, id: &str, arguments: Value) {
    let message = faux_assistant_message(
        vec![faux_tool_call(id, "edit", args(arguments))],
        StopReason::ToolUse,
    );
    let results = [tool_result(id, "edit", vec![faux_text("ok")])];
    (hooks.on_turn)(&TurnSnapshot {
        message: &message,
        tool_results: &results,
    });
}

fn edit_turn(hooks: &yi_runtime::session::TurnCoupling, id: &str) {
    edit_turn_at(hooks, id, "menu.html");
}

fn args(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

fn drive_rows(todos: &TodoStore) -> Vec<Todo> {
    todos
        .list()
        .items()
        .filter(|item| is_drive(item))
        .cloned()
        .collect()
}

fn drive_id(todos: &TodoStore) -> Result<String, Box<dyn Error>> {
    let row = drive_rows(todos).into_iter().next().ok_or("no drive row")?;
    Ok(row.id.ok_or("no id")?.to_string())
}

fn call(tool: &TodoTool, args: Value) -> (bool, String) {
    let input = args.as_object().cloned().unwrap_or_default();
    let output = tool.execute(input, &ToolContext::new(std::env::temp_dir()));
    let text = match output.result.content.first() {
        Some(Content::Text { text, .. }) => text.clone(),
        _ => String::new(),
    };
    (output.is_error, text)
}

fn record(r: &Rig, message: AgentMessage) -> Result<(), Box<dyn Error>> {
    yi_session::lock_session(&r.store).append_message("main", message)?;
    Ok(())
}

/// The program's output as a dev server prints it: several lines, one of them not ASCII.
fn served_page(r: &Rig) -> Result<(), Box<dyn Error>> {
    let output = "GET / 200 in 41ms\n<h1>Café menu — today</h1>\n<p>3 dishes</p>\n";
    record(r, tool_result("b1", "bash", vec![faux_text(output)]))
}

fn read_png() -> Result<Vec<Content>, Box<dyn Error>> {
    let read = (yi_tools::builtin_tools().into_iter())
        .find(|tool| tool.name() == "read")
        .ok_or("no read tool")?;
    let mut input = Map::new();
    input.insert("path".to_owned(), json!(CHECKER));
    let output = read.execute(input, &ToolContext::new(Path::new(CHECKER).to_path_buf()));
    let pictured =
        (output.result.content.iter()).any(|block| matches!(block, Content::Image { .. }));
    assert!(pictured, "read attaches the image");
    Ok(output.result.content)
}

fn read_call(r: &Rig, content: Vec<Content>) -> TestResult {
    record(
        r,
        faux_assistant_message(
            vec![faux_tool_call("r1", "read", args(json!({"path": CHECKER})))],
            StopReason::ToolUse,
        ),
    )?;
    record(r, tool_result("r1", "read", content))
}

/// A capture of the picture: a bash run copied it, then `read` opened the copy.
fn read_screenshot(r: &Rig) -> TestResult {
    let content = read_png()?;
    let copy = json!({"command": format!("cp captured.png {CHECKER}")});
    record(
        r,
        faux_assistant_message(
            vec![faux_tool_call("bc1", "bash", args(copy))],
            StopReason::ToolUse,
        ),
    )?;
    record(r, tool_result("bc1", "bash", vec![faux_text("copied")]))?;
    read_call(r, content)
}

#[test]
fn an_edit_in_a_root_session_adds_one_drive_row_last() -> TestResult {
    let r = rig("drive-insert")?;
    let hooks = hooks(&r, true);
    edit_turn(&hooks, "e1");
    edit_turn(&hooks, "e2");
    let rows = drive_rows(&r.todos);
    assert_eq!(rows.len(), 1, "one row however many edits land");
    let last = r.todos.list().items().last().cloned().ok_or("empty list")?;
    assert_eq!(
        last.label.as_str(),
        DRIVE_LABEL,
        "the drive row is the last row"
    );

    r.todos.apply(
        Op::Set {
            list: "- [ ] fix the header".to_owned(),
        },
        None,
    )?;
    assert!(drive_rows(&r.todos).is_empty(), "a set dropped it");
    edit_turn(&hooks, "e3");
    assert_eq!(
        drive_rows(&r.todos).len(),
        1,
        "the next edit brings it back"
    );
    Ok(())
}

#[test]
fn a_child_session_gets_no_drive_row() -> TestResult {
    let r = rig("drive-child")?;
    edit_turn(&hooks(&r, false), "e1");
    assert!(drive_rows(&r.todos).is_empty());
    Ok(())
}

/// Incident: patching the held answer draft, a file under the session's spills, added a drive
/// row, and the row then held the very answer the patch was for.
#[test]
fn patching_the_sessions_own_answer_draft_adds_no_drive_row() -> TestResult {
    let r = rig("drive-own")?;
    let hooks = hooks(&r, true);
    edit_turn_at(&hooks, "e1", ".state/spills/answers/draft.md");
    assert!(drive_rows(&r.todos).is_empty());
    edit_turn_at(&hooks, "e2", "/shop/.state/spills/answers/draft.md");
    assert!(drive_rows(&r.todos).is_empty());
    let patch = "[/shop/.state/spills/answers/draft.md#58D2]\nPUT 2.=2:\n+The check passed.";
    edit_with(&hooks, "e3", json!({"patch": patch}));
    assert!(
        drive_rows(&r.todos).is_empty(),
        "an edit names its file in the patch header"
    );
    Ok(())
}

#[test]
fn a_drive_rows_done_is_held_until_printed_output_and_a_picture() -> TestResult {
    let r = rig("drive-done")?;
    edit_turn(&hooks(&r, true), "e1");
    let tool = TodoTool::new(Arc::clone(&r.todos));
    let id = drive_id(&r.todos)?;

    let (error, text) = call(&tool, json!({"op": "start", "id": id}));
    assert!(!error, "{text}");
    assert!(
        text.contains("yi://skills/verify"),
        "start points at the skill: {text}"
    );

    let claimed = "`<h1>Café menu — today</h1>` renders";
    let (_, text) = call(&tool, json!({"op": "done", "id": id, "evidence": claimed}));
    assert!(text.contains("quotes no line a tool printed"), "{text}");

    served_page(&r)?;
    let (_, text) = call(&tool, json!({"op": "done", "id": id, "evidence": claimed}));
    assert!(text.contains("no picture of the program"), "{text}");

    read_screenshot(&r)?;
    let (error, text) = call(&tool, json!({"op": "done", "id": id, "evidence": claimed}));
    assert!(!error, "{text}");
    let row = drive_rows(&r.todos).into_iter().next().ok_or("row gone")?;
    assert_eq!(TodoStateName::of(&row.state), TodoStateName::Done, "{text}");
    Ok(())
}

#[test]
fn a_read_of_a_file_does_not_count_as_printed_output() -> TestResult {
    let r = rig("drive-read-text")?;
    edit_turn(&hooks(&r, true), "e1");
    let tool = TodoTool::new(Arc::clone(&r.todos));
    let id = drive_id(&r.todos)?;
    call(&tool, json!({"op": "start", "id": id}));
    read_call(&r, vec![faux_text("<h1>Café menu — today</h1>\n")])?;
    let claimed = "`<h1>Café menu — today</h1>` renders";
    let (_, text) = call(&tool, json!({"op": "done", "id": id, "evidence": claimed}));
    assert!(text.contains("quotes no line a tool printed"), "{text}");
    Ok(())
}

#[test]
fn ipython_output_closes_a_drive_row() -> TestResult {
    let r = rig("drive-ipython")?;
    edit_turn(&hooks(&r, true), "e1");
    let tool = TodoTool::new(Arc::clone(&r.todos));
    let id = drive_id(&r.todos)?;
    call(&tool, json!({"op": "start", "id": id}));
    record(
        &r,
        tool_result("cell", "ipython", vec![faux_text("result: 42")]),
    )?;
    let evidence = "`result: 42` no picture: CLI";
    let (error, text) = call(&tool, json!({"op": "done", "id": id, "evidence": evidence}));
    assert!(!error, "{text}");
    let row = drive_rows(&r.todos).into_iter().next().ok_or("row gone")?;
    assert_eq!(TodoStateName::of(&row.state), TodoStateName::Done, "{text}");
    Ok(())
}

#[test]
fn an_old_picture_mentioned_by_a_command_does_not_close_the_picture_check() -> TestResult {
    let r = rig("drive-old-picture")?;
    edit_turn(&hooks(&r, true), "e1");
    let tool = TodoTool::new(Arc::clone(&r.todos));
    let id = drive_id(&r.todos)?;
    call(&tool, json!({"op": "start", "id": id}));
    served_page(&r)?;
    record(
        &r,
        faux_assistant_message(
            vec![faux_tool_call(
                "b2",
                "bash",
                args(json!({"command": format!("ls {CHECKER}")})),
            )],
            StopReason::ToolUse,
        ),
    )?;
    record(&r, tool_result("b2", "bash", vec![faux_text(CHECKER)]))?;
    read_call(&r, read_png()?)?;
    let evidence = "`<h1>Café menu — today</h1>` renders";
    let (_, text) = call(&tool, json!({"op": "done", "id": id, "evidence": evidence}));
    assert!(text.contains("no picture of the program"), "{text}");
    for (call_id, command, details) in [
        ("b4", format!("cp {CHECKER} /tmp/other.png"), None),
        ("b5", format!("chmod 644 {CHECKER}"), None),
        ("b6", format!("ls {CHECKER} > /tmp/listing"), None),
        (
            "b7",
            format!("capture > {CHECKER}"),
            Some(json!({"exitCode": 1})),
        ),
        (
            "b8",
            format!("capture > {CHECKER}"),
            Some(json!({"job": 42, "backgrounded": true})),
        ),
    ] {
        record(
            &r,
            faux_assistant_message(
                vec![faux_tool_call(
                    call_id,
                    "bash",
                    args(json!({"command": command})),
                )],
                StopReason::ToolUse,
            ),
        )?;
        let mut result = tool_result(call_id, "bash", vec![faux_text("ok")]);
        if let AgentMessage::ToolResult {
            details: output, ..
        } = &mut result
        {
            *output = details;
        }
        record(&r, result)?;
        read_call(&r, read_png()?)?;
        let (_, text) = call(&tool, json!({"op": "done", "id": id, "evidence": evidence}));
        assert!(
            text.contains("no picture of the program"),
            "{command}: {text}"
        );
    }
    record(
        &r,
        faux_assistant_message(
            vec![faux_tool_call(
                "b3",
                "bash",
                args(json!({"command": format!("capture > {CHECKER}")})),
            )],
            StopReason::ToolUse,
        ),
    )?;
    record(&r, tool_result("b3", "bash", vec![faux_text("captured")]))?;
    read_call(&r, read_png()?)?;
    let (_, text) = call(&tool, json!({"op": "done", "id": id, "evidence": evidence}));
    let row = drive_rows(&r.todos).into_iter().next().ok_or("row gone")?;
    assert_eq!(TodoStateName::of(&row.state), TodoStateName::Done, "{text}");
    Ok(())
}

#[test]
fn an_unrelated_picture_does_not_close_the_picture_check() -> TestResult {
    let r = rig("drive-unrelated-picture")?;
    edit_turn(&hooks(&r, true), "e1");
    let tool = TodoTool::new(Arc::clone(&r.todos));
    let id = drive_id(&r.todos)?;
    call(&tool, json!({"op": "start", "id": id}));
    served_page(&r)?;
    read_call(&r, read_png()?)?;
    let claimed = "`<h1>Café menu — today</h1>` renders";
    let (_, text) = call(&tool, json!({"op": "done", "id": id, "evidence": claimed}));
    assert!(text.contains("no picture of the program"), "{text}");
    Ok(())
}

#[test]
fn a_web_page_cannot_waive_its_picture_with_the_marker() -> TestResult {
    let r = rig("drive-marker-web")?;
    edit_turn(&hooks(&r, true), "e1");
    let tool = TodoTool::new(Arc::clone(&r.todos));
    let id = drive_id(&r.todos)?;
    call(&tool, json!({"op": "start", "id": id}));
    served_page(&r)?;
    let evidence = "`<h1>Café menu — today</h1>` no picture: web page";
    let (_, text) = call(&tool, json!({"op": "done", "id": id, "evidence": evidence}));
    assert!(text.contains("no picture of the program"), "{text}");
    Ok(())
}

#[test]
fn a_surface_with_no_picture_closes_on_its_output_and_the_marker() -> TestResult {
    let r = rig("drive-cli")?;
    edit_turn(&hooks(&r, true), "e1");
    let tool = TodoTool::new(Arc::clone(&r.todos));
    let id = drive_id(&r.todos)?;
    served_page(&r)?;
    let evidence = "`GET / 200 in 41ms` no picture: HTTP";
    let (error, text) = call(&tool, json!({"op": "done", "id": id, "evidence": evidence}));
    assert!(!error, "{text}");
    let row = drive_rows(&r.todos).into_iter().next().ok_or("row gone")?;
    assert_eq!(TodoStateName::of(&row.state), TodoStateName::Done, "{text}");
    Ok(())
}

#[test]
fn a_bare_done_and_an_rm_leave_the_drive_row_open() -> TestResult {
    let r = rig("drive-bypass")?;
    edit_turn(&hooks(&r, true), "e1");
    let tool = TodoTool::new(Arc::clone(&r.todos));
    let id = drive_id(&r.todos)?;
    call(
        &tool,
        json!({"op": "drop", "id": "t1", "reason": "folded into the drive"}),
    );

    let (_, text) = call(
        &tool,
        json!({"op": "done", "evidence": "`all good` everything"}),
    );
    assert!(text.contains("done held"), "{text}");
    let whole = json!({"op": "done", "phase": "Tasks", "evidence": "`all good` everything"});
    let (_, text) = call(&tool, whole);
    assert!(text.contains("done held"), "a phase-wide done: {text}");
    let (error, text) = call(&tool, json!({"op": "rm", "id": id}));
    assert!(error, "{text}");
    assert!(text.contains("`drop` it with the reason"), "{text}");
    let row = drive_rows(&r.todos).into_iter().next().ok_or("row gone")?;
    assert!(!row.state.is_terminal());

    let (error, text) = call(
        &tool,
        json!({"op": "drop", "id": id, "reason": "a comment-only change"}),
    );
    assert!(!error, "{text}");
    Ok(())
}

#[test]
fn the_stop_ladder_names_what_closes_a_running_drive_row() -> TestResult {
    let r = rig("drive-ladder")?;
    let hooks = hooks(&r, true);
    edit_turn(&hooks, "e1");
    let tool = TodoTool::new(Arc::clone(&r.todos));
    call(
        &tool,
        json!({"op": "drop", "id": "t1", "reason": "folded into the drive"}),
    );
    call(&tool, json!({"op": "start", "id": drive_id(&r.todos)?}));
    let message = faux_assistant_message(vec![faux_text("All set.")], StopReason::Stop);
    let refused = (hooks.intercept_stop)(&TurnSnapshot {
        message: &message,
        tool_results: &[],
    })
    .ok_or("an open drive row refuses the stop")?;
    let AgentMessage::Custom {
        content: yi_types::message::UserContent::Text(text),
        ..
    } = refused
    else {
        return Err("not a custom message".into());
    };
    assert!(text.contains("once a picture of it is in"), "{text}");
    Ok(())
}
