//! `_yi/*` method results as `yi acp` wrote them at e90d332b6 (fixtures/acp/methods, request then
//! reply per pair), read back by a client of this version and by one a version older.
use std::error::Error;

use serde_json::Value;
use yi_types::acp_method::{
    AcpPlanResult, AcpRewindResult, AcpRewriteResult, AcpSessionList, AcpTextResult, AcpTodoResult,
    AcpTrackedResult, AcpWhyResult,
};

type Through = fn(&Value) -> Result<Value, Box<dyn Error>>;

/// Decodes `result` as `T`, a stray key added, and hands back what `T` re-encodes.
fn through<T: serde::de::DeserializeOwned + serde::Serialize>(
    result: &Value,
) -> Result<Value, Box<dyn Error>> {
    let mut result = result.clone();
    if let Some(object) = result.as_object_mut() {
        object.insert("zzNewer".to_owned(), serde_json::json!([1.5, null]));
    }
    Ok(serde_json::to_value(serde_json::from_value::<T>(result)?)?)
}

/// Dies with a key renamed, a null dropped, or an extra map turned off on any method result.
#[test]
fn every_recorded_result_keeps_its_body_and_a_newer_key() -> Result<(), Box<dyn Error>> {
    let dir = crate::workspace_root()?.join("crates/types/tests/fixtures/acp/methods");
    let typed: [(&str, Through); 9] = [
        ("rewind-v1.jsonl", through::<AcpRewindResult>),
        ("todo-v1.jsonl", through::<AcpTodoResult>),
        ("child-answer-v1.jsonl", through::<AcpTextResult>),
        ("slash-v1.jsonl", through::<AcpTextResult>),
        ("heartbeat-v1.jsonl", through::<AcpTextResult>),
        ("tracked-v1.jsonl", through::<AcpTrackedResult>),
        ("why-v1.jsonl", through::<AcpWhyResult>),
        ("rewrite-v1.jsonl", through::<AcpRewriteResult>),
        ("session-list-v1.jsonl", through::<AcpSessionList>),
    ];
    let mut checked = 0_usize;
    for (name, through) in typed
        .into_iter()
        .chain([("plan-v1.jsonl", through::<AcpPlanResult> as _)])
    {
        for line in std::fs::read_to_string(dir.join(name))?.lines() {
            let frame: Value = serde_json::from_str(line)?;
            let Some(result) = frame.get("result") else {
                continue;
            };
            if result.get("plan").is_some_and(Value::is_string) {
                continue;
            }
            let mut expected = result.clone();
            if let Some(object) = expected.as_object_mut() {
                object.insert("zzNewer".to_owned(), serde_json::json!([1.5, null]));
            }
            assert_eq!(through(result)?, expected, "{name}");
            checked = checked.saturating_add(1);
        }
    }
    assert_eq!(checked, 14);
    Ok(())
}
