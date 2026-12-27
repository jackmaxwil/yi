//! The entry tree `/tree` lists, against a real rewind: both branches, the leaf's lit.

use serde_json::{Value, json};
use yi_types::message::{AgentMessage, HostSource};

use super::commands::reconnect;
use super::{Check, address, feed, head, played, recording, rows, run, sent, thread};
use crate::ids::Millis;
use crate::kind::Kind;
use crate::msg::{Msg, step};
use crate::reduce::step::commands::OPEN;
use crate::reduce::threads::tree::{Entries, Filter, Row, shown, start};
use crate::reduce::turns::{CallId, ToolCall};
use crate::wire::event::WireEvent;
use crate::wire::frame::Kept;

const THREAD: &str = "01a25458-a0ab-7797-bfe8-df250b087cf7";
/// The lines before the first `session/resume`: two turns, seen only as live commits.
const LIVE: usize = 42;
/// The lines up to the replay the rewind brings.
const REWOUND: usize = 47;

/// A row as the tree draws it: its depth, whether the leaf's branch runs through it, its words.
fn drawn(rows: &[&Row]) -> Vec<(usize, bool, String)> {
    let line = |row: &&Row| {
        (
            row.depth,
            row.on_path,
            format!("{}{}", row.role.lead(), row.words),
        )
    };
    rows.iter().map(line).collect()
}

#[test]
fn a_rewound_thread_lists_both_branches_and_lights_the_leafs() -> Check {
    let (model, _) = played(&recording("session-tree.jsonl")?)?;
    let rows = thread(&model, THREAD)?.entries.rows();
    let said = shown(&rows, Filter::Said, "");
    assert_eq!(
        drawn(&said),
        [
            (0, true, "user: first question".to_owned()),
            (0, true, "assistant: faux:".to_owned()),
            (1, false, "user: second question".to_owned()),
            (1, false, "assistant: (no content)".to_owned()),
            (1, true, "user: another way".to_owned()),
            (1, true, "assistant: (no content)".to_owned()),
        ]
    );
    let lasts: Vec<bool> = said.iter().map(|row| row.last).collect();
    assert_eq!(
        lasts,
        [true, true, false, true, true, true],
        "only the first branch continues"
    );
    let opened = start(&said).map(|id| id.as_str().to_owned());
    assert_eq!(opened, said.last().map(|row| row.id.as_str().to_owned()));
    let users = shown(&rows, Filter::User, "WAY");
    assert_eq!(drawn(&users), [(1, true, "user: another way".to_owned())]);
    Ok(())
}

/// Incident: the replay after a rewind sends every entry stored, so the turn gone back past was
/// drawn again under the ones kept.
#[test]
fn a_rewound_thread_shows_only_the_messages_of_the_leafs_branch() -> Check {
    let asked = |lines: usize| -> Result<[usize; 4], Box<dyn std::error::Error>> {
        let (model, _) = played(&head("session-tree.jsonl", lines)?)?;
        let transcript = &thread(&model, THREAD)?.transcript;
        let of = |words: &str| transcript.prompted(words).count();
        let all = transcript.messages.len();
        Ok([of("first"), of("second"), of("another"), all])
    };
    assert_eq!(asked(REWOUND - 1)?, [1, 1, 0, 4]);
    assert_eq!(asked(REWOUND)?, [1, 0, 0, 2], "gone back past");
    assert_eq!(asked(usize::MAX)?, [1, 0, 1, 4], "and gone on from there");
    Ok(())
}

/// The update of the recording's first whole replay: both turns, the second one's end the leaf.
fn both_turns() -> Result<Value, Box<dyn std::error::Error>> {
    let mut frames = rows("session-tree.jsonl")?.into_iter();
    let replay = frames.find(|(_, frame)| frame["params"]["update"]["entries"].is_array());
    Ok(replay.ok_or("the recording has no replay")?.1)
}

