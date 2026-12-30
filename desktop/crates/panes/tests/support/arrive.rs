//! An approval or a question that comes while a card or a list is open over the box: it is on
//! screen as it comes, and a key answers the one that stands there.

use std::error::Error;

use rune::{Key, KeyEvent, Mods, Runtime};
use yd_core::address::uri::Address;
use yd_core::command::table::{Run, Target};
use yd_core::kind::Kind;
use yd_core::pane::PaneKind;
use yd_core::reduce::step::commands::ALLOW;
use yd_ui::grid_view::view;
use yd_ui::menu::{command_box, context};
use yd_ui::win::Win;

use super::does::{App, Sent, ending, playing, tap};
use super::gaps::{
    APPROVAL, ASK, Room, answer_with, asked, asks_card, card, chord, fit, hidden, plays, press,
    write,
};

type Fault = Box<dyn Error>;
type Check = Result<(), Fault>;

/// Each recording's line before the one an ask comes with, and the line after it.
const ASKS: [(&str, usize, usize, [&str; 2]); 2] = [
    (APPROVAL, 26, 29, [".command", ".approval.allow"]),
    (ASK, 120, 136, [".question.prompt", ".question.option.1"]),
];
const OPEN: [&str; 4] = ["/watch", "/quota all", "/secret github.token", "/"];

/// `words` open in `room`, with ask `nth` of [`ASKS`] still to come.
pub fn open(app: &App, room: Room, nth: usize, words: &str) -> Result<(Runtime<Win>, Sent), Fault> {
    let (recording, until, ..) = ASKS[nth];
    let (mut runtime, sent) = playing(app, recording, until)?;
    runtime.on_key = Some(app.keys);
    runtime.set_system_reduced_motion(true);
    fit(&mut runtime, room);
    match words {
        "/" => {
            tap(&mut runtime, ".composer.input")?;
            write(&mut runtime, words);
        }
        _ => card(&mut runtime, &sent, words)?,
    }
    Ok((runtime, sent))
}

pub fn comes(runtime: &mut Runtime<Win>, nth: usize) -> Check {
    let (recording, from, to, _) = ASKS[nth];
    let lines: Vec<&str> = recording.lines().take(to).skip(from).collect();
    plays(runtime, &lines.join("\n"))
}

/// How much of what is asked and of its first answer is off the screen, beyond what the
/// scroller over the box has no room for.
pub fn off(runtime: &Runtime<Win>, room: Room, nth: usize) -> Result<f32, Fault> {
    let [asks, answer] = ASKS[nth].3;
    let (asks, answer) = (ending(runtime, asks)?, ending(runtime, answer)?);
    let tall = answer.rect[1] + answer.rect[3] - asks.rect[1];
    let over = tall - ending(runtime, "above-the-box")?.visible[3];
    let mut most: f32 = 0.0;
    for one in [asks, answer] {
        most = most.max(hidden(runtime, room, &one.key.ok_or("no key")?)?);
    }
    Ok(most - over.max(0.0) * runtime.zoom())
}

/// Scrolls up to the top of what is open over the box, as a person does to read it.
pub fn away(runtime: &mut Runtime<Win>, words: &str) -> Check {
    let part = match words {
        "/watch" => ".composer.watching",
        "/quota all" => ".composer.limits",
        "/" => ".composer.commands",
        _ => ".composer.secret",
    };
    let key = ending(runtime, part)?.key.ok_or("no key")?;
    runtime.update(move |_, tx| tx.scroll_key_to(key, 0.0));
    (0..3).for_each(|_| _ = runtime.frame(1.0 / 60.0));
    Ok(())
}

