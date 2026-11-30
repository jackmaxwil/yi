//! `_yi/*` updates as `yi acp`/`yi serve` printed them at 4edec87cf on faux-model runs (child, kernel
//! cell, ask, close, compact, worker replace); `event-gap`, `name`, `landing` are rebuilt by hand.
use std::error::Error;

use yi_types::acp_update::{AcpCustomUpdate, AcpPermissionClosed, AcpYiUpdate as U};
use yi_types::event::AgentEvent;

type Matches = fn(&U<'_>) -> bool;

fn lines(name: &str) -> Result<Vec<String>, Box<dyn Error>> {
    let path = crate::workspace_root()?.join("crates/types/tests/fixtures/acp");
    let text = std::fs::read_to_string(path.join(name))?;
    Ok(text.lines().map(str::to_owned).collect())
}

fn roundtrip(name: &str, of: Matches) -> Result<usize, Box<dyn Error>> {
    let lines = lines(name)?;
    for line in &lines {
        let typed: U<'_> = serde_json::from_str(line)?;
        assert!(of(&typed), "{name}: decoded as another update");
        assert_eq!(
            serde_json::to_string(&typed)?,
            *line,
            "byte drift in {name}"
        );
    }
    Ok(lines.len())
}

/// Dies with an update re-serialized off its recorded bytes: a key reordered or renamed, a null
/// dropped, a float respelled, or a frame read as an update it is not, and every client breaks.
#[test]
fn every_recorded_update_round_trips_byte_for_byte() -> Result<(), Box<dyn Error>> {
    let files: [(&str, Matches, usize); 20] = [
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
    ];
    for (name, of, count) in files {
        assert_eq!(roundtrip(name, of)?, count, "{name}");
    }
    for line in lines("custom-v1.jsonl")? {
        let (_, rest) = line.split_once(',').ok_or("a custom update with no body")?;
        let body = format!("{{{rest}");
        let typed: AcpCustomUpdate = serde_json::from_str(&body)?;
        assert_eq!(serde_json::to_string(&typed)?, body);
    }
    for line in lines("permission-closed-v1.jsonl")? {
        let typed: AcpPermissionClosed = serde_json::from_str(&line)?;
        assert_eq!(serde_json::to_string(&typed)?, line);
    }
    Ok(())
}

/// Dies with a newer Yi's update name, key or event kind lost on the way through an older reader.
#[test]
fn an_unknown_name_key_and_event_survive_a_round_trip() -> Result<(), Box<dyn Error>> {
    let line = r#"{"sessionUpdate":"_yi/forecast","zeta":1,"alpha":[1.5]}"#;
    let typed: U<'_> = serde_json::from_str(line)?;
    assert!(matches!(typed, U::Other(_)), "{typed:?}");
    assert_eq!(serde_json::to_string(&typed)?, line);
    let line = r#"{"sessionUpdate":"_yi/notice","level":"warn","text":"hi"}"#;
    let typed: U<'_> = serde_json::from_str(line)?;
    let U::Notice(ref notice) = typed else {
        return Err(format!("{typed:?}").into());
    };
    assert_eq!(notice.extra.get("level"), Some(&serde_json::json!("warn")));
    assert_eq!(serde_json::to_string(&typed)?, line);
    let line = r#"{"sessionUpdate":"_yi/event","event":{"type":"forecast","rain":0.5},"seq":3}"#;
    let typed: U<'_> = serde_json::from_str(line)?;
    let U::Event(ref event) = typed else {
        return Err(format!("{typed:?}").into());
    };
    assert!(matches!(*event.event, AgentEvent::Other(_)), "{event:?}");
    assert_eq!(serde_json::to_string(&typed)?, line);
    Ok(())
}
