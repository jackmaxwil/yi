//! A sent message written again: its words in the box, and Send that goes back to before it.

use std::error::Error;

use rune::{Key, Runtime};
use yd_core::command::by_kind::ANSWER_REWIND;
use yd_core::grid::windows::{Pane, Scope};
use yd_core::pane::PaneKind;
use yd_core::reduce::step::commands::PROMPT;
use yd_ui::pane::SCENE_PANE;
use yd_ui::theme::scale::phone;
use yd_ui::win::{Hub, Win};

use super::super::{acts, scenes, tree::REWOUND};
use super::acts::ZOOM;
use super::tree::{Sent, sent, words};
use super::{draw, has, key, press, settle, texts};

type Check = Result<(), Box<dyn Error>>;

pub(super) const BOX: &str = "chat-0.composer.input";
const LINE: &str = "chat-0.composer.again";
/// The recorded thread's second prompt: its place, its entry and its own turn.
const SECOND: &str = "chat-0.message.2";
pub(super) const SIZE: (f32, f32) = (390.0, 750.0);
const MORE: &str = " größer 🙂";

/// The recording's frame at `row`, as it went over the wire.
pub(super) fn recorded(row: usize) -> Result<&'static str, Box<dyn Error>> {
    let line = REWOUND.lines().nth(row).ok_or("no such row")?;
    let (_, frame) = line.split_once("\"frame\":").ok_or("no frame")?;
    Ok(frame.strip_suffix('}').ok_or("no end")?)
}

/// The id of the request `line`, as it is written.
pub(super) fn id(line: &str) -> Result<&str, Box<dyn Error>> {
    let (_, rest) = line.split_once("\"id\":").ok_or("no id")?;
    Ok(rest.split(',').next().ok_or("no id")?)
}

/// What the request `line` asks with.
pub(super) fn params(line: &str) -> Option<&str> {
    line.split_once("\"params\":").map(|(_, params)| params)
}

/// A real server's thread of two answered prompts, just before the client rewound it.
pub(super) fn two_prompts(hub: &mut Hub) {
    let lines: Vec<&str> = REWOUND.lines().take(45).collect();
    let _ = yd_core::wire::replay::play(&mut hub.model, &lines.join("\n"));
}

pub(super) fn hears(rt: &mut Runtime<Win>, frame: &str) {
    let line = frame.to_owned();
    rt.update(move |win: &mut Win, _| {
        let event = yd_core::wire::event::WireEvent::Line(line.clone());
        yd_ui::win::dispatch(win, yd_core::msg::Msg::Wire(event));
    });
    rt.frame(0.016);
    rt.update(|win: &mut Win, tx| {
        super::super::tick(win, tx);
    });
    settle(rt, 3, 0.016);
}

/// What was asked of the server by `method`, each its whole frame.
pub(super) fn asked(sent: &Sent, method: &str) -> Vec<String> {
    let named = format!("\"method\":\"{method}\"");
    let lines = sent.borrow();
    let lines = lines.iter().filter(|line| line.contains(&named));
    lines.cloned().collect()
}

pub(super) fn drawn(rt: &Runtime<Win>, key: &str) -> bool {
    let tree = rt.elements();
    tree.iter()
        .any(|e| !e.exiting && e.key.as_deref() == Some(key))
}

/// The thread with a draft in its box, then its second prompt picked to be edited and added to.
fn edited(setup: fn(&mut Hub)) -> Result<Runtime<Win>, Box<dyn Error>> {
    let mut rt = draw(setup, SIZE)?;
    press(&mut rt, BOX)?;
    key(&mut rt, Key::Text("ein Entwurf".into()), false);
    press(&mut rt, &format!("{SECOND}.edit"))?;
    assert_eq!(words(&rt, BOX)?, "second question");
    assert!(drawn(&rt, LINE), "{}", texts(&rt.elements()));
    key(&mut rt, Key::Text(MORE.into()), false);
    settle(&mut rt, 30, 0.016);
    Ok(rt)
}

