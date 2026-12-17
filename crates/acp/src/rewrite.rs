use std::sync::Arc;

use serde_json::Value;
use yi_types::acp_method::{AcpRewriteLengthParams, AcpRewriteParams};

use crate::{AcpState, INVALID_PARAMS, respond};

impl AcpState {
    pub(crate) fn rewriter_start(
        &self,
        session_id: &str,
    ) -> Option<yi_types::config::RewriteLength> {
        let handle = self.sessions.get(session_id)?;
        handle.session.rewriter().map(|rewriter| rewriter.length())
    }

    pub(crate) fn set_rewrite_length(
        &mut self,
        params: &Value,
    ) -> Option<Result<Value, (i64, String)>> {
        let asked: AcpRewriteLengthParams = crate::method::parse(params);
        if let Ok(id) = Self::session_id(params) {
            self.ensure_loaded(&id);
        }
        let (handle, id) = match self.session(params) {
            Ok(found) => found,
            Err(error) => return Some(Err(error)),
        };
        let Some(length) = asked.length else {
            return Some(Err((
                INVALID_PARAMS,
                "length is short, medium or long".to_owned(),
            )));
        };
        let session = Arc::clone(&handle.session);
        if let Err(why) = yi_runtime::rewrite::remember_length(&session, &self.home, length) {
            return Some(Err((crate::INTERNAL_ERROR, why)));
        }
        self.emit_config(&id);
        Some(Ok(serde_json::json!({"length": length})))
    }
}

impl AcpState {
    /// `_yi/rewrite`: answered from a task when the model has, with `{"text"}` or `{"reason"}`
    /// (a rewrite that cannot run is no protocol error); only bad params answer here.
    pub(crate) fn rewrite(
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
        let asked: AcpRewriteParams = crate::method::parse(params);
        let Some(length) = asked.length else {
            return Some(Err((
                INVALID_PARAMS,
                "length is short, medium or long".to_owned(),
            )));
        };
        let Some(draft) = asked.draft else {
            return Some(Err((
                INVALID_PARAMS,
                "draft is the text to rewrite".to_owned(),
            )));
        };
        let session = std::sync::Arc::clone(&handle.session);
        let sink = std::sync::Arc::clone(&self.sink);
        tokio::spawn(async move {
            let answer = session.rewrite_draft(length, &draft).await;
            respond(&sink, request, Ok(crate::method::rewrite(answer)));
        });
        None
    }
}
