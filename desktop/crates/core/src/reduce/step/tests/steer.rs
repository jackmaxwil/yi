//! Words typed into a running turn: until the turn shows them they can be taken back, and a Stop
//! keeps them.

use serde_json::{Value, json};

use super::commands::{replayed, stored};
use super::{Check, address, feed, head, played, run, sent, thread, update};
use crate::address::thing::Thing;
use crate::address::uri::Address;
use crate::ids::{CommandId, Millis, ThreadId};
use crate::kind::Kind;
use crate::model::Model;
use crate::msg::{Msg, step};
use crate::reduce::step::commands::{CANCEL, OPEN, PROMPT, SEND_QUEUED, STEER, TAKE_BACK, UNQUEUE};
use crate::wire::event::WireEvent;

const TURN: &str = "01a1de97-bf6c-7514-9fae-b57db1eaa7e1";
const WORDS: &str = "größer, bitte 🙂";
const NEXT: &str = "und die Doku";

/// The recorded turn after the server took its prompt: it runs.
fn running() -> Result<Model, Box<dyn std::error::Error>> {
    Ok(played(&head("turn.jsonl", 14)?)?.0)
}

fn asks(
    model: &mut Model,
    command: CommandId,
    text: Option<&str>,
) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    sent(&run(model, command, address(Kind::Thread, TURN)?, text))
}

fn queued(model: &Model) -> Vec<&str> {
    model.wire.queued(&ThreadId::new(TURN)).collect()
}

fn recallable(model: &Model) -> Vec<&str> {
    let waiting = model.wire.recallable(&ThreadId::new(TURN)).into_iter();
    waiting.map(|(words, _)| words).collect()
}

/// The server's answer to `asked`: a refusal when it says why.
fn answers(
    model: &mut Model,
    asked: &Value,
    why: Option<&str>,
) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    let mut reply = json!({"jsonrpc": "2.0", "id": asked["id"]});
    match why {
        Some(why) => reply["error"] = json!({"code": -32000, "message": why}),
        None => reply["result"] = json!({}),
    }
    sent(&feed(model, 8, &reply))
}

fn ends(model: &mut Model) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    let idle = json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn"});
    sent(&feed(model, 9, &update(TURN, idle)))
}

fn methods(frames: &[Value]) -> Vec<&str> {
    frames
        .iter()
        .filter_map(|frame| frame["method"].as_str())
        .collect()
}

#[test]
fn words_typed_into_a_turn_wait_until_the_turn_shows_them() -> Check {
    let mut model = running()?;
    let frames = asks(&mut model, STEER, Some(WORDS))?;
    assert_eq!(methods(&frames), ["_yi/steer"]);
    assert_eq!(
        frames[0]["params"],
        json!({"sessionId": TURN, "text": WORDS})
    );
    assert_eq!(queued(&model), [WORDS]);
    assert_eq!(answers(&mut model, &frames[0], None)?, [Value::Null; 0]);
    assert_eq!(queued(&model), [WORDS], "taken is not read");
    let seq = match thread(&model, TURN)?.sync {
        crate::wire::replay::Sync::Live(last) => last.map_or(0, |last| last + 1),
        _ => return Err("the thread is not followed".into()),
    };
    let message = json!({"role": "user", "content": WORDS, "timestamp": 1, "attribution": "user"});
    let shown = json!({"sessionUpdate": "_yi/event", "seq": seq,
        "event": {"type": "message_start", "message": message}});
    feed(&mut model, 8, &update(TURN, shown));
    assert_eq!(queued(&model), [""; 0]);
    assert_eq!(ends(&mut model)?, [Value::Null; 0], "it is not sent twice");
    assert!(!model.wire.busy(&ThreadId::new(TURN)));
    Ok(())
}

#[test]
fn a_server_that_takes_no_words_into_a_turn_gets_them_as_the_next_prompt() -> Check {
    let mut model = running()?;
    let frames = asks(&mut model, STEER, Some(WORDS))?;
    answers(&mut model, &frames[0], Some("unknown method _yi/steer"))?;
    assert_eq!(queued(&model), [WORDS]);
    let next = ends(&mut model)?;
    assert_eq!(methods(&next), ["session/prompt"]);
    assert_eq!(next[0]["params"]["prompt"][0]["text"], WORDS);
    Ok(())
}

