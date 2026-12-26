use serde_json::Value;

use crate::AcpState;

impl AcpState {
    pub(crate) fn recap(
        &mut self,
        request: Value,
        params: &Value,
    ) -> Option<Result<Value, (i64, String)>> {
        if let Ok(id) = Self::session_id(params) {
            self.ensure_loaded(&id);
        }
        let (handle, _) = match self.session(params) {
            Ok(found) => found,
            Err(error) => return Some(Err(error)),
        };
        let session = std::sync::Arc::clone(&handle.session);
        let auto = params.get("auto") == Some(&Value::Bool(true));
        let sink = std::sync::Arc::clone(&self.sink);
        tokio::spawn(async move {
            let answer =
                crate::method::recap(yi_runtime::recap::recap_session(&session, auto).await);
            crate::respond(&sink, request, Ok(answer));
        });
        None
    }
}