/// Dies with Yi's question about a clash put over an old message being written anew, whose box
/// was emptied.
#[test]
fn a_box_with_an_emptied_edit_is_still_in_use() -> Check {
    let mut rt = edited(two_prompts)?;
    let held = |rt: &Runtime<Win>| -> Result<bool, Box<dyn Error>> {
        let hub = rt.state.hub.try_borrow()?;
        let thread = hub.model.wire.threads.keys().next().ok_or("no thread")?;
        Ok(crate::chat::composer::holds(&hub, thread))
    };
    let chat = Pane {
        id: SCENE_PANE,
        kind: PaneKind::Chat,
        seated: false,
        scope: Scope::Window,
        thing: None,
        at: None,
        unseen: false,
    };
    rt.state.hub.try_borrow_mut()?.model.grid.panes.push(chat);
    let empty = |rt: &mut Runtime<Win>| -> Check {
        key(rt, Key::Command('a'), true);
        key(rt, Key::Backspace, false);
        settle(rt, 3, 0.016);
        assert_eq!(words(rt, BOX)?, "");
        Ok(())
    };
    empty(&mut rt)?;
    assert!(held(&rt)?, "the edit goes on");
    key(&mut rt, Key::Escape, false);
    empty(&mut rt)?;
    assert!(!held(&rt)?);
    Ok(())
}