/// Dies with half a conversation shown: another app went back to the branch left while this one
/// was away, and the server sends a returning client only what is newer than it has.
#[test]
fn a_return_to_a_branch_left_while_away_shows_it_again_with_nothing_asked() -> Check {
    let shown = |model: &crate::model::Model| -> Result<_, Box<dyn std::error::Error>> {
        let of = &thread(model, THREAD)?.transcript;
        let entries: Vec<_> = of.messages.iter().map(|m| m.entry.clone()).collect();
        Ok((entries, of.tools.keys().cloned().collect::<Vec<_>>()))
    };
    let (mut model, _) = played(&head("session-tree.jsonl", REWOUND)?)?;
    run(&mut model, OPEN, address(Kind::Thread, THREAD)?, None);
    // The second answer calls a tool, which stays: a file it wrote is still written.
    let mut all = both_turns()?;
    let entries = all["params"]["update"]["entries"].as_array_mut();
    let mut entries = entries.ok_or("no entries")?.iter_mut().rev();
    let last = entries.find(|entry| entry["message"]["role"] == "assistant");
    let call = json!({"type": "toolCall", "id": "c1", "name": "bash", "arguments": {}});
    last.ok_or("no answer")?["message"]["content"] = json!([call]);
    feed(&mut model, 9, &all);
    let whole = shown(&model)?;
    assert_eq!((whole.0.len(), whole.1.len()), (4, 1));
    let mut back = all.clone();
    let first = whole.0[1].as_ref().ok_or("not stored")?.as_str();
    back["params"]["update"]["leafId"] = first.into();
    feed(&mut model, 9, &back);
    assert_eq!(shown(&model)?, (whole.0[..2].to_vec(), whole.1.clone()));
    reconnect(&mut model);
    let update = &mut all["params"]["update"];
    update["from"] = update["entries"].as_array().map_or(0, Vec::len).into();
    update["entries"] = json!([]);
    feed(&mut model, 9, &all);
    let at = Millis(10);
    let asked = sent(&step(&mut model, Msg::Wire(WireEvent::Poll { at })))?;
    assert!(
        asked.iter().all(|f| f["method"] != "session/resume"),
        "nothing is read again: {asked:?}"
    );
    assert_eq!(shown(&model)?, whole);
    Ok(())
}

/// Dies with the new answer's step gone at the next replay: a model that numbers its calls starts
/// from the same number after a go-back, and the step went with the answer gone back past.
#[test]
fn a_call_with_the_id_of_one_gone_back_past_stays_through_a_replay() -> Check {
    let calling = |id: &str, parent: &Value, command: &str| {
        let args = json!({"command": command});
        let call = json!({"type": "toolCall", "id": "bash:1", "name": "bash", "arguments": args});
        let mut entry = both_turns()?["params"]["update"]["entries"]
            .as_array_mut()
            .and_then(|all| {
                all.iter()
                    .rfind(|e| e["message"]["role"] == "assistant")
                    .cloned()
            })
            .ok_or("no answer")?;
        entry["message"]["content"] = json!([call]);
        (entry["id"], entry["parentId"]) = (id.into(), parent.clone());
        Ok::<Value, Box<dyn std::error::Error>>(entry)
    };
    for whole in [false, true] {
        let (mut model, _) = played(&head("session-tree.jsonl", REWOUND)?)?;
        run(&mut model, OPEN, address(Kind::Thread, THREAD)?, None);
        let mut replay = both_turns()?;
        let update = &mut replay["params"]["update"];
        let from = update["leafId"].clone();
        let mut all = update["entries"].as_array().ok_or("no entries")?.clone();
        all.push(calling("left", &from, "ls alt")?);
        (update["entries"], update["leafId"]) = (json!(all), "left".into());
        feed(&mut model, 9, &replay);
        replay["params"]["update"]["leafId"] = from.clone();
        feed(&mut model, 9, &replay);
        let new = calling("new", &from, "ls größe")?;
        reconnect(&mut model);
        let update = &mut replay["params"]["update"];
        (update["from"], update["entries"]) = match whole {
            true => (0.into(), json!([all, vec![new]].concat())),
            false => (all.len().into(), json!([new])),
        };
        update["leafId"] = "new".into();
        feed(&mut model, 9, &replay);
        let shown = &thread(&model, THREAD)?.transcript;
        let last = shown.messages.last().ok_or("no message")?;
        assert_eq!(last.calls().collect::<Vec<_>>(), ["bash:1"]);
        let call = shown.tools.get("bash:1").ok_or("the step is gone")?;
        assert_eq!(call.args["command"], "ls größe", "whole {whole}");
    }
    Ok(())
}

/// Dies with a finished job listed as running again: only its arrival said that it was over, and
/// that message is of the branch gone back past.
#[test]
fn a_job_that_ended_on_a_branch_gone_back_past_stays_ended() -> Check {
    let (mut model, _) = played(&head("session-tree.jsonl", REWOUND)?)?;
    let said = "<async_result job=\"3\">job 3 finished (exit 0): make größe\nbuilt</async_result>";
    let message = AgentMessage::host_text(HostSource::Job, said, 20);
    let mut replay = both_turns()?;
    let update = &mut replay["params"]["update"];
    let from = update["leafId"].clone();
    let entries = update["entries"].as_array_mut().ok_or("no entries")?;
    let ended = entries.iter().rfind(|entry| entry["message"].is_object());
    let mut ended = ended.ok_or("no message")?.clone();
    ended["message"] = serde_json::to_value(message)?;
    (ended["id"], ended["parentId"]) = ("ended".into(), from.clone());
    entries.push(ended);
    update["leafId"] = "ended".into();
    feed(&mut model, 9, &replay);
    replay["params"]["update"]["leafId"] = from;
    feed(&mut model, 9, &replay);
    let threads = model.wire.threads.values_mut();
    let mut threads = threads.filter(|thread| thread.id.as_str() == THREAD);
    let starter = ToolCall {
        id: CallId::new("c3"),
        name: "bash".to_owned(),
        args: json!({"command": "make größe"}),
        details: json!({"job": 3, "backgrounded": true, "timeoutSecs": 300}),
        started: Some(Millis(10)),
        ..ToolCall::default()
    };
    let tools = &mut threads.next().ok_or("no thread")?.transcript.tools;
    tools.insert(starter.id.clone(), starter);
    let transcript = &thread(&model, THREAD)?.transcript;
    assert_eq!(transcript.messages.len(), 4);
    assert_eq!(transcript.jobs(Millis(30)), []);
    Ok(())
}

