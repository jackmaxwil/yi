//! Commands into the frames the server takes, held against what a real client sent.

use serde_json::{Value, json};

use super::{Check, address, branch, feed, head, played, recording, rows, run, said, sent};
use super::{showing, thread, update};
use crate::address::thing::Thing;
use crate::address::uri::Address;
use crate::command::table::Target;
use crate::ids::{CommandId, EntryId, Millis, ThreadId};
use crate::kind::Kind;
use crate::model::Model;
use crate::msg::{Msg, step};
use crate::reduce::state::{Asked, Failure};
use crate::reduce::step::commands::{
    CANCEL, FORK, LOCAL_RUN, MANAGE_ACT, MANAGE_READ, NEW, NEW_IMPROVED, OPEN, PAIR_SQUARE, PIN,
    PROMPT, PROMPT_AGAIN, REWIND, SEEN, SET_OPTION, SETTINGS_READ, SETTINGS_WRITE, SLASH, STEER,
    message_address,
};
use crate::wire::event::{Down, WireEvent};
use crate::wire::frame::Refusal;

const LIVE: &str = "01a1de97-d02c-79c2-940c-f7bb1e2b2cd8";
const ENTRY: &str = "01a1de97-d0c8-7227-af80-0ca86e7a5f84";

/// What the recording's client sent at `row`: the method and its params.
fn recorded(row: usize) -> Result<(Value, Value), Box<dyn std::error::Error>> {
    let (_, frame) = rows("lists.jsonl")?.into_iter().nth(row).ok_or("no row")?;
    Ok((frame["method"].clone(), frame["params"].clone()))
}

/// Runs a command and gives the one call it made: the method and its params.
fn call(
    model: &mut Model,
    command: CommandId,
    target: Target,
    text: Option<&str>,
) -> Result<(Value, Value), Box<dyn std::error::Error>> {
    let frames = sent(&run(model, command, target, text))?;
    let [frame] = frames.as_slice() else {
        return Err(format!("{} frames were sent", frames.len()).into());
    };
    Ok((frame["method"].clone(), frame["params"].clone()))
}

#[test]
fn each_command_sends_what_the_recorded_client_sent() -> Check {
    // The model as it stood when the recording's client began its list of calls.
    let (mut model, _) = played(&head("lists.jsonl", 27)?)?;
    let live = address(Kind::Thread, LIVE)?;
    let message = Target::Thing(message_address(&ThreadId::new(LIVE), &EntryId::new(ENTRY))?);
    let place = address(Kind::Place, "$OTHER")?;
    let enabled = address(Kind::Setting, "catalog.enabled")?;
    let m = &mut model;
    let (method, params) = recorded(2)?;
    assert_eq!(call(m, NEW, place, None)?, (method, showing(params)));
    assert_eq!(
        call(m, PROMPT, live.clone(), Some("something to fork"))?,
        recorded(4)?
    );
    // This recording's pin names no folder; `pin.jsonl`, recorded since, names it.
    let (method, mut params) = recorded(29)?;
    params["cwd"] = Value::from("$OTHER");
    assert_eq!(call(m, PIN, live.clone(), None)?, (method, params));
    assert_eq!(call(m, FORK, message.clone(), Some("at"))?, recorded(35)?);
    assert_eq!(call(m, FORK, message, None)?, recorded(37)?);
    assert_eq!(call(m, SETTINGS_READ, Target::App, None)?, recorded(39)?);
    assert_eq!(
        call(m, SETTINGS_WRITE, enabled, Some("true"))?,
        recorded(41)?
    );
    let option = |m: &mut Model, text| call(m, SET_OPTION, live.clone(), Some(text));
    assert_eq!(option(m, "model=faux/faux-1")?, recorded(45)?);
    assert_eq!(option(m, "thought_level=high")?, recorded(47)?);
    assert_eq!(option(m, "mode=ask")?, recorded(50)?);
    Ok(())
}

/// A press on an engine's Start button reaches Yi as the one verb `yi local` takes; with no
/// words the pane is asking for every engine's state.
#[test]
fn an_engine_button_sends_its_verb_and_a_bare_run_asks_for_status() -> Check {
    let (mut model, _) = played(&head("lists.jsonl", 27)?)?;
    assert_eq!(
        call(&mut model, LOCAL_RUN, Target::App, Some("start splash"))?,
        (json!("_yi/local"), json!({"args": "start splash"}))
    );
    assert_eq!(
        call(&mut model, LOCAL_RUN, Target::App, None)?,
        (json!("_yi/local"), json!({"args": "status"}))
    );
    Ok(())
}

