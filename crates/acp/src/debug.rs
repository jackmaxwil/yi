//! `_yi/debug`: a person's asks of the session's debugger, answered with how it stands, and the
//! notice that tells every app on the session what moved.

use std::sync::Arc;

use serde_json::Value;
use yi_runtime::debug::{Place, of};
use yi_types::debug::DebugParams;

use crate::update::{debug_changed, update_notification};
use crate::{AcpState, INTERNAL_ERROR, INVALID_PARAMS};

impl AcpState {
    /// Answered from a blocking task: an ask waits its turn behind the adapter's messages.
    pub(crate) fn debug(
        &mut self,
        request: Value,
        params: &Value,
    ) -> Option<Result<Value, (i64, String)>> {
        if let Ok(id) = Self::session_id(params) {
            self.ensure_loaded(&id);
        }
        let (owner, root) = match self.session(params) {
            Ok((handle, _)) => (
                handle.session.job_owner(),
                crate::review::root(&handle.session, &self.cwd),
            ),
            Err(error) => return Some(Err(error)),
        };
        let asked = match serde_json::from_value::<DebugParams>(params.clone()) {
            Ok(asked) => asked,
            Err(error) => return Some(Err((INVALID_PARAMS, format!("_yi/debug: {error}")))),
        };
        let place = Place {
            home: self.home.clone(),
            root,
            project: self.cwd.clone(),
        };
        let (tells, session) = (Arc::clone(&self.sink), asked.session_id);
        let tell = Arc::new(move |changed| {
            tells(&update_notification(&session, debug_changed(changed)));
        });
        let sink = Arc::clone(&self.sink);
        tokio::task::spawn_blocking(move || {
            let stands = of(owner, place, tell).ask(asked.ask);
            let answer = stands
                .and_then(|stands| serde_json::to_value(stands).map_err(|error| error.to_string()));
            crate::respond(&sink, request, answer.map_err(|why| (INTERNAL_ERROR, why)));
        });
        None
    }
}
