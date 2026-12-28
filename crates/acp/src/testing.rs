//! `_yi/tests`: a person's asks of the session's tests, answered from the host's book of them, and
//! the notice that tells every app on the session what moved.

use std::sync::Arc;

use serde_json::Value;
use yi_runtime::debug::{Place, of as debugger};
use yi_runtime::testing::{Launch, of};
use yi_types::testing::{AcpTestsChanged, TestsParams};

use crate::update::{debug_changed, tests_changed, update_notification};
use crate::{AcpState, INTERNAL_ERROR, INVALID_PARAMS};

impl AcpState {
    /// Answered from a blocking task: the folder is read for its tests before a run begins, and a
    /// test to debug is built.
    pub(crate) fn tests(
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
        let asked = match serde_json::from_value::<TestsParams>(params.clone()) {
            Ok(asked) => asked,
            Err(error) => return Some(Err((INVALID_PARAMS, format!("_yi/tests: {error}")))),
        };
        let (tells, session) = (Arc::clone(&self.sink), asked.session_id);
        let (told, debugged) = (Arc::clone(&tells), session.clone());
        let tell = Arc::new(move |changed: AcpTestsChanged| {
            tells(&update_notification(&session, tests_changed(changed)));
        });
        let place = Place {
            home: self.home.clone(),
            root: root.clone(),
            project: self.cwd.clone(),
        };
        let start = Arc::new(move |Launch { argv, cwd, stop }: Launch| {
            let (tells, session) = (Arc::clone(&told), debugged.clone());
            let tell = Arc::new(move |changed| {
                tells(&update_notification(&session, debug_changed(changed)));
            });
            let debugger = debugger(owner, place.clone(), tell);
            debugger
                .command(&argv, Some(cwd), stop)
                .map(|_told_to_every_app| ())
        });
        let sink = Arc::clone(&self.sink);
        // Before the chat can close: one made after that would be nobody's to stop.
        let bench = of(owner, &self.home, tell, start);
        tokio::task::spawn_blocking(move || {
            let stands = bench.ask(&root, &asked.ask);
            let answer = stands
                .and_then(|stands| serde_json::to_value(stands).map_err(|error| error.to_string()));
            crate::respond(&sink, request, answer.map_err(|why| (INTERNAL_ERROR, why)));
        });
        None
    }
}
