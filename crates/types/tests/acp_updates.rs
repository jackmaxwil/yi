//! `_yi/*` updates as `yi acp`/`yi serve` printed them at 4edec87cf on faux-model runs (child, kernel
//! cell, ask, close, compact, worker replace); `event-gap`, `name`, `landing`, `rebuilt` by hand.
use std::error::Error;

use serde_json::{Map, Value};
use yi_types::acp_update::{
    AcpCustomUpdate, AcpPermissionClosed, AcpYiUpdate as U, AcpYiUpdateTag,
};
use yi_types::event::AgentEvent;
use yi_types::wire::UnknownTag;

type Matches = fn(&U<'_>) -> bool;

/// Every fixture file, the update each line decodes as, and its line count.
const FILES: [(&str, Matches, usize); 25] = [
    ("event-v1.jsonl", |u| matches!(u, U::Event(_)), 18),
    ("event-gap-v1.jsonl", |u| matches!(u, U::EventGap(_)), 2),
    ("replay-v1.jsonl", |u| matches!(u, U::Replay(_)), 2),
    ("committed-v1.jsonl", |u| matches!(u, U::Committed(_)), 6),
    ("config-v1.jsonl", |u| matches!(u, U::Config(_)), 1),
    ("goal-v1.jsonl", |u| matches!(u, U::Goal(_)), 2),
    ("todo-v1.jsonl", |u| matches!(u, U::Todo(_)), 2),
    ("claims-v1.jsonl", |u| matches!(u, U::Claims(_)), 1),
    (
        "plan-progress-v1.jsonl",
        |u| matches!(u, U::PlanProgress(_)),
        1,
    ),
    ("name-v1.jsonl", |u| matches!(u, U::Name(_)), 1),
    ("notice-v1.jsonl", |u| matches!(u, U::Notice(_)), 1),
    ("workdir-v1.jsonl", |u| matches!(u, U::Workdir(_)), 2),
    ("landing-v1.jsonl", |u| matches!(u, U::Landing(_)), 4),
    (
        "subagent-update-v1.jsonl",
        |u| matches!(u, U::SubagentUpdate(_)),
        4,
    ),
    (
        "tool-progress-v1.jsonl",
        |u| matches!(u, U::ToolProgress(_)),
        4,
    ),
    (
        "heartbeat-changed-v1.jsonl",
        |u| matches!(u, U::HeartbeatChanged(_)),
        1,
    ),
    ("compaction-v1.jsonl", |u| matches!(u, U::Compaction(_)), 1),
    (
        "prompt-dropped-v1.jsonl",
        |u| matches!(u, U::PromptDropped(_)),
        1,
    ),
    (
        "worker-replaced-v1.jsonl",
        |u| matches!(u, U::WorkerReplaced(_)),
        1,
    ),
    ("custom-v1.jsonl", |u| matches!(u, U::Other(_)), 3),
    ("rebuilt-v1.jsonl", |_| true, 7),
    (
        "debug-changed-v1.jsonl",
        |u| matches!(u, U::DebugChanged(_)),
        2,
    ),
    (
        "draft-changed-v1.jsonl",
        |u| matches!(u, U::DraftChanged(_)),
        2,
    ),
    (
        "tests-changed-v1.jsonl",
        |u| matches!(u, U::TestsChanged(_)),
        3,
    ),
    (
        "commit-changed-v1.jsonl",
        |u| matches!(u, U::CommitChanged(_)),
        2,
    ),
];

fn lines(name: &str) -> Result<Vec<String>, Box<dyn Error>> {
    let path = crate::workspace_root()?.join("crates/types/tests/fixtures/acp");
    let text = std::fs::read_to_string(path.join(name))?;
    Ok(text.lines().map(str::to_owned).collect())
}

/// The update decoded from `line` must hand back the line's own body, key for key, null for null.
fn body_survives(line: &Value, of: Matches) -> Result<(), Box<dyn Error>> {
    let typed: U<'_> = serde_json::from_value(line.clone())?;
    assert!(of(&typed), "decoded as another update: {line}");
    let (kind, body) = typed.parts();
    let mut expected = line.as_object().cloned().ok_or("not an object")?;
    assert_eq!(expected.remove("sessionUpdate"), Some(Value::from(kind)));
    assert!(
        matches!(typed, U::Other(_)) || AcpYiUpdateTag::KNOWN.contains(&kind),
        "{kind}"
    );
    assert_eq!(Value::Object(body?), Value::Object(expected), "{kind}");
    Ok(())
}

/// Dies with a key renamed, a null dropped or absent turned null, or a frame read as an update it
/// is not; the byte-for-byte check against the worker's own builders is in yi-acp.
#[test]
fn every_recorded_update_decodes_with_its_whole_body() -> Result<(), Box<dyn Error>> {
    for (name, of, count) in FILES {
        let lines = lines(name)?;
        assert_eq!(lines.len(), count, "{name}");
        for line in &lines {
            body_survives(&serde_json::from_str(line)?, of)?;
        }
    }
    for line in lines("custom-v1.jsonl")?
        .iter()
        .chain(&lines("rebuilt-v1.jsonl")?)
    {
        let mut body: Map<String, Value> = serde_json::from_str(line)?;
        let kind = body.remove("sessionUpdate");
        let kind = kind.as_ref().and_then(Value::as_str).unwrap_or_default();
        if !AcpYiUpdateTag::KNOWN.contains(&kind) {
            let typed: AcpCustomUpdate = serde_json::from_value(Value::Object(body.clone()))?;
            assert_eq!(serde_json::to_value(typed)?, Value::Object(body));
        }
    }
    for line in lines("permission-closed-v1.jsonl")? {
        let typed: AcpPermissionClosed = serde_json::from_str(&line)?;
        assert_eq!(serde_json::to_string(&typed)?, line);
    }
    Ok(())
}

/// Dies with an extra map turned off: a newer Yi's key on any body, `plan` included, is lost on
/// the way through an older reader. `_yi/landing` is left out: `Landing` keeps no unknown keys.
#[test]
fn an_unknown_key_survives_on_every_body() -> Result<(), Box<dyn Error>> {
    for (name, of, _) in FILES {
        if name == "landing-v1.jsonl" {
            continue;
        }
        for line in lines(name)? {
            let mut line: Value = serde_json::from_str(&line)?;
            let object = line.as_object_mut().ok_or("not an object")?;
            object.insert("zzNewer".to_owned(), serde_json::json!([1.5, null]));
            if let Some(Value::Object(plan)) = object.get_mut("plan") {
                plan.insert("zzNewer".to_owned(), Value::Bool(true));
            }
            body_survives(&line, of)?;
        }
    }
    Ok(())
}

/// Dies with a newer Yi's update name or event kind lost on the way through an older reader.
#[test]
fn an_unknown_name_and_event_survive() -> Result<(), Box<dyn Error>> {
    let line = r#"{"sessionUpdate":"_yi/forecast","zeta":1,"alpha":[1.5]}"#;
    body_survives(&serde_json::from_str(line)?, |u| matches!(u, U::Other(_)))?;
    let line = r#"{"sessionUpdate":"_yi/event","event":{"type":"forecast","rain":0.5},"seq":3}"#;
    let typed: U<'_> = serde_json::from_str(line)?;
    let U::Event(ref event) = typed else {
        return Err(format!("{typed:?}").into());
    };
    assert!(matches!(*event.event, AgentEvent::Other(_)), "{event:?}");
    body_survives(&serde_json::from_str(line)?, |u| matches!(u, U::Event(_)))
}
