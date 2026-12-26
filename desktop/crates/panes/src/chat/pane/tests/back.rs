//! Going back to before an answer, by the menu's row and by the session tree.

use std::error::Error;

use rune::{Key, Runtime};
use yd_core::address::uri::Address;
use yd_core::command::by_kind::{ANSWER_REWIND, MESSAGE_FORK};
use yd_core::command::table::Target;
use yd_core::ids::CommandId;
use yd_core::reduce::step::commands::message_address;
use yd_ui::theme::scale::phone;
use yd_ui::win::{Hub, Win};

use super::acts::ZOOM;
use super::again::{BOX, SIZE, asked, drawn, hears, id, params, recorded, two_prompts};
use super::tree::{Sent, sent, words};
use super::{draw, key, press, settle, texts};
use crate::chat::pane::tree;

type Check = Result<(), Box<dyn Error>>;

const LINE: &str = "chat-0.composer.back";
const TREE: &str = "chat-0.tree";

/// Runs the menu's row `command` on the message at `at`.
pub(super) fn menu(rt: &mut Runtime<Win>, command: CommandId, at: usize) -> Check {
    let to = {
        let hub = rt.state.hub.try_borrow()?;
        let thread = hub.model.wire.threads.values().next().ok_or("no thread")?;
        let message = thread.transcript.messages.get(at).ok_or("no message")?;
        message_address(&thread.id, message.entry.as_ref().ok_or("unsaved")?)?
    };
    let mut took = false;
    rt.update(|win: &mut Win, tx| {
        took = crate::chat::pane::carry(win, tx, command, &Target::Thing(to.clone()));
    });
    settle(rt, 30, 0.016);
    took.then_some(())
        .ok_or_else(|| "the row does nothing".into())
}

fn rewinds(sent: &Sent) -> Vec<String> {
    asked(sent, "_yi/rewind")
}

#[test]
fn going_back_offers_the_terminals_two_choices_and_goes_to_before_the_prompt() -> Check {
    let mut rt = draw(two_prompts, SIZE)?;
    let sent = sent(&rt)?;
    menu(&mut rt, ANSWER_REWIND, 3)?;
    let offer = words(&rt, LINE)?;
    assert!(offer.contains("Conversation"), "{offer}");
    assert!(offer.contains("Conversation and files"), "{offer}");
    assert!(
        rewinds(&sent).is_empty(),
        "nothing moves until one is picked"
    );
    press(&mut rt, &format!("{LINE}.talk"))?;
    let asks = rewinds(&sent);
    let [ask] = asks.as_slice() else {
        return Err(format!("{} rewinds", asks.len()).into());
    };
    assert_eq!(
        params(ask),
        params(recorded(45)?),
        "to before what was asked"
    );
    assert!(!drawn(&rt, LINE));
    // The words of the prompt gone back past are in the box again.
    hears(&mut rt, recorded(46)?);
    let answer = recorded(47)?.replacen("\"id\":4,", &format!("\"id\":{},", id(ask)?), 1);
    hears(&mut rt, &answer);
    assert_eq!(words(&rt, BOX)?, "second question");
    Ok(())
}

