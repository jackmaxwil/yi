//! `_yi/goal`, and `_yi/plan`'s submit, as a client's request: each can wait on the person's ask
//! about a command, so it settles off the dispatch loop, which other sessions and a cancel share.

use std::sync::Arc;

use serde_json::{Map, Value};
use yi_types::acp_method::{AcpGoalParams, AcpPlanParams};

use crate::update::update_notification;

impl crate::AcpState {
    /// Answered when the work and any ask it raised settle; a cancel withdraws that ask.
    pub(crate) fn asked(
        &mut self,
        id: Value,
        method: &str,
        params: &Value,
    ) -> Option<Result<Value, (i64, String)>> {
        let goal = method == "_yi/goal";
        if !goal && crate::method::parse::<AcpPlanParams>(params).action != "submit" {
            return Some(self.handle(method, params));
        }
        if let Some(id) = params.get("sessionId").and_then(Value::as_str) {
            self.ensure_loaded(id);
        }
        let (session, session_id) = match self.session(params) {
            Ok((handle, session_id)) => (Arc::clone(&handle.session), session_id),
            Err(refused) => return Some(Err(refused)),
        };
        let payload = params.as_object().cloned().unwrap_or_default();
        let shows = goal && crate::method::parse::<AcpGoalParams>(params).action != "get";
        let sink = Arc::clone(&self.sink);
        tokio::task::spawn_blocking(move || {
            let outcome = match goal {
                true => act(&session, &payload),
                false => submit(&session, &payload),
            };
            if let (true, Ok(reply)) = (shows, &outcome) {
                let update = crate::update::goal_update(reply["goal"].clone());
                sink(&update_notification(&session_id, update));
            }
            crate::respond(&sink, id, outcome);
        });
        None
    }
}

fn act(
    session: &yi_runtime::AgentSession,
    payload: &Map<String, Value>,
) -> Result<Value, (i64, String)> {
    let service = (session.goal_service()).ok_or((
        crate::INTERNAL_ERROR,
        "no goal service is attached".to_owned(),
    ))?;
    let goal = service.act_for_client(payload);
    goal.map(crate::method::goal)
        .map_err(|error| (crate::INVALID_PARAMS, error))
}

fn submit(
    session: &yi_runtime::AgentSession,
    payload: &Map<String, Value>,
) -> Result<Value, (i64, String)> {
    let service = (session.plan_service()).ok_or((
        crate::INTERNAL_ERROR,
        "no plan service is attached".to_owned(),
    ))?;
    let beat = session.heartbeat_service();
    yi_runtime::plan::authority::submit_for_client(&service, payload, beat.as_deref())
        .map_err(|error| (crate::INVALID_PARAMS, error))
}