/// Dies when Pair a phone asks for anything but a square, drops the daemon's answer, shows a
/// spent square while a new one is asked, or loses the daemon's refusal.
#[test]
fn pair_a_phone_asks_for_a_square_and_keeps_its_answer_or_refusal() -> Check {
    let (mut model, _) = played(&head("lists.jsonl", 27)?)?;
    let frames = sent(&run(&mut model, PAIR_SQUARE, Target::App, None))?;
    let frame = frames.first().ok_or("nothing sent")?;
    let asked = (frame["method"].clone(), frame["params"].clone());
    assert_eq!(asked, (json!("_yi/pair_code"), json!({"square": true})));
    // Recorded from `yi serve --relay`'s answer.
    let answer: Value = serde_json::from_str(include_str!(
        "../../../../../../../crates/types/tests/fixtures/pair-square-result-v1.json"
    ))?;
    let reply = json!({"jsonrpc": "2.0", "id": frame["id"], "result": answer});
    step(&mut model, Msg::Wire(WireEvent::Line(reply.to_string())));
    let shown = model.wire.square.clone().ok_or("no answer kept")?;
    assert_eq!(shown.map(|square| square.link.host), Ok("forge".to_owned()));
    // The daemon says so once the host stops waiting under it: paired, expired or replaced.
    let ended =
        json!({"jsonrpc": "2.0", "method": "_yi/pair_code_ended", "params": {"id": frame["id"]}});
    step(&mut model, Msg::Wire(WireEvent::Line(ended.to_string())));
    assert_eq!(model.wire.square, None, "a spent square stayed on screen");

    let frames = sent(&run(&mut model, PAIR_SQUARE, Target::App, None))?;
    assert_eq!(
        model.wire.square, None,
        "the last square shows while a new one is asked"
    );
    // The daemon's own words when it dials no relay.
    let why = "this daemon dials no relay; start it with `yi serve --relay`, as yi-host does";
    let id = frames.first().map(|frame| frame["id"].clone());
    let refusal = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32002, "message": why}});
    step(&mut model, Msg::Wire(WireEvent::Line(refusal.to_string())));
    assert_eq!(model.wire.square, Some(Err(why.to_owned())));
    Ok(())
}

/// Dies when pressing Pair a phone twice leaves no square: the first code's end notice, which
/// the daemon sends after the second answer, clears the square the second request drew.
#[test]
fn the_first_codes_end_notice_leaves_the_second_square() -> Check {
    let (mut model, _) = played(&head("lists.jsonl", 27)?)?;
    let answer: Value = serde_json::from_str(include_str!(
        "../../../../../../../crates/types/tests/fixtures/pair-square-result-v1.json"
    ))?;
    let mut asked = Vec::new();
    for _ in 0..2 {
        let frames = sent(&run(&mut model, PAIR_SQUARE, Target::App, None))?;
        let id = frames
            .first()
            .map(|frame| frame["id"].clone())
            .ok_or("nothing sent")?;
        let reply = json!({"jsonrpc": "2.0", "id": id, "result": answer});
        step(&mut model, Msg::Wire(WireEvent::Line(reply.to_string())));
        asked.push(id);
    }
    let ended = |id: &Value| json!({"jsonrpc": "2.0", "method": "_yi/pair_code_ended", "params": {"id": id}});
    step(
        &mut model,
        Msg::Wire(WireEvent::Line(ended(&asked[0]).to_string())),
    );
    assert!(
        model.wire.square.is_some(),
        "the first code's end cleared the second square"
    );
    step(
        &mut model,
        Msg::Wire(WireEvent::Line(ended(&asked[1]).to_string())),
    );
    assert_eq!(
        model.wire.square, None,
        "the second code's end left its square"
    );
    Ok(())
}

/// Dies when an app joined to another machine refuses to ask that host for a square: a Mac
/// over ssh or a paired device gets one as the host's own app does.
#[test]
fn pair_a_phone_from_a_far_host_asks_that_host() -> Check {
    let (mut model, _) = played(&head("lists.jsonl", 27)?)?;
    model.wire.far = Some("forge".to_owned());
    let frames = sent(&run(&mut model, PAIR_SQUARE, Target::App, None))?;
    let asked = frames.first().map(|frame| frame["method"].clone());
    assert_eq!(
        asked,
        Some(json!("_yi/pair_code")),
        "{:?}",
        model.wire.square
    );
    Ok(())
}