#[test]
fn files_go_back_only_after_a_second_press_that_names_them() -> Check {
    let mut rt = draw(two_prompts, SIZE)?;
    let sent = sent(&rt)?;
    menu(&mut rt, ANSWER_REWIND, 3)?;
    press(&mut rt, &format!("{LINE}.files"))?;
    settle(&mut rt, 30, 0.016);
    assert!(rewinds(&sent).is_empty(), "the first press only asks");
    let asks = words(&rt, LINE)?;
    assert!(asks.contains("Every file Yi changed"), "{asks}");
    press(&mut rt, &format!("{LINE}.files.go"))?;
    let asks = rewinds(&sent);
    let ask = asks.first().ok_or("no rewind")?;
    assert!(ask.contains(r#""files":true"#), "{ask}");
    let refused = format!(
        r#"{{"jsonrpc":"2.0","id":{},"error":{{"code":-32602,"message":"no checkpoint holds the files from before that message"}}}}"#,
        id(ask)?
    );
    hears(&mut rt, &refused);
    let said = words(&rt, "chat-0.composer.unattached")?;
    assert_eq!(
        said,
        "Yi could not go back to that message: no checkpoint holds the files from before that message"
    );
    Ok(())
}

#[test]
fn cancel_and_esc_leave_the_conversation_as_it_is() -> Check {
    for by_key in [true, false] {
        let mut rt = draw(two_prompts, SIZE)?;
        let sent = sent(&rt)?;
        press(&mut rt, BOX)?;
        menu(&mut rt, ANSWER_REWIND, 1)?;
        match by_key {
            true => key(&mut rt, Key::Escape, false),
            false => press(&mut rt, &format!("{LINE}.cancel"))?,
        }
        settle(&mut rt, 30, 0.016);
        assert!(!drawn(&rt, LINE), "by a key: {by_key}");
        assert!(rewinds(&sent).is_empty());
    }
    Ok(())
}

fn running(hub: &mut Hub) {
    two_prompts(hub);
    for thread in hub.model.wire.threads.values_mut() {
        thread.state = yd_core::reduce::threads::Run::Running;
    }
}

#[test]
fn a_running_turn_is_not_cut_short_to_go_back() -> Check {
    let mut rt = draw(running, SIZE)?;
    let sent = sent(&rt)?;
    menu(&mut rt, ANSWER_REWIND, 1)?;
    assert!(!drawn(&rt, LINE));
    let said = words(&rt, "chat-0.composer.unattached")?;
    assert_eq!(said, "Wait for the turn to end, then go back");
    assert!(rewinds(&sent).is_empty());
    Ok(())
}

/// The tree's row for the first prompt, and the entry it names.
fn first(rt: &Runtime<Win>) -> Result<(String, Address), Box<dyn Error>> {
    let hub = rt.state.hub.try_borrow()?;
    let thread = hub.model.wire.threads.values().next().ok_or("no thread")?;
    let entry = thread
        .transcript
        .messages
        .first()
        .and_then(|m| m.entry.as_ref());
    let entry = entry.ok_or("no entry")?;
    let row = format!("{TREE}.row.{entry}");
    Ok((row, message_address(&thread.id, entry)?))
}

#[test]
fn return_and_a_press_on_the_picked_row_of_the_tree_go_back_to_it() -> Check {
    for by_key in [true, false] {
        let mut rt = draw(tree::scene, SIZE)?;
        let sent = sent(&rt)?;
        let (row, to) = first(&rt)?;
        press(&mut rt, &row)?;
        assert!(rewinds(&sent).is_empty(), "the first press picks it");
        assert!(drawn(&rt, TREE));
        match by_key {
            true => {
                rt.update(|_, tx| tx.focus(TREE, false));
                rt.frame(0.016);
                key(&mut rt, Key::Enter, false);
            }
            false => press(&mut rt, &row)?,
        }
        let asks = rewinds(&sent);
        let ask = asks.first().ok_or("no rewind")?;
        let (_, entry) = to.id().split_once('/').ok_or("no entry")?;
        assert!(ask.contains(&format!(r#""entryId":"{entry}""#)), "{ask}");
        assert!(!ask.contains("files"), "{ask}");
        settle(&mut rt, 30, 0.016);
        assert!(!drawn(&rt, TREE), "the tree is done with");
    }
    Ok(())
}

/// The tree at a phone's size.
fn on_a_phone(hub: &mut Hub) {
    if hub.model.wire.threads.is_empty() {
        tree::rewound(hub);
    }
    tree::opened(hub, tree::What::Session);
    hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
}

#[test]
fn a_finger_goes_back_with_one_tap_reaches_every_row_and_closes_the_tree() -> Check {
    let mut rt = draw(on_a_phone, SIZE)?;
    let sent = sent(&rt)?;
    let height = |rt: &Runtime<Win>, key: &str| -> Result<f32, Box<dyn Error>> {
        let tree = rt.elements();
        let hit = tree
            .iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key));
        Ok(hit
            .ok_or_else(|| format!("no {key} in {}", texts(&tree)))?
            .rect[3]
            * ZOOM)
    };
    let (row, _) = first(&rt)?;
    assert!(height(&rt, &row)? >= 31.5, "{}", height(&rt, &row)?);
    press(&mut rt, &format!("{TREE}.close"))?;
    settle(&mut rt, 30, 0.016);
    assert!(!drawn(&rt, TREE));
    assert!(rewinds(&sent).is_empty());
    let mut rt = draw(on_a_phone, SIZE)?;
    let sent = super::tree::sent(&rt)?;
    press(&mut rt, &row)?;
    assert_eq!(rewinds(&sent).len(), 1, "one tap goes");
    Ok(())
}

/// A session of forty prompts, more than the tree draws at once.
fn many(hub: &mut Hub) {
    let entries = (0..40).map(|n| {
        let parent = match n {
            0 => "null".to_owned(),
            n => format!("\"e{}\"", n - 1),
        };
        format!(
            r#"{{"type":"message","id":"e{n}","parentId":{parent},"seq":{n},"timestamp":1,"message":{{"role":"user","content":"Frage {n} über größere Dinge","timestamp":0,"attribution":"user"}}}}"#
        )
    });
    let entries = entries.collect::<Vec<_>>().join(",");
    let line = format!(
        r#"{{"dir":"recv","frame":{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s","update":{{"sessionUpdate":"_yi/replay","contextWindow":128000,"entries":[{entries}],"from":0,"goal":null,"leafId":"e39","name":"Fragen","replayedTo":40}}}}}}}}"#
    );
    let _ = yd_core::wire::replay::play(&mut hub.model, &line);
    on_a_phone(hub);
}

#[test]
fn a_finger_reaches_the_rows_the_tree_does_not_draw() -> Check {
    let mut rt = draw(many, SIZE)?;
    let row = format!("{TREE}.row.e0");
    assert!(!drawn(&rt, &row), "{}", texts(&rt.elements()));
    for _ in 0..4 {
        press(&mut rt, &format!("{TREE}.up"))?;
        settle(&mut rt, 10, 0.016);
    }
    assert!(drawn(&rt, &row), "{}", texts(&rt.elements()));
    let cut = words(&rt, &format!("{TREE}.cut"))?;
    assert_eq!(cut, "[…] rows 1–12 of 40 · Up and Down reach the rest");
    Ok(())
}

/// The session the pane shows, by id.
fn showing(rt: &Runtime<Win>) -> Result<String, Box<dyn Error>> {
    let hub = rt.state.hub.try_borrow()?;
    let shown = crate::chat::pane::shown(&hub, yd_ui::pane::SCENE_PANE);
    Ok(shown.ok_or("no session")?.id.to_string())
}

#[test]
fn a_fork_opens_in_the_pane_from_before_a_prompt_or_after_an_answer() -> Check {
    for (at, position, prefill) in [(2, false, "zweite Frage 🙂"), (3, true, "")] {
        let mut rt = draw(two_prompts, SIZE)?;
        let sent = sent(&rt)?;
        let source = showing(&rt)?;
        menu(&mut rt, MESSAGE_FORK, at)?;
        let asks = asked(&sent, "_yi/fork");
        let ask = asks.first().ok_or("no fork")?;
        assert_eq!(ask.contains(r#""position":"at""#), position, "{ask}");
        assert_eq!(showing(&rt)?, source, "until the server has made it");
        let made = format!(
            r#"{{"jsonrpc":"2.0","id":{},"result":{{"sessionId":"the-fork","_meta":{{"yi":{{"prefill":"{prefill}"}}}}}}}}"#,
            id(ask)?
        );
        hears(&mut rt, &made);
        assert_eq!(showing(&rt)?, "the-fork");
        assert_eq!(words(&rt, BOX)?, prefill);
        let said = words(&rt, "chat-0.composer.unattached")?;
        assert_eq!(said, "Forked. The first chat stays as it is");
        assert!(rewinds(&sent).is_empty(), "the session it is of stays");
    }
    Ok(())
}

#[test]
fn a_refused_fork_says_why_and_leaves_the_session_open() -> Check {
    let mut rt = draw(two_prompts, SIZE)?;
    let sent = sent(&rt)?;
    let source = showing(&rt)?;
    menu(&mut rt, MESSAGE_FORK, 3)?;
    let asks = asked(&sent, "_yi/fork");
    let refused = format!(
        r#"{{"jsonrpc":"2.0","id":{},"error":{{"code":-32601,"message":"method not found"}}}}"#,
        id(asks.first().ok_or("no fork")?)?
    );
    hears(&mut rt, &refused);
    assert_eq!(showing(&rt)?, source);
    let said = words(&rt, "chat-0.composer.unattached")?;
    let old = "Yi could not fork from that message: this host's Yi is too old for it";
    assert_eq!(said, old);
    Ok(())
}
