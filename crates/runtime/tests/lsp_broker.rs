use std::error::Error;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use yi_lsp::model::{Spot, TrustProfile};
use yi_runtime::lsp_broker::LspBroker;
use yi_runtime::lsp_service::Operation;

const FAKE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../lsp/tests/fixtures/fake/server.py"
);
const BASIC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../lsp/tests/fixtures/fake/basic.json"
);

fn project(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let root = std::env::temp_dir().join(format!("yi-lsp-broker-{name}-{}", std::process::id()));
    std::fs::create_dir_all(root.join("src"))?;
    std::fs::write(root.join("src/lib.rs"), "fn main() { let x = 1; }\n")?;
    Ok(root)
}

fn configured() -> yi_types::config::LspConfig {
    yi_types::config::LspConfig {
        servers: Some(vec![yi_types::config::LspServerConfig {
            name: "broker-fake".to_owned(),
            language: "Rust".to_owned(),
            id: "rust".to_owned(),
            extensions: vec!["rs".to_owned()],
            program: "python3".to_owned(),
            args: vec![FAKE.to_owned(), BASIC.to_owned()],
            ..yi_types::config::LspServerConfig::default()
        }]),
        ..yi_types::config::LspConfig::default()
    }
}

fn spot() -> Spot {
    Spot {
        path: "src/lib.rs".into(),
        line: 1,
        col: 14,
    }
}

fn gone(pid: u32) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let alive = rustix::process::Pid::from_raw(pid as i32)
            .is_some_and(|pid| rustix::process::test_kill_process(pid).is_ok());
        if !alive {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn broker_reuses_a_warm_service_and_evicts_the_oldest() -> Result<(), Box<dyn Error>> {
    let root = project("reuse")?;
    let other = project("other")?;
    let configured = configured();
    let mut broker = LspBroker::with_capacity(1);
    let first = broker.get(&root, Some(&configured), &root)?;
    let same = broker.get(&root, Some(&configured), &root)?;
    assert!(std::sync::Arc::ptr_eq(&first, &same));
    first
        .lock()
        .map_err(|error| error.to_string())?
        .execute(Operation::Hover, &spot(), &root)?;
    let pid = first
        .lock()
        .map_err(|error| error.to_string())?
        .process_id();
    assert!(pid.is_some());
    let other_service = broker.get(&other, Some(&configured), &other)?;
    assert!(!std::sync::Arc::ptr_eq(&first, &other_service));
    let pid = pid.ok_or("the broker did not start a server")?;
    let original = std::sync::Arc::clone(&first);
    drop(first);
    drop(same);
    let replacement = broker.get(&root, Some(&configured), &root)?;
    assert!(!std::sync::Arc::ptr_eq(&original, &replacement));
    drop(original);
    assert!(gone(pid), "the evicted server still runs");
    let views = broker.views(&root);
    assert_eq!(views.as_array().map(Vec::len), Some(1));
    assert_eq!(views[0]["multiServer"], false);
    assert_eq!(views[0]["trust"], "restricted");
    Ok(())
}

#[test]
fn a_broker_view_tracks_status_and_trust() -> Result<(), Box<dyn Error>> {
    let root = project("views")?;
    let configured = yi_types::config::LspConfig {
        trust: Some(yi_types::config::LspTrust::Convenient),
        multi_server: Some(true),
        ..configured()
    };
    let mut broker = LspBroker::default();
    let service = broker.get(&root, Some(&configured), &root)?;
    service
        .lock()
        .map_err(|error| error.to_string())?
        .set_trust(TrustProfile::Convenient);
    let views = broker.views(&root);
    assert_eq!(views.as_array().map(Vec::len), Some(1));
    assert_eq!(views[0]["multiServer"], true);
    assert_eq!(views[0]["trust"], "convenient");
    assert!(views[0]["idleMs"].is_number());
    assert_eq!(
        broker
            .views(&project("unrelated")?)
            .as_array()
            .map(Vec::len),
        Some(0)
    );
    Ok(())
}

#[test]
fn brokered_tool_lists_only_the_current_root_without_a_file() -> Result<(), Box<dyn Error>> {
    let root = project("tool-view")?;
    let other = project("hidden-view")?;
    let configured = configured();
    let service = yi_runtime::lsp_broker::shared()
        .lock()
        .map_err(|error| error.to_string())?
        .get(&root, Some(&configured), &root)?;
    let _other = yi_runtime::lsp_broker::shared()
        .lock()
        .map_err(|error| error.to_string())?
        .get(&other, Some(&configured), &other)?;
    let tool = yi_runtime::lsp_tool::LspTool::with_broker(true, std::sync::Arc::clone(&service));
    let input = serde_json::json!({"operation": "servers"});
    let input = input.as_object().ok_or("input is not an object")?;
    let output = tool.query(input, &root, &[])?;
    let text = output.result.content.iter().find_map(|block| {
        if let yi_types::message::Content::Text { text, .. } = block {
            Some(text.as_str())
        } else {
            None
        }
    });
    let text = text.ok_or("the broker view has no text")?;
    assert!(text.contains(&root.canonicalize()?.to_string_lossy().into_owned()));
    assert!(!text.contains(&other.canonicalize()?.to_string_lossy().into_owned()));
    assert_eq!(output.result.details["operation"], "servers");
    let held = service.lock().map_err(|error| error.to_string())?;
    let busy = yi_runtime::lsp_broker::saved_views(&root)?;
    assert!(
        busy[0]["status"]["error"]
            .as_str()
            .is_some_and(|error| error.contains("busy"))
    );
    drop(held);
    Ok(())
}

#[test]
fn broker_separates_different_server_definitions() -> Result<(), Box<dyn Error>> {
    let root = project("identity")?;
    let first = configured();
    let mut second = configured();
    if let Some(servers) = &mut second.servers {
        for server in servers {
            server.args.push("--different".to_owned());
        }
    }
    let mut broker = LspBroker::default();
    let one = broker.get(&root, Some(&first), &root)?;
    let two = broker.get(&root, Some(&second), &root)?;
    assert!(!std::sync::Arc::ptr_eq(&one, &two));
    assert_eq!(broker.views(&root).as_array().map(Vec::len), Some(2));
    Ok(())
}