#[test]
fn seen_clears_what_was_unseen_and_tells_the_server() -> Check {
    let (mut model, _) = played(&head("lists.jsonl", 27)?)?;
    assert!(
        thread(&model, LIVE)?.unseen() > 0,
        "a turn ended with no view"
    );
    let live = address(Kind::Thread, LIVE)?;
    assert_eq!(call(&mut model, SEEN, live, None)?, recorded(31)?);
    assert_eq!(thread(&model, LIVE)?.unseen(), 0);
    Ok(())
}

/// Dies with a recap that was paid for and kept as a quiet note, which the chat never draws.
#[test]
fn a_thread_opened_with_unseen_work_shows_its_recap_and_next_step() -> Check {
    let (mut model, _) = played(&head("lists.jsonl", 27)?)?;
    let frames = sent(&run(&mut model, OPEN, address(Kind::Thread, LIVE)?, None))?;
    let asked = frames.iter().find(|frame| frame["method"] == "_yi/recap");
    assert_eq!(asked.ok_or("no recap asked")?["params"]["auto"], true);
    let result = json!({"text": "Fixed the count.", "next": "Run it on Linux."});
    let id = &asked.ok_or("no recap asked")?["id"];
    let reply = json!({"jsonrpc": "2.0", "id": id, "result": result});
    step(&mut model, Msg::Wire(WireEvent::Line(reply.to_string())));
    let recap = thread(&model, LIVE)?
        .recapped(Millis(0))
        .ok_or("no recap")?;
    assert_eq!(recap.summary, "Fixed the count.");
    assert_eq!(recap.next.as_deref(), Some("Run it on Linux."));
    Ok(())
}

#[test]
fn cancel_steer_slash_and_rewind_name_their_thread() -> Check {
    let (mut model, _) = played(&head("lists.jsonl", 27)?)?;
    let live = address(Kind::Thread, LIVE)?;
    let message = Target::Thing(message_address(&ThreadId::new(LIVE), &EntryId::new(ENTRY))?);
    let m = &mut model;
    // The methods and params of Yi's `acp` crate; no recording holds these four.
    assert_eq!(
        call(m, CANCEL, live.clone(), None)?,
        (json!("session/cancel"), json!({"sessionId": LIVE}))
    );
    assert_eq!(
        call(m, STEER, live.clone(), Some("skip the docs"))?,
        (
            json!("_yi/steer"),
            json!({"sessionId": LIVE, "text": "skip the docs"})
        )
    );
    assert_eq!(
        call(m, SLASH, live, Some("undo"))?,
        (
            json!("_yi/slash"),
            json!({"sessionId": LIVE, "line": "undo"})
        )
    );
    assert_eq!(
        call(m, REWIND, message.clone(), None)?,
        (
            json!("_yi/rewind"),
            json!({"sessionId": LIVE, "entryId": ENTRY})
        )
    );
    assert_eq!(
        call(m, REWIND, message, Some("files"))?,
        (
            json!("_yi/rewind"),
            json!({"sessionId": LIVE, "entryId": ENTRY, "files": true})
        )
    );
    Ok(())
}

#[test]
fn a_prompt_carries_the_attached_things_as_links() -> Check {
    let (mut model, _) = played(&head("lists.jsonl", 27)?)?;
    let lines = Address::new(Kind::Lines, "src/upload.rs")?.part("L13-L20");
    model.attached.things.push(Thing {
        label: "upload.rs lines 13 to 20".to_owned(),
        address: lines,
        excerpt: Some("fn upload() {}".to_owned()),
        image: None,
    });
    let (_, params) = call(
        &mut model,
        PROMPT,
        address(Kind::Thread, LIVE)?,
        Some("why?"),
    )?;
    assert_eq!(
        params["prompt"],
        json!([
            {"type": "text", "text": "why?"},
            {"type": "resource_link", "uri": "src/upload.rs#L13-L20",
                "name": "upload.rs lines 13 to 20"},
            {"type": "text", "text": "\nfn upload() {}\n"}
        ])
    );
    Ok(())
}

/// The server's answer at `row` of `name`, under the id a request here was sent with.
fn answer(name: &str, row: usize, id: &Value) -> Result<WireEvent, Box<dyn std::error::Error>> {
    let (_, mut frame) = rows(name)?.into_iter().nth(row).ok_or("no row")?;
    frame["id"] = id.clone();
    Ok(WireEvent::Line(frame.to_string()))
}

