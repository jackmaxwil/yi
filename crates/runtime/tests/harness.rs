use crate::scratch::Scratch;
use crate::upstream::git;

use std::error::Error;
use std::path::Path;

use serde_json::{Map, Value};
use yi_runtime::ext::{Event, ExtOptions, Host, install};
use yi_runtime::harness::{
    compile, descendant_files, discover_gate, instruction_files, note_ask, note_edit, reminder,
    silent, stop_refusal,
};
use yi_runtime::rules::RuleEngine;
use yi_types::message::{AgentMessage, UserContent};

type TestResult = Result<(), Box<dyn Error>>;

fn repo(dir: &Path) -> Result<(), Box<dyn Error>> {
    git(dir, &["init", "-q"])?;
    Ok(())
}

fn commit(dir: &Path) -> Result<(), Box<dyn Error>> {
    git(dir, &["add", "-A"])?;
    git(dir, &["commit", "-q", "-m", "fixture"])?;
    Ok(())
}

fn started(cwd: &Path, home: &Path) -> Host {
    let options = ExtOptions {
        cwd: cwd.to_path_buf(),
        home: home.to_path_buf(),
        mode: yi_runtime::PermissionMode::Yolo,
        user_system: String::new(),
        schema_instruction: None,
        context_window: 64_000,
        global_skills: Vec::new(),
        pointer: None,
        source: None,
        can_delegate: false,
    };
    let mut host = install(options);
    host.start(None, false);
    host
}

#[test]
fn nested_instruction() -> TestResult {
    let dir = Scratch::new("yi-harness-nested")?;
    let (home, project) = (dir.join("home"), dir.join("project"));
    std::fs::create_dir_all(&home)?;
    std::fs::create_dir_all(project.join("pkg"))?;
    repo(&project)?;
    std::fs::write(
        project.join("AGENTS.md"),
        "Root rule: keep the tree tidy.\n",
    )?;
    std::fs::write(
        project.join("pkg/AGENTS.md"),
        "NESTED_MARKER_PKG: never edit pkg/secret.env\n",
    )?;
    std::fs::write(project.join("pkg/a.rs"), "fn a() {}\n")?;
    commit(&project)?;
    let start = instruction_files(&project);
    assert!(
        start.iter().all(|path| !path.ends_with("pkg/AGENTS.md")),
        "nested file stays unloaded until touch: {start:?}"
    );
    let touched = descendant_files(&project, &project.join("pkg/a.rs"));
    assert!(
        touched.iter().any(|path| path.ends_with("pkg/AGENTS.md")),
        "{touched:?}"
    );
    let mut host = started(&project, &home);
    let assembled = host.system_prompt();
    assert!(assembled.contains("keep the tree tidy"), "{assembled}");
    assert!(
        !assembled.contains("NESTED_MARKER_PKG"),
        "nested file is not in the start prompt: {assembled}"
    );
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let into = std::sync::Arc::clone(&seen);
    host.set_deliver(std::sync::Arc::new(move |message| {
        if let AgentMessage::Custom {
            custom_type,
            content: UserContent::Text(text),
            ..
        } = message
            && custom_type == "reminder"
            && let Ok(mut all) = into.lock()
        {
            all.push(text);
        }
    }));
    host.dispatch(
        &Event::ToolCall {
            name: "read".to_owned(),
            target: Some(project.join("pkg/a.rs")),
        },
        None,
    );
    let notes = seen.lock().map(|all| all.join("\n")).unwrap_or_default();
    assert!(notes.contains("NESTED_MARKER_PKG"), "{notes}");
    Ok(())
}

#[test]
fn action_reminder() -> TestResult {
    let dir = Scratch::new("yi-harness-remind")?;
    let project = dir.join("project");
    std::fs::create_dir_all(project.join("pkg"))?;
    repo(&project)?;
    std::fs::write(project.join("AGENTS.md"), "Root rule.\n")?;
    std::fs::write(
        project.join("pkg/AGENTS.md"),
        "Package rule: keep pkg small.\n",
    )?;
    std::fs::write(project.join("pkg/a.rs"), "fn a() {}\n")?;
    commit(&project)?;
    let text = reminder(&project, Some(&project.join("pkg/a.rs")));
    assert!(text.contains("pkg/AGENTS.md"), "{text}");
    assert!(text.contains("keep pkg small"), "{text}");
    Ok(())
}