#[test]
fn an_edit_goes_back_first_and_sends_the_new_words_once_the_server_has() -> Check {
    let mut rt = edited(two_prompts)?;
    let sent = sent(&rt)?;
    key(&mut rt, Key::Enter, false);
    let asks = asked(&sent, "_yi/rewind");
    let [rewind] = asks.as_slice() else {
        return Err(format!("{} rewinds", asks.len()).into());
    };
    assert_eq!(
        params(rewind),
        params(recorded(45)?),
        "as a real client asked"
    );
    assert!(
        asked(&sent, "session/prompt").is_empty(),
        "not before the answer"
    );
    assert_eq!(
        words(&rt, BOX)?,
        format!("second question{MORE}"),
        "still in the box"
    );
    hears(&mut rt, recorded(46)?);
    let answer = recorded(47)?;
    let ours = format!("\"id\":{},", id(rewind)?);
    hears(&mut rt, &answer.replacen("\"id\":4,", &ours, 1));
    let prompts = asked(&sent, "session/prompt");
    let [prompt] = prompts.as_slice() else {
        return Err(format!("{} prompts", prompts.len()).into());
    };
    let said = format!(r#""text":"second question{MORE}""#);
    assert!(prompt.contains(&said), "{prompt}");
    assert_eq!(
        words(&rt, BOX)?,
        "ein Entwurf",
        "the draft from before is back"
    );
    assert!(!drawn(&rt, LINE), "the edit is over");
    Ok(())
}

#[test]
fn a_cancelled_edit_leaves_the_box_as_it_was_and_asks_nothing() -> Check {
    for by_key in [true, false] {
        let mut rt = edited(two_prompts)?;
        let sent = sent(&rt)?;
        match by_key {
            true => key(&mut rt, Key::Escape, false),
            false => press(&mut rt, &format!("{LINE}.cancel"))?,
        }
        settle(&mut rt, 3, 0.016);
        assert_eq!(words(&rt, BOX)?, "ein Entwurf");
        assert!(!drawn(&rt, LINE));
        assert_eq!(asked(&sent, "_yi/rewind").len(), 0);
        // The next Send is a plain prompt again.
        press(&mut rt, BOX)?;
        key(&mut rt, Key::Enter, false);
        assert_eq!(asked(&sent, "_yi/rewind").len(), 0);
        assert_eq!(asked(&sent, "session/prompt").len(), 1, "{}", PROMPT.0);
    }
    Ok(())
}

/// Dies with the words lost, or sent after what looked like a cancel: Esc and the edit button of
/// another message both ended an edit that was already on its way.
#[test]
fn an_edit_on_its_way_is_neither_cancelled_nor_replaced() -> Check {
    for esc in [true, false] {
        let mut rt = edited(two_prompts)?;
        let sent = sent(&rt)?;
        key(&mut rt, Key::Enter, false);
        let asks = asked(&sent, "_yi/rewind");
        match esc {
            true => key(&mut rt, Key::Escape, false),
            false => rt.update(|win: &mut Win, tx| {
                crate::chat::composer::again::begin(win, tx, SCENE_PANE, 0);
            }),
        }
        settle(&mut rt, 3, 0.016);
        assert_eq!(words(&rt, BOX)?, format!("second question{MORE}"));
        assert!(drawn(&rt, LINE), "esc: {esc}");
        let refused = format!(
            r#"{{"jsonrpc":"2.0","id":{},"error":{{"code":-32602,"message":"the current turn is still running"}}}}"#,
            id(asks.first().ok_or("no rewind")?)?
        );
        hears(&mut rt, &refused);
        assert_eq!(words(&rt, BOX)?, format!("second question{MORE}"));
        key(&mut rt, Key::Escape, false);
        settle(&mut rt, 3, 0.016);
        assert_eq!(words(&rt, BOX)?, "ein Entwurf", "refused, it can be left");
    }
    Ok(())
}

#[test]
fn a_refused_edit_keeps_the_words_and_says_what_the_server_said() -> Check {
    let mut rt = edited(two_prompts)?;
    let sent = sent(&rt)?;
    key(&mut rt, Key::Enter, false);
    let asks = asked(&sent, "_yi/rewind");
    // What Yi's `_yi/rewind` answers while another client's turn runs.
    let refused = format!(
        r#"{{"jsonrpc":"2.0","id":{},"error":{{"code":-32602,"message":"the current turn is still running"}}}}"#,
        id(asks.first().ok_or("no rewind")?)?
    );
    hears(&mut rt, &refused);
    assert_eq!(words(&rt, BOX)?, format!("second question{MORE}"));
    let said = "Not sent: the current turn is still running";
    assert!(has(&rt.elements(), said), "{}", texts(&rt.elements()));
    assert!(drawn(&rt, LINE), "it is still an edit");
    assert!(asked(&sent, "session/prompt").is_empty());
    key(&mut rt, Key::Enter, false);
    assert_eq!(asked(&sent, "_yi/rewind").len(), 2, "and can be sent again");
    Ok(())
}

/// What a Yi before this one answered for a branch that was left, its id and all.
#[test]
fn a_refusal_that_names_an_entry_is_said_in_plain_words() -> Check {
    let refused = |ask: &str| -> Result<String, Box<dyn Error>> {
        let why = "the new leaf 01a2b093-7f7d-7a2c-9d2b-0123456789ab is not on the main branch";
        let id = id(ask)?;
        Ok(format!(
            r#"{{"jsonrpc":"2.0","id":{id},"error":{{"code":-32602,"message":"{why}"}}}}"#
        ))
    };
    let mut rt = edited(two_prompts)?;
    let sent = sent(&rt)?;
    key(&mut rt, Key::Enter, false);
    let answer = refused(asked(&sent, "_yi/rewind").first().ok_or("no rewind")?)?;
    hears(&mut rt, &answer);
    let said = words(&rt, "chat-0.composer.unattached")?;
    assert_eq!(said, "Not sent: Yi could not go back to that message");
    assert_eq!(words(&rt, BOX)?, format!("second question{MORE}"));

    let mut rt = draw(two_prompts, SIZE)?;
    let sent = self::sent(&rt)?;
    super::back::menu(&mut rt, ANSWER_REWIND, 3)?;
    press(&mut rt, "chat-0.composer.back.talk")?;
    let answer = refused(asked(&sent, "_yi/rewind").first().ok_or("no rewind")?)?;
    hears(&mut rt, &answer);
    let said = words(&rt, "chat-0.composer.unattached")?;
    assert_eq!(said, "Yi could not go back to that message");
    Ok(())
}

/// Another app went on with the conversation while the words were written here.
#[test]
fn an_edit_of_a_conversation_that_went_on_is_not_sent_unasked() -> Check {
    let mut rt = edited(two_prompts)?;
    let sent = sent(&rt)?;
    rt.update(|win: &mut Win, _| {
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            for thread in hub.model.wire.threads.values_mut() {
                let messages = &mut thread.transcript.messages;
                if let Some(mut more) = messages.last().cloned() {
                    more.entry = Some(yd_core::ids::EntryId::new("from-the-phone"));
                    messages.push(more);
                }
            }
        }
    });
    key(&mut rt, Key::Enter, false);
    settle(&mut rt, 3, 0.016);
    assert_eq!(asked(&sent, "_yi/rewind").len(), 0);
    assert_eq!(words(&rt, BOX)?, format!("second question{MORE}"));
    let said = "Not sent: this conversation went on while you edited";
    assert!(has(&rt.elements(), said), "{}", texts(&rt.elements()));
    key(&mut rt, Key::Enter, false);
    assert_eq!(
        asked(&sent, "_yi/rewind").len(),
        1,
        "the second Send means it"
    );
    Ok(())
}