/// Dies with New chat's words sent as typed though Improve is on: the box they were written in
/// has no thread to rewrite for, so the chat they make must hold them and ask.
#[test]
fn a_new_chats_words_wait_in_its_box_to_be_improved_when_it_has_a_rewriter() -> Check {
    for (rewriter, off, prompts, held) in [
        ("medium", false, 0, Some("hello")),
        ("medium", true, 1, None),
        ("none", false, 1, None),
    ] {
        let mut model = Model::default();
        model.wire.improve = off.then_some(None);
        let place = address(Kind::Place, "$OTHER")?;
        let asked = sent(&run(&mut model, NEW_IMPROVED, place, Some("hello")))?;
        let id = asked.first().map(|frame| frame["id"].clone());
        let (_, mut made) = rows("turn.jsonl")?.into_iter().nth(3).ok_or("no row")?;
        made["id"] = id.ok_or("nothing sent")?;
        // What a server with a rewriter model says of the thread it makes.
        made["result"]["_meta"]["yi"]["rewriter"] = Value::from(rewriter);
        let effects = step(&mut model, Msg::Wire(WireEvent::Line(made.to_string())));
        let said = sent(&effects)?;
        let said = said.iter().filter(|f| f["method"] == "session/prompt");
        assert_eq!(said.count(), prompts, "{rewriter}");
        let thread = model.wire.threads.values().next().ok_or("no thread")?;
        assert_eq!(thread.prefill.as_deref(), held, "{rewriter}");
        assert_eq!(thread.improve, held.is_some(), "{rewriter}");
    }
    Ok(())
}

/// Dies with a pasted picture sent whole kept for good: its message names it by its label alone.
#[test]
fn what_is_sent_is_known_by_its_thread_a_new_one_once_it_is_made() -> Check {
    let mut model = Model::default();
    let picture = address(Kind::File, "/app/pasted/1.png")?;
    let Target::Thing(picture) = picture else {
        return Err("no address".into());
    };
    model.attached.things.push(Thing {
        label: "Pasted image 40×30".to_owned(),
        address: picture.clone(),
        excerpt: None,
        image: None,
    });
    run(
        &mut model,
        PROMPT,
        address(Kind::Thread, "here")?,
        Some("look"),
    );
    let here = (picture.clone(), ThreadId::new("here"));
    assert_eq!(std::mem::take(&mut model.wire.sent), [here]);
    let asked = sent(&run(
        &mut model,
        NEW,
        address(Kind::Place, "$OTHER")?,
        Some("look"),
    ))?;
    let id = asked.first().ok_or("nothing sent")?["id"].clone();
    assert!(model.wire.sent.is_empty(), "no thread has it yet");
    step(&mut model, Msg::Wire(answer("turn.jsonl", 3, &id)?));
    let made = ThreadId::new("01a1de97-bf6c-7514-9fae-b57db1eaa7e1");
    assert_eq!(model.wire.sent, [(picture, made)]);
    Ok(())
}

#[test]
fn a_new_thread_gets_its_first_prompt_once_the_server_has_made_it() -> Check {
    let mut model = Model::default();
    let ticket = model.wire.ticket();
    let asked = sent(&run(
        &mut model,
        NEW,
        address(Kind::Place, "$OTHER")?,
        Some("hello"),
    ))?;
    let id = asked
        .first()
        .map(|frame| frame["id"].clone())
        .ok_or("nothing sent")?;
    assert!(
        model.wire.born(&ticket).is_none(),
        "the server has not answered"
    );
    // Row 3 of `turn.jsonl` is the server's answer to `session/new`.
    let effects = step(&mut model, Msg::Wire(answer("turn.jsonl", 3, &id)?));
    let made = model.wire.born(&ticket).ok_or("the thread was not made")?;
    assert_eq!(
        made.id,
        ThreadId::new("01a1de97-bf6c-7514-9fae-b57db1eaa7e1")
    );
    assert_eq!(made.cwd, "$OTHER");
    let prompts: Vec<Value> = sent(&effects)?
        .into_iter()
        .map(|f| f["params"].clone())
        .collect();
    let (_, first) = rows("turn.jsonl")?.into_iter().nth(4).ok_or("no row 4")?;
    assert_eq!(
        prompts,
        [first["params"].clone()],
        "the prompt of the recording"
    );
    Ok(())
}

