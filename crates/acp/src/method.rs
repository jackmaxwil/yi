pub mod lsp;

use serde_json::{Map, Value};
use yi_types::acp_app::{AcpQuota, AcpQuotaResult, AcpSecretResult, AcpSkill, AcpSkillsResult};
use yi_types::acp_method::{
    AcpDaemonListedMeta, AcpDaemonListedSession, AcpDaemonListedYi, AcpDaemonSessionList,
    AcpEmptyResult, AcpGoalResult, AcpKernelExecuteResult, AcpListedMeta, AcpListedSession,
    AcpListedYi, AcpLspPermitResult, AcpLspResult, AcpOpenResult, AcpPinResult, AcpPlanResult,
    AcpRewindResult, AcpRewriteResult, AcpSessionList, AcpSettingsResult, AcpSuggestResult,
    AcpTextResult, AcpTodoResult, AcpTrackedResult, AcpUnpairResult, AcpWhyAnswer, AcpWhyResult,
    AcpWorkerReplaceResult,
};
use yi_types::plan::doc::Plan;
use yi_types::recap::{AcpRecapResult, RecapRecord};
use yi_types::settings::SettingRow;
use yi_types::todo::TodoList;
use yi_types::wire::SessionMetadata;

pub use yi_types::acp_method::parse_params as parse;

pub(crate) fn params_of(frame: &Value) -> &Value {
    frame.get("params").unwrap_or(&Value::Null)
}

macro_rules! reply {
    ($result:expr) => {
        serde_json::to_value($result).unwrap_or(serde_json::Value::Null)
    };
}

pub fn empty() -> Value {
    reply!(&AcpEmptyResult::default())
}

pub fn text(text: String) -> Value {
    reply!(&AcpTextResult {
        text,
        extra: Map::new(),
    })
}

pub fn secret(kept: Result<String, String>) -> Value {
    let ok = kept.is_ok();
    let (Ok(text) | Err(text)) = kept;
    reply!(&AcpSecretResult {
        ok,
        text,
        extra: Map::new(),
    })
}

pub fn quota(sections: Vec<AcpQuota>) -> Value {
    reply!(&AcpQuotaResult {
        sections,
        extra: Map::new(),
    })
}

/// Skills one `_yi/skills` answer names; the rest count in `more`.
const SKILLS_CAP: usize = 1000;

pub fn skills(found: impl ExactSizeIterator<Item = (String, String)>) -> Value {
    let more = found.len().saturating_sub(SKILLS_CAP);
    reply!(&AcpSkillsResult {
        skills: found
            .take(SKILLS_CAP)
            .map(|(name, description)| AcpSkill {
                name,
                description,
                extra: Map::new(),
            })
            .collect(),
        more: (more > 0).then(|| u64::try_from(more).unwrap_or(u64::MAX)),
        extra: Map::new(),
    })
}

pub fn goal(goal: Value) -> Value {
    reply!(&AcpGoalResult {
        goal,
        extra: Map::new(),
    })
}

pub fn tracked(tracked: Vec<bool>) -> Value {
    reply!(&AcpTrackedResult {
        tracked,
        extra: Map::new(),
    })
}

pub fn kernel_execute(call_id: String) -> Value {
    reply!(&AcpKernelExecuteResult {
        call_id,
        extra: Map::new(),
    })
}

pub fn lsp(result: AcpLspResult) -> Value {
    reply!(&result)
}

pub fn lsp_permit(result: AcpLspPermitResult) -> Value {
    reply!(&result)
}

pub fn rewrite(answer: Result<String, String>) -> Value {
    let (text, reason) = match answer {
        Ok(text) => (Some(text), None),
        Err(reason) => (None, Some(reason)),
    };
    reply!(&AcpRewriteResult {
        text,
        reason,
        extra: Map::new(),
    })
}

