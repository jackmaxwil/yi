//! What a message offers under it: a copy of its words, in the pane and in the reading layout.

use std::error::Error;

use rune::Runtime;
use yd_core::command::by_kind::{ANSWER_COPY, MESSAGE_COPY};
use yd_core::command::table::Target;
use yd_core::ids::EntryId;
use yd_core::kind::Kind;
use yd_ui::pane::SCENE_PANE;
use yd_ui::theme::scale::phone;
use yd_ui::win::{Hub, Win};

use super::super::{acts, finder, scenes};
use super::{draw, has, press, settle, texts};

type Check = Result<(), Box<dyn Error>>;

/// How far a phone zooms the view: its 14-point body over the 11.5 every view is set in.
pub(super) const ZOOM: f32 = 14.0 / 11.5;
const ASKED: &str = "chat-0.message.0";
const REPLY: &str = "chat-0.message.1";
/// What a person types: two lines, not all of it English.
const TYPED: &str = "Fasse `src/über.rs` zusammen 🙂\nund zwar **kurz**";

/// Twelve hundred paragraphs of Markdown, past the 20,000 characters a message draws.
fn long() -> String {
    let lines = (0..1_200).map(|n| format!("{n}. größer und **wärmer** — `x[{n}]`"));
    lines.collect::<Vec<_>>().join("\n\n")
}

/// One question and one answer past the drawing cap, neither of them all ASCII.
fn conversation(hub: &mut Hub) {
    scenes::said(hub, &[scenes::asks(TYPED), scenes::says(&long())]);
}

fn on_a_phone(hub: &mut Hub) {
    conversation(hub);
    hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
}

fn opacity(rt: &Runtime<Win>, key: &str) -> Result<f32, Box<dyn Error>> {
    let tree = rt.elements();
    let at = tree
        .iter()
        .position(|e| !e.exiting && e.key.as_deref() == Some(key))
        .ok_or_else(|| format!("no {key}"))?;
    let [x, y, w, h] = tree.get(at).ok_or("gone")?.rect;
    // Opacity is the group's, so what is drawn is the least over the button.
    let over = tree.iter().filter(|e| {
        let [a, b, c, d] = e.rect;
        !e.exiting && a <= x + 0.5 && b <= y + 0.5 && a + c >= x + w - 0.5 && b + d >= y + h - 0.5
    });
    Ok(over.map(|e| e.opacity).fold(1.0, f32::min))
}

/// Copies from the button under the message keyed `key` and says what the clipboard holds.
fn copies(rt: &mut Runtime<Win>, key: &str) -> Result<String, Box<dyn Error>> {
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    press(rt, &format!("{key}.copy"))?;
    Ok(clipboard.text().ok_or("an empty clipboard")?.to_string())
}

#[test]
fn a_message_is_copied_whole_as_it_was_written_and_says_so_for_a_moment() -> Check {
    for setup in [conversation, on_a_phone] {
        let mut rt = draw(setup, (390.0, 700.0))?;
        settle(&mut rt, 40, 1.0 / 60.0);
        assert!(!has(&rt.elements(), "Copied"));
        assert!(has(&rt.elements(), "20000 of"), "the answer is drawn cut");
        assert_eq!(copies(&mut rt, REPLY)?, long());
        assert!(has(&rt.elements(), "Copied"), "{}", texts(&rt.elements()));
        rt.update(|win: &mut Win, tx| {
            assert!(!acts::tick(win, tx), "its moment is not over");
        });
        settle(&mut rt, 120, 1.0 / 60.0);
        rt.update(|win: &mut Win, tx| {
            assert!(acts::tick(win, tx), "its moment is over");
        });
        settle(&mut rt, 2, 1.0 / 60.0);
        assert!(!has(&rt.elements(), "Copied"));
    }
    Ok(())
}

/// Dies with a kept row that never hears of the copy: at rest nothing else redraws it.
#[test]
fn a_chat_at_rest_says_copied_in_an_earlier_turn_and_in_the_last() -> Check {
    fn rested(hub: &mut Hub) {
        let turn = [scenes::asks(TYPED), scenes::says("Fertig.")];
        scenes::said(hub, &[turn.clone(), turn].concat());
        for thread in hub.model.wire.threads.values_mut() {
            thread.state = yd_core::reduce::threads::Run::Idle { stop: None };
        }
    }
    let mut rt = draw(rested, (390.0, 700.0))?;
    settle(&mut rt, 40, 1.0 / 60.0);
    for at in 0..4 {
        copies(&mut rt, &format!("chat-0.message.{at}"))?;
        rt.frame(0.016);
        let tree = rt.elements();
        let said = format!("chat-0.message.{at}.copied");
        let said = |e: &rune::ElementInfo| !e.exiting && e.key.as_deref() == Some(&said);
        assert!(tree.iter().any(said), "message {at}");
    }
    Ok(())
}

