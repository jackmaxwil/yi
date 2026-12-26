//! What the terminal does in its own process and an app asks the server for, over `yi serve`.

use std::error::Error;
use std::path::Path;

use serde_json::{Value, json};

use crate::reaped::Reaped;
use crate::scratch::Scratch;
use crate::serve_daemon::{DaemonClient, new_session};

type TestResult = Result<(), Box<dyn Error>>;

/// A server set by `config` whose home holds `files`, a client of it, and a session in its `repo`.
fn served(
    mut config: Value,
    files: &[(&str, &str)],
) -> Result<(Scratch, Reaped, DaemonClient, String), Box<dyn Error>> {
    let dir = Scratch::new("yi-gaps")?;
    let (home, repo) = (dir.join("home"), dir.join("repo"));
    std::fs::create_dir_all(&repo)?;
    // A new home would build a kernel's whole environment before the first turn.
    config["kernel"] = json!({"prewarm": false});
    let config = config.to_string();
    for (name, holds) in files.iter().chain(&[(".yi/config.json", config.as_str())]) {
        let path = home.join(name);
        std::fs::create_dir_all(path.parent().ok_or("no folder")?)?;
        std::fs::write(path, holds)?;
    }
    let (daemon, socket) = crate::daemon::spawn_daemon_in(&dir, &home)?;
    let daemon = Reaped(daemon);
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "n", &repo)?;
    Ok((dir, daemon, client, session))
}

/// Dies with `/server:prompt` refused as an unknown command outside `yi --solo`.
#[test]
fn an_mcp_servers_prompt_runs_from_any_client() -> TestResult {
    let server = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mcp_fixture_server.py");
    let servers = json!({"mcpServers": {
        "fixture": {"command": "python3", "args": [server.display().to_string()]}
    }});
    let (_dir, _daemon, mut client, session) = served(
        json!({"mcp": {"enabled": true}}),
        &[(".yi/mcp.json", &servers.to_string())],
    )?;
    let line = |text: &str| json!({"sessionId": session, "line": text});
    let slash = "fixture:review src/Maß.rs größer";
    client.send("p", "_yi/slash", line(slash))?;
    // The turn it starts holds the line as the person's own words; the answer names it too.
    client.read_until(|frame| {
        frame["method"] == "session/update" && frame.to_string().contains("src/Maß.rs größer")
    })?;
    let missing = client.request("m", "_yi/slash", line("fixture:nosuch"))?;
    let missing = missing["result"]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(!missing.contains("unknown command"), "{missing}");
    assert!(
        missing.contains("nosuch"),
        "the server's own refusal: {missing}"
    );
    Ok(())
}
