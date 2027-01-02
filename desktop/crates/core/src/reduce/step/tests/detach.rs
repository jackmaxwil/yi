//! A thread left alone is let go by the server and freed here, and comes whole again.

use serde_json::{Value, json};

use super::{Check, address, feed, run, said, sent, thread, update};
use crate::ids::Millis;
use crate::kind::Kind;
use crate::model::Model;
use crate::msg::{Msg, step};
use crate::reduce::state::Asked;
use crate::reduce::step::commands::{CLOSE, OPEN};
use crate::reduce::step::detach::LEFT;
use crate::wire::event::WireEvent;

const DETACH: &str = "_yi/detach";

/// A model whose link is up, with `threads` threads opened and read, and all but the first left.
fn left(threads: usize) -> Result<Model, Box<dyn std::error::Error>> {
    let mut model = Model::default();
    let (at, server) = (Millis(1), "1.0.0".to_owned());
    let latency = None;
    step(
        &mut model,
        Msg::Wire(WireEvent::Up {
            at,
            server,
            latency,
        }),
    );
    for n in 0..threads {
        let id = format!("s{n}");
        let asked = sent(&run(&mut model, OPEN, address(Kind::Thread, &id)?, None))?;
        let entry = json!({"type": "message", "id": format!("e{n}"), "parentId": null,
            "seq": 1, "timestamp": 1,
            "message": {"role": "user", "content": [{"type": "text", "text": format!("hello {n}")}],
                "timestamp": 1}});
        let replay = json!({"sessionUpdate": "_yi/replay", "from": 0, "entries": [entry],
            "leaf": format!("e{n}")});
        feed(&mut model, 2, &update(&id, replay));
        for frame in asked {
            let done = json!({"jsonrpc": "2.0", "id": frame["id"], "result": {}});
            feed(&mut model, 2, &done);
        }
        if n > 0 {
            run(&mut model, CLOSE, address(Kind::Thread, &id)?, None);
        }
    }
    Ok(model)
}

fn poll(model: &mut Model, at: u64) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    step(model, Msg::Tick(Millis(at)));
    let polled = step(model, Msg::Wire(WireEvent::Poll { at: Millis(at) }));
    let asked = sent(&polled)?.into_iter();
    Ok(asked.filter(|frame| frame["method"] == DETACH).collect())
}

#[test]
fn threads_left_for_ten_minutes_are_let_go_and_come_whole_when_opened() -> Check {
    let mut model = left(20)?;
    feed(
        &mut model,
        3,
        &update(
            "s7",
            json!({"sessionUpdate": "state_update", "state": "running"}),
        ),
    );
    assert!(poll(&mut model, 60_000)?.is_empty(), "left for a minute");
    let over = LEFT.0 + 10;
    let asked = poll(&mut model, over)?;
    let mut told: Vec<&str> = asked
        .iter()
        .filter_map(|frame| frame["params"]["sessionId"].as_str())
        .collect();
    told.sort_unstable();
    assert_eq!(
        told.len(),
        18,
        "the shown one and the running one stay: {told:?}"
    );
    assert!(!told.contains(&"s0") && !told.contains(&"s7"), "{told:?}");
    assert!(poll(&mut model, over + 10)?.is_empty(), "asked twice");
    for frame in &asked {
        let done = json!({"jsonrpc": "2.0", "id": frame["id"], "result": {}});
        feed(&mut model, over + 20, &done);
    }
    let held = |model: &Model| {
        let threads = model.wire.threads.values();
        threads
            .filter(|t| !t.transcript.messages.is_empty())
            .count()
    };
    assert_eq!(held(&model), 2, "a thread let go keeps no copy");
    assert!(poll(&mut model, over + LEFT.0)?.is_empty(), "let go twice");
    let opened = sent(&run(&mut model, OPEN, address(Kind::Thread, "s3")?, None))?;
    assert_eq!(opened[0]["method"], "session/resume");
    assert_eq!(opened[0]["params"]["replayFrom"], 0);
    Ok(())
}

#[test]
fn a_server_without_detach_is_asked_once_and_keeps_every_thread() -> Check {
    let mut model = left(3)?;
    let over = LEFT.0 + 10;
    for frame in poll(&mut model, over)? {
        let old = json!({"jsonrpc": "2.0", "id": frame["id"],
            "error": {"code": -32601, "message": "method not found"}});
        feed(&mut model, over, &old);
    }
    assert!(poll(&mut model, over + LEFT.0)?.is_empty(), "asked again");
    assert_eq!(said(&thread(&model, "s1")?.transcript), ["user: 1"]);
    let mut told = model.wire.failures.iter();
    assert!(
        !told.any(|failure| matches!(failure.asked, Asked::Detach(_))),
        "told as a failure"
    );
    Ok(())
}

/// Dies with a server that no longer knows a session asked about it at every poll for ever.
#[test]
fn a_refused_detach_is_asked_once_and_one_of_no_such_verb_is_not_forgotten() -> Check {
    let refuse = |model: &mut Model, frame: &Value, code: i64| {
        let why = json!({"code": code, "message": "no"});
        let no = json!({"jsonrpc": "2.0", "id": frame["id"], "error": why});
        feed(model, LEFT.0 + 10, &no);
    };
    let mut model = left(3)?;
    let asked = poll(&mut model, LEFT.0 + 10)?;
    assert_eq!(asked.len(), 2);
    refuse(&mut model, &asked[0], -32602);
    refuse(&mut model, &asked[1], -32603);
    let again = poll(&mut model, LEFT.0 * 2)?;
    assert!(again.is_empty(), "asked again: {again:?}");
    let opened = sent(&run(&mut model, OPEN, address(Kind::Thread, "s1")?, None))?;
    assert_eq!(opened[0]["method"], "session/resume");

    let mut model = left(3)?;
    let asked = poll(&mut model, LEFT.0 + 10)?;
    refuse(&mut model, &asked[0], -32601);
    refuse(&mut model, &asked[1], -32603);
    assert!(model.wire.undetached, "the second refusal undid the first");
    Ok(())
}
