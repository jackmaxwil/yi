//! The lines `yi ask --json` closes a run with, as the binary printed them before they were typed.
use std::error::Error;

use yi_types::ask_close::{AskLine, FinalKind};

fn roundtrip(name: &str) -> Result<Vec<AskLine>, Box<dyn Error>> {
    let path = crate::workspace_root()?
        .join("crates/types/tests/fixtures/ask")
        .join(name);
    let mut lines = Vec::new();
    for line in std::fs::read_to_string(&path)?.lines() {
        let typed: AskLine = serde_json::from_str(line)?;
        assert_eq!(serde_json::to_string(&typed)?, line, "byte drift in {name}");
        lines.push(typed);
    }
    Ok(lines)
}

/// Dies with a closing line re-serialized off its recorded bytes: a field reordered, a quota
/// `window: null` dropped or a line read as a type it is not, and every script reading it breaks.
#[test]
fn every_recorded_closing_line_round_trips_byte_for_byte() -> Result<(), Box<dyn Error>> {
    let named = |name, of: fn(&AskLine) -> bool| -> Result<usize, Box<dyn Error>> {
        let lines = roundtrip(name)?;
        assert!(lines.iter().all(of), "{name}: {lines:?}");
        Ok(lines.len())
    };
    assert_eq!(
        named("final-v1.jsonl", |l| matches!(l, AskLine::Final(_)))?,
        10
    );
    let carried =
        |l: &AskLine| matches!(l, AskLine::Final(f) if f.usage.is_some() && f.session_id.is_some());
    assert_eq!(named("final-v2.jsonl", carried)?, 3);
    assert_eq!(
        named("check-v1.jsonl", |l| matches!(l, AskLine::Check(_)))?,
        2
    );
    assert_eq!(
        named("denied-v1.jsonl", |l| matches!(l, AskLine::Denied(_)))?,
        1
    );
    assert_eq!(
        named("leftovers-v1.jsonl", |l| matches!(l, AskLine::Leftovers(_)))?,
        1
    );
    assert_eq!(
        named("no-answer-v1.jsonl", |l| matches!(l, AskLine::NoAnswer(_)))?,
        2
    );
    Ok(())
}

/// Dies with a newer Yi's line type, kind or field lost on the way through an older reader.
#[test]
fn an_unknown_type_kind_and_field_survive_a_round_trip() -> Result<(), Box<dyn Error>> {
    let line = r#"{"type":"final","kind":"paused","costUsd":1.5}"#;
    let typed: AskLine = serde_json::from_str(line)?;
    let AskLine::Final(ref last) = typed else {
        return Err(format!("{typed:?}").into());
    };
    assert_eq!(last.kind, FinalKind::Other("paused".to_owned()));
    assert_eq!(serde_json::to_string(&typed)?, line);
    let line = r#"{"type":"leftovers","children":[{"name":"a","state":"running","pid":3}],"services":[],"requests":[{"id":"x","from":"p","to":"q","age":1}],"undelivered":0}"#;
    let typed: AskLine = serde_json::from_str(line)?;
    assert_eq!(serde_json::to_string(&typed)?, line);
    let line = r#"{"type":"verdict","pass":true}"#;
    let typed: AskLine = serde_json::from_str(line)?;
    assert!(matches!(typed, AskLine::Other(_)), "{typed:?}");
    assert_eq!(serde_json::to_string(&typed)?, line);
    Ok(())
}
