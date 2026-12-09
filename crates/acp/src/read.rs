use std::sync::Arc;

use serde_json::Value;

use crate::{AcpState, INTERNAL_ERROR, INVALID_PARAMS};

impl AcpState {
    /// `_yi/read`: one address through the session's own resolver, so its wall refuses by name;
    /// answered from a blocking task, since a resolve reads files and runs git.
    pub(crate) fn read(
        &mut self,
        request: Value,
        params: &Value,
    ) -> Option<Result<Value, (i64, String)>> {
        if let Ok(id) = Self::session_id(params) {
            self.ensure_loaded(&id);
        }
        let resolver = match self.session(params) {
            Ok((handle, _)) => handle.host.resolver(),
            Err(error) => return Some(Err(error)),
        };
        let Some(resolver) = resolver else {
            return Some(Err((INTERNAL_ERROR, "no resolver is attached".to_owned())));
        };
        let params = params.clone();
        let sink = Arc::clone(&self.sink);
        tokio::spawn(async move {
            let read = move || yi_runtime::fetch::read_for_client(&resolver, &params);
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
