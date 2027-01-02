//! While a turn runs: Return puts words into it, and what waits can be edited or removed.

use std::error::Error;

use rune::{Key, Runtime};
use yd_core::address::thing::{Inline, Thing};
use yd_core::address::uri::Address;
use yd_core::kind::Kind;
use yd_ui::theme::scale::phone;
use yd_ui::win::{Hub, Win};

use super::acts::ZOOM;
use super::again::{BOX, SIZE, asked, drawn, hears, id, two_prompts};
use super::tree::{Sent, sent, words};
use super::{draw, has, key, press, settle, texts};

type Check = Result<(), Box<dyn Error>>;

const ROW: &str = "chat-0.composer.queued";
const FIRST: &str = "größer, bitte 🙂";
const SECOND: &str = "und die Doku";

fn running(hub: &mut Hub) {
    two_prompts(hub);
    for thread in hub.model.wire.threads.values_mut() {
        thread.state = yd_core::reduce::threads::Run::Running;
    }
}

fn says(rt: &mut Runtime<Win>, words: &str) -> Check {
    press(rt, BOX)?;
    key(rt, Key::Text(words.into()), false);
    key(rt, Key::Enter, false);
    settle(rt, 30, 0.016);
    Ok(())
}

fn answered(rt: &mut Runtime<Win>, sent: &Sent, method: &str, refused: Option<&str>) -> Check {
    let asks = asked(sent, method);
    let ask = asks.last().ok_or_else(|| format!("no {method}"))?;
    let result = match refused {
        Some(why) => format!(r#""error":{{"code":-32000,"message":"{why}"}}"#),
        None => r#""result":{}"#.to_owned(),
    };
    hears(
        rt,
        &format!(r#"{{"jsonrpc":"2.0","id":{},{result}}}"#, id(ask)?),
    );
    settle(rt, 30, 0.016);
    Ok(())
}

/// The running turn reads `words` and shows them as its next message.
fn shown(rt: &mut Runtime<Win>, words: &str) -> Check {
    let (thread, seq) = {
        let hub = rt.state.hub.try_borrow()?;
        let thread = hub.model.wire.threads.values().next().ok_or("no thread")?;
        let yd_core::wire::replay::Sync::Live(last) = thread.sync else {
            return Err("the thread is not followed".into());
        };
        (thread.id.clone(), last.map_or(0, |last| last + 1))
    };
    let message =
        format!(r#"{{"role":"user","content":"{words}","timestamp":1,"attribution":"user"}}"#);
    let event = format!(r#"{{"type":"message_start","message":{message}}}"#);
    let update = format!(r#"{{"sessionUpdate":"_yi/event","seq":{seq},"event":{event}}}"#);
    let params = format!(r#"{{"sessionId":"{}","update":{update}}}"#, thread.as_str());
    let method = "session/update";
    hears(
        rt,
        &format!(r#"{{"jsonrpc":"2.0","method":"{method}","params":{params}}}"#),
    );
    settle(rt, 30, 0.016);
    Ok(())
}

/// Dies with "joins this turn" over a turn that is over: a Yi that takes words into a turn and
/// cannot give them back reads them with the next message, and the row has to say so.
#[test]
fn words_an_older_yi_keeps_past_a_stop_say_when_they_will_be_read() -> Check {
    let mut rt = draw(running, SIZE)?;
    let sent = sent(&rt)?;
    says(&mut rt, FIRST)?;
    key(&mut rt, Key::Escape, false);
    key(&mut rt, Key::Escape, false);
    let ask = asked(&sent, "_yi/unsteer");
    let ask = id(ask.first().ok_or("not asked back")?)?.to_owned();
    let error = r#"{"code":-32601,"message":"method not found"}"#;
    hears(
        &mut rt,
        &format!(r#"{{"jsonrpc":"2.0","id":{ask},"error":{error}}}"#),
    );
    rt.update(|win: &mut Win, _| {
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            for thread in hub.model.wire.threads.values_mut() {
                thread.state = yd_core::reduce::threads::Run::Idle { stop: None };
            }
        }
    });
    settle(&mut rt, 30, 0.016);
    let row = format!("read with your next message · {FIRST}");
    assert!(has(&rt.elements(), &row), "{}", texts(&rt.elements()));
    Ok(())
}

#[test]
fn return_puts_words_into_the_running_turn_and_up_takes_the_newest_back() -> Check {
    let mut rt = draw(running, SIZE)?;
    let sent = sent(&rt)?;
    says(&mut rt, FIRST)?;
    says(&mut rt, SECOND)?;
    let steers = asked(&sent, "_yi/steer");
    assert_eq!(steers.len(), 2);
    assert!(steers[0].contains(FIRST), "{}", steers[0]);
    assert!(asked(&sent, "session/prompt").is_empty());
    for words in [FIRST, SECOND] {
        assert!(has(&rt.elements(), &format!("joins this turn · {words}")));
    }
    key(&mut rt, Key::Up, false);
    let back = asked(&sent, "_yi/unsteer");
    assert!(back.len() == 1 && back[0].contains(SECOND), "{back:?}");
    assert_eq!(words(&rt, BOX)?, "", "the turn may read them first");
    answered(&mut rt, &sent, "_yi/unsteer", None)?;
    assert_eq!(words(&rt, BOX)?, SECOND);
    assert!(!has(&rt.elements(), &format!("joins this turn · {SECOND}")));
    assert!(has(&rt.elements(), &format!("joins this turn · {FIRST}")));
    Ok(())
}

#[test]
fn a_queued_message_is_edited_only_into_an_empty_box_and_removed_at_a_press() -> Check {
    let mut rt = draw(running, SIZE)?;
    let sent = sent(&rt)?;
    says(&mut rt, FIRST)?;
    says(&mut rt, SECOND)?;
    key(&mut rt, Key::Text("ein Entwurf".into()), false);
    press(&mut rt, &format!("{ROW}.0.edit"))?;
    assert!(asked(&sent, "_yi/unsteer").is_empty());
    assert_eq!(words(&rt, BOX)?, "ein Entwurf");
    let why = words(&rt, "chat-0.composer.unattached")?;
    assert_eq!(why, "Send or clear what is in the box first");
    press(&mut rt, &format!("{ROW}.0.remove"))?;
    answered(&mut rt, &sent, "_yi/unsteer", None)?;
    assert_eq!(words(&rt, BOX)?, "ein Entwurf");
    assert!(
        !has(&rt.elements(), &format!("joins this turn · {FIRST}")),
        "{}",
        texts(&rt.elements())
    );
    // The one left was read before its press arrived: the box says so.
    press(&mut rt, &format!("{ROW}.0.remove"))?;
    answered(
        &mut rt,
        &sent,
        "_yi/unsteer",
        Some("und die Doku already reached the model"),
    )?;
    let why = words(&rt, "chat-0.composer.unattached")?;
    assert_eq!(why, "Not done: und die Doku already reached the model");
    shown(&mut rt, SECOND)?;
    assert!(!drawn(&rt, &format!("{ROW}.0.remove")));
    Ok(())
}

/// A turn takes words alone: a message with a file waits for its end, as it did.
#[test]
fn a_message_with_something_attached_waits_and_comes_back_with_it() -> Check {
    fn attached(hub: &mut Hub) {
        running(hub);
        if let Ok(address) = Address::new(Kind::File, "src/über.rs") {
            hub.model.attached.things.push(Thing {
                label: "über.rs".to_owned(),
                address,
                excerpt: None,
                image: None,
            });
        }
    }
    let mut rt = draw(attached, SIZE)?;
    let sent = sent(&rt)?;
    says(&mut rt, FIRST)?;
    assert!(sent.borrow().is_empty(), "{:?}", sent.borrow());
    assert!(rt.state.hub.try_borrow()?.model.attached.things.is_empty());
    key(&mut rt, Key::Up, false);
    settle(&mut rt, 30, 0.016);
    assert_eq!(words(&rt, BOX)?, FIRST);
    assert_eq!(rt.state.hub.try_borrow()?.model.attached.things.len(), 1);
    assert!(sent.borrow().is_empty(), "nothing was asked of the server");
    Ok(())
}

/// Dies with four large pictures sent in one line: the server closes the connection over it.
#[test]
fn a_message_too_large_for_one_line_stays_in_the_box_with_its_pictures() -> Check {
    fn attached(hub: &mut Hub) {
        two_prompts(hub);
        // The head of a one-pixel PNG, and as much after it as Yi takes of one picture.
        let head = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB";
        for n in 0..4 {
            let data = format!("{head}{}", "A".repeat(9_000_000));
            let image = Inline::new("image/png", data).ok();
            if let Ok(address) = Address::new(Kind::File, format!("/tmp/größe{n}.png")) {
                hub.model.attached.things.push(Thing {
                    label: format!("größe{n}.png"),
                    address,
                    excerpt: None,
                    image,
                });
            }
        }
    }
    let mut rt = draw(attached, SIZE)?;
    let sent = sent(&rt)?;
    says(&mut rt, FIRST)?;
    assert!(asked(&sent, "session/prompt").is_empty(), "it was sent");
    assert_eq!(words(&rt, BOX)?, FIRST);
    let why = "Not sent: this message is 34.4 MiB and one holds 32 MiB at most";
    assert_eq!(words(&rt, "chat-0.composer.unattached")?, why);
    let things = |rt: &Runtime<Win>| -> Result<usize, Box<dyn Error>> {
        Ok(rt.state.hub.try_borrow()?.model.attached.things.len())
    };
    assert_eq!(things(&rt)?, 4);
    rt.update(|win: &mut Win, _| {
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            hub.model.attached.things.pop();
        }
    });
    key(&mut rt, Key::Enter, false);
    settle(&mut rt, 30, 0.016);
    assert_eq!(asked(&sent, "session/prompt").len(), 1, "three fit");
    assert_eq!((things(&rt)?, words(&rt, BOX)?), (0, String::new()));
    Ok(())
}

#[test]
fn a_finger_finds_edit_and_remove_beside_a_long_queued_message() -> Check {
    fn on_a_phone(hub: &mut Hub) {
        running(hub);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    }
    let mut rt = draw(on_a_phone, (320.0 / ZOOM, 800.0 / ZOOM))?;
    says(&mut rt, &"und noch größer ".repeat(40))?;
    let tree = rt.elements();
    for part in ["edit", "remove"] {
        let of = format!("{ROW}.0.{part}");
        let found = tree
            .iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(&of));
        let [x, _, w, h] = found.ok_or_else(|| format!("no {of}"))?.rect;
        assert!(h * ZOOM >= 31.5 && w * ZOOM >= 43.5, "{part}: {w} by {h}");
        assert!((x + w) * ZOOM <= 320.0, "{part} is on the screen");
    }
    Ok(())
}

/// Dies with Remove pressed twice in a row on a phone: the first press put the keyboard away, the
/// rows moved, and the second hit nothing.
#[test]
fn a_press_on_a_waiting_row_keeps_the_keyboard_as_it_was() -> Check {
    for part in ["remove", "edit", ""] {
        let mut rt = draw(running, SIZE)?;
        says(&mut rt, FIRST)?;
        let typing = |rt: &Runtime<Win>| rt.state.edits.values().any(|edit| edit.focused);
        assert!(typing(&rt));
        let tree = rt.elements();
        let mut shown = tree.iter().filter(|e| !e.exiting);
        let found = match part {
            "" => shown.find(|e| {
                e.text
                    .as_deref()
                    .is_some_and(|t| t.starts_with("joins this"))
            }),
            part => shown.find(|e| e.key.as_deref() == Some(&format!("{ROW}.0.{part}"))),
        };
        let [x, y, w, h] = found.ok_or_else(|| format!("no {part:?}"))?.rect;
        rt.pointer_down(x + w / 2.0, y + h / 2.0);
        rt.pointer_up(x + w / 2.0, y + h / 2.0);
        settle(&mut rt, 5, 0.016);
        assert!(typing(&rt), "{part:?} put the keyboard away");
        press(&mut rt, "chat-0.conversation")?;
        settle(&mut rt, 5, 0.016);
        assert!(!typing(&rt), "a press on the conversation still does");
    }
    Ok(())
}
