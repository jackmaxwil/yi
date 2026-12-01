//! A tool a client lent the session, run through the session's own adapter, with a stand-in
//! client that counts the calls it was asked.
use std::error::Error;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Map, json};
use yi_loop::{AgentTool, ExecutionMode};
use yi_runtime::permission::PermissionBroker;
use yi_runtime::{AgentSession, ClientAnswer, ClientCaller, ProviderStream, SessionConfig};

pub(crate) type Asked = Arc<AtomicUsize>;
type Lent = (AgentSession, Arc<dyn AgentTool>, Asked);

/// `lookup` lent to a session that `broker` gates, and how many calls reached the client.
pub(crate) fn lent_lookup(broker: Option<Arc<PermissionBroker>>) -> Result<Lent, Box<dyn Error>> {
    let config = SessionConfig {
        system_prompt: String::new(),
        model: crate::faux_model::faux_model(128_000),
        thinking_level: None,
        tool_execution: ExecutionMode::Sequential,
    };
    let mut session = AgentSession::new(config, Arc::new(ProviderStream::new(None)));
    session.use_tools(Vec::new(), std::env::temp_dir(), broker);
    let ran = serde_json::from_value(json!({"content": [{"type": "text", "text": "ran"}]}))?;
    let asked = Asked::default();
    let counted = Arc::clone(&asked);
    let caller: ClientCaller = Arc::new(move |_| {
        counted.fetch_add(1, Ordering::SeqCst);
        ClientAnswer::Replied(Clone::clone(&ran))
    });
    let tool = json!({"name": "lookup", "description": "A client's lookup.",
        "inputSchema": {"type": "object"}});
    session.lend_tools(&[serde_json::from_value(tool)?], &caller)?;
    let adapter = (session.tools().into_iter())
        .find(|tool| tool.name() == "lookup")
        .ok_or("lookup was not lent")?;
    Ok((session, adapter, asked))
}

/// Dies with a cell reaching a lent tool: interrupting the cell does not release the client's
/// call, so the cell would hold the kernel for the call's whole wait.
#[tokio::test(flavor = "multi_thread")]
async fn a_cell_cannot_call_a_lent_tool() -> Result<(), Box<dyn Error>> {
    let (_session, adapter, asked) = lent_lookup(None)?;
    let signal = yi_loop::interrupt::InterruptSignal::default();
    let (outcome, _) = adapter.execute_program("c1", Map::new(), &signal).await;
    let text = yi_types::message::join_text(&outcome.result.content, "\n");
    assert_eq!(asked.load(Ordering::SeqCst), 0, "{text}");
    let said = "lookup is a tool a client lent the session, so only the model calls it";
    assert!(outcome.is_error && text.starts_with(said), "{text}");
    Ok(())
}