/// Dies with an approval or a question that comes out of sight, or that a later line of the
/// chat brings back once the person scrolled away from it.
pub fn an_ask_comes_into_view(app: &App, rooms: &[Room]) -> Check {
    let mut missed = Vec::new();
    for (at, room) in rooms.iter().enumerate() {
        for (nth, words) in (0..ASKS.len()).flat_map(|n| OPEN.map(|words| (n, words))) {
            // Scrolled up in what is open, in every other room.
            let scrolled = (at + nth) % 2 == 1;
            let (mut runtime, _) = open(app, *room, nth, words)?;
            if scrolled {
                away(&mut runtime, words)?;
            }
            comes(&mut runtime, nth)?;
            let past = off(&runtime, *room, nth)?;
            if past > 1.0 {
                let ask = ASKS[nth].3[1];
                missed.push(format!(
                    "{ask} over {words}, {scrolled}: {past:.0} in {room:?}"
                ));
            }
            away(&mut runtime, words)?;
            let before = off(&runtime, *room, nth)?;
            let (recording, from, ..) = ASKS[nth];
            let again: Vec<&str> = recording.lines().take(from).skip(from - 1).collect();
            plays(&mut runtime, &again.join("\n"))?;
            assert_eq!(off(&runtime, *room, nth)?, before, "{words} moved it");
        }
    }
    assert_eq!(missed, Vec::<String>::new());
    Ok(())
}

/// The answers sent since the last look.
fn answers(sent: &Sent) -> Vec<String> {
    let mut sent = sent.borrow_mut();
    let is = |line: &String| line.contains("\"outcome\"") || line.contains("session/prompt");
    let found = sent.iter().filter(|line| is(line)).cloned().collect();
    sent.clear();
    found
}

/// Whether the question on the card is `words`.
fn asks(runtime: &Runtime<Win>, words: &str) -> bool {
    let card = ending(runtime, ".question.prompt").ok();
    let is = |text: &str| text == words.replace("\\n", "\n");
    card.and_then(|card| card.text).as_deref().is_some_and(is)
}

/// Dies with a value half typed lost, sent, or given to the ask that came over it.
pub fn a_secret_being_typed_outlasts_an_ask(app: &App, room: Room) -> Check {
    for nth in 0..ASKS.len() {
        let (mut runtime, sent) = open(app, room, nth, "/secret github.token")?;
        write(&mut runtime, "größe");
        answers(&sent);
        comes(&mut runtime, nth)?;
        write(&mut runtime, "-1");
        assert!(asked(&sent, "_yi/secret").is_err(), "it left by itself");
        press(&mut runtime, Key::Enter);
        assert_eq!(asked(&sent, "_yi/secret")?["params"]["value"], "größe-1");
        assert_eq!(answers(&sent), Vec::<String>::new());
    }
    Ok(())
}

/// Dies with a key deaf to an ask or a question that stands there with its end, its answers or
/// all of it out of view, or with one of over 2,000 characters, or with a digit or a Return over a
/// menu heard.
pub fn a_key_answers_the_ask_that_stands_there(app: &App, room: Room) -> Check {
    let long = "Größe\\n".repeat(429);
    for (key, cmd, sends) in [
        (Key::Enter, false, "allow_once"),
        (Key::Enter, true, "allow_always"),
        (Key::Escape, false, "reject_once"),
    ] {
        let (mut runtime, sent) = asking(app, room, 0, [COMMAND, &long])?;
        let allow = ending(&runtime, ASKS[0].3[1])?.key.ok_or("no key")?;
        let past = hidden(&runtime, room, &allow)?;
        assert!(past > 1.0 || !app.touch, "all of it fits");
        chord(&mut runtime, key, cmd);
        let given = answers(&sent);
        assert!(given.len() == 1 && given[0].contains(sends), "{given:?}");
    }
    let (mut runtime, _) = asking(app, room, 1, [QUESTION, &long])?;
    runtime.update(|win, _| {
        assert!(context::secondary(win, [20.0, 80.0], "code-0.line.0", None));
    });
    press(&mut runtime, Key::Text("1".to_owned()));
    assert!(!asks(&runtime, NEXT), "a digit over a menu");
    let option = ending(&runtime, ASKS[1].3[1])?.key.ok_or("no key")?;
    runtime.update(move |_, tx| tx.focus(option, true));
    press(&mut runtime, Key::Enter);
    assert!(!asks(&runtime, NEXT), "Return on an answer under a menu");
    runtime.update(|win, _| _ = yd_ui::menu::shut(win));
    press(&mut runtime, Key::Text("1".to_owned()));
    assert!(asks(&runtime, NEXT), "a digit");
    // Scrolled away under an open card: words from the box, then Return on an approval.
    let (mut runtime, _) = open(app, room, 1, "/quota all")?;
    comes(&mut runtime, 1)?;
    tap(&mut runtime, ".composer.input")?;
    write(&mut runtime, "Größe behalten");
    away(&mut runtime, "/quota all")?;
    assert!(off(&runtime, room, 1)? > 1.0, "all of it fits");
    press(&mut runtime, Key::Enter);
    assert!(asks(&runtime, NEXT), "the words");
    let (mut runtime, sent) = open(app, room, 0, "/quota all")?;
    comes(&mut runtime, 0)?;
    runtime.update(|_, tx| tx.blur());
    away(&mut runtime, "/quota all")?;
    answers(&sent);
    chord(&mut runtime, Key::Enter, false);
    assert_eq!(answers(&sent).len(), 1);
    Ok(())
}

