//! `yi ask` in a project that is not Yi's: an edit adds the drive row, a stop that leaves it
//! open is sent back before the run ends, and commands that change no file earn no nudge.
use std::error::Error;

use serde_json::{Map, Value, json};
use yi_runtime::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_types::message::StopReason;

use crate::scratch::Scratch;
use crate::session_files::first_session_file;
use crate::yi_bin::yi_command;

type TestResult = Result<(), Box<dyn Error>>;

fn args(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

/// One scripted `yi ask` in a fresh project: every entry its session files hold, the project
/// and what the run wrote to stderr.
fn asked(
    name: &str,
    turns: Vec<Vec<yi_types::message::Content>>,
) -> Result<(Vec<Value>, Scratch, String), Box<dyn Error>> {
    asked_on(name, turns, None)
}

fn asked_on(
    name: &str,
    turns: Vec<Vec<yi_types::message::Content>>,
    path: Option<&std::ffi::OsStr>,
) -> Result<(Vec<Value>, Scratch, String), Box<dyn Error>> {
    asked_as(name, turns, path, &["--yolo"], "write the menu page")
}

fn asked_as(
    name: &str,
    turns: Vec<Vec<yi_types::message::Content>>,
    path: Option<&std::ffi::OsStr>,
    mode: &[&str],
    prompt: &str,
) -> Result<(Vec<Value>, Scratch, String), Box<dyn Error>> {
    let dir = Scratch::new(name)?;
    let (project, home) = (dir.join("shop"), dir.home()?);
    std::fs::create_dir_all(&project)?;
    let mut lines = Vec::new();
    for turn in turns {
        let message = faux_assistant_message(turn, StopReason::ToolUse);
        lines.push(serde_json::to_string(&message)?);
    }
    for _ in 0..5 {
        lines.push(serde_json::to_string(&faux_assistant_message(
            vec![faux_text("Done: the menu page is written.")],
            StopReason::Stop,
        ))?);
    }
    let script = dir.join("script.jsonl");
    std::fs::write(&script, lines.join("\n"))?;
    let sessions = dir.join("sessions");
    let mut command = yi_command(&home);
    if let Some(path) = path {
        command.env("PATH", path);
    }
    let output = command
        .args(["ask", "--json", "--model", "faux/faux-1", "--faux"])
        .arg(&script)
        .arg("--session-dir")
        .arg(&sessions)
        .arg("--cwd")
        .arg(&project)
        .args(mode)
        .arg(prompt)
        .current_dir(&project)
        .output()?;
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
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
    Ok((entries, dir, stderr))
}

fn custom(entries: &[Value], kind: &str) -> Vec<Value> {
    (entries.iter())
        .filter(|entry| entry["customType"] == kind)
        .cloned()
        .collect()
}

fn drive_rows(entries: &[Value]) -> usize {
    (custom(entries, "todo").iter())
        .flat_map(|entry| {
            entry["data"]["list"]["phases"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .flat_map(|phase| phase["items"].as_array().cloned().unwrap_or_default())
        .filter(|item| item["drive"] == json!(true))
        .count()
}

/// The host's own todo nudges, as the model reads them.
fn nudges(entries: &[Value]) -> Vec<String> {
    (entries.iter())
        .filter(|entry| entry["message"]["customType"] == "todo_nudge")
        .filter_map(|entry| entry["message"]["content"].as_str().map(str::to_owned))
        .collect()
}

fn bash(id: &str, command: &str, todo: Option<&str>) -> yi_types::message::Content {
    let mut call = args(json!({"command": command}));
    if let Some(todo) = todo {
        call.insert("todo".to_owned(), json!(todo));
    }
    faux_tool_call(id, "bash", call)
}

#[test]
fn an_ask_that_edits_gets_a_drive_row_and_its_early_stop_is_sent_back() -> TestResult {
    let list = json!({"op": "set", "list": "- [ ] write the menu page"});
    let page = json!({"path": "index.html", "content": "<h1>Café menu</h1>\n", "todo": "t1"});
    let turn = vec![
        faux_tool_call("c1", "todo", args(list)),
        faux_tool_call("c2", "write", args(page)),
    ];
    let (entries, dir, stderr) = asked("yi-ask-drive", vec![turn])?;
    assert!(
        dir.join("shop").join("index.html").is_file(),
        "the write ran: {stderr}"
    );
    assert!(
        drive_rows(&entries) > 0,
        "the list gained a drive row: {stderr}"
    );
    let refusals = custom(&entries, "todo_intercept");
    assert!(
        refusals
            .iter()
            .any(|entry| entry["data"]["reason"] == "open"),
        "the early stop was sent back: {refusals:?}"
    );
    Ok(())
}

/// Commands the classifier cannot prove read-only, from a recorded claude-haiku-5-5 turn of
/// 2026-12-02 that changed no file: an unknown program, a variable, and a `;` list.
const LOOKS: [&str; 3] = [
    "uptime",
    "echo $HOME",
    "git config --get user.name; echo done",
];

/// Dies as that turn did: after three such commands the model was told "3 changes have landed
/// with no todo list", and after one more beside a tick, "Work landed", with a drive item added.
#[test]
fn commands_that_change_no_file_earn_no_nudge_and_no_drive_row() -> TestResult {
    let looks = (LOOKS.iter().zip(["c1", "c2", "c3"]))
        .map(|(command, id)| bash(id, command, None))
        .collect();
    let list = json!({"op": "set", "list": "- [ ] look around"});
    let tick = vec![
        faux_tool_call("c4", "todo", args(list)),
        bash("c5", "ls; echo \"exit=$?\"", Some("t1 done")),
    ];
    let (entries, _dir, stderr) = asked("yi-ask-looks", vec![looks, tick])?;
    let said = nudges(&entries);
    assert!(
        !said.iter().any(|nudge| nudge.contains("landed")),
        "nothing landed, and the model was told it had: {said:#?}\n{stderr}"
    );
    assert_eq!(drive_rows(&entries), 0, "{stderr}");
    Ok(())
}

/// Dies when snapshots turn off and the probe cannot say the tree is unmoved: the same
/// read-only commands then earn "3 changes have landed" and a drive row.
#[test]
fn commands_that_change_no_file_earn_no_nudge_when_snapshots_are_off() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let shim = Scratch::new("yi-ask-looks-slow")?;
    let path = std::env::var_os("PATH").ok_or("no PATH")?;
    let real = (std::env::split_paths(&path).map(|dir| dir.join("git")))
        .find(|candidate| candidate.is_file())
        .ok_or("no git on PATH")?;
    let body = format!(
        "#!/bin/sh\ncase \"$*\" in *write-tree*) sleep 0.6;; esac\nexec '{}' \"$@\"\n",
        real.display()
    );
    std::fs::write(shim.join("git"), body)?;
    std::fs::set_permissions(shim.join("git"), std::fs::Permissions::from_mode(0o755))?;
    let joined = std::env::join_paths(
        std::iter::once(shim.to_path_buf()).chain(std::env::split_paths(&path)),
    )?;
    let looks = (LOOKS.iter().zip(["c1", "c2", "c3"]))
        .map(|(command, id)| bash(id, command, None))
        .collect();
    let list = json!({"op": "set", "list": "- [ ] look around"});
    let tick = vec![
        faux_tool_call("c4", "todo", args(list)),
        bash("c5", "ls; echo \"exit=$?\"", Some("t1 done")),
    ];
    let (entries, _dir, stderr) = asked_on("yi-ask-looks-off", vec![looks, tick], Some(&joined))?;
    let said = nudges(&entries);
    assert!(
        entries.iter().any(|entry| {
            entry["message"]["content"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|block| {
                    block["text"]
                        .as_str()
                        .is_some_and(|text| text.contains("per-call snapshots off"))
                })
        }),
        "snapshots stayed on: {stderr}"
    );
    assert!(
        !said.iter().any(|nudge| nudge.contains("landed")),
        "nothing landed, and the model was told it had: {said:#?}\n{stderr}"
    );
    assert_eq!(drive_rows(&entries), 0, "{stderr}");
    Ok(())
}

/// The other direction: the same shapes of command, each writing a file, still earn both.
#[test]
fn commands_that_write_files_earn_the_first_list_nudge_and_a_drive_row() -> TestResult {
    let writes = ["c1", "c2", "c3"]
        .map(|id| bash(id, &format!("echo {id} > {id}.txt"), None))
        .to_vec();
    let list = json!({"op": "set", "list": "- [ ] write the notes"});
    let tick = vec![
        faux_tool_call("c4", "todo", args(list)),
        bash("c5", "echo d > d.txt; echo \"exit=$?\"", Some("t1 done")),
    ];
    let (entries, dir, stderr) = asked("yi-ask-writes", vec![writes, tick])?;
    assert!(dir.join("shop").join("d.txt").is_file(), "{stderr}");
    let said = nudges(&entries);
    assert!(
        said.iter()
            .any(|nudge| nudge.contains("changes have landed")),
        "three writes with no list: {said:#?}\n{stderr}"
    );
    assert!(drive_rows(&entries) > 0, "{said:#?}\n{stderr}");
    Ok(())
}

/// Dies with a run whose save failed exiting 0 and saying nothing: the session file is swapped for a
/// directory while the run is held in a tool call, so the next append fails and the run says so.
#[test]
fn an_ask_whose_save_fails_says_so_and_fails() -> TestResult {
    let dir = Scratch::new("yi-ask-held")?;
    let (project, sessions) = (dir.join("shop"), dir.join("sessions"));
    std::fs::create_dir_all(&project)?;
    let turns = [
        faux_assistant_message(vec![bash("c1", "sleep 2", None)], StopReason::ToolUse),
        faux_assistant_message(vec![faux_text("unsaid")], StopReason::Stop),
    ];
    let lines: Vec<String> = (turns.iter())
        .map(serde_json::to_string)
        .collect::<Result<_, _>>()?;
    let script = dir.join("script.jsonl");
    std::fs::write(&script, lines.join("\n"))?;
    let child = yi_command(&dir.home()?)
        .args(["ask", "--yolo", "--model", "faux/faux-1", "--faux"])
        .arg(&script)
        .arg("--session-dir")
        .arg(&sessions)
        .arg("--cwd")
        .arg(&project)
        .arg("swap it")
        .current_dir(&project)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let file = loop {
        if let Ok(file) = first_session_file(&sessions) {
            break file;
        }
        if std::time::Instant::now() > deadline {
            return Err("no session file appeared".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    std::fs::rename(&file, file.with_extension("aside"))?;
    std::fs::create_dir(&file)?;
    let output = child.wait_with_output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    let named = (stderr.lines()).filter(|line| {
        line.starts_with("yi: Yi could not save this session: ") && line.contains("reopen it")
    });
    assert_eq!(named.count(), 1, "{stderr}");
    assert!(!stderr.contains("Yi refused"), "{stderr}");
    Ok(())
}

/// Dies with a ledger that names a model the catalog no longer has failing the run: nothing
/// failed to save, so `yi ask --session` exits as on main and says nothing about saving.
#[test]
fn a_session_whose_ledger_names_a_gone_model_resumes_quietly() -> TestResult {
    let dir = Scratch::new("yi-ask-gone-model")?;
    let (project, sessions, home) = (dir.join("shop"), dir.join("sessions"), dir.home()?);
    std::fs::create_dir_all(&project)?;
    let ask = |prompt: &str, session: Option<&str>| {
        let mut command = yi_command(&home);
        command.args(["ask", "--model", "faux/faux-1", "--session-dir"]);
        command.arg(&sessions).arg("--cwd").arg(&project);
        command.args(session.map(|id| ["--session", id]).unwrap_or_default());
        command.arg(prompt).current_dir(&project).output()
    };
    assert!(ask("first", None)?.status.success());
    let file = first_session_file(&sessions)?;
    let text = std::fs::read_to_string(&file)?;
    let lines: Vec<Value> = text
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let id = lines
        .first()
        .and_then(|header| header["id"].as_str())
        .ok_or("no id")?
        .to_owned();
    let seq = lines
        .iter()
        .filter_map(|line| line["seq"].as_u64())
        .max()
        .unwrap_or_default();
    let leaf = (lines.iter().rev())
        .find(|line| line["kind"] == "entry" && line["lane"] == "main")
        .and_then(|line| line["id"].as_str())
        .ok_or("no leaf")?;
    let gone = json!({"kind": "entry", "lane": "main", "type": "model_change", "id": "gone-1",
        "provider": "nowhere", "modelId": "gone", "parentId": leaf, "seq": seq + 1, "timestamp": 1});
    std::fs::write(&file, format!("{text}{gone}\n"))?;
    let resumed = ask("again", Some(&id))?;
    let stderr = String::from_utf8_lossy(&resumed.stderr);
    assert!(resumed.status.success(), "{stderr}");
    assert!(!stderr.contains("yi: "), "{stderr}");
    Ok(())
}

/// Dies as 797 of 1,909 recorded review readers did: a diff's removed lines read as list items, and
/// the answer of a run that may not write was held for a `check.py` it could not make.
#[test]
fn a_run_that_cannot_write_is_not_held_for_a_spec() -> TestResult {
    let diff = include_str!("fixtures/review-diff.patch");
    let prompt = format!("Review this change and say what is wrong with it.\n\n{diff}");
    let allow = ["--confirm", "--allow", "write *"];
    for (name, mode, held) in [
        ("yi-ask-confirm", &["--confirm"][..], false),
        ("yi-ask-allowed", &allow[..], true),
        ("yi-ask-yolo", &["--yolo"][..], true),
    ] {
        let (entries, _dir, stderr) = asked_as(name, Vec::new(), None, mode, &prompt)?;
        let said = |kind: &str, words: &str| {
            (entries.iter()).any(|entry| {
                let content = entry["message"]["content"].as_str().unwrap_or_default();
                entry["message"]["customType"] == kind && content.contains(words)
            })
        };
        let answers = (entries.iter())
            .filter(|entry| entry["message"]["role"] == "assistant")
            .count();
        assert_eq!(answers > 1, held, "{name}: {answers} answers\n{stderr}");
        assert_eq!(said("spec_prelude", "A spec is expected"), held, "{name}");
        assert_eq!(said("todo_intercept", "No spec exists"), held, "{name}");
    }
    Ok(())
}