/// Another app rewound past the message: the words are a new prompt's, beside the draft.
#[test]
fn an_edit_of_a_message_that_is_gone_keeps_every_word_written() -> Check {
    let mut rt = edited(two_prompts)?;
    let sent = sent(&rt)?;
    hears(&mut rt, recorded(46)?);
    key(&mut rt, Key::Enter, false);
    settle(&mut rt, 3, 0.016);
    let held = words(&rt, BOX)?;
    assert!(held.contains("second question größer"), "{held}");
    assert!(held.contains("ein Entwurf"), "{held}");
    assert!(!drawn(&rt, LINE));
    assert!(sent.borrow().iter().all(|line| !line.contains("rewind")));
    assert!(has(&rt.elements(), "no longer in this conversation"));
    Ok(())
}

#[test]
fn a_message_that_cannot_be_edited_now_says_why_and_leaves_the_box_alone() -> Check {
    fn running(hub: &mut Hub) {
        two_prompts(hub);
        for thread in hub.model.wire.threads.values_mut() {
            thread.state = yd_core::reduce::threads::Run::Running;
        }
    }
    fn unsaved(hub: &mut Hub) {
        two_prompts(hub);
        for thread in hub.model.wire.threads.values_mut() {
            for message in &mut thread.transcript.messages {
                message.entry = None;
            }
        }
    }
    for (setup, why) in [
        (running as fn(&mut Hub), "Wait for the turn to end"),
        (unsaved, "not saved yet"),
    ] {
        let mut rt = draw(setup, SIZE)?;
        press(&mut rt, BOX)?;
        key(&mut rt, Key::Text("ein Entwurf".into()), false);
        press(&mut rt, &format!("{SECOND}.edit"))?;
        assert_eq!(words(&rt, BOX)?, "ein Entwurf");
        assert!(!drawn(&rt, LINE));
        let notes = words(&rt, "chat-0.composer.unattached")?;
        assert!(notes.contains(why), "{notes}");
    }
    Ok(())
}

/// The smallest PNG there is: one clear pixel.
const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

/// The prompt as Yi stores one sent with a picture: its name on a line after the words.
fn pictured(hub: &mut Hub) {
    let long = "größer und wärmer. ".repeat(1_200);
    let words = format!("{}\n\nAttached: Übersicht.png\n", long.trim());
    let words = words.replace('\n', "\\n");
    let user = format!(
        r#"{{"role":"user","content":[{{"type":"text","text":"{words}"}},{{"type":"image","data":"{PIXEL}","mimeType":"image/png"}}],"timestamp":0,"attribution":"user"}}"#
    );
    scenes::said(hub, &[user, scenes::says("Gut.")]);
    for thread in hub.model.wire.threads.values_mut() {
        thread.state = yd_core::reduce::threads::Run::Idle { stop: None };
        for (n, message) in thread.transcript.messages.iter_mut().enumerate() {
            message.entry = Some(yd_core::ids::EntryId::new(format!("e{n}")));
        }
    }
}

#[test]
fn an_edited_message_takes_all_its_words_and_its_picture_along() -> Check {
    let mut rt = draw(pictured, SIZE)?;
    let sent = sent(&rt)?;
    rt.update(|win: &mut Win, tx| {
        crate::chat::composer::again::begin(win, tx, SCENE_PANE, 0);
    });
    settle(&mut rt, 3, 0.016);
    // What every chat's next prompt takes along holds nothing of it, before and after a refusal.
    let shared = |rt: &Runtime<Win>| -> Result<usize, Box<dyn Error>> {
        Ok(rt.state.hub.try_borrow()?.model.attached.things.len())
    };
    let picture = format!("{LINE}.picture.0");
    assert_eq!(words(&rt, &picture)?, "Übersicht.png ×");
    assert_eq!(shared(&rt)?, 0);
    key(&mut rt, Key::Enter, false);
    assert_eq!(shared(&rt)?, 0);
    let asks = asked(&sent, "_yi/rewind");
    let refused = r#""error":{"code":-32602,"message":"the current turn is still running"}"#;
    let ask = id(asks.first().ok_or("no rewind")?)?;
    hears(
        &mut rt,
        &format!(r#"{{"jsonrpc":"2.0","id":{ask},{refused}}}"#),
    );
    assert_eq!(words(&rt, &picture)?, "Übersicht.png ×");
    assert_eq!(shared(&rt)?, 0);
    key(&mut rt, Key::Enter, false);
    let asks = asked(&sent, "_yi/rewind");
    let id = id(asks.get(1).ok_or("not sent again")?)?;
    let answer = format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{"unsent":"größer"}}}}"#);
    hears(&mut rt, &answer);
    let prompts = asked(&sent, "session/prompt");
    let prompt = prompts.first().ok_or("no prompt")?;
    let long = "größer und wärmer. ".repeat(1_200);
    let typed = format!(r#""text":"{}""#, long.trim());
    assert_eq!(prompt.matches(&typed).count(), 1, "every word, once");
    assert_eq!(prompt.matches(PIXEL).count(), 1);
    assert_eq!(prompt.matches("Attached: Übersicht.png").count(), 1);
    let hub = rt.state.hub.try_borrow()?;
    assert!(hub.model.attached.things.is_empty(), "and stays with it");
    Ok(())
}