/// Dies with an approval beside a question that a key does not answer, or a question beside an
/// approval that words sent from the box do not.
pub fn an_approval_beside_a_question_is_answered(app: &App, room: Room) -> Check {
    let (mut runtime, sent) = open(app, room, 1, "/watch")?;
    comes(&mut runtime, 1)?;
    let session = |lines: &str| {
        Some(
            lines
                .split_once("\"sessionId\"")?
                .1
                .split('"')
                .nth(1)?
                .to_owned(),
        )
    };
    let (theirs, ours) = (session(APPROVAL), session(ASK));
    let (theirs, ours) = (theirs.ok_or("no session")?, ours.ok_or("no session")?);
    let ask = APPROVAL.lines().nth(ASKS[0].1).ok_or("no ask")?;
    plays(&mut runtime, &ask.replace(&theirs, &ours))?;
    ending(&runtime, ".question.prompt")?;
    ending(&runtime, ".approval.allow")?;
    tap(&mut runtime, ".composer.input")?;
    chord(&mut runtime, Key::Enter, false);
    let given = answers(&sent);
    assert!(
        given.len() == 1 && given[0].contains("allow_once"),
        "{given:?}"
    );
    write(&mut runtime, "Größe behalten");
    away(&mut runtime, "/watch")?;
    press(&mut runtime, Key::Enter);
    assert!(asks(&runtime, NEXT), "the words answered nothing");
    Ok(())
}

/// Dies with an approval pushed out of view as the card over it is filled in, or with one that
/// waited already in the way of the card.
pub fn a_card_filled_in_leaves_an_ask_in_view(app: &App, room: Room) -> Check {
    for late in [true, false] {
        let (recording, before, after, _) = ASKS[0];
        let to = if late { before } else { after };
        let (mut runtime, sent) = playing(app, recording, to)?;
        runtime.set_system_reduced_motion(true);
        fit(&mut runtime, room);
        let ask = asks_card(&mut runtime, &sent, "/quota all")?.ok_or("nothing asked")?;
        if late {
            comes(&mut runtime, 0)?;
        }
        answer_with(&mut runtime, &ask)?;
        let close = ending(&runtime, ".limits.close")?.key.ok_or("no key")?;
        let past = match late {
            true => off(&runtime, room, 0)?,
            false => hidden(&runtime, room, &close)?,
        };
        assert!(past <= 1.0, "late {late}: {past}");
    }
    Ok(())
}

/// A key the person holds down: one press, and then the keyboard's own repeats.
fn holds(runtime: &mut Runtime<Win>, key: &Key, physical: rune::PhysicalKeyCode) {
    let (key, mods) = (key.clone(), Mods::default());
    for repeat in [false, true, true, true, true] {
        let event = rune::PhysicalInput::Key {
            key: physical,
            mods,
            pressed: true,
            repeat,
            text: None,
            consumed_mods: Mods::default(),
        };
        let key = key.clone();
        runtime.physical_key_input(event, KeyEvent { key, mods }, None);
        super::does::settle(runtime);
    }
}

