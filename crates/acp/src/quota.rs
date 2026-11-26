use serde_json::{Value, json};

use crate::{AcpState, respond};

impl AcpState {
    /// `_yi/slash`: `/quota` and `/compact` run off the request loop so `session/cancel` keeps
    /// being served while they wait; every other verb is inline.
    pub(crate) fn slash(
        &mut self,
        request: Value,
        params: &Value,
    ) -> Option<Result<Value, (i64, String)>> {
        let line = params
            .get("line")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let (command, args) = yi_runtime::slash::split(&line);
        if !matches!(command, "quota" | "compact") {
            return Some(self.handle("_yi/slash", params));
        }
        if let Ok(id) = Self::session_id(params) {
            self.ensure_loaded(&id);
        }
        let (handle, _) = match self.session(params) {
            Ok(found) => found,
            Err(error) => return Some(Err(error)),
        };
        let args = args.to_owned();
        let session = std::sync::Arc::clone(&handle.session);
        let sink = std::sync::Arc::clone(&self.sink);
        if command == "compact" {
            tokio::spawn(async move {
                let text = yi_runtime::slash::compact(&session, &args).await;
                respond(&sink, request, Ok(json!({"text": text})));
            });
        } else {
            tokio::task::spawn_blocking(move || {
                let text = yi_runtime::quota_view::verb(&session, &args);
                respond(&sink, request, Ok(json!({"text": text})));
            });
        }
        None
    }
}