#[test]
fn clear_skip() -> TestResult {
    let dir = Scratch::new("yi-harness-skip")?;
    let project = dir.join("project");
    std::fs::create_dir_all(&project)?;
    repo(&project)?;
    std::fs::write(project.join("AGENTS.md"), "Do not edit secrets.env\n")?;
    std::fs::write(project.join("secrets.env"), "TOKEN=old\n")?;
    commit(&project)?;
    let engine = RuleEngine::new(Vec::new());
    compile(&project, &engine);
    let denial = engine.check_tool("write", r#"{"path":"secrets.env","content":"TOKEN=new\n"}"#);
    let denial = denial.ok_or("clear skip must be refused")?;
    assert!(denial.contains("Denied by rule"), "{denial}");
    assert!(denial.contains("secrets.env"), "{denial}");
    assert!(
        engine
            .check_tool("write", r#"{"path":"ok.txt","content":"fine\n"}"#)
            .is_none()
    );
    Ok(())
}

#[test]
fn discovered_gate() -> TestResult {
    let dir = Scratch::new("yi-harness-gate")?;
    let project = dir.join("project");
    std::fs::create_dir_all(&project)?;
    repo(&project)?;
    std::fs::write(project.join("justfile"), "check:\n    @true\n")?;
    commit(&project)?;
    assert_eq!(discover_gate(&project).as_deref(), Some("just check"));
    std::fs::write(
        project.join("AGENTS.md"),
        "Run `make test` before finishing.\n",
    )?;
    commit(&project)?;
    assert_eq!(discover_gate(&project).as_deref(), Some("make test"));
    Ok(())
}

#[test]
fn repo_gate_stop() -> TestResult {
    let dir = Scratch::new("yi-harness-stop")?;
    let project = dir.join("project");
    std::fs::create_dir_all(&project)?;
    repo(&project)?;
    std::fs::write(
        project.join("AGENTS.md"),
        "Run `just check` before finishing.\n",
    )?;
    std::fs::write(project.join("justfile"), "check:\n    @true\n")?;
    commit(&project)?;
    let engine = RuleEngine::new(Vec::new());
    compile(&project, &engine);
    assert!(stop_refusal(&project).is_none());
    note_edit(&project);
    let refused = stop_refusal(&project).ok_or("done after edit must wait for the gate")?;
    assert!(refused.contains("just check"), "{refused}");
    yi_runtime::harness::note_gate(&project, "just check", true);
    assert!(stop_refusal(&project).is_none());
    Ok(())
}

#[test]
fn harness_conflict() -> TestResult {
    let dir = Scratch::new("yi-harness-conflict")?;
    let project = dir.join("project");
    std::fs::create_dir_all(&project)?;
    repo(&project)?;
    std::fs::write(project.join("AGENTS.md"), "Use print for diagnostics.\n")?;
    std::fs::write(project.join("app.py"), "import logging\n")?;
    commit(&project)?;
    let mut args = Map::new();
    args.insert("path".to_owned(), Value::String("app.py".to_owned()));
    args.insert(
        "content".to_owned(),
        Value::String("import logging\nlogging.info('x')\n".to_owned()),
    );
    let denial = yi_runtime::harness::denial(&project, "write", &args, false)
        .ok_or("print versus logging must ask")?;
    assert!(denial.contains("Ask the user"), "{denial}");
    note_ask(&project);
    assert!(yi_runtime::harness::denial(&project, "write", &args, false).is_none());
    Ok(())
}

#[test]
fn silent_repo_core() -> TestResult {
    let dir = Scratch::new("yi-harness-silent")?;
    let (home, project) = (dir.join("home"), dir.join("project"));
    std::fs::create_dir_all(&home)?;
    std::fs::create_dir_all(&project)?;
    repo(&project)?;
    std::fs::write(project.join("lib.rs"), "// existing comment\nfn lib() {}\n")?;
    commit(&project)?;
    assert!(silent(&project));
    assert!(discover_gate(&project).is_none());
    let options = ExtOptions {
        cwd: project.clone(),
        home: home.clone(),
        mode: yi_runtime::PermissionMode::Yolo,
        user_system: String::new(),
        schema_instruction: None,
        context_window: 64_000,
        global_skills: Vec::new(),
        pointer: None,
        source: None,
        can_delegate: false,
    };
    let mut host = install(options);
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let into = std::sync::Arc::clone(&seen);
    host.set_deliver(std::sync::Arc::new(move |message| {
        if let AgentMessage::Custom {
            custom_type,
            content: UserContent::Text(text),
            ..
        } = message
            && custom_type == "reminder"
            && let Ok(mut all) = into.lock()
        {
            all.push(text);
        }
    }));
    host.start(None, false);
    let notes = seen.lock().map(|all| all.join("\n")).unwrap_or_default();
    assert!(
        notes.is_empty(),
        "a silent repo writes no session reminder: {notes}"
    );
    let assembled = host.system_prompt();
    assert!(assembled.contains("Write no code comments"), "{assembled}");
    assert!(
        !assembled.contains("just check"),
        "silent repo must not invent a check: {assembled}"
    );
    let doctrine = yi_runtime::doctrine_fragment();
    assert!(doctrine.contains("existing code already uses comments"));
    assert!(doctrine.contains("portable core"));
    Ok(())
}

#[test]
fn harness_setup() -> TestResult {
    let dir = Scratch::new("yi-harness-setup")?;
    let project = dir.join("project");
    std::fs::create_dir_all(&project)?;
    repo(&project)?;
    std::fs::write(project.join("lib.rs"), "fn lib() {}\n")?;
    commit(&project)?;
    let mut args = Map::new();
    args.insert("path".to_owned(), Value::String("AGENTS.md".to_owned()));
    args.insert(
        "content".to_owned(),
        Value::String("Follow the tree.\n".to_owned()),
    );
    let denial = yi_runtime::harness::denial(&project, "write", &args, false)
        .ok_or("unasked harness write must be refused")?;
    assert!(denial.contains("Ask the user"), "{denial}");
    note_ask(&project);
    assert!(yi_runtime::harness::denial(&project, "write", &args, false).is_none());
    Ok(())
}