/// Dies with one Return or digit, held down, answering every ask that waits.
pub fn a_held_key_answers_one_ask(app: &App, room: Room) -> Check {
    for focused in [true, false] {
        let (mut runtime, sent) = open(app, room, 0, "/")?;
        press(&mut runtime, Key::Backspace);
        comes(&mut runtime, 0)?;
        let ask = APPROVAL.lines().nth(ASKS[0].1).ok_or("no ask")?;
        plays(&mut runtime, &ask.replace("_1\"", "_2\""))?;
        if !focused {
            runtime.update(|_, tx| tx.blur());
        }
        answers(&sent);
        holds(&mut runtime, &Key::Enter, rune::PhysicalKeyCode::Enter);
        assert_eq!(answers(&sent).len(), 1, "box {focused}");
        ending(&runtime, ".approval.allow")?;
    }
    let (mut runtime, _) = open(app, room, 1, "/")?;
    press(&mut runtime, Key::Backspace);
    comes(&mut runtime, 1)?;
    let card = ending(&runtime, ".question")?.key.ok_or("no key")?;
    runtime.update(move |_, tx| tx.focus(card, false));
    let one = Key::Text("1".to_owned());
    holds(&mut runtime, &one, rune::PhysicalKeyCode::Digit1);
    assert!(asks(&runtime, "How stale may a read be?"));
    Ok(())
}

/// Dies with Allow, aimed at the thread, answering an ask whose card is not drawn, or another
/// than the one picked with `›`: the first Allow shows it.
pub fn an_ask_not_drawn_is_shown_first(app: &App, room: Room) -> Check {
    let (mut runtime, sent) = playing(app, APPROVAL, ASKS[0].2)?;
    runtime.set_system_reduced_motion(true);
    fit(&mut runtime, room);
    let ask = APPROVAL.lines().nth(ASKS[0].1).ok_or("no ask")?;
    plays(&mut runtime, &ask.replace("_1\"", "_2\""))?;
    tap(&mut runtime, "_1.next")?;
    ending(&runtime, "_2.approval.allow")?;
    if app.touch {
        tap(&mut runtime, "narrow.back")?;
    } else {
        let other = {
            let hub = runtime.state.hub.try_borrow()?;
            let mut panes = hub.model.grid.panes.iter();
            let other = panes.find(|pane| pane.kind == PaneKind::Files);
            other.ok_or("no Files")?.id
        };
        runtime.update(move |win, tx| view::act(win, tx, view::Act::Fill(other)));
    }
    super::does::settle(&mut runtime);
    assert!(ending(&runtime, ".approval.allow").is_err(), "it is drawn");
    answers(&sent);
    let allow = |runtime: &mut Runtime<Win>| -> Check {
        let thread = {
            let hub = runtime.state.hub.try_borrow()?;
            let mut asks = hub.model.wire.waiting();
            Address::new(Kind::Thread, asks.next().ok_or("no ask")?.thread.as_str())?
        };
        let run = Run::new(ALLOW).on(Target::Thing(thread));
        runtime.update(move |win, tx| _ = command_box::run(win, tx, run));
        super::does::settle(runtime);
        Ok(())
    };
    allow(&mut runtime)?;
    assert_eq!(answers(&sent), Vec::<String>::new(), "answered unseen");
    assert!(off(&runtime, room, 0)? <= 1.0, "it was not shown");
    allow(&mut runtime)?;
    let given = answers(&sent);
    assert!(given.len() == 1 && given[0].contains("_2\""), "{given:?}");
    Ok(())
}

