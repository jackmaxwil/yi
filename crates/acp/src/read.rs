use std::sync::Arc;

use serde_json::Value;

use crate::{AcpState, INTERNAL_ERROR, INVALID_PARAMS};

pub(crate) mod page;

impl AcpState {
    /// `_yi/read`: one address through the session's own resolver and permission broker, judged
    /// as the model's `read` is; answered from a blocking task, since an ask waits for its answer.
    pub(crate) fn read(
        &mut self,
        request: Value,
        params: &Value,
    ) -> Option<Result<Value, (i64, String)>> {
        if let Ok(id) = Self::session_id(params) {
            self.ensure_loaded(&id);
        }
        let (resolver, broker) = match self.session(params) {
            Ok((handle, _)) => (handle.host.resolver(), handle.session.permission_broker()),
            Err(error) => return Some(Err(error)),
        };
        let Some(resolver) = resolver else {
            return Some(Err((INTERNAL_ERROR, "no resolver is attached".to_owned())));
        };
        let params = params.clone();
        let sink = Arc::clone(&self.sink);
        tokio::spawn(async move {
            let read =
                move || yi_runtime::fetch::read_for_client(&resolver, &params, broker.as_deref());
            let answer = match tokio::task::spawn_blocking(read).await {
                Ok(Ok(read)) => Ok(serde_json::to_value(read).unwrap_or(Value::Null)),
                Ok(Err(refused)) => Err((INVALID_PARAMS, refused)),
                Err(error) => Err((INTERNAL_ERROR, format!("the read task failed: {error}"))),
            };
            crate::respond(&sink, request, answer);
        });
        None
    }
}