pub fn suggest(answer: Result<Option<String>, String>) -> Value {
    let (text, reason) = match answer {
        Ok(text) => (text, None),
        Err(reason) => (None, Some(reason)),
    };
    reply!(&AcpSuggestResult {
        text,
        reason,
        extra: Map::new(),
    })
}

pub fn recap(answer: Result<Option<RecapRecord>, String>) -> Value {
    reply!(&AcpRecapResult::of(answer))
}

pub fn rewind(
    leaf_id: Option<String>,
    unsent: Option<String>,
    summarizing: bool,
    restored: Option<String>,
) -> Value {
    let extra = Map::new();
    reply!(&AcpRewindResult {
        leaf_id,
        unsent,
        summarizing,
        restored,
        extra,
    })
}

pub fn session_list(
    listed: Vec<SessionMetadata>,
    cwd: &std::path::Path,
    attached: impl Fn(&str) -> bool,
) -> AcpSessionList {
    let cwd = cwd.to_string_lossy().into_owned();
    let sessions = listed.into_iter().map(|metadata| {
        let yi = AcpListedYi {
            attached: attached(&metadata.id),
            created_at: metadata.created_at,
            extra: Map::new(),
        };
        AcpListedSession {
            session_id: metadata.id,
            cwd: cwd.clone(),
            title: metadata.name,
            meta: AcpListedMeta {
                yi,
                extra: Map::new(),
            },
            extra: Map::new(),
        }
    });
    AcpSessionList {
        sessions: sessions.collect(),
        extra: Map::new(),
    }
}

pub fn todo(list: Option<TodoList>) -> Value {
    reply!(&AcpTodoResult {
        list,
        extra: Map::new()
    })
}

pub fn plan(plan: Plan, subplans: Vec<Plan>) -> Value {
    reply!(&AcpPlanResult {
        plan,
        subplans,
        extra: Map::new()
    })
}

pub fn why(path: String, answers: Vec<AcpWhyAnswer>, unasked: Vec<u32>) -> Value {
    let cap = u64::try_from(crate::review::WHY_LINES).unwrap_or(u64::MAX);
    reply!(&AcpWhyResult {
        path,
        answers,
        cap,
        unasked,
        extra: Map::new()
    })
}

/// A `_yi/host` verb's reply, written in that verb's shape; a reply off its shape is an error.
pub fn host(verb: &str, reply: Map<String, Value>) -> Result<Value, String> {
    let shape = crate::host::reply_shape(verb).ok_or_else(|| format!("{verb} is not offered"))?;
    shape(Value::Object(reply)).map_err(|error| format!("{verb} replied off its shape: {error}"))
}

pub fn session_list_reply(list: AcpSessionList) -> Value {
    reply!(&list)
}

pub fn stats(stats: yi_types::wire::SessionStats) -> Value {
    reply!(&stats)
}

pub fn pin(pinned_ms: Option<u64>) -> Value {
    reply!(&AcpPinResult {
        pinned_ms,
        extra: Map::new()
    })
}

pub fn settings(rows: Vec<SettingRow>, models: Vec<String>) -> Value {
    reply!(&AcpSettingsResult {
        rows,
        models,
        extra: Map::new()
    })
}

pub fn open(argv: Vec<String>) -> Value {
    reply!(&AcpOpenResult {
        argv,
        extra: Map::new()
    })
}

pub fn unpair(closed: u64) -> Value {
    reply!(&AcpUnpairResult {
        closed,
        extra: Map::new()
    })
}

pub fn worker_replace(result: AcpWorkerReplaceResult) -> Value {
    reply!(&result)
}

pub fn daemon_session_list(list: AcpDaemonSessionList) -> Value {
    reply!(&list)
}

