//! A daemon's worker holds many sessions, so its own launch flags would narrow every one of them;
//! a `session/new` carries the words for its one session instead, judged before any store exists.

use std::sync::Arc;

use serde_json::{Value, json};
use yi_runtime::session_store::{CreateOptions, SessionRepo, lock_session};
use yi_types::acp_method::{AcpLaunchWords, AcpSessionParams};

use crate::{AcpState, INTERNAL_ERROR, INVALID_PARAMS};

/// Judges a `session/new`'s launch words as the launch flags are judged, before any store, and
/// names the records the new session journals before it is answered.
pub type Admit = Arc<dyn Fn(Option<&AcpLaunchWords>) -> Result<Admitted, String> + Send + Sync>;

#[derive(Default)]
pub struct Admitted {
    pub wall: Option<yi_types::permission::LaunchWallRecord>,
    pub limits: Option<yi_types::permission::LaunchLimitsRecord>,
}

impl AcpState {
    pub(crate) fn new_session(&mut self, params: &Value) -> Result<Value, (i64, String)> {
        let lent = crate::client_tools::declared(params)?;
        let words = self.launch_words(params)?;
        let said = |why| match words {
            Some(_) => format!("_meta.yi.launch: {why}"),
            None => why,
        };
        let admitted = (self.admit)(words.as_ref()).map_err(|why| (INVALID_PARAMS, said(why)))?;
        let name = words.as_ref().and_then(|words| words.name.as_ref());
        self.name_free(name)?;
        let creating = yi_types::trace::span("acp.repo_create");
        let store = self
            .repo
            .create_deferred(CreateOptions::default())
            .map_err(|error| (INTERNAL_ERROR, error.to_string()))?;
        drop(creating);
        self.named(Some(&store), name)?;
        // Invariant: the narrowing and the limits ride in the session's own store and reach the
        // file the moment it exists, so a worker that replaces this one still builds with both.
        let id = journal_launch(&store, &admitted).map_err(|why| (INTERNAL_ERROR, why))?;
        self.note_shows(&id, params);
        if let Some(words) = words {
            self.launched.insert(id, words);
        }
        let Some(defaults) = (self.defaults)() else {
            let session_id = self
                .attach(&store)
                .map_err(|error| (INTERNAL_ERROR, error))?;
            self.lend_new(&session_id, lent)?;
            self.emit_start_notices(&session_id, params);
            return Ok(json!(self.session_result(&session_id)));
        };
        let options = crate::options_for(
            &defaults.model,
            defaults.model.clamp_effort(defaults.effort),
            crate::mode_value(Some(defaults.mode)),
        );
        let session_id = self.attach_later(&store);
        self.lend_new(&session_id, lent)?;
        self.emit_start_notices(&session_id, params);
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
        // Invariant: said after the replay, which a pane redraws from, so the pane keeps it.
        if let Ok(session) = Self::session_id(params)
            && resumed.is_ok()
            && let Some(said) = self.reloaded.remove(&session)
        {
            let said = crate::update::notice(said);
            (self.sink)(&crate::update::update_notification(&session, said));
        }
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
        bounded(&words).map_err(refused)?;
        Ok(Some(words))
    }

    /// Invariant: a session keeps its lines in memory until the person says something, so opening a
    /// window writes no conversation and the first prompt writes one under the id the pane holds.
    pub(crate) fn record_input(&mut self, session_id: &str) -> Result<(), (i64, String)> {
        let Some(store) = self.store_of(session_id) else {
            return Ok(());
        };
        self.repo
            .materialize(&store)
            .map(drop)
            .map_err(|error| (INTERNAL_ERROR, error.to_string()))
    }

    /// A session closed before its first line was a launch, not history: the boards it made go with
    /// it, so closing a window leaves the sessions directory as it was.
    pub(crate) fn reap_untyped(&mut self, session_id: &str) {
        let Some(store) = self.store_of(session_id) else {
            return;
        };
        let (unwritten, typed) = {
            let session = lock_session(&store);
            (
                session.file_path().is_none(),
                session.holds_user_message().unwrap_or(true),
            )
        };
        if !unwritten || typed {
            return;
        }
        let _ = self.repo.delete(session_id);
        self.repo.forget_deferred(session_id);
        let _ = yi_runtime::session_files::remove(self.repo.root(), session_id);
    }
}

fn journal_launch(
    store: &yi_runtime::session_store::SharedSession,
    admitted: &Admitted,
) -> Result<String, String> {
    let mut session = lock_session(store);
    let written = |result: Result<String, _>| {
        result
            .map(drop)
            .map_err(|e: yi_runtime::session_store::SessionError| e.to_string())
    };
    if let Some(wall) = &admitted.wall {
        written(session.append_custom_record(wall))?;
    }
    if let Some(limits) = &admitted.limits {
        written(session.append_custom_record(limits))?;
    }
    Ok(session.metadata().id.clone())
}

