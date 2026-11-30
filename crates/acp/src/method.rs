use serde_json::{Map, Value};
use yi_types::acp_method::{
    AcpEmptyResult, AcpGoalResult, AcpKernelExecuteResult, AcpListedMeta, AcpListedSession,
    AcpListedYi, AcpPlanResult, AcpRewindResult, AcpRewriteResult, AcpSessionList, AcpTextResult,
    AcpTodoResult, AcpTrackedResult, AcpWhyAnswer, AcpWhyResult,
};
use yi_types::plan::doc::Plan;
use yi_types::todo::TodoList;
use yi_types::wire::SessionMetadata;

pub use yi_types::acp_method::parse_params as parse;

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

pub fn session_list_reply(list: AcpSessionList) -> Value {
    reply!(&list)
}