/// Dies with Return or Space on a button the person went to with Tab doing nothing, or what
/// another button does.
pub fn a_button_takes_its_own_keys(app: &App, room: Room) -> Check {
    let went = |runtime: &mut Runtime<Win>, button: &str| -> Check {
        let part = match button.starts_with(".question") {
            true => ".question",
            false => ".command",
        };
        let card = ending(runtime, part)?.key.ok_or("no key")?;
        let card = card.trim_end_matches(".command").to_owned();
        runtime.update(move |_, tx| tx.focus(card, false));
        super::does::settle(runtime);
        for _ in 0..20 {
            press(runtime, Key::Tab);
            let all = runtime.elements();
            let on = all.iter().find(|e| e.focused && !e.exiting);
            if on
                .and_then(|e| e.key.as_deref())
                .is_some_and(|k| k.ends_with(button))
            {
                return Ok(());
            }
        }
        Err(format!("Tab never comes to {button}").into())
    };
    let long = "ß".repeat(2_001);
    for key in [Key::Enter, Key::Text(" ".to_owned())] {
        for (button, sends, words) in [
            (".approval.allow", "allow_once", COMMAND),
            (".approval.always", "allow_always", COMMAND),
            (".approval.deny", "reject_once", COMMAND),
            (".approval.allow", "allow_once", &long),
            (".approval.deny", "reject_once", &long),
        ] {
            let (mut runtime, sent) = asking(app, room, 0, [COMMAND, words])?;
            went(&mut runtime, button)?;
            press(&mut runtime, key.clone());
            let given = answers(&sent);
            let said = format!("{key:?} on {button}: {given:?}");
            assert!(given.len() == 1 && given[0].contains(sends), "{said}");
        }
        let (mut runtime, sent) = asking(app, room, 1, [QUESTION, QUESTION])?;
        let mut does = |button: &str, then: &str| -> Check {
            went(&mut runtime, button)?;
            press(&mut runtime, key.clone());
            assert!(asks(&runtime, then), "{key:?} on {button}");
            assert_eq!(answers(&sent), Vec::<String>::new());
            Ok(())
        };
        does(".question.option.2", NEXT)?;
        does(".question.back", QUESTION)?;
        does(".question.keep", NEXT)?;
        does(".question.back", QUESTION)?;
        does(".question.skip", NEXT)?;
        went(&mut runtime, ".question.option.1")?;
        press(&mut runtime, key.clone());
        assert_eq!(answers(&sent).len(), 1, "{key:?} on the last");
    }
    Ok(())
}

/// Dies with a finger or the pointer laid on one ask's button, or the keyboard left on it,
/// answering the ask that took its place meanwhile.
pub fn a_press_answers_the_ask_it_began_on(app: &App, room: Room) -> Check {
    let down = |runtime: &mut Runtime<Win>, button: &str| -> Result<(f32, f32), Fault> {
        let [x, y, w, h] = ending(runtime, button)?.rect;
        let at = (x + w / 2.0, y + h / 2.0);
        runtime.pointer_move(at.0, at.1);
        runtime.pointer_down(at.0, at.1);
        super::does::settle(runtime);
        Ok(at)
    };
    let (mut runtime, sent) = asking(app, room, 1, [QUESTION, QUESTION])?;
    let (x, y) = down(&mut runtime, ".question.option.1")?;
    press(&mut runtime, Key::Text("2".to_owned()));
    assert!(asks(&runtime, NEXT), "the digit");
    runtime.pointer_up(x, y);
    super::does::settle(&mut runtime);
    assert!(asks(&runtime, NEXT), "the release answered the next one");
    assert_eq!(answers(&sent), Vec::<String>::new(), "the release");
    let (mut runtime, sent) = asking(app, room, 1, [QUESTION, QUESTION])?;
    let option = ending(&runtime, ".question.option.1")?
        .key
        .ok_or("no key")?;
    runtime.update(move |_, tx| tx.focus(option, false));
    press(&mut runtime, Key::Enter);
    assert!(asks(&runtime, NEXT), "Return");
    press(&mut runtime, Key::Enter);
    assert_eq!(answers(&sent), Vec::<String>::new(), "a second Return");
    let (mut runtime, sent) = asking(app, room, 0, [COMMAND, COMMAND])?;
    let ask = APPROVAL.lines().nth(ASKS[0].1).ok_or("no ask")?;
    plays(&mut runtime, &ask.replace("_1\"", "_2\""))?;
    let (x, y) = down(&mut runtime, "_1.approval.allow")?;
    press(&mut runtime, Key::Escape);
    ending(&runtime, "_2.approval.allow")?;
    runtime.pointer_up(x, y);
    super::does::settle(&mut runtime);
    let given = answers(&sent);
    assert!(given.len() == 1 && given[0].contains("_1\""), "{given:?}");
    Ok(())
}

