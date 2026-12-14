//! The orb's state at points of real recordings, played as the server sent them.

use std::error::Error;

use yi_orb::OrbState;

use crate::model::Model;
use crate::wire::replay::play_line;

const TURN: &str = include_str!("../../../../../fixtures/wire/turn.jsonl");
const TOOLS: &str = include_str!("../../../../../fixtures/wire/tools-turn.jsonl");
const CHILD: &str = include_str!("../../../../../fixtures/wire/child-turn.jsonl");
const RESUME: &str = include_str!("../../../../../fixtures/wire/resume.jsonl");

/// The state of the one thread once `recording` has played through the `nth` line holding
/// `needle`, or to its end when `needle` is empty.
fn nth(recording: &str, needle: &str, nth: usize) -> Result<Option<OrbState>, Box<dyn Error>> {
    let mut model = Model::default();
    let mut seen = 0;
    for line in recording.lines().filter(|line| !line.trim().is_empty()) {
        play_line(&mut model, line).map_err(|_| format!("line did not play: {line}"))?;
        seen += usize::from(!needle.is_empty() && line.contains(needle));
        if seen == nth {
            break;
        }
    }
    let thread = model.wire.threads.values().next().ok_or("no thread")?;
    Ok(thread.orb(&model.wire))
}

fn at(recording: &str, needle: &str) -> Result<Option<OrbState>, Box<dyn Error>> {
    nth(recording, needle, 1)
}

/// Dies when the orb shows a stream the client cannot tell from a still turn, or rests mid-turn.
#[test]
fn a_turn_awaits_then_composes_then_rests() -> Result<(), Box<dyn Error>> {
    let prompted = r#""type":"message_end","message":{"role":"user""#;
    assert_eq!(at(TURN, prompted)?, Some(OrbState::Awaiting));
    assert_eq!(at(TURN, "\"text_delta\"")?, Some(OrbState::Composing));
    assert_eq!(at(TURN, "")?, None);
    Ok(())
}

/// Dies when a tool's state is lost to the ask that holds it, or a finished read's never shows.
#[test]
fn a_tool_shows_its_state_and_holds_it_until_the_next() -> Result<(), Box<dyn Error>> {
    assert_eq!(at(TOOLS, "\"requires_action\"")?, Some(OrbState::Listening));
    let allowed = r#""state":"running""#;
    assert_eq!(nth(TOOLS, allowed, 2)?, Some(OrbState::Executing));
    let ran = r#""type":"tool_execution_end","toolCallId":"t1""#;
    assert_eq!(at(TOOLS, ran)?, Some(OrbState::Executing));
    let reading = r#""type":"tool_execution_start","toolCallId":"t2""#;
    assert_eq!(at(TOOLS, reading)?, Some(OrbState::Reading));
    Ok(())
}

/// Dies when the kernel's first boot, which holds the turn for half a minute, hides behind the
/// tool that waits on it.
#[test]
fn a_kernel_boot_outranks_the_tool_it_holds() -> Result<(), Box<dyn Error>> {
    let todo =
        r#""type":"tool_execution_start","toolCallId":"toolu_bdrk_01CgGQ4xnAbpH5LUKtKC5XTt""#;
    assert_eq!(at(CHILD, todo)?, Some(OrbState::KernelBoot));
    let booted = r#""type":"wait","wait":null"#;
    assert_eq!(at(CHILD, booted)?, Some(OrbState::Computing));
    Ok(())
}

/// Dies when a step left waiting by a closed app, whose ask nobody holds, keeps the orb
/// listening and its window drawing frames forever.
#[test]
fn a_step_whose_ask_was_lost_rests_the_orb() -> Result<(), Box<dyn Error>> {
    let lines: Vec<&str> = RESUME.lines().collect();
    let waits = lines.get(28).ok_or("no requires_action row")?;
    let second = lines.get(29..34).ok_or("no second connection")?;
    let mut model = Model::default();
    for line in std::iter::once(waits).chain(second) {
        play_line(&mut model, line).map_err(|_| format!("line did not play: {line}"))?;
    }
    let thread = model.wire.threads.values().next().ok_or("no thread")?;
    assert!(thread.lost(), "the recording no longer leaves a step lost");
    assert_eq!(thread.orb(&model.wire), None);
    Ok(())
}