#[test]
fn a_prompt_the_server_refuses_goes_back_to_the_composer() -> Check {
    let (mut model, _) = played(&recording("turn.jsonl")?)?;
    let id = "01a1de97-bf6c-7514-9fae-b57db1eaa7e1";
    let ticket = model.wire.ticket();
    let frames = sent(&run(
        &mut model,
        PROMPT,
        address(Kind::Thread, id)?,
        Some("and then?"),
    ))?;
    let asked: Vec<&str> = model.wire.queued(&ThreadId::new(id)).collect();
    assert_eq!(
        asked,
        ["and then?"],
        "a prompt waits until the server takes it"
    );
    let call = frames
        .first()
        .map(|frame| frame["id"].clone())
        .ok_or("nothing sent")?;
    // The shape of the refusals in `lists.jsonl`.
    let refusal = json!({"jsonrpc": "2.0", "id": call,
        "error": {"code": -32603, "message": "the worker is gone"}});
    step(&mut model, Msg::Wire(WireEvent::Line(refusal.to_string())));
    assert_eq!(thread(&model, id)?.prefill.as_deref(), Some("and then?"));
    let failure = model
        .wire
        .failed(&ticket)
        .ok_or("the refusal was not kept")?;
    assert!(matches!(failure.asked, Asked::Prompt { .. }));
    assert_eq!(
        failure.why,
        Refusal::Server {
            code: -32603,
            message: "the worker is gone".to_owned()
        }
    );
    assert_eq!(model.wire.queued(&ThreadId::new(id)).count(), 0);
    Ok(())
}

#[test]
fn a_request_that_never_left_fails_as_unsent() -> Check {
    let (mut model, _) = played(&recording("turn.jsonl")?)?;
    let ticket = model.wire.ticket();
    let id = "01a1de97-bf6c-7514-9fae-b57db1eaa7e1";
    run(
        &mut model,
        PROMPT,
        address(Kind::Thread, id)?,
        Some("offline"),
    );
    let unsent = WireEvent::Unsent {
        at: Millis(3),
        id: ticket.clone(),
    };
    step(&mut model, Msg::Wire(unsent));
    assert_eq!(
        model.wire.failed(&ticket).map(|f| &f.why),
        Some(&Refusal::Unsent)
    );
    assert_eq!(thread(&model, id)?.prefill.as_deref(), Some("offline"));
    Ok(())
}

const TURN: &str = "01a1de97-bf6c-7514-9fae-b57db1eaa7e1";

/// The entry that stored the recorded turn's prompt, as the server writes one for `words`.
pub(super) fn stored(entry: &str, words: &str) -> Result<Value, Box<dyn std::error::Error>> {
    let mut entries = branch("turn.jsonl")?.into_iter();
    let prompt = entries.find(|entry| entry["message"]["role"] == "user");
    let mut stored = prompt.ok_or("the recording stored no prompt")?;
    stored["id"] = Value::from(entry);
    stored["message"]["content"] = Value::from(words);
    Ok(stored)
}

/// The recorded turn's whole branch and `more`, as the server replays it after a resume.
pub(super) fn replayed(more: Vec<Value>) -> Result<Value, Box<dyn std::error::Error>> {
    let mut entries = branch("turn.jsonl")?;
    entries.extend(more);
    let replay = json!({"sessionUpdate": "_yi/replay", "entries": entries, "from": 0});
    Ok(update(TURN, replay))
}

fn queued(model: &Model) -> Vec<&str> {
    model.wire.queued(&ThreadId::new(TURN)).collect()
}

/// The connection goes and comes back while a view shows the recorded turn's thread.
pub(super) fn reconnect(model: &mut Model) {
    let lost = WireEvent::Down {
        at: Millis(4),
        why: Down::Closed("the server went away".to_owned()),
    };
    step(model, Msg::Wire(lost));
    let up = WireEvent::Up {
        at: Millis(5),
        server: "0.1041.0".to_owned(),
        latency: None,
    };
    step(model, Msg::Wire(up));
}