pub(crate) fn daemon_listed(
    sessions: &std::collections::HashMap<String, crate::daemon::SessionEntry>,
) -> AcpDaemonSessionList {
    let rows = sessions.iter().filter(|(_, entry)| !entry.provisional);
    let sessions = rows.map(|(session_id, entry)| AcpDaemonListedSession {
        session_id: session_id.clone(),
        cwd: entry.root.clone(),
        title: entry.name.clone(),
        meta: AcpDaemonListedMeta {
            yi: AcpDaemonListedYi {
                attached: !entry.attached.is_empty(),
                unseen: entry.unseen,
                last_state: entry.last_state.clone(),
                last_event_ms: entry.last_event_ms,
                pinned_ms: entry.pinned_ms,
                extra: Map::new(),
            },
            extra: Map::new(),
        },
        extra: Map::new(),
    });
    AcpDaemonSessionList {
        sessions: sessions.collect(),
        extra: Map::new(),
    }
}

impl crate::AcpState {
    pub(crate) fn name_free(&mut self, name: Option<&String>) -> Result<(), (i64, String)> {
        use yi_runtime::session_store::SessionRepo;
        let Some(name) = name.or(self.name.as_ref()).cloned() else {
            return Ok(());
        };
        let listed =
            (self.repo.list()).map_err(|error| (crate::INTERNAL_ERROR, error.to_string()))?;
        match listed.iter().find(|row| row.name.as_ref() == Some(&name)) {
            Some(row) => Err((
                crate::INVALID_PARAMS,
                format!("--name {name:?} is already session {}'s", row.id),
            )),
            None => Ok(()),
        }
    }

    /// `--name` titles the session `session/new` made (`Some`); a reopen (`None`) is refused.
    pub(crate) fn named(
        &self,
        store: Option<&yi_runtime::session_store::SharedSession>,
        name: Option<&String>,
    ) -> Result<(), (i64, String)> {
        let (Some(name), Some(store)) = (name.or(self.name.as_ref()), store) else {
            let said = "--name names a new session; it does not rename one session/resume reopens";
            return self
                .name
                .as_ref()
                .map_or(Ok(()), |_| Err((crate::INVALID_PARAMS, said.to_owned())));
        };
        (yi_runtime::session_store::lock_session(store).set_name(Some(name.clone())))
            .map_err(|error| (crate::INTERNAL_ERROR, error.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::SessionEntry;

    /// Dies with a skills answer past its cap that names every skill, or cuts and says nothing.
    #[test]
    fn a_skills_answer_stops_at_its_cap_and_counts_the_rest() {
        let answer = |count: usize| {
            let named = |n: usize| (format!("größe-{n}"), String::new());
            let answer = skills((0..count).map(named));
            let listed = answer["skills"].as_array().map(Vec::len);
            (listed, answer["more"].as_u64())
        };
        assert_eq!(answer(SKILLS_CAP), (Some(SKILLS_CAP), None));
        assert_eq!(answer(SKILLS_CAP + 1), (Some(SKILLS_CAP), Some(1)));
    }

    /// Dies with a daemon row field fed from its neighbour: every value here is distinct.
    #[test]
    fn each_daemon_row_value_lands_in_its_own_field() -> Result<(), serde_json::Error> {
        let mut entry = SessionEntry::new("/repo".to_owned(), Some(4));
        entry.unseen = 3;
        entry.last_event_ms = 5;
        entry.pinned_ms = Some(7);
        entry.last_state = Some("idle".to_owned());
        entry.name = Some("named".to_owned());
        let mut hidden = SessionEntry::new("/other".to_owned(), None);
        hidden.provisional = true;
        let sessions = [("s1".to_owned(), entry), ("s2".to_owned(), hidden)];
        let listed = daemon_session_list(daemon_listed(&sessions.into_iter().collect()));
        let wire = r#"{"sessions":[{"sessionId":"s1","cwd":"/repo","title":"named","_meta":{"yi":{"attached":true,"unseen":3,"lastState":"idle","lastEventMs":5,"pinnedMs":7}}}]}"#;
        assert_eq!(serde_json::to_string(&listed)?, wire);
        Ok(())
    }
}
