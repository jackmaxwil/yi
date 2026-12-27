//! The next-prompt suggestion on a recorded turn: when it is asked for, and what each answer
//! leaves for the composer.

use serde_json::{Value, json};

use super::{Check, address, feed, head, played, recording, rows, run, sent, thread};
use crate::ids::Millis;
use crate::kind::Kind;
use crate::model::Model;
use crate::msg::{Msg, step};
use crate::reduce::step::commands::{OPEN, PROMPT, SUGGEST_DROP};
use crate::reduce::step::suggest::Suggestion;
use crate::wire::event::WireEvent;

const THREAD: &str = "01a1de97-bf6c-7514-9fae-b57db1eaa7e1";
/// When the recording's turn ends.
const ENDED: u64 = 10_000;

/// The recording's `_yi/config` row with the suggester a configured server adds.
fn config() -> Result<Value, Box<dyn std::error::Error>> {
    let (_, mut frame) = rows("turn.jsonl")?.into_iter().nth(7).ok_or("no row 7")?;
    let update = &mut frame["params"]["update"];
    update["suggester"] = Value::Bool(true);
    Ok(frame)
}

/// The recorded turn, shown in a view, up to its last frame: the state going idle.
fn running() -> Result<Model, Box<dyn std::error::Error>> {
    let (mut model, _) = played(&head("turn.jsonl", 26)?)?;
    feed(&mut model, 1_000, &config()?);
    run(&mut model, OPEN, address(Kind::Thread, THREAD)?, None);
    Ok(model)
}

fn ended() -> Result<Model, Box<dyn std::error::Error>> {
    let mut model = running()?;
    let (_, idle) = rows("turn.jsonl")?.into_iter().nth(26).ok_or("no row 26")?;
    feed(&mut model, ENDED, &idle);
    Ok(model)
}

/// The `_yi/suggest` frames a poll at `at` sends.
fn poll(model: &mut Model, at: u64) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    let effects = step(model, Msg::Wire(WireEvent::Poll { at: Millis(at) }));
    let frames = sent(&effects)?;
    Ok(frames
        .into_iter()
        .filter(|f| f["method"] == "_yi/suggest")
        .collect())
}

fn answer(model: &mut Model, frame: &Value, result: Value) {
    let reply = json!({"jsonrpc": "2.0", "id": frame["id"], "result": result});
    step(model, Msg::Wire(WireEvent::Line(reply.to_string())));
}

#[test]
fn a_finished_turn_asks_for_a_next_prompt_after_the_pause_and_shows_it() -> Check {
    let mut model = ended()?;
    let id = THREAD;
    assert_eq!(
        thread(&model, id)?.suggestion,
        Suggestion::Armed(Millis(ENDED + 2_000))
    );
    assert!(
        poll(&mut model, ENDED + 1_000)?.is_empty(),
        "the pause is not over"
    );
    let asked = poll(&mut model, ENDED + 2_000)?;
    let [frame] = asked.as_slice() else {
        return Err(format!("one ask, not {asked:?}").into());
    };
    assert_eq!(frame["params"], json!({"sessionId": id}));
    assert!(poll(&mut model, ENDED + 9_000)?.is_empty(), "asked once");
    // The daemon's answer, as `crates/console/src/app/suggest.rs` reads it.
    answer(&mut model, frame, json!({"text": "Run the tests"}));
    let shown = Suggestion::Showing("Run the tests".to_owned());
    assert_eq!(thread(&model, id)?.suggestion, shown);
    run(
        &mut model,
        PROMPT,
        address(Kind::Thread, id)?,
        Some("Run the tests"),
    );
    assert_eq!(
        thread(&model, id)?.suggestion,
        Suggestion::Quiet,
        "sent, it is gone"
    );
    Ok(())
}

#[test]
fn a_dropped_or_refused_suggestion_shows_nothing_and_says_why_once() -> Check {
    let mut model = ended()?;
    run(
        &mut model,
        SUGGEST_DROP,
        address(Kind::Thread, THREAD)?,
        None,
    );
    assert!(
        poll(&mut model, ENDED + 2_000)?.is_empty(),
        "the person typed first"
    );
    let mut model = ended()?;
    let reason = "no suggester model is configured";
    let (_, running) = rows("turn.jsonl")?.into_iter().nth(9).ok_or("no row 9")?;
    let (_, idle) = rows("turn.jsonl")?.into_iter().nth(26).ok_or("no row 26")?;
    for turn in 0..2_u64 {
        let ended = ENDED + turn * 10_000;
        feed(&mut model, ended - 500, &running);
        feed(&mut model, ended, &idle);
        let asked = poll(&mut model, ended + 2_000)?;
        let frame = asked.first().ok_or("no ask")?;
        answer(&mut model, frame, json!({"reason": reason}));
        let thread = thread(&model, THREAD)?;
        assert_eq!(thread.suggestion, Suggestion::Quiet, "turn {turn}");
        let said: Vec<&str> = thread.notes.iter().map(|n| n.text.as_str()).collect();
        assert_eq!(
            said,
            [format!("no next-prompt suggestion: {reason}")],
            "turn {turn}"
        );
    }
    Ok(())
}

#[test]
fn a_thread_without_a_suggester_asks_for_nothing() -> Check {
    let (mut model, _) = played(&recording("turn.jsonl")?)?;
    run(&mut model, OPEN, address(Kind::Thread, THREAD)?, None);
    assert_eq!(thread(&model, THREAD)?.suggestion, Suggestion::Quiet);
    assert!(poll(&mut model, 60_000)?.is_empty());
    Ok(())
}
