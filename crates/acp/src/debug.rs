//! `_yi/debug`: a person's asks of the session's debugger, answered with how it stands, and the
//! notice that tells every app on the session what moved.

use std::sync::Arc;

use serde_json::Value;
use yi_runtime::debug::{Place, of};
use yi_types::debug::DebugParams;

use crate::settle::json;
use crate::update::{debug_changed, update_notification};
use crate::{AcpState, INVALID_PARAMS};

impl AcpState {
    /// Answered away from the loop: an ask waits its turn behind the adapter's messages.
    pub(crate) fn debug(
        &mut self,
        request: Value,
        params: &Value,
    ) -> Option<Result<Value, (i64, String)>> {
        let found = (self.folder(params))
            .and_then(|root| Ok((root, self.session(params)?.0.session.job_owner())));
        let (root, owner) = match found {
            Ok(found) => found,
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
        // Incident: a launch whose chat closed first made the closed chat a debugger off the loop,
        // and nothing was left to end its program.
        let debugger = of(owner, place, tell);
        let work = move || {
            let stands = debugger.ask(asked.ask)?;
            Ok((json(serde_json::to_value(stands)), ()))
        };
        self.away(request, None, work, |_| ());
        None
    }
}
