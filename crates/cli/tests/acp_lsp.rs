use std::error::Error;

use serde_json::json;

use crate::acp_client_tools::{Worker, reply, scratch, session_id};

#[test]
fn a_client_gets_typed_lsp_capabilities_and_no_silent_disabled_fallback()
-> Result<(), Box<dyn Error>> {
    let dir = scratch("lsp-acp")?;
    let mut worker = Worker::start(&dir, &[reply(None)])?;
    let initialized = worker.call("initialize", json!({"protocolVersion": 2}))?;
    assert_eq!(initialized["result"]["_meta"]["yi"]["lsp"]["version"], 1);
    assert_eq!(
        initialized["result"]["_meta"]["yi"]["lsp"]["cancellation"],
        true
    );
    let session = session_id(&worker.new_session(&dir, json!([]))?)?;
    let asked = worker.call(
        yi_types::acp_method::LSP_METHOD,
        json!({"sessionId": session, "operation": "diagnostics", "path": "src/lib.rs"}),
    )?;
    assert_eq!(asked["error"]["code"], -32602);
    assert_eq!(
        asked["error"]["message"].as_str(),
        Some("LSP is not enabled for this session")
    );
    let cancelled = worker.call(
        yi_types::acp_method::LSP_CANCEL_METHOD,
        json!({"sessionId": session}),
    )?;
    assert_eq!(cancelled["result"], json!({}));
    Ok(())
}
