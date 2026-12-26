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

/// The second reply's stream, one event after its start and first words.
fn streams(model: &mut Model, seq: u64, event: &Value) {
    let event = json!({"type": "message_update", "assistantMessageEvent": event});
    let told = json!({"sessionUpdate": "_yi/event", "seq": seq, "event": event});
    feed(model, LATER, &update(SESSION, told));
}

/// The whole replay's entries `range`, its leaf named by the frame that is the last.
fn part(range: std::ops::Range<usize>, last: bool) -> Result<Value, Box<dyn std::error::Error>> {
    let recorded = rows(NAME)?;
    let mut frame = recorded.get(57).ok_or("no row 58")?.1.clone();
    let update = &mut frame["params"]["update"];
    let entries = update["entries"].as_array().ok_or("no entries")?;
    let entries = entries.get(range.clone()).ok_or("fewer entries")?.to_vec();
    (update["from"], update["entries"]) = (range.start.into(), entries.into());
    if last {
        update["leafId"] = update["entries"][range.len() - 1]["id"].clone();
    } else {
        (update["leafId"], update["stats"]) = (Value::Null, Value::Null);
    }
    Ok(frame)
}

/// Dies with the reply gone until its end, half a minute on: a session read again while a turn
/// runs brings what is stored, which the reply being written is not.
#[test]
fn a_reply_being_written_stays_while_the_session_is_read_again() -> Check {
    const WORDS: &str = "Größe: sieben";
    // The second prompt is stored as entry 9 of the whole replay, its reply as entry 11.
    let parts: [&[(usize, usize)]; 3] = [&[(0, 11)], &[(0, 4), (4, 11)], &[(8, 11)]];
    for frames in parts {
        let mut model = played(&head(NAME, 42)?)?.0;
        model.wire.far = Some("studio".to_owned());
        run(&mut model, OPEN, address(Kind::Thread, SESSION)?, None);
        streams(
            &mut model,
            16,
            &json!({"type": "text_start", "contentIndex": 0}),
        );
        let delta = json!({"type": "text_delta", "contentIndex": 0, "delta": WORDS});
        streams(&mut model, 17, &delta);
        let before = said(&thread(&model, SESSION)?.transcript);
        assert!(before.last().is_some_and(|reply| reply.contains(WORDS)));
        let why = Down::Closed("the phone slept".to_owned());
        let at = Millis(LATER);
        step(&mut model, Msg::Wire(WireEvent::Down { at, why }));
        back(&mut model);
        for (n, &(from, to)) in frames.iter().enumerate() {
            let last = n + 1 == frames.len();
            feed(&mut model, LATER, &part(from..to, last)?);
            let shown = said(&thread(&model, SESSION)?.transcript);
            assert_eq!(shown.last(), before.last(), "to {to}");
            if last {
                assert_eq!(shown, before, "{frames:?}");
            }
        }
        // What was missed is not known, so later words are not joined to those shown.
        streams(
            &mut model,
            30,
            &json!({"type": "text_delta", "contentIndex": 0, "delta": "!"}),
        );
        assert_eq!(said(&thread(&model, SESSION)?.transcript), before);
        // Its end was missed too, and the entry stored for it is the one that shows.
        let mut ended = model.clone();
        feed(&mut ended, LATER, &part(11..12, true)?);
        assert_eq!(
            said(&thread(&ended, SESSION)?.transcript),
            said(&thread(&whole()?, SESSION)?.transcript)
        );
        // The host died with the reply, so the next prompt comes with no end before it.
        let mut next = model.clone();
        let prompt =
            json!({"role": "user", "content": "weiter", "timestamp": 0, "attribution": "user"});
        let starts = json!({"type": "message_start", "message": prompt});
        let told = json!({"sessionUpdate": "_yi/event", "seq": 31, "event": starts});
        feed(&mut next, LATER, &update(SESSION, told));
        let after = said(&thread(&next, SESSION)?.transcript);
        assert_eq!(after.last().map(String::as_str), Some("user: weiter"));
        assert_eq!(after.len(), before.len(), "the half reply went: {after:?}");
        // A turn that ends with nothing stored leaves no reply open.
        let idle = json!({"sessionUpdate": "state_update", "state": "idle"});
        feed(&mut model, LATER, &update(SESSION, idle));
        assert_eq!(
            said(&thread(&model, SESSION)?.transcript).len(),
            before.len() - 1
        );
    }
    Ok(())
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
