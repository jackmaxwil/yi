use std::error::Error;

use serde_json::{Value, json};
use yi_runtime::session::user_input;
use yi_runtime::session_tools::{new_tool, offer_tool, search_tool};
use yi_session::{JsonlRepo, SessionRepo, lock_session};
use yi_tools::ToolContext;

use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

fn context(cwd: &std::path::Path) -> ToolContext {
    ToolContext::new(cwd.to_path_buf())
}

fn details(output: &yi_tools::ToolOutput) -> &Value {
    &output.result.details
}

#[test]
fn session_new_creates_a_full_session_with_a_name() -> TestResult {
    let root = Scratch::new("session-new")?;
    let sessions = root.join("sessions");
    let cwd = root.join("repo");
    std::fs::create_dir_all(&sessions)?;
    std::fs::create_dir_all(&cwd)?;
    let tool = new_tool(sessions.clone(), cwd.clone());
    let output = tool.execute(
        json!({"prompt": "Fix the flaky test", "title": "Flaky test"})
            .as_object()
            .cloned()
            .unwrap_or_default(),
        &context(&cwd),
    );
    assert!(!output.is_error, "{:?}", output.result.content);
    let rows = details(&output)["sessions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let id = rows[0]["id"].as_str().ok_or("session id")?;
    assert_eq!(rows[0]["title"], "Flaky test");
    let mut repo = JsonlRepo::new(sessions, cwd.display().to_string());
    let store = repo.open(id)?;
    let metadata = lock_session(&store).metadata().clone();
    assert_eq!(metadata.name.as_deref(), Some("Flaky test"));
    assert!(metadata.parent_session_id.is_none(), "{metadata:?}");
    Ok(())
}

#[test]
fn session_search_finds_a_session_by_transcript_text() -> TestResult {
    let root = Scratch::new("session-search")?;
    let sessions = root.join("sessions");
    let cwd = root.join("repo");
    std::fs::create_dir_all(&sessions)?;
    std::fs::create_dir_all(&cwd)?;
    let created = new_tool(sessions.clone(), cwd.clone()).execute(
        json!({"prompt": "investigate the cache", "title": "Cache investigation"})
            .as_object()
            .cloned()
            .unwrap_or_default(),
        &context(&cwd),
    );
    let rows = details(&created)["sessions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let id = rows[0]["id"].as_str().ok_or("session id")?.to_owned();
    let mut repo = JsonlRepo::new(sessions.clone(), cwd.display().to_string());
    let store = repo.open(&id)?;
    lock_session(&store).append_message("main", user_input("needle in the cache layer"))?;
    drop(store);
    let output = search_tool(sessions, cwd.clone(), "another-session".to_owned()).execute(
        json!({"query": "needle", "all": true})
            .as_object()
            .cloned()
            .unwrap_or_default(),
        &context(&cwd),
    );
    assert!(!output.is_error, "{:?}", output.result.content);
    let rows = details(&output)["sessions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        rows.iter().any(|row| row["id"] == id
            && row["snippet"]
                .as_str()
                .is_some_and(|s| s.contains("needle"))),
        "{rows:?}"
    );
    Ok(())
}

#[test]
fn session_search_excludes_the_session_that_called_it() -> TestResult {
    let root = Scratch::new("session-search-self")?;
    let sessions = root.join("sessions");
    let cwd = root.join("repo");
    std::fs::create_dir_all(&sessions)?;
    std::fs::create_dir_all(&cwd)?;
    let created = new_tool(sessions.clone(), cwd.clone()).execute(
        json!({"prompt": "a distinct task", "title": "Other task"})
            .as_object()
            .cloned()
            .unwrap_or_default(),
        &context(&cwd),
    );
    let rows = details(&created)["sessions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let id = rows[0]["id"].as_str().ok_or("session id")?.to_owned();
    let output = search_tool(sessions, cwd.clone(), id.clone()).execute(
        json!({"query": "", "all": true})
            .as_object()
            .cloned()
            .unwrap_or_default(),
        &context(&cwd),
    );
    let rows = details(&output)["sessions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(rows.iter().all(|row| row["id"] != id), "{rows:?}");
    Ok(())
}

#[test]
fn offer_presents_do_here_and_new_parent() -> TestResult {
    let output = offer_tool().execute(
        json!({"tasks": [{"title": "Fix the flaky test", "prompt": "Fix it", "why": "It fails"}]})
            .as_object()
            .cloned()
            .unwrap_or_default(),
        &ToolContext::new(std::path::PathBuf::from(".")),
    );
    assert!(!output.is_error, "{:?}", output.result.content);
    assert_eq!(output.result.terminate, Some(true));
    let offers = details(&output)["offers"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0]["title"], "Fix the flaky test");
    assert_eq!(offers[0]["prompt"], "Fix it");
    assert_eq!(offers[0]["why"], "It fails");
    Ok(())
}