/// Bounds on one session's words, which its worker holds for its life and journals: a list's
/// entries, each entry's bytes, and the system text's bytes. A name is the title rule's.
pub const LAUNCH_LIST_MAX: usize = 64;
pub const LAUNCH_ENTRY_BYTES_MAX: usize = 1024;
pub const LAUNCH_SYSTEM_BYTES_MAX: usize = 32 * 1024;

fn bounded(words: &AcpLaunchWords) -> Result<(), String> {
    let lists = [
        ("scope", &words.scope),
        ("denyWrite", &words.deny_write),
        ("denyRead", &words.deny_read),
        ("denyUrl", &words.deny_url),
        ("allow", &words.allow),
    ];
    for (word, list) in lists {
        if list.len() > LAUNCH_LIST_MAX {
            return Err(format!(
                "{word} holds {} entries, more than LAUNCH_LIST_MAX ({LAUNCH_LIST_MAX})",
                list.len()
            ));
        }
        if let Some(long) = list
            .iter()
            .find(|entry| entry.len() > LAUNCH_ENTRY_BYTES_MAX)
        {
            return Err(format!(
                "an entry of {word} is {} bytes, more than LAUNCH_ENTRY_BYTES_MAX ({LAUNCH_ENTRY_BYTES_MAX})",
                long.len()
            ));
        }
    }
    match words.system.as_ref().map(String::len) {
        Some(bytes) if bytes > LAUNCH_SYSTEM_BYTES_MAX => Err(format!(
            "system is {bytes} bytes, more than LAUNCH_SYSTEM_BYTES_MAX ({LAUNCH_SYSTEM_BYTES_MAX})"
        )),
        _ => Ok(()),
    }
}

/// Invariant: a request whose `_meta.yi` does not read whole, or a `session/new` naming a key
/// twice, is refused: read as none or as one copy, its launch words or cursor go unseen.
pub(crate) fn refused_request(method: &str, line: &str, params: &Value) -> Option<String> {
    if !matches!(
        method,
        "session/new" | "session/resume" | "session/prompt" | "_yi/queue"
    ) {
        return None;
    }
    if method == "session/new"
        && let Some(key) = yi_types::acp_method::duplicated_key(line)
    {
        return Some(format!(
            "session/new names `{key}` twice in one object, and a reader keeps one copy; send it once"
        ));
    }
    yi_types::acp_method::request_meta(params).err()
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with a cap off by one or a word left unbounded: each at its limit passes, one past
    /// is refused naming the cap and its value.
    #[test]
    fn each_word_is_held_to_its_cap_at_the_limit_and_refused_one_past() {
        let entries = |n: usize, bytes: usize| vec!["e".repeat(bytes); n];
        let at = |words: AcpLaunchWords| bounded(&words);
        for word in ["scope", "denyWrite", "denyRead", "denyUrl", "allow"] {
            let set = |list: Vec<String>| {
                let mut words = AcpLaunchWords::default();
                let slot = match word {
                    "scope" => &mut words.scope,
                    "denyWrite" => &mut words.deny_write,
                    "denyRead" => &mut words.deny_read,
                    "denyUrl" => &mut words.deny_url,
                    _ => &mut words.allow,
                };
                *slot = list;
                words
            };
            assert_eq!(at(set(entries(LAUNCH_LIST_MAX, 1))), Ok(()), "{word}");
            let over = at(set(entries(LAUNCH_LIST_MAX + 1, 1)));
            assert!(
                over.is_err_and(|why| why.contains("LAUNCH_LIST_MAX (64)")),
                "{word}"
            );
            assert_eq!(
                at(set(entries(1, LAUNCH_ENTRY_BYTES_MAX))),
                Ok(()),
                "{word}"
            );
            let long = at(set(entries(1, LAUNCH_ENTRY_BYTES_MAX + 1)));
            assert!(
                long.is_err_and(|why| why.contains("LAUNCH_ENTRY_BYTES_MAX (1024)")),
                "{word}"
            );
        }
        let system = |bytes: usize| AcpLaunchWords {
            system: Some("s".repeat(bytes)),
            ..AcpLaunchWords::default()
        };
        assert_eq!(at(system(LAUNCH_SYSTEM_BYTES_MAX)), Ok(()));
        let over = at(system(LAUNCH_SYSTEM_BYTES_MAX + 1));
        assert!(over.is_err_and(|why| why.contains("LAUNCH_SYSTEM_BYTES_MAX (32768)")));
    }
}
