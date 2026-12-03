//! A daemon's worker holds many sessions, so its own launch flags would narrow every one of them;
//! a `session/new` carries the words for its one session instead, judged before any store exists.

use std::sync::Arc;

use serde_json::{Value, json};
use yi_runtime::session_store::{CreateOptions, SessionRepo, lock_session};
use yi_types::acp_method::{AcpLaunchWords, AcpSessionParams};

use crate::{AcpState, INTERNAL_ERROR, INVALID_PARAMS};

/// Judges a `session/new`'s launch words as the launch flags are judged, before any store.
pub type Admit = Arc<dyn Fn(&AcpLaunchWords) -> Result<(), String> + Send + Sync>;

impl AcpState {
    pub(crate) fn new_session(&mut self, params: &Value) -> Result<Value, (i64, String)> {
        let lent = crate::client_tools::declared(params)?;
        let words = self.launch_words(params)?;
        let name = words.as_ref().and_then(|words| words.name.as_ref());
        self.name_free(name)?;
        let creating = yi_types::trace::span("acp.repo_create");
        let store = self
            .repo
            .create(CreateOptions::default())
            .map_err(|error| (INTERNAL_ERROR, error.to_string()))?;
        drop(creating);
        self.named(Some(&store), name)?;
        let id = lock_session(&store).metadata().id.clone();
        self.note_shows(&id, params);
        if let Some(words) = words {
            self.launched.insert(id, words);
        }
        let Some(defaults) = (self.defaults)() else {
            let session_id = self
                .attach(&store)
                .map_err(|error| (INTERNAL_ERROR, error))?;
            self.lend_new(&session_id, lent)?;
            self.emit_servers_notice(&session_id, params);
            return Ok(json!(self.session_result(&session_id)));
        };
        let options = crate::options_for(
            &defaults.model,
            defaults.model.clamp_effort(defaults.effort),
            crate::mode_value(Some(defaults.mode)),
        );
        let session_id = self.attach_later(&store);
        self.lend_new(&session_id, lent)?;
        self.emit_servers_notice(&session_id, params);
        let mut result = self.session_result(&session_id);
        result.config_options = options;
        Ok(json!(result))
    }

    pub(crate) fn resume_for(
        &mut self,
        id: &Value,
        params: &Value,
    ) -> Result<Value, (i64, String)> {
        self.replay_to = Some(id.clone());
        let resumed = self.handle("session/resume", params);
        self.replay_to = None;
        resumed
    }

    /// Invariant: a word of the wrong shape or one this build does not know refuses the session,
    /// since a narrowing read as absent would run the session wider than its client asked.
    pub(crate) fn launch_words(
        &self,
        params: &Value,
    ) -> Result<Option<AcpLaunchWords>, (i64, String)> {
        let asked: AcpSessionParams = crate::method::parse(params);
        let Some(raw) = asked.meta.yi.launch else {
            return Ok(None);
        };
        let refused = |why: String| (INVALID_PARAMS, format!("_meta.yi.launch: {why}"));
        let words: AcpLaunchWords =
            serde_json::from_value(raw).map_err(|why| refused(why.to_string()))?;
        if let Some(word) = words.extra.keys().next() {
            return Err(refused(format!(
                "this yi does not know the word `{word}`, so the session is refused rather than opened without it"
            )));
        }
        (self.admit)(&words).map_err(refused)?;
        Ok(Some(words))
    }
}

/// A reopen keeps the narrowing its session journaled; a word on it would be a second launch.
pub(crate) fn refused_on_reopen(params: &Value) -> Result<(), (i64, String)> {
    let asked: AcpSessionParams = crate::method::parse(params);
    match asked.meta.yi.launch {
        None => Ok(()),
        Some(_) => Err((
            INVALID_PARAMS,
            "_meta.yi.launch names a new session's words and rides session/new only; a reopen keeps the session's own".to_owned(),
        )),
    }
}