/// Dies with an ask that offers no rule deaf to ⌘Return, or one that offers no refusal to Esc.
pub fn a_key_with_no_button_still_answers(app: &App, room: Room) -> Check {
    for (without, key, cmd, sends) in [
        ("allow_always", Key::Enter, true, "allow_once"),
        ("reject_once", Key::Escape, false, "cancelled"),
    ] {
        let mut lines: Vec<String> = APPROVAL.lines().map(str::to_owned).collect();
        let mut ask: serde_json::Value = serde_json::from_str(&lines[ASKS[0].1])?;
        let offers = ask["frame"]["params"]["options"].as_array_mut();
        let offers = offers.ok_or("no options")?;
        offers.retain(|offer| offer["kind"] != without);
        assert_eq!(offers.len(), 2);
        lines[ASKS[0].1] = ask.to_string();
        let (mut runtime, sent) = playing(app, &lines.join("\n"), ASKS[0].2)?;
        runtime.on_key = Some(app.keys);
        runtime.set_system_reduced_motion(true);
        fit(&mut runtime, room);
        let card = ending(&runtime, ".command")?.key.ok_or("no key")?;
        let card = card.trim_end_matches(".command").to_owned();
        runtime.update(move |_, tx| tx.focus(card, false));
        answers(&sent);
        chord(&mut runtime, key.clone(), cmd);
        let given = answers(&sent);
        assert!(given.len() == 1 && given[0].contains(sends), "{given:?}");
    }
    Ok(())
}

/// Ask `nth` of [`ASKS`], `is` in the recording for `was`, come in `room` with its card focused.
pub fn asking(
    app: &App,
    room: Room,
    nth: usize,
    [was, is]: [&str; 2],
) -> Result<(Runtime<Win>, Sent), Fault> {
    let (recording, from, to, [first, _]) = ASKS[nth];
    let recording = recording.replace(was, is);
    let (mut runtime, sent) = playing(app, &recording, from)?;
    runtime.on_key = Some(app.keys);
    runtime.set_system_reduced_motion(true);
    fit(&mut runtime, room);
    let ask: Vec<&str> = recording.lines().take(to).skip(from).collect();
    plays(&mut runtime, &ask.join("\n"))?;
    let words = ending(&runtime, first)?.key.ok_or("no key")?;
    let card = words.rsplit_once('.').ok_or("no card")?.0.to_owned();
    runtime.update(move |_, tx| tx.focus(card, false));
    super::does::settle(&mut runtime);
    answers(&sent);
    Ok((runtime, sent))
}

pub const COMMAND: &str = "echo one > one.txt";
pub const QUESTION: &str = "Keep the reader's cache, or drop it?";
const NEXT: &str = "How stale may a read be?";

/// Dies with a long path in a question, or in what an answer means, off the card's side.
pub fn a_long_path_in_a_question_wraps(app: &App, room: Room) -> Check {
    let long = "/Volumes/".to_owned() + &"größe_".repeat(30);
    let high = yd_ui::theme::look::META.line_height;
    for was in [QUESTION, "Faster reads; stale for up to a second"] {
        let (runtime, _) = asking(app, room, 1, [was, &long])?;
        let all = runtime.elements();
        let text = all.iter().find(|e| e.text.as_deref() == Some(&*long));
        let [.., tall] = text.ok_or("not drawn")?.rect;
        assert!(tall > 2.5 * high, "{was:?} is {tall} tall: one line, cut");
    }
    Ok(())
}

/// Dies with an ask of whose call nothing can be shown, as it is not known or names nothing,
/// drawn without all the server says of it.
pub fn an_ask_with_no_call_shows_the_servers_words(app: &App, room: Room) -> Check {
    let says = "is not read-only: ".to_owned() + &"größe ".repeat(60) + "rm -rf ~";
    let was = format!("is not read-only: {COMMAND}");
    for known in [false, true] {
        let (mut runtime, _) = asking(app, room, 0, [&was, &says])?;
        let mut hub = runtime.state.hub.try_borrow_mut()?;
        for thread in hub.model.wire.threads.values_mut() {
            let tools = &mut thread.transcript.tools;
            tools.retain(|_, _| known);
            let calls = tools.values_mut();
            calls.for_each(|call| call.args = serde_json::json!({}));
        }
        drop(hub);
        super::does::settle(&mut runtime);
        let all = runtime.elements();
        let whole = format!("tool invocation {says}");
        let drawn = all.iter().find(|e| e.text.as_deref() == Some(&*whole));
        let ([_, top, ..], [_, well, _, tall]) = (
            drawn.ok_or(format!("not drawn whole, known {known}"))?.rect,
            ending(&runtime, ".command")?.rect,
        );
        assert!(well <= top && top < well + tall, "outside the well");
    }
    Ok(())
}
