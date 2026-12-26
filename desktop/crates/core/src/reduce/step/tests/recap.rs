//! The recap on a recorded turn: when it is asked for, what calls it off, and where it shows.

use serde_json::{Value, json};

use super::{Check, address, feed, head, played, rows, run, sent, thread};
use crate::ids::Millis;
use crate::kind::Kind;
use crate::model::Model;
use crate::msg::{Msg, step};
use crate::reduce::step::commands::{CLOSE, OPEN, SLASH, SUGGEST_DROP};
use crate::wire::event::WireEvent;

const THREAD: &str = "01a1de97-bf6c-7514-9fae-b57db1eaa7e1";
const ENDED: u64 = 10_000;
const DUE: u64 = ENDED + 300_000;

/// The recorded turn, shown in a view, ended with `reason`.
fn ended(reason: &str) -> Result<Model, Box<dyn std::error::Error>> {
    let (mut model, _) = played(&head("turn.jsonl", 26)?)?;
    run(&mut model, OPEN, address(Kind::Thread, THREAD)?, None);
    let (_, mut idle) = rows("turn.jsonl")?.into_iter().nth(26).ok_or("no row 26")?;
    let update = &mut idle["params"]["update"];
    assert_eq!(update["stopReason"], "end_turn", "{update}");
    update["stopReason"] = json!(reason);
    feed(&mut model, ENDED, &idle);
    Ok(model)
}

fn asks(frames: Vec<Value>) -> Vec<Value> {
    let recap = |frame: &Value| frame["method"] == "_yi/recap";
    frames.into_iter().filter(recap).collect()
}

fn poll(model: &mut Model, at: u64) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    let effects = step(model, Msg::Wire(WireEvent::Poll { at: Millis(at) }));
    Ok(asks(sent(&effects)?))
}

fn answer(model: &mut Model, frame: &Value, result: Value) {
    let reply = json!({"jsonrpc": "2.0", "id": frame["id"], "result": result});
    step(model, Msg::Wire(WireEvent::Line(reply.to_string())));
}

#[test]
fn a_quiet_thread_is_recapped_at_five_minutes_and_once() -> Check {
    let mut model = ended("end_turn")?;
    assert!(poll(&mut model, DUE - 1)?.is_empty(), "asked at 4:59");
    let frames = poll(&mut model, DUE)?;
    let [frame] = frames.as_slice() else {
        return Err(format!("asked {frames:?}").into());
    };
    assert_eq!(frame["params"], json!({"sessionId": THREAD, "auto": true}));
    answer(
        &mut model,
        frame,
        json!({"text": "Fixed it.", "next": "Ship."}),
    );
    assert!(poll(&mut model, DUE * 3)?.is_empty(), "asked twice");
    let shown = thread(&model, THREAD)?;
    assert_eq!(
        shown.recapped(Millis(0)).ok_or("none")?.summary,
        "Fixed it."
    );
    assert!(
        shown.recapped(Millis(u64::MAX)).is_none(),
        "under a later turn"
    );
    Ok(())
}

#[test]
fn writing_a_closed_view_and_a_stopped_turn_each_call_it_off() -> Check {
    for command in [SUGGEST_DROP, CLOSE] {
        let mut model = ended("end_turn")?;
        run(&mut model, command, address(Kind::Thread, THREAD)?, None);
        assert!(poll(&mut model, DUE)?.is_empty(), "{command:?}");
    }
    for reason in ["cancelled", "max_tokens", "_yi/error"] {
        assert!(poll(&mut ended(reason)?, DUE)?.is_empty(), "{reason}");
    }
    Ok(())
}

/// Dies with a typed `/recap` that says nothing, or an automatic one that nags.
#[test]
fn only_a_typed_recap_says_why_there_is_none() -> Check {
    let mut model = ended("end_turn")?;
    let frames = poll(&mut model, DUE)?;
    let before = thread(&model, THREAD)?.notes.len();
    answer(&mut model, &frames[0], json!({"reason": "no model"}));
    assert_eq!(thread(&model, THREAD)?.notes.len(), before);
    for (result, said) in [
        (json!({"reason": "no model"}), "no recap: no model"),
        (
            json!({}),
            "nothing to recap: no work since your last message",
        ),
    ] {
        let at = address(Kind::Thread, THREAD)?;
        let frames = asks(sent(&run(&mut model, SLASH, at, Some("recap")))?);
        let frame = frames.first().ok_or("/recap asked for nothing")?;
        assert_eq!(frame["params"]["auto"], false);
        answer(&mut model, frame, result);
        let note = thread(&model, THREAD)?.notes.last().ok_or("no note")?;
        assert_eq!((note.text.as_str(), note.asked), (said, true));
    }
    Ok(())
}

#[test]
fn a_stored_recap_shows_when_the_thread_is_read_back() -> Check {
    let mut model = ended("end_turn")?;
    let at = thread(&model, THREAD)?
        .transcript
        .turns()
        .last()
        .ok_or("no turn")?
        .started;
    let entry = serde_json::from_value(json!({
        "type": "custom", "id": "r1", "parentId": null, "seq": 90, "timestamp": at.0 + 1,
        "customType": "recap", "data": {"through": "m9", "summary": "Fixed it."}
    }))?;
    let id = crate::ids::ThreadId::new(THREAD);
    let held = model.wire.threads.get_mut(&id).ok_or("no thread")?;
    held.commit(vec![crate::wire::frame::Kept::Known(entry)]);
    assert_eq!(held.recapped(at).ok_or("no recap")?.summary, "Fixed it.");
    Ok(())
}