/// Incident: words Yi held past a Stop were never answered. They come back before the Stop.
#[test]
fn a_stop_takes_unread_words_back_and_keeps_them_for_the_person() -> Check {
    let mut model = running()?;
    let to = ThreadId::new(TURN);
    for words in [WORDS, NEXT] {
        asks(&mut model, STEER, Some(words))?;
    }
    let frames = asks(&mut model, CANCEL, None)?;
    assert_eq!(
        methods(&frames),
        ["_yi/unsteer", "_yi/unsteer", "session/cancel"]
    );
    assert_eq!(frames[0]["params"]["text"], WORDS);
    // The turn had read the first one before the Stop came.
    answers(
        &mut model,
        &frames[0],
        Some("größer, bitte 🙂 already reached the model"),
    )?;
    answers(&mut model, &frames[1], None)?;
    assert_eq!(ends(&mut model)?, [Value::Null; 0], "nothing goes unasked");
    assert_eq!(queued(&model), [NEXT]);
    assert!(model.wire.holds(&to));
    let sent = asks(&mut model, SEND_QUEUED, None)?;
    assert_eq!(methods(&sent), ["session/prompt"]);
    assert_eq!(sent[0]["params"]["prompt"][0]["text"], NEXT);
    Ok(())
}

#[test]
fn words_taken_back_are_the_boxs_once_the_server_gave_them_up() -> Check {
    let mut model = running()?;
    asks(&mut model, STEER, Some(WORDS))?;
    let frames = asks(&mut model, TAKE_BACK, Some(WORDS))?;
    assert_eq!(methods(&frames), ["_yi/unsteer"]);
    assert_eq!(
        thread(&model, TURN)?.prefill,
        None,
        "the turn may still read them"
    );
    assert_eq!(recallable(&model), [""; 0], "they are asked for once");
    answers(&mut model, &frames[0], None)?;
    assert_eq!(thread(&model, TURN)?.prefill.as_deref(), Some(WORDS));
    assert_eq!(queued(&model), [""; 0]);

    asks(&mut model, STEER, Some(NEXT))?;
    let ticket = model.wire.ticket();
    let frames = asks(&mut model, UNQUEUE, Some(NEXT))?;
    answers(
        &mut model,
        &frames[0],
        Some("und die Doku already reached the model"),
    )?;
    assert!(model.wire.failed(&ticket).is_some(), "the person is told");
    assert_eq!(queued(&model), [""; 0], "it waits no longer");
    assert_eq!(thread(&model, TURN)?.prefill.as_deref(), Some(WORDS));
    Ok(())
}

#[test]
fn a_prompt_not_sent_yet_is_taken_back_with_what_was_attached() -> Check {
    let mut model = running()?;
    let to = ThreadId::new(TURN);
    model.attached.things.push(Thing {
        label: "über.rs".to_owned(),
        address: Address::new(Kind::File, "src/über.rs")?,
        excerpt: None,
        image: None,
    });
    assert_eq!(asks(&mut model, PROMPT, Some(WORDS))?, [Value::Null; 0]);
    asks(&mut model, PROMPT, Some(NEXT))?;
    let waiting = model.wire.recallable(&to);
    let things: Vec<usize> = waiting.iter().map(|(_, things)| things.len()).collect();
    assert_eq!(things, [1, 1]);
    assert_eq!(asks(&mut model, UNQUEUE, Some(NEXT))?, [Value::Null; 0]);
    assert_eq!(thread(&model, TURN)?.prefill, None);
    asks(&mut model, TAKE_BACK, Some(WORDS))?;
    assert_eq!(thread(&model, TURN)?.prefill.as_deref(), Some(WORDS));
    assert_eq!(ends(&mut model)?, [Value::Null; 0], "neither is sent");
    Ok(())
}