#[test]
fn a_prompt_is_copied_as_it_was_typed_without_what_was_attached() -> Check {
    fn attached(hub: &mut Hub) {
        let sent = format!("{TYPED} yi://file/src/über.rs");
        scenes::said(hub, &[scenes::asks(&sent), scenes::says("Fertig.")]);
    }
    let mut rt = draw(attached, (390.0, 700.0))?;
    assert_eq!(copies(&mut rt, ASKED)?, TYPED);
    Ok(())
}

#[test]
fn a_mac_shows_the_copy_button_under_the_pointer_and_moves_nothing() -> Check {
    fn short(hub: &mut Hub) {
        scenes::said(hub, &[scenes::asks(TYPED), scenes::says("Fertig.")]);
    }
    let mut rt = draw(short, (390.0, 700.0))?;
    let rects = |rt: &Runtime<Win>| {
        let tree = rt.elements().into_iter().filter(|e| !e.exiting);
        tree.map(|e| (e.key, e.rect)).collect::<Vec<_>>()
    };
    let before = rects(&rt);
    for (key, words) in [(ASKED, "bubble"), (REPLY, "answer")] {
        rt.pointer_move(2.0, 2.0);
        settle(&mut rt, 30, 1.0 / 60.0);
        assert!(
            opacity(&rt, &format!("{key}.copy"))? < 0.05,
            "{key} at rest"
        );
        let tree = rt.elements();
        let over = format!("{key}.{words}");
        let on = tree
            .iter()
            .find(|e| e.key.as_deref() == Some(over.as_str()));
        let [x, y, w, h] = on.ok_or(over)?.rect;
        rt.pointer_move(x + w / 2.0, y + h / 2.0);
        settle(&mut rt, 30, 1.0 / 60.0);
        assert!(
            opacity(&rt, &format!("{key}.copy"))? > 0.95,
            "{key} under the pointer"
        );
        assert_eq!(rects(&rt), before, "{key}: nothing moved");
    }
    Ok(())
}

#[test]
fn a_finger_finds_the_copy_button_at_rest_and_at_its_size() -> Check {
    let rt = draw(on_a_phone, (390.0, 700.0))?;
    let tree = rt.elements();
    for key in [ASKED, REPLY] {
        let key = format!("{key}.copy");
        let button = tree.iter().find(|e| e.key.as_deref() == Some(key.as_str()));
        let [x, _, w, h] = button.ok_or_else(|| format!("no {key}"))?.rect;
        // 44 points on the glass.
        assert!(w * ZOOM >= 43.5 && h * ZOOM >= 43.5, "{key}: {w} by {h}");
        assert!(x >= 0.0 && x + w <= 390.0, "{key} is on the screen");
        assert!(opacity(&rt, &key)? > 0.95, "{key} is drawn at rest");
    }
    Ok(())
}

#[test]
fn a_message_being_written_has_no_copy_button_until_it_ends() -> Check {
    let rt = draw(scenes::streaming, (390.0, 900.0))?;
    let tree = rt.elements();
    let writing = |e: &&rune::ElementInfo| {
        let key = e.key.as_deref().unwrap_or_default();
        !e.exiting && key.ends_with(".copy")
    };
    let answers = tree
        .iter()
        .filter(|e| !e.exiting && e.key.as_deref().is_some_and(|k| k.ends_with(".answer")))
        .count();
    let asked = 1;
    assert_eq!(tree.iter().filter(writing).count(), asked + answers - 1);
    Ok(())
}

/// Gives every message of the one thread an entry named by its index, as the server's store does.
fn store(hub: &mut Hub) {
    for thread in hub.model.wire.threads.values_mut() {
        for (n, message) in thread.transcript.messages.iter_mut().enumerate() {
            message.entry = Some(EntryId::new(format!("e{n}")));
        }
    }
}

#[test]
fn the_menu_copies_the_message_the_pointer_was_on() -> Check {
    fn stored(hub: &mut Hub) {
        conversation(hub);
        store(hub);
    }
    let mut rt = draw(stored, (390.0, 700.0))?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    for (key, kind, command, words) in [
        ("bubble", Kind::Message, MESSAGE_COPY, TYPED.to_owned()),
        ("answer", Kind::Answer, ANSWER_COPY, long()),
    ] {
        let at = if kind == Kind::Message { ASKED } else { REPLY };
        let thing = finder::thing_at(
            &*rt.state.hub.try_borrow()?,
            SCENE_PANE,
            &format!("{at}.{key}"),
        );
        let thing = thing.ok_or_else(|| format!("nothing under {at}.{key}"))?;
        assert_eq!(thing.address.kind(), kind);
        let target = Target::Thing(thing.address);
        rt.update(move |win: &mut Win, tx| {
            assert!(super::super::carry(win, tx, command, &target));
        });
        rt.frame(0.016);
        let held = clipboard.text().ok_or("an empty clipboard")?;
        assert_eq!(held.to_string(), words);
        assert!(has(&rt.elements(), "Copied"), "{at} says it was copied");
    }
    Ok(())
}