/// Dies with every message still shown after going back to before the first prompt: the server
/// then names no leaf, and the one from before was kept.
#[test]
fn a_thread_gone_back_past_its_first_prompt_shows_no_message() -> Check {
    let (mut model, _) = played(&head("session-tree.jsonl", REWOUND)?)?;
    let mut back = both_turns()?;
    back["params"]["update"]["leafId"] = Value::Null;
    let mut part = back.clone();
    let update = &mut part["params"]["update"];
    update["from"] = update["entries"].as_array().map_or(0, Vec::len).into();
    (update["entries"], update["stats"]) = (json!([]), Value::Null);
    feed(&mut model, 9, &part);
    let leaf = thread(&model, THREAD)?.entries.leaf.clone();
    assert!(leaf.is_some(), "a frame with more to come names none");
    let mut unsaid = both_turns()?;
    let update = unsaid["params"]["update"].as_object_mut();
    update.ok_or("no update")?.remove("leafId");
    feed(&mut model, 9, &unsaid);
    assert_eq!(
        thread(&model, THREAD)?.transcript.messages.len(),
        4,
        "a server that says nothing of a leaf"
    );
    feed(&mut model, 9, &back);
    let gone = thread(&model, THREAD)?;
    assert_eq!(gone.transcript.messages.len(), 0);
    assert_eq!(gone.entries.leaf, None);
    assert!(gone.entries.rows().iter().all(|row| !row.on_path));
    feed(&mut model, 9, &both_turns()?);
    assert_eq!(thread(&model, THREAD)?.transcript.messages.len(), 4);
    Ok(())
}

#[test]
fn before_the_rewind_the_tree_is_one_branch_of_live_commits() -> Check {
    let (model, _) = played(&head("session-tree.jsonl", LIVE)?)?;
    let rows = thread(&model, THREAD)?.entries.rows();
    let said = shown(&rows, Filter::Said, "");
    assert_eq!(said.len(), 4);
    assert!(said.iter().all(|row| row.depth == 0 && row.on_path));
    Ok(())
}

#[test]
fn a_parent_cycle_ends_the_leaf_walk_and_an_unheld_parent_makes_a_root() -> Check {
    let user = |id: &str, parent: &str, words: &str| {
        Kept::read(
            json!({"type": "message", "id": id, "parentId": parent, "seq": 1,
            "timestamp": 1, "message": {"role": "user", "content": words, "timestamp": 0,
            "attribution": "user"}}),
        )
    };
    let mut entries = Entries::default();
    for entry in [
        user("a", "b", "one"),
        user("b", "a", "two"),
        user("c", "gone", "three"),
    ] {
        entries.take(&entry);
    }
    entries.leaf = Some(crate::ids::EntryId::new("a"));
    let rows = entries.rows();
    assert_eq!(
        drawn(&shown(&rows, Filter::All, "")),
        [(0, false, "user: three".to_owned())]
    );
    Ok(())
}

#[test]
fn a_plan_read_holds_the_ledger_and_a_thread_with_none_holds_the_servers_refusal() -> Check {
    use crate::reduce::threads::Ledger;
    let (model, _) = played(&recording("plan-tree.jsonl")?)?;
    let planned = thread(&model, "01a25458-632f-79a4-8a33-23aefd6b85ad")?;
    let Some(Ledger::Read(read)) = &planned.ledger else {
        return Err(format!("no plan read: {:?}", planned.ledger).into());
    };
    assert_eq!(read.plan.id.to_string(), "stop-notebook-and-reader-lag");
    assert_eq!(read.plan.todos.len(), 5);
    assert!(read.subplans.is_empty());
    let bare = thread(&model, "01a25458-9ff8-7844-bf1c-64ef0b52f5ec")?;
    assert_eq!(
        bare.ledger,
        Some(Ledger::Refused(
            "no plan is open under $PROJECT/.yi/plans".to_owned()
        ))
    );
    Ok(())
}
