//! `_yi/history` and `_yi/why`: a file's past as every record of it tells, each read in a blocking
//! task, since both ask git and every chat of the project.

use std::path::Path;
use std::sync::Arc;

use serde_json::Value;
use yi_runtime::timeline::Timeline;
use yi_types::acp_method::AcpWhyParams;
use yi_types::history::HistoryParams;

use crate::{AcpState, INTERNAL_ERROR, INVALID_PARAMS};

type Answer = Result<Value, (i64, String)>;

impl AcpState {
    pub(crate) fn history(&mut self, request: Value, params: &Value) -> Option<Answer> {
        let asked = match serde_json::from_value::<HistoryParams>(params.clone()) {
            Ok(asked) => asked,
            Err(error) => return Some(Err((INVALID_PARAMS, format!("_yi/history: {error}")))),
        };
        self.past(request, params, asked.path.clone(), move |timeline, _| {
            let found = timeline.and_then(|timeline| timeline.answer(asked.ask));
            let mut found = found.map_err(|why| (INVALID_PARAMS, why))?;
            found.path = asked.path;
            Ok(serde_json::to_value(found).unwrap_or(Value::Null))
        })
    }

    pub(crate) fn why(&mut self, request: Value, params: &Value) -> Option<Answer> {
        let asked: AcpWhyParams = crate::method::parse(params);
        self.past(
            request,
            params,
            asked.path.clone(),
            move |timeline, root| {
                // Read once, and only where some line has no commit.
                let read = std::cell::OnceCell::new();
                let written = || timeline.as_ref().map_err(Clone::clone)?.written();
                let by = |line| match read.get_or_init(written) {
                    Ok(written) => written.by(line).map(|by| by.cloned()),
                    Err(why) => Err(format!("Not known: {why}")),
                };
                let (path, lines) = (&asked.path, &asked.lines);
                Ok(crate::review::why_answers(root, path, lines, &by))
            },
        )
    }

    /// Runs `read` over the past of the session's file `path` and answers `request` with it.
    fn past(
        &mut self,
        request: Value,
        params: &Value,
        path: String,
        read: impl FnOnce(Result<Timeline, String>, &Path) -> Answer + Send + 'static,
    ) -> Option<Answer> {
        let (root, _) = match self.folder_of(params, &path) {
            Ok(found) => found,
            Err(error) => return Some(Err(error)),
        };
        let (sink, home) = (Arc::clone(&self.sink), self.home.clone());
        let sessions = self.sessions_dir.clone();
        tokio::spawn(async move {
            let read = move || {
                crate::settle::recorded();
                read(Timeline::new(&home, &sessions, &root, &path), &root)
            };
            let done = tokio::task::spawn_blocking(read).await;
            let answer = done.unwrap_or_else(|error| {
                let why = format!("the file's past was not read: {error}");
                Err((INTERNAL_ERROR, why))
            });
            crate::respond(&sink, request, answer);
        });
        None
    }
}