/// With the last held prompt removed the next one typed must not be held for a Stop long over.
#[test]
fn a_stop_is_over_once_nothing_it_kept_is_left() -> Check {
    let mut model = running()?;
    asks(&mut model, PROMPT, Some(WORDS))?;
    asks(&mut model, CANCEL, None)?;
    asks(&mut model, UNQUEUE, Some(WORDS))?;
    feed(
        &mut model,
        8,
        &update(
            TURN,
            json!({"sessionUpdate": "state_update", "state": "running"}),
        ),
    );
    asks(&mut model, PROMPT, Some(NEXT))?;
    assert!(!model.wire.holds(&ThreadId::new(TURN)));
    assert_eq!(methods(&ends(&mut model)?), ["session/prompt"]);
    Ok(())
}

/// Dies with Return pressed as the turn ends: Yi took the words, held them unread until the next
/// prompt, and nothing on screen would ever answer them.
#[test]
fn words_that_reach_a_turn_as_it_ends_go_once_each_in_order() -> Check {
    let mut model = running()?;
    let first = asks(&mut model, STEER, Some(WORDS))?;
    let second = asks(&mut model, STEER, Some(NEXT))?;
    let none: [Value; 0] = [];
    assert_eq!(ends(&mut model)?, none, "the server has not answered");
    assert_eq!(answers(&mut model, &first[0], None)?, none, "nor for both");
    let back = answers(&mut model, &second[0], None)?;
    assert_eq!(methods(&back), ["_yi/unsteer", "_yi/unsteer"]);
    assert_eq!(queued(&model), [WORDS, NEXT]);
    assert_eq!(answers(&mut model, &back[0], None)?, none, "one is owed");
    let sent = answers(&mut model, &back[1], None)?;
    assert_eq!(methods(&sent), ["session/prompt"]);
    assert_eq!(sent[0]["params"]["prompt"][0]["text"], WORDS);
    assert_eq!(queued(&model), [WORDS, NEXT]);
    Ok(())
}

/// The next turn reads the words before they are asked back, or a server that started over has
/// lost them: what is stored tells the two apart, so they are neither doubled nor lost.
#[test]
fn words_gone_from_the_server_are_the_boxs_only_if_they_were_never_said() -> Check {
    for said in [true, false] {
        let mut model = running()?;
        asks(&mut model, OPEN, None)?;
        let steer = asks(&mut model, STEER, Some(WORDS))?;
        answers(&mut model, &steer[0], None)?;
        let back = ends(&mut model)?;
        assert_eq!(methods(&back), ["_yi/unsteer"]);
        let why = Some("größer, bitte 🙂 already reached the model");
        assert_eq!(answers(&mut model, &back[0], why)?, [Value::Null; 0]);
        assert_eq!(queued(&model), [WORDS], "until it is known");
        let at = Millis(10);
        let asked = sent(&step(&mut model, Msg::Wire(WireEvent::Poll { at })))?;
        assert!(methods(&asked).contains(&"session/resume"), "{asked:?}");
        let entry = stored("01a1de97-ffff-7000-8000-00000000000a", WORDS)?;
        let more = if said { vec![entry] } else { Vec::new() };
        assert_eq!(
            sent(&feed(&mut model, 11, &replayed(more)?))?,
            [Value::Null; 0]
        );
        assert_eq!(queued(&model), [""; 0]);
        let prefill = thread(&model, TURN)?.prefill.as_deref();
        assert_eq!(prefill, (!said).then_some(WORDS), "said: {said}");
    }
    Ok(())
}

/// Yi took words into a turn before it could give them back: Edit there says so and they wait on.
#[test]
fn words_an_older_server_cannot_give_back_still_wait() -> Check {
    let mut model = running()?;
    asks(&mut model, STEER, Some(WORDS))?;
    let ticket = model.wire.ticket();
    let frames = asks(&mut model, TAKE_BACK, Some(WORDS))?;
    let error = json!({"code": -32601, "message": "method not found"});
    let reply = json!({"jsonrpc": "2.0", "id": frames[0]["id"], "error": error});
    feed(&mut model, 8, &reply);
    assert!(model.wire.failed(&ticket).is_some());
    assert_eq!(queued(&model), [WORDS]);
    assert_eq!(thread(&model, TURN)?.prefill, None);
    Ok(())
}