#[test]
fn prompts_lost_with_the_connection_wait_until_the_server_stores_them() -> Check {
    let (mut model, _) = played(&recording("turn.jsonl")?)?;
    run(&mut model, OPEN, address(Kind::Thread, TURN)?, None);
    // "hello" is what the recorded turn began with: the user says it again.
    for text in ["hello", "second thought"] {
        run(&mut model, PROMPT, address(Kind::Thread, TURN)?, Some(text));
    }
    reconnect(&mut model);
    assert_eq!(
        queued(&model),
        ["hello", "second thought"],
        "the server may hold them"
    );
    assert_eq!(
        thread(&model, TURN)?.prefill,
        None,
        "sent again from the composer, a prompt the server holds runs twice"
    );
    let prompt = |failure: &&Failure| matches!(failure.asked, Asked::Prompt { .. });
    assert_eq!(
        model.wire.failures.iter().find(prompt),
        None,
        "a prompt whose answer was lost has not failed"
    );

    // The branch as it stood when the connection went: its "hello" is the old one.
    feed(&mut model, 6, &replayed(Vec::new())?);
    assert_eq!(
        queued(&model),
        ["hello", "second thought"],
        "a message stored before the prompt was sent took it"
    );

    // The server had read the first and stores it; the second it never got.
    let again = stored("01a1de97-ffff-7000-8000-00000000000a", "hello")?;
    let commit = json!({"sessionUpdate": "_yi/committed", "ancestors": [], "entry": again});
    feed(&mut model, 7, &update(TURN, commit));
    assert_eq!(queued(&model), ["second thought"]);
    let thread = thread(&model, TURN)?;
    assert_eq!(
        said(&thread.transcript),
        ["user: hello", "assistant: faux: ", "user: hello"]
    );
    assert_eq!(thread.prefill, None);
    Ok(())
}

#[test]
fn one_stored_message_lets_go_of_one_of_two_lost_prompts_alike() -> Check {
    let (mut model, _) = played(&recording("turn.jsonl")?)?;
    run(&mut model, OPEN, address(Kind::Thread, TURN)?, None);
    for _ in 0..2 {
        run(
            &mut model,
            PROMPT,
            address(Kind::Thread, TURN)?,
            Some("again"),
        );
    }
    reconnect(&mut model);
    let entry = stored("01a1de97-ffff-7000-8000-00000000000c", "again")?;
    // The server stored one; the branch is then replayed whole, with it, a second time.
    feed(&mut model, 6, &replayed(vec![entry.clone()])?);
    feed(&mut model, 7, &replayed(vec![entry])?);
    assert_eq!(
        queued(&model),
        ["again"],
        "the second may still be on its way"
    );
    Ok(())
}

#[test]
fn a_lost_prompt_with_things_attached_is_known_by_the_words_it_starts_with() -> Check {
    let (mut model, _) = played(&recording("turn.jsonl")?)?;
    run(&mut model, OPEN, address(Kind::Thread, TURN)?, None);
    let lines = Address::new(Kind::Lines, "src/upload.rs")?.part("L13-L20");
    model.attached.things.push(Thing {
        label: "upload.rs lines 13 to 20".to_owned(),
        address: lines,
        excerpt: Some("fn upload() {}".to_owned()),
        image: None,
    });
    run(
        &mut model,
        PROMPT,
        address(Kind::Thread, TURN)?,
        Some("why?"),
    );
    reconnect(&mut model);
    assert_eq!(queued(&model), ["why?"]);
    // `prompt_parts` in Yi's `acp` crate stores a prompt's blocks as one text: each text as
    // it is, a link's address after a space. No recording holds a link.
    let words = "why? yi://lines/src/upload.rs#L13-L20\nfn upload() {}\n";
    let entry = stored("01a1de97-ffff-7000-8000-00000000000b", words)?;
    feed(&mut model, 6, &replayed(vec![entry])?);
    assert_eq!(queued(&model), [""; 0], "the server stored it");
    Ok(())
}

/// Runs a command on the recorded thread and steps the server's `result` for it.
fn answered(
    command: CommandId,
    target: Target,
    text: &str,
    result: Value,
) -> Result<Model, Box<dyn std::error::Error>> {
    let (mut model, _) = played(&head("lists.jsonl", 27)?)?;
    let frames = sent(&run(&mut model, command, target, Some(text)))?;
    let id = frames.first().map(|frame| frame["id"].clone());
    let reply = json!({"jsonrpc": "2.0", "id": id.ok_or("nothing sent")?, "result": result});
    step(&mut model, Msg::Wire(WireEvent::Line(reply.to_string())));
    Ok(model)
}

#[test]
fn what_a_slash_command_answers_is_kept_as_a_note() -> Check {
    // What Yi's own protocol test reads back from `/undo` on a thread with no turn.
    let words = "/undo: this session has taken no turn yet — `yi undo` restores an earlier session";
    let model = answered(
        SLASH,
        address(Kind::Thread, LIVE)?,
        "undo",
        json!({"text": words}),
    )?;
    let notes = &thread(&model, LIVE)?.notes;
    assert_eq!(notes.last().map(|note| note.text.as_str()), Some(words));
    Ok(())
}

