use serde_json::{Value, json};

use crate::AcpState;

impl AcpState {
    pub(crate) fn suggester_on(&self, session_id: &str) -> bool {
        self.sessions
            .get(session_id)
            .is_some_and(|handle| handle.session.suggester().is_some())
    }
}
impl AcpState {
    /// `_yi/suggest`: answered from a task with `{"text"}` (null when nothing follows plainly)
    /// or `{"reason"}`; a suggestion that cannot run is no protocol error.
    pub(crate) fn suggest(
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
        let sink = std::sync::Arc::clone(&self.sink);
        tokio::spawn(async move {
            let answer = match session.suggest_prompt().await {
                Ok(text) => json!({"text": text}),
                Err(reason) => json!({"reason": reason}),
            };
            crate::respond(&sink, request, Ok(answer));
        });
        None
    }
}
