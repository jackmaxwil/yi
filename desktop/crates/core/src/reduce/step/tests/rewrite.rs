//! The draft rewrite on a recorded thread: what is asked of the server, and what its answers
//! leave for the composer.

use serde_json::{Value, json};

use super::{Check, address, feed, head, played, rows, run, sent, thread};
use crate::kind::Kind;
use crate::model::Model;
use crate::msg::{Msg, step};
use crate::reduce::step::commands::REWRITE;
use crate::reduce::step::rewrite::Rewritten;
use crate::reduce::threads::RewriteLength;
use crate::wire::event::WireEvent;

const THREAD: &str = "01a1de97-bf6c-7514-9fae-b57db1eaa7e1";

/// The recorded thread, its `_yi/config` row carrying the rewriter a configured server names.
fn configured() -> Result<Model, Box<dyn std::error::Error>> {
    let (mut model, _) = played(&head("turn.jsonl", 26)?)?;
    let (_, mut frame) = rows("turn.jsonl")?.into_iter().nth(7).ok_or("no row 7")?;
    frame["params"]["update"]["rewriter"] = Value::from("medium");
    feed(&mut model, 1_000, &frame);
    Ok(model)
}

fn answer(model: &mut Model, frame: &Value, result: Value) {
    let reply = json!({"jsonrpc": "2.0", "id": frame["id"], "result": result});
    step(model, Msg::Wire(WireEvent::Line(reply.to_string())));
}

#[test]
fn a_rewrite_asks_with_the_draft_and_length_and_keeps_the_answer_for_that_draft() -> Check {
    let mut model = configured()?;
    assert_eq!(
        thread(&model, THREAD)?.rewriter,
        Some(RewriteLength::Medium)
    );
    let target = address(Kind::Thread, THREAD)?;
    let frames = sent(&run(
        &mut model,
        REWRITE,
        target.clone(),
        Some("short fix it"),
    ))?;
    let [frame] = frames.as_slice() else {
        return Err(format!("one frame, not {frames:?}").into());
    };
    // What `crates/types/tests/fixtures/acp/methods/rewrite-v1.jsonl` recorded a client sending.
    assert_eq!(frame["method"], "_yi/rewrite");
    let want = json!({"sessionId": THREAD, "draft": "fix it", "length": "short"});
    assert_eq!(frame["params"], want);
    answer(
        &mut model,
        frame,
        json!({"reason": "no rewriter model is configured"}),
    );
    let refused = Rewritten {
        draft: "fix it".to_owned(),
        outcome: Err("no rewriter model is configured".to_owned()),
    };
    assert_eq!(thread(&model, THREAD)?.rewritten.as_ref(), Some(&refused));
    let frames = sent(&run(
        &mut model,
        REWRITE,
        target.clone(),
        Some("long fix it"),
    ))?;
    assert_eq!(
        thread(&model, THREAD)?.rewritten,
        None,
        "a new ask clears the old answer"
    );
    let frame = frames.first().ok_or("no frame")?;
    answer(
        &mut model,
        frame,
        json!({"text": "Fix the failing upload test."}),
    );
    let outcome = thread(&model, THREAD)?
        .rewritten
        .as_ref()
        .map(|r| r.outcome.clone());
    assert_eq!(outcome, Some(Ok("Fix the failing upload test.".to_owned())));
    assert!(
        sent(&run(&mut model, REWRITE, target, Some("huge fix it")))?.is_empty(),
        "a length Yi refuses is not sent"
    );
    Ok(())
}

#[test]
fn a_length_pick_tells_the_server_and_an_unchanged_config_keeps_the_off_pick() -> Check {
    use crate::ids::ThreadId;
    use crate::reduce::step::commands::REWRITE_LENGTH;
    let mut model = configured()?;
    let target = address(Kind::Thread, THREAD)?;
    let frames = sent(&run(
        &mut model,
        REWRITE_LENGTH,
        target.clone(),
        Some("long"),
    ))?;
    let [frame] = frames.as_slice() else {
        return Err(format!("one frame, not {frames:?}").into());
    };
    assert_eq!(frame["method"], "_yi/rewrite_length");
    assert_eq!(
        frame["params"],
        json!({"sessionId": THREAD, "length": "long"})
    );
    if let Some(held) = model.wire.threads.get_mut(&ThreadId::new(THREAD)) {
        held.rewriter = Some(RewriteLength::Long);
    }
    assert_eq!(thread(&model, THREAD)?.rewriter, Some(RewriteLength::Long));
    assert!(
        sent(&run(&mut model, REWRITE_LENGTH, target, Some("huge")))?.is_empty(),
        "a length Yi refuses is not sent"
    );

    if let Some(held) = model.wire.threads.get_mut(&ThreadId::new(THREAD)) {
        held.rewrite_off = true;
    }
    let (_, mut frame) = rows("turn.jsonl")?.into_iter().nth(7).ok_or("no row 7")?;
    frame["params"]["update"]["rewriter"] = Value::from("long");
    feed(&mut model, 1_000, &frame);
    assert_eq!(
        thread(&model, THREAD)?.rewrite_position(),
        Some(None),
        "an unrelated config frame keeps off"
    );

    frame["params"]["update"]["rewriter"] = Value::from("short");
    feed(&mut model, 1_000, &frame);
    assert_eq!(
        thread(&model, THREAD)?.rewrite_position(),
        Some(Some(RewriteLength::Short)),
        "another client's length moves the thread and clears off"
    );
    Ok(())
}