/// Dies with no way to stop a typed ask while no turn runs, or with Stop left up once it answered.
#[test]
fn a_typed_ask_can_be_stopped_until_it_is_answered() -> Check {
    let (mut model, _) = played(&head("lists.jsonl", 27)?)?;
    let live = ThreadId::new(LIVE);
    let typed = |model: &mut Model, line: &str| -> Result<Value, Box<dyn std::error::Error>> {
        let frames = sent(&run(model, SLASH, address(Kind::Thread, LIVE)?, Some(line)))?;
        Ok(frames.first().ok_or("nothing sent")?["id"].clone())
    };
    typed(&mut model, "undo")?;
    assert!(
        !model.wire.advising(&live),
        "every other line answers at once"
    );
    let id = typed(&mut model, "advise one table each?")?;
    assert!(model.wire.advising(&live));
    let reply = json!({"jsonrpc": "2.0", "id": id, "result": {"text": "/advise: stopped"}});
    step(&mut model, Msg::Wire(WireEvent::Line(reply.to_string())));
    assert!(!model.wire.advising(&live));
    let last = thread(&model, LIVE)?.notes.last();
    assert_eq!(
        last.map(|note| note.text.as_str()),
        Some("/advise: stopped")
    );
    Ok(())
}

#[test]
fn a_slash_line_the_server_refuses_says_why_in_its_thread() -> Check {
    let (mut model, _) = played(&head("lists.jsonl", 27)?)?;
    let frames = sent(&run(
        &mut model,
        SLASH,
        address(Kind::Thread, LIVE)?,
        Some("tree"),
    ))?;
    let id = frames.first().map(|frame| frame["id"].clone());
    // What Yi's `_yi/slash` answers for a verb only the terminal knows.
    let error = json!({"code": -32602, "message": "unknown command: /tree"});
    let reply = json!({"jsonrpc": "2.0", "id": id.ok_or("nothing sent")?, "error": error});
    step(&mut model, Msg::Wire(WireEvent::Line(reply.to_string())));
    let notes = &thread(&model, LIVE)?.notes;
    let last = notes.last().map(|note| note.text.as_str());
    assert_eq!(last, Some("unknown command: /tree"));
    Ok(())
}

/// The words of a prompt the server refused wait for an empty box: a rewind that undid no prompt
/// wiped them.
#[test]
fn a_rewind_gives_the_prompt_it_undid_and_leaves_words_already_waiting() -> Check {
    let message = Target::Thing(message_address(&ThreadId::new(LIVE), &EntryId::new(ENTRY))?);
    for unsent in [Some("something to fork"), None] {
        let (mut model, _) = played(&head("lists.jsonl", 27)?)?;
        let frames = sent(&run(
            &mut model,
            PROMPT,
            address(Kind::Thread, LIVE)?,
            Some("größer"),
        ))?;
        let error = json!({"code": -32000, "message": "busy"});
        let reply = json!({"jsonrpc": "2.0", "id": frames[0]["id"], "error": error});
        step(&mut model, Msg::Wire(WireEvent::Line(reply.to_string())));
        assert_eq!(thread(&model, LIVE)?.prefill.as_deref(), Some("größer"));
        let frames = sent(&run(&mut model, REWIND, message.clone(), None))?;
        // The shape Yi's `acp` crate gives `_yi/rewind`; `unsent` is the prompt it undid.
        let result = json!({"leafId": "01a1de97-d0c7-783f-a543-626bf8dbdd06",
            "unsent": unsent, "summarizing": false, "restored": null});
        let reply = json!({"jsonrpc": "2.0", "id": frames[0]["id"], "result": result});
        step(&mut model, Msg::Wire(WireEvent::Line(reply.to_string())));
        let back = thread(&model, LIVE)?;
        assert_eq!(back.unsent.as_deref(), unsent);
        assert_eq!(back.prefill.as_deref(), Some("größer"));
    }
    Ok(())
}

