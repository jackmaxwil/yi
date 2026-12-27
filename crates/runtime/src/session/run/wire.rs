use std::sync::Arc;

use yi_loop::LoopConfig;
use yi_types::message::AgentMessage;

use super::Shared;

pub(super) fn request_tail(shared: Arc<Shared>) -> impl Fn() -> Vec<AgentMessage> + Send + Sync {
    let hook = shared.environment.lock().ok().and_then(|slot| slot.clone());
    // Incident: one block per prompt froze `files:`, `deadline:` and `todos:` for an hour of
    // tool calls, so the model read its own files as deleted; the facts are read per request.
    move || {
        let _span = yi_types::trace::span("env.block");
        let mut messages: Vec<AgentMessage> = hook
            .as_ref()
            .and_then(|hook| hook())
            .map(crate::environment::message)
            .into_iter()
            .collect();
        if let Ok(guard) = shared.mcp_tail.lock()
            && let Some(text) = guard.as_ref()
        {
            messages.push(yi_context::wrap_internal("mcp", text, 0));
        }
        messages
    }
}

pub(super) fn wire_environment(config: &mut LoopConfig, shared: &Arc<Shared>) {
    let tail = request_tail(Arc::clone(shared));
    config.request_tail = Some(Box::new(tail));
}
