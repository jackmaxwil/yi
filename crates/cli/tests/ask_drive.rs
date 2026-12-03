//! `yi ask` in a project that is not Yi's: an edit adds the drive row, and a stop that leaves it
//! open is sent back before the run ends.
use std::error::Error;

use serde_json::{Map, Value, json};
use yi_runtime::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_types::message::StopReason;

use crate::scratch::Scratch;
use crate::yi_bin::yi_command;

type TestResult = Result<(), Box<dyn Error>>;

fn args(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

#[test]
fn an_ask_that_edits_gets_a_drive_row_and_its_early_stop_is_sent_back() -> TestResult {
    let dir = Scratch::new("yi-ask-drive")?;
    let (project, home) = (dir.join("shop"), dir.home()?);
    std::fs::create_dir_all(&project)?;
    let list = json!({"op": "set", "list": "- [ ] write the menu page"});
    let page = json!({"path": "index.html", "content": "<h1>Café menu</h1>\n", "todo": "t1"});
    let mut lines = vec![serde_json::to_string(&faux_assistant_message(
        vec![
            faux_tool_call("c1", "todo", args(list)),
            faux_tool_call("c2", "write", args(page)),
        ],
        StopReason::ToolUse,
    ))?];
    for _ in 0..5 {
        lines.push(serde_json::to_string(&faux_assistant_message(
            vec![faux_text("Done: the menu page is written.")],
            StopReason::Stop,
        ))?);
    }
    let script = dir.join("script.jsonl");
    std::fs::write(&script, lines.join("\n"))?;
    let sessions = dir.join("sessions");
    let output = yi_command(&home)
        .args([
            "ask",
            "--yolo",
            "--json",
            "--model",
            "faux/faux-1",
            "--faux",
        ])
        .arg(&script)
        .arg("--session-dir")
        .arg(&sessions)
        .arg("--cwd")
        .arg(&project)
        .arg("write the menu page")
        .current_dir(&project)
        .output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        project.join("index.html").is_file(),
        "the write ran: {stderr}"
    );

    let (mut entries, mut dirs) = (Vec::new(), vec![sessions]);
    while let Some(dir) = dirs.pop() {
        for path in std::fs::read_dir(&dir)?.map(|entry| entry.map(|entry| entry.path())) {
            let path = path?;
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|ext| ext == "jsonl") {
                let text = std::fs::read_to_string(&path)?;
                entries.extend(
                    text.lines()
                        .filter_map(|line| serde_json::from_str::<Value>(line).ok()),
                );
            }
        }
    }
    let custom = |kind: &str| {
        (entries.iter())
            .filter(|entry| entry["customType"] == kind)
            .cloned()
            .collect::<Vec<Value>>()
    };
    let drive_rows = (custom("todo").iter())
        .flat_map(|entry| {
            entry["data"]["list"]["phases"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .flat_map(|phase| phase["items"].as_array().cloned().unwrap_or_default())
        .filter(|item| item["drive"] == json!(true))
        .count();
    assert!(drive_rows > 0, "the list gained a drive row: {stderr}");
    let refusals = custom("todo_intercept");
    assert!(
        refusals
            .iter()
            .any(|entry| entry["data"]["reason"] == "open"),
        "the early stop was sent back: {refusals:?}"
    );
    Ok(())
}
