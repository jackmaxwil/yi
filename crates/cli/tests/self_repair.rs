//! `yi.source` through the shipped binary: set, a session is told where Yi's source is and
//! lists the `self-repair` skill; unset, neither the line nor the skill exists anywhere.
use std::error::Error;
use std::path::Path;

use serde_json::{Value, json};
use yi_runtime::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_types::message::StopReason;

use crate::scratch::{Scratch, copy_tree};
use crate::yi_bin::yi_command;

type TestResult = Result<(), Box<dyn Error>>;

/// Reads the skill index, then blocks a todo on the user, as a session about to ask would.
fn cassette(dir: &Path) -> Result<String, Box<dyn Error>> {
    let calls = [
        ("read", json!({"path": "yi://skills"})),
        ("todo", json!({"op": "init", "items": ["commit"]})),
        (
            "todo",
            json!({"op": "block", "id": "t1", "on": "user", "note": "rm the lock"}),
        ),
    ];
    let mut lines = Vec::new();
    for (at, (name, args)) in calls.into_iter().enumerate() {
        let args = args.as_object().cloned().ok_or("args")?;
        let call = faux_tool_call(&format!("c{at}"), name, args);
        let message = faux_assistant_message(vec![call], StopReason::ToolUse);
        lines.push(serde_json::to_string(&message)?);
    }
    let done = faux_assistant_message(vec![faux_text("done")], StopReason::Stop);
    lines.push(serde_json::to_string(&done)?);
    let path = dir.join("script.jsonl");
    std::fs::write(&path, lines.join("\n") + "\n")?;
    Ok(path.display().to_string())
}

/// The tool results the run printed, in order, and every session file's text.
fn run(dir: &Path, home: &Path) -> Result<(Vec<String>, String), Box<dyn Error>> {
    let project = dir.join("project");
    std::fs::create_dir_all(&project)?;
    let script = cassette(dir)?;
    let sessions = home.join("sessions");
    let output = (yi_command(home).current_dir(&project))
        .args([
            "ask",
            "--yolo",
            "--json",
            "--model",
            "faux/faux-1",
            "--faux",
            &script,
        ])
        .arg("--session-dir")
        .arg(&sessions)
        .arg("go")
        .output()?;
    let stdout = String::from_utf8(output.stdout)?;
    let results = (stdout.lines())
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| event["type"] == "tool_execution_end")
        .filter_map(|event| {
            event
                .pointer("/result/content/0/text")?
                .as_str()
                .map(str::to_owned)
        })
        .collect::<Vec<_>>();
    let mut stored = String::new();
    let mut pending = vec![sessions];
    while let Some(at) = pending.pop() {
        for entry in std::fs::read_dir(&at)?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                stored.push_str(&std::fs::read_to_string(&path).unwrap_or_default());
            }
        }
    }
    Ok((results, stored))
}

fn home_with_skills(dir: &Scratch) -> Result<std::path::PathBuf, Box<dyn Error>> {
    let home = dir.home()?;
    let bundle = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/yi");
    copy_tree(&bundle, &home.join(".yi/skills/yi"))?;
    Ok(home)
}

#[test]
fn a_configured_source_reaches_the_session_and_an_unset_one_lists_no_self_repair() -> TestResult {
    let dir = Scratch::new("yi-self-repair-source")?;
    let home = home_with_skills(&dir)?;
    let source = dir.join("source");
    std::fs::create_dir_all(source.join("docs"))?;
    std::fs::write(
        source.join("docs/ARCHITECTURE.md"),
        "---\nversion: 9.9.9   # x\n",
    )?;
    let config = json!({"yi": {"source": source.display().to_string()}});
    std::fs::write(home.join(".yi/config.json"), config.to_string())?;
    let (results, stored) = run(&dir, &home)?;
    let [index, _, blocked] = results.as_slice() else {
        return Err(format!("three tool results expected: {results:?}").into());
    };
    assert!(index.contains("- self-repair:"), "{index}");
    let line = format!("Yi source: {} (installed ", source.display());
    assert!(
        stored.contains(&line) && stored.contains("source 9.9.9)"),
        "{line}"
    );
    assert!(
        blocked.ends_with("read(\"yi://skills/unblock\") before you ask"),
        "{blocked}"
    );

    let bare = Scratch::new("yi-self-repair-bare")?;
    let home = home_with_skills(&bare)?;
    let (results, stored) = run(&bare, &home)?;
    let index = results.first().ok_or("no index read")?;
    assert!(
        index.contains("- unblock:") && !index.contains("self-repair"),
        "{index}"
    );
    assert!(
        !stored.contains("Yi source:"),
        "an unset source still named one"
    );
    Ok(())
}
