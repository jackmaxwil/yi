//! A far host resumed from the cursor after a gap, and offline asking nothing.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::{
    Check, address, entries, feed, head, played, recording, rows, run, said, sent, thread, update,
};
use crate::command::table::Target;
use crate::ids::{Millis, ThreadId};
use crate::kind::Kind;
use crate::model::Model;
use crate::msg::{Effect, Msg, step};
use crate::reduce::step::commands::{ALLOW, OPEN, PROMPT};
use crate::wire::event::{Down, WireEvent};

/// Four connections to `yi serve`: a turn, a resume from 0 and a second turn, a resume from
/// that resume's `replayedTo`, and a whole resume. Written by `tools/fixtures/resume_cursor.py`.
const NAME: &str = "resume-cursor.jsonl";
const SESSION: &str = "01a25c88-55a7-7d41-ad8a-39f33a956b5d";
/// Ten minutes and a moment, in the app's milliseconds.
const LATER: u64 = 600_001;

/// The app after the recording's first `kept` rows, joined to a far host that then went away
/// while a view showed the session.
fn gone_quiet(kept: usize) -> Result<Model, Box<dyn std::error::Error>> {
    let mut model = played(&head(NAME, kept)?)?.0;
    model.wire.far = Some("studio".to_owned());
    let why = Down::Closed("the phone slept".to_owned());
    step(
        &mut model,
        Msg::Wire(WireEvent::Down { at: Millis(1), why }),
    );
    run(&mut model, OPEN, address(Kind::Thread, SESSION)?, None);
    Ok(model)
}

fn back(model: &mut Model) -> Vec<Effect> {
    let server = "0.1299.0".to_owned();
    let up = WireEvent::Up {
        at: Millis(LATER),
        server,
        latency: None,
    };
    step(model, Msg::Wire(up))
}

/// The session as the fourth connection's whole replay gave it to an app that held nothing.
fn whole() -> Result<Model, Box<dyn std::error::Error>> {
    let text = recording(NAME)?;
    let last: Vec<&str> = text.lines().skip(54).collect();
    Ok(played(&last.join("\n"))?.0)
}

/// Resumes from the cursor as the third connection did, and plays that connection's replay.
fn resumed(mut model: Model) -> Result<Model, Box<dyn std::error::Error>> {
    let asked: Vec<Value> = sent(&back(&mut model))?
        .into_iter()
        .filter(|frame| frame["method"] == "session/resume")
        .map(|frame| frame["params"]["replayFrom"].clone())
        .collect();
    let recorded = rows(NAME)?;
    let (_, third) = recorded.get(51).ok_or("no row 52")?;
    assert_eq!(
        asked,
        [third["params"]["replayFrom"].clone()],
        "not from the cursor"
    );
    let (_, replay) = recorded.get(52).ok_or("no row 53")?;
    feed(&mut model, LATER, replay);
    Ok(model)
}

fn same_as_whole(model: &Model) -> Check {
    let reference = whole()?;
    let (got, want) = (thread(model, SESSION)?, thread(&reference, SESSION)?);
    assert_eq!(said(&got.transcript), said(&want.transcript));
    let ids = entries(&got.transcript);
    assert_eq!(ids, entries(&want.transcript));
    let once: BTreeSet<&&str> = ids.iter().collect();
    assert_eq!(once.len(), ids.len(), "an entry shows twice");
    Ok(())
}

#[test]
fn after_a_gap_a_far_host_is_asked_from_the_cursor_and_each_entry_shows_once() -> Check {
    // Rows 1 to 49: both turns seen, the second's entries live, then the session closed.
    same_as_whole(&resumed(gone_quiet(49)?)?)
}

#[test]
fn a_reply_cut_off_mid_stream_is_replaced_by_the_one_stored() -> Check {
    // Row 42 starts the second reply; the link falls before it ends or is stored.
    same_as_whole(&resumed(gone_quiet(42)?)?)
}

#[test]
fn offline_from_a_far_host_nothing_is_asked_and_no_answer_waits_to_be_sent() -> Check {
    // Rows 1 to 29 of `approval-allow.jsonl`: a bash call's ask waits.
    let mut model = played(&head("approval-allow.jsonl", 29)?)?.0;
    let thread_id = "01a1de97-c166-7d2e-9ca8-5dee496589e1";
    model.wire.far = Some("studio".to_owned());
    let why = Down::Closed("no route to host".to_owned());
    step(
        &mut model,
        Msg::Wire(WireEvent::Down { at: Millis(1), why }),
    );
    assert!(model.wire.offline());
    let typed = run(
        &mut model,
        PROMPT,
        address(Kind::Thread, thread_id)?,
        Some("go on"),
    );
    let allowed = run(&mut model, ALLOW, Target::App, None);
    assert!(
        typed.is_empty() && allowed.is_empty(),
        "asked while offline"
    );
    let queued = model.wire.queued(&ThreadId::new(thread_id)).count();
    assert_eq!(queued, 0, "a prompt waits to be sent late");
    let on_return = sent(&back(&mut model))?;
    assert!(on_return.is_empty(), "sent late: {on_return:?}");
    Ok(())
}

#[test]
fn an_answer_a_far_link_lost_is_not_sent_again_when_it_returns() -> Check {
    let mut model = played(&head("approval-allow.jsonl", 29)?)?.0;
    model.wire.far = Some("studio".to_owned());
    let answered = sent(&run(&mut model, ALLOW, Target::App, None))?;
    assert_eq!(answered.len(), 1, "the answer went out while up");
    let why = Down::Closed("no route to host".to_owned());
    step(
        &mut model,
        Msg::Wire(WireEvent::Down { at: Millis(1), why }),
    );
    // The daemon asks a client that attaches again; the old answer may meet a settled ask.
    let on_return = sent(&back(&mut model))?;
    assert!(on_return.is_empty(), "sent late: {on_return:?}");
    Ok(())
}

#[test]
fn a_prompt_queued_before_a_far_link_fell_goes_back_to_the_composer() -> Check {
    // Rows 1 to 29 of `approval-allow.jsonl`: the turn waits on an ask, so a prompt queues.
    let mut model = played(&head("approval-allow.jsonl", 29)?)?.0;
    let thread_id = "01a1de97-c166-7d2e-9ca8-5dee496589e1";
    model.wire.far = Some("studio".to_owned());
    let aimed = address(Kind::Thread, thread_id)?;
    assert!(run(&mut model, PROMPT, aimed, Some("then this")).is_empty());
    let why = Down::Closed("no route to host".to_owned());
    step(
        &mut model,
        Msg::Wire(WireEvent::Down { at: Millis(1), why }),
    );
    back(&mut model);
    // The turn the gap hid ends: a queued prompt would go now, before the replay shows why.
    let idle = json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn"});
    let after = sent(&feed(&mut model, LATER, &update(thread_id, idle)))?;
    let prompts: Vec<&Value> = after
        .iter()
        .filter(|f| f["method"] == "session/prompt")
        .collect();
    assert!(prompts.is_empty(), "sent late: {prompts:?}");
    let kept = thread(&model, thread_id)?.prefill.as_deref();
    assert_eq!(kept, Some("then this"), "the words were lost");
    Ok(())
}