/// A reply given through the `answer` tool is drawn at the caller's place: a right-click on it
/// found nothing, though the host stores it as a message of its own.
#[test]
fn a_reply_the_answer_tool_gave_is_an_answer_under_the_pointer() -> Check {
    fn stored(hub: &mut Hub) {
        let call = scenes::calls("answer", r#"{"text":"Vier."}"#);
        scenes::said(hub, &[scenes::asks(TYPED), call, scenes::says("Vier.")]);
        store(hub);
    }
    let rt = draw(stored, (390.0, 700.0))?;
    let tree = rt.elements();
    let key = "chat-0.message.1.reply.answer";
    assert!(tree.iter().any(|e| e.key.as_deref() == Some(key)));
    let hub = rt.state.hub.try_borrow()?;
    let thing = finder::thing_at(&hub, SCENE_PANE, key).ok_or("nothing under the pointer")?;
    assert_eq!(thing.address.kind(), Kind::Answer);
    let (_, message) = acts::find(&hub, &thing.address).ok_or("no such message")?;
    let words = message.said().map(|said| acts::words(&said, false));
    assert_eq!(words.as_deref(), Some("Vier."));
    assert_eq!(
        message.entry,
        Some(EntryId::new("e2")),
        "the one the host stored"
    );
    Ok(())
}

/// A phone's chat of short messages, laid out in the points of its zoomed view.
fn short_ones(hub: &mut Hub) {
    let more = scenes::says(&"Und noch größer. ".repeat(12));
    let turn = [
        scenes::asks("Größer? 🙂"),
        scenes::says("Ja, größer."),
        more,
    ];
    scenes::said(hub, &[turn.clone(), turn].concat());
    for thread in hub.model.wire.threads.values_mut() {
        thread.state = yd_core::reduce::threads::Run::Idle { stop: None };
    }
    hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
}

/// A phone showed 58 points, mostly empty, from a bubble to the next message's words.
#[test]
fn a_phones_buttons_stand_close_and_cover_no_words() -> Check {
    for glass in [390.0, 320.0] {
        let mut rt = draw(short_ones, (glass / ZOOM, 1_400.0))?;
        settle(&mut rt, 40, 1.0 / 60.0);
        let tree: Vec<_> = rt.elements().into_iter().filter(|e| !e.exiting).collect();
        let rect = |key: &str| {
            let found = tree.iter().find(|e| e.key.as_deref() == Some(key));
            let found = found.map(|e| e.rect.map(|side| side * ZOOM));
            found.ok_or_else(|| format!("no {key}"))
        };
        // Where each message is drawn, and how far inside that its words are.
        let mut drawn = Vec::new();
        for at in 0..6 {
            let (part, pad) = match at % 3 {
                0 => ("bubble", 6.0 * ZOOM),
                _ => ("answer", 0.0),
            };
            let [_, y, _, h] = rect(&format!("chat-0.message.{at}.{part}"))?;
            drawn.push((y, y + h, pad));
        }
        for (at, pair) in drawn.windows(2).enumerate() {
            let [(_, end, _), (next, ..)] = pair else {
                return Err("no pair".into());
            };
            let space = next - end;
            assert!(space <= 50.0, "after message {at}, {glass} wide: {space}");
        }
        for at in 0..6 {
            let edit = (at % 3 == 0).then(|| format!("chat-0.message.{at}.edit"));
            for key in edit
                .into_iter()
                .chain([format!("chat-0.message.{at}.copy")])
            {
                let [x, y, w, h] = rect(&key)?;
                assert!(w >= 43.5 && h >= 43.5, "{key}: {w} by {h}");
                assert!(x >= -0.5 && x + w <= glass + 0.5, "{key} is on the screen");
                for (n, (top, end, pad)) in drawn.iter().enumerate() {
                    let apart = y + h <= top + pad + 0.5 || end - pad <= y + 0.5;
                    assert!(
                        apart,
                        "{key}, {y} by {h}, covers message {n}, {top} to {end}"
                    );
                }
            }
        }
        // The whole of the 44 points is pressed, not only the part on the row.
        for (at, words) in [(0, "Größer? 🙂"), (1, "Ja, größer.")] {
            let [x, y, w, h] = rect(&format!("chat-0.message.{at}.copy"))?.map(|v| v / ZOOM);
            for edge in [y + 1.0, y + h - 1.0] {
                let clipboard = rune::clipboard::memory();
                rt.use_clipboard(&clipboard);
                rt.pointer_down(x + w / 2.0, edge);
                rt.pointer_up(x + w / 2.0, edge);
                rt.frame(0.016);
                let held = clipboard.text();
                let held = held.ok_or_else(|| format!("message {at}: nothing at {edge}"))?;
                assert_eq!(held.to_string(), words);
            }
        }
    }
    Ok(())
}