/// Incident: a prompt sent while a turn ran was held by Yi as a follow-up and never answered.
#[test]
fn a_prompt_typed_while_the_turn_runs_goes_once_the_turn_ends() -> Check {
    // The recorded turn after the server took its prompt: it is running.
    let (mut model, _) = played(&head("turn.jsonl", 14)?)?;
    let early = sent(&run(
        &mut model,
        PROMPT,
        address(Kind::Thread, TURN)?,
        Some("and the docs"),
    ))?;
    assert_eq!(early, [Value::Null; 0], "nothing goes while the turn runs");
    assert_eq!(queued(&model), ["and the docs"]);
    let idle = json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn"});
    let frames = sent(&feed(&mut model, 9, &update(TURN, idle)))?;
    let words = |frame: &Value| frame["params"]["prompt"][0]["text"].clone();
    let [frame] = frames.as_slice() else {
        return Err(format!("{} frames went as the turn ended", frames.len()).into());
    };
    assert_eq!(
        (frame["method"].clone(), words(frame)),
        (json!("session/prompt"), json!("and the docs"))
    );
    Ok(())
}

#[test]
fn the_plugins_and_mcp_rows_are_asked_for_acted_on_and_kept() -> Check {
    let (mut model, _) = played(&head("lists.jsonl", 27)?)?;
    let m = &mut model;
    assert_eq!(
        call(m, MANAGE_READ, Target::App, None)?,
        (json!("_yi/ext_list"), json!({}))
    );
    let action = r#"{"kind":"mcp","id":"web","action":"remove","target":null}"#;
    let frames = sent(&run(m, MANAGE_ACT, Target::App, Some(action)))?;
    let [frame] = frames.as_slice() else {
        return Err("one call expected".into());
    };
    assert_eq!(frame["method"], "_yi/ext_act");
    assert_eq!(frame["params"]["id"], "web");
    let rows = json!([{
        "kind": "mcp", "id": "web", "state": "live", "applies": "live",
        "actions": ["probe", "remove"], "editable": true
    }]);
    feed(
        m,
        1,
        &json!({"jsonrpc": "2.0", "id": frame["id"], "result": {"rows": rows}}),
    );
    assert_eq!(m.wire.manage.len(), 1);
    assert!(matches!(&m.wire.manage[0], crate::wire::frame::Kept::Known(row) if row.id == "web"));
    Ok(())
}

/// An edited message: its words must not reach the conversation it still is in, nor be lost
/// where the server refuses to go back.
#[test]
fn an_edited_message_is_sent_only_once_the_thread_went_back() -> Check {
    const WORDS: &str = "größer, bitte 🙂";
    let message = Target::Thing(message_address(&ThreadId::new(LIVE), &EntryId::new(ENTRY))?);
    let begun = |model: &mut Model| -> Result<Value, Box<dyn std::error::Error>> {
        let frames = sent(&run(model, PROMPT_AGAIN, message.clone(), Some(WORDS)))?;
        let [frame] = frames.as_slice() else {
            return Err(format!("{} frames were sent", frames.len()).into());
        };
        assert_eq!(frame["method"], "_yi/rewind");
        let files_stay = json!({"sessionId": LIVE, "entryId": ENTRY});
        assert_eq!(frame["params"], files_stay);
        Ok(frame["id"].clone())
    };
    let hears = |model: &mut Model, reply: Value| {
        sent(&step(model, Msg::Wire(WireEvent::Line(reply.to_string()))))
    };

    let (mut model, _) = played(&head("lists.jsonl", 27)?)?;
    let id = begun(&mut model)?;
    let reply = json!({"jsonrpc": "2.0", "id": id, "result": {"unsent": "the old words"}});
    let frames = hears(&mut model, reply)?;
    let [prompt] = frames.as_slice() else {
        return Err(format!("{} frames were sent", frames.len()).into());
    };
    assert_eq!(prompt["method"], "session/prompt");
    let blocks = json!([{"type": "text", "text": WORDS}]);
    assert_eq!(prompt["params"]["prompt"], blocks);
    assert_eq!(
        thread(&model, LIVE)?.prefill,
        None,
        "the old words are done with"
    );

    let (mut model, _) = played(&head("lists.jsonl", 27)?)?;
    let ticket = model.wire.ticket();
    let id = begun(&mut model)?;
    assert!(model.wire.waits(&ticket));
    let refused = json!({"jsonrpc": "2.0", "id": id,
        "error": {"code": -32602, "message": "the current turn is still running"}});
    assert!(hears(&mut model, refused)?.is_empty(), "nothing goes out");
    assert!(!model.wire.waits(&ticket));
    let failure = model.wire.failed(&ticket).ok_or("the refusal is lost")?;
    assert!(matches!(&failure.asked, Asked::Again { text, .. } if text == WORDS));
    Ok(())
}