#[test]
fn a_picture_taken_off_an_edited_message_is_not_sent() -> Check {
    let mut rt = draw(pictured, SIZE)?;
    let sent = sent(&rt)?;
    rt.update(|win: &mut Win, tx| {
        crate::chat::composer::again::begin(win, tx, SCENE_PANE, 0);
    });
    settle(&mut rt, 30, 0.016);
    press(&mut rt, &format!("{LINE}.picture.0"))?;
    settle(&mut rt, 30, 0.016);
    assert!(!drawn(&rt, &format!("{LINE}.picture.0")));
    press(&mut rt, "chat-0.composer.send")?;
    let asks = asked(&sent, "_yi/rewind");
    let id = id(asks.first().ok_or("no rewind")?)?;
    let answer = format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{"unsent":"größer"}}}}"#);
    hears(&mut rt, &answer);
    let prompts = asked(&sent, "session/prompt");
    assert_eq!(
        prompts.first().ok_or("no prompt")?.matches(PIXEL).count(),
        0
    );
    Ok(())
}

#[test]
fn a_finger_finds_the_edit_button_and_the_way_out_at_its_size() -> Check {
    fn finger(hub: &mut Hub) {
        two_prompts(hub);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    }
    let mut rt = draw(finger, SIZE)?;
    let size = |rt: &Runtime<Win>, key: &str| -> Result<[f32; 2], Box<dyn Error>> {
        let tree = rt.elements();
        let hit = tree
            .iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key));
        let [_, _, w, h] = hit.ok_or_else(|| format!("no {key}"))?.rect;
        Ok([w * ZOOM, h * ZOOM])
    };
    let [w, h] = size(&rt, &format!("{SECOND}.edit"))?;
    assert!(w >= 43.5 && h >= 43.5, "{w} by {h}");
    press(&mut rt, &format!("{SECOND}.edit"))?;
    settle(&mut rt, 20, 0.016);
    assert_eq!(words(&rt, BOX)?, "second question");
    let [w, h] = size(&rt, &format!("{LINE}.cancel"))?;
    assert!(w >= 43.5 && h >= 31.5, "{w} by {h}");
    assert!(acts::copied(&*rt.state.hub.try_borrow()?).is_none());
    Ok(())
}

/// On a phone the line over the box took two rows of it.
#[test]
fn the_words_over_a_phones_box_take_one_row_of_it() -> Check {
    fn finger(hub: &mut Hub) {
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    }
    fn editing(hub: &mut Hub) {
        crate::chat::composer::again::scene(hub);
        finger(hub);
    }
    fn going(hub: &mut Hub) {
        crate::chat::composer::back::scene(hub);
        finger(hub);
    }
    for (setup, words) in [
        (editing as fn(&mut Hub), "Editing. Send"),
        (going, "Go back to before"),
    ] {
        let rt = draw(setup, (390.0 / ZOOM, 844.0 / ZOOM))?;
        let tree = rt.elements();
        let said = |e: &&rune::ElementInfo| e.text.as_deref().is_some_and(|t| t.starts_with(words));
        let line = tree.iter().find(said).ok_or("no line")?;
        assert!(line.rect[3] < 20.0, "{words}: {:?}", line.rect);
        let cancel = tree.iter().find(|e| e.text.as_deref() == Some("Cancel"));
        let [x, _, w, _] = cancel.ok_or("no way out")?.rect;
        assert!((x + w) * ZOOM <= 390.0, "Cancel is on the screen");
    }
    Ok(())
}
