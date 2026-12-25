use std::error::Error;

use serde_json::json;

use crate::acp_client_tools::{Worker, reply, scratch, session_id};

#[test]
fn a_client_gets_typed_lsp_capabilities_and_a_plain_word_where_help_is_off()
-> Result<(), Box<dyn Error>> {
    let dir = scratch("lsp-acp")?;
    let mut worker = Worker::start(&dir, &[reply(None)])?;
    let config = json!({"kernel": {"prewarm": false}, "lsp": {"apps": false}});
    std::fs::write(dir.join("home/.yi/config.json"), config.to_string())?;
    let initialized = worker.call("initialize", json!({"protocolVersion": 2}))?;
    let can = &initialized["result"]["_meta"]["yi"]["lsp"];
    assert_eq!(can["version"], 2);
    assert_eq!(can["cancellation"], true);
    let session = session_id(&worker.new_session(&dir, json!([]))?)?;
    let asked = worker.call(
        yi_types::acp_method::LSP_METHOD,
        json!({"sessionId": session, "operation": "diagnostics", "path": "src/lib.rs"}),
    )?;
    let said = &asked["result"];
    assert_eq!(
        (&said["state"], &said["note"]),
        (&json!("off"), &json!("Language help is off (lsp.apps).")),
        "{asked}"
    );
    let cancelled = worker.call(
        yi_types::acp_method::LSP_CANCEL_METHOD,
        json!({"sessionId": session}),
    )?;
    assert_eq!(cancelled["result"], json!({}));
    Ok(())
}
