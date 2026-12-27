//! An approval or a question that comes while a card or a list is open over the box: it is on
//! screen as it comes, and no key answers it while it is not.

use std::error::Error;

use rune::{Key, KeyEvent, Mods, Runtime};
use yd_core::address::uri::Address;
use yd_core::command::table::{Run, Target};
use yd_core::kind::Kind;
use yd_core::pane::PaneKind;
use yd_core::reduce::step::commands::ALLOW;
use yd_core::reduce::threads::Suggestion;
use yd_ui::grid_view::view;
use yd_ui::menu::command_box;
use yd_ui::win::Win;

use super::does::{App, Sent, ending, playing, tap};
use super::gaps::{
    APPROVAL, ASK, Room, answer_with, asked, asks_card, card, fit, hidden, plays, press, write,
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

/// How much of its first answer is.
fn answer(runtime: &Runtime<Win>, room: Room, nth: usize) -> Result<f32, Fault> {
    let key = ending(runtime, ASKS[nth].3[1])?.key.ok_or("no key")?;
    hidden(runtime, room, &key)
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

fn chord(runtime: &mut Runtime<Win>, key: Key, cmd: bool) {
    let mods = Mods {
        cmd,
        ..Mods::default()
    };
    runtime.key(KeyEvent { key, mods });
    super::does::settle(runtime);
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

/// Dies with a key that answers an approval or a question out of sight. The first press shows
/// it, and only the next answers.
pub fn no_key_answers_what_is_not_in_view(app: &App, room: Room) -> Check {
    // From the empty box, and from the window with nothing focused.
    for (cmd, focused, sends) in [
        (false, true, "allow_once"),
        (true, true, "allow_always"),
        (false, false, "allow_once"),
        (true, false, "allow_always"),
    ] {
        let said = format!("cmd {cmd}, box {focused}");
        let (mut runtime, sent) = open(app, room, 0, "/quota all")?;
        comes(&mut runtime, 0)?;
        if focused {
            tap(&mut runtime, ".composer.input")?;
        } else {
            runtime.update(|_, tx| tx.blur());
        }
        away(&mut runtime, "/quota all")?;
        assert!(off(&runtime, room, 0)? > 1.0, "all of it fits: {said}");
        answers(&sent);
        chord(&mut runtime, Key::Enter, cmd);
        assert_eq!(answers(&sent), Vec::<String>::new(), "{said}");
        let past = answer(&runtime, room, 0)?;
        assert!(past <= 1.0, "it was not shown, by {past}: {said}");
        chord(&mut runtime, Key::Enter, cmd);
        let given = answers(&sent);
        assert!(given.len() == 1 && given[0].contains(sends), "{given:?}");
    }
    // Words in the box answer a question, a digit does on its card.
    for typed in [Some("Größe behalten"), None] {
        let (mut runtime, sent) = open(app, room, 1, "/quota all")?;
        comes(&mut runtime, 1)?;
        if let Some(words) = typed {
            tap(&mut runtime, ".composer.input")?;
            write(&mut runtime, words);
        } else {
            let card = ending(&runtime, ".question")?.key.ok_or("no key")?;
            runtime.update(move |_, tx| tx.focus(card, false));
        }
        away(&mut runtime, "/quota all")?;
        assert!(off(&runtime, room, 1)? > 1.0, "all of it fits");
        let next = "How stale may a read be?";
        let go = |runtime: &mut Runtime<Win>| match typed {
            Some(_) => press(runtime, Key::Enter),
            None => press(runtime, Key::Text("1".into())),
        };
        go(&mut runtime);
        assert!(!asks(&runtime, next), "answered unseen: {typed:?}");
        assert!(answer(&runtime, room, 1)? <= 1.0, "not shown: {typed:?}");
        if let Some(words) = typed {
            let held = ending(&runtime, ".composer.input")?.text;
            assert_eq!(held.as_deref(), Some(words));
        }
        go(&mut runtime);
        assert!(asks(&runtime, next), "not answered: {typed:?}");
        assert!(off(&runtime, room, 1)? <= 1.0, "the next is not in view");
        assert_eq!(answers(&sent), Vec::<String>::new());
    }
    Ok(())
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

/// Dies with an approval beside a question that no key can answer, or a question beside an
/// approval that is answered out of sight.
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
    // It shows the first line, then the answers, and answers at the latest with the third.
    (0..3).for_each(|_| chord(&mut runtime, Key::Enter, false));
    let given = answers(&sent);
    assert!(
        given.len() == 1 && given[0].contains("allow_once"),
        "{given:?}"
    );
    write(&mut runtime, "Größe behalten");
    away(&mut runtime, "/watch")?;
    press(&mut runtime, Key::Enter);
    let held = ending(&runtime, ".composer.input")?.text;
    assert_eq!(held.as_deref(), Some("Größe behalten"), "answered unseen");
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

/// Dies with a long command or question that a key answers with a line of it never on screen,
/// also after a jump to its end, or that takes a press more once all of it was.
pub fn a_long_ask_is_read_to_its_end(app: &App, rooms: &[Room]) -> Check {
    for (nth, lines, jumps) in [
        (0, 2, false),
        (0, 4, false),
        (0, 10, false),
        (0, 10, true),
        (0, 40, true),
        (1, 3, false),
        (1, 24, true),
    ] {
        for room in rooms {
            let said = format!("ask {nth} of {lines} lines in {room:?}, jumps {jumps}");
            let words = (1..=lines).map(|n| match n {
                8 => "rm -rf ~/work".to_owned(),
                n => format!("echo Größe {n}"),
            });
            let words = words.collect::<Vec<_>>().join("\\n");
            let (recording, from, to, [_, button]) = ASKS[nth];
            let was = ["echo one > one.txt", "Keep the reader's cache, or drop it?"][nth];
            let recording = recording.replace(was, &words);
            let (mut runtime, sent) = playing(app, &recording, from)?;
            runtime.on_key = Some(app.keys);
            runtime.set_system_reduced_motion(true);
            fit(&mut runtime, *room);
            tap(&mut runtime, ".composer.input")?;
            let ask: Vec<&str> = recording.lines().take(to).skip(from).collect();
            plays(&mut runtime, &ask.join("\n"))?;
            if nth == 1 {
                write(&mut runtime, "Größe behalten");
            }
            answers(&sent);
            let high = match (nth, room.document) {
                (0, false) => 20.0,
                (0, true) => 26.0,
                _ => yd_ui::theme::look::BODY.line_height,
            };
            let mut unread = None;
            for press in 0.. {
                let own = |e: &rune::ElementInfo| {
                    let words = e.text.as_deref().unwrap_or_default();
                    let prompt = e
                        .key
                        .as_deref()
                        .is_some_and(|k| k.ends_with(".question.prompt"));
                    !e.exiting && (prompt || words.starts_with("$ echo Größe 1"))
                };
                let all = runtime.elements();
                let text = all.iter().find(|e| own(e)).ok_or("no words")?;
                let ([_, top, _, tall], [_, from, _, seen]) = (text.rect, text.visible);
                let unread: &mut Vec<f32> = unread.get_or_insert_with(|| {
                    let lines = (tall / high).round() as u16;
                    (0..lines).map(|n| f32::from(n) * high).collect()
                });
                // What is on screen of a line, less what whole pixels take.
                unread.retain(|line| {
                    let line = top + line;
                    seen == 0.0 || line + 1.0 < from || line + high - 1.0 > from + seen
                });
                let there = ending(&runtime, button)?.key.ok_or("no key")?;
                let past = hidden(&runtime, *room, &there)?;
                let ready = unread.is_empty() && past <= 1.0;
                assert!(press < 60, "no end: {unread:?}, {past}: {said}");
                if press == 0 {
                    for part in [".first", ".words"].iter().filter(|_| jumps) {
                        let key = ending(&runtime, part)?.key.ok_or("no key")?;
                        runtime.update(move |_, tx| tx.scroll_key_to(key, -1e6));
                        super::does::settle(&mut runtime);
                    }
                    continue;
                }
                chord(&mut runtime, Key::Enter, false);
                let gave = !answers(&sent).is_empty() || (nth == 1 && !asks(&runtime, &words));
                assert_eq!(gave, ready, "press {press}, {unread:?}, {past}: {said}");
                if gave {
                    break;
                }
            }
        }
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
    let past = answer(&runtime, room, 0)?;
    assert!(past <= 1.0, "it was not shown, by {past}");
    allow(&mut runtime)?;
    let given = answers(&sent);
    assert!(given.len() == 1 && given[0].contains("_2\""), "{given:?}");
    Ok(())
}

/// Dies with Return on a suggested prompt answering a question out of sight.
pub fn a_suggested_prompt_answers_nothing_unseen(app: &App, room: Room) -> Check {
    let (mut runtime, sent) = open(app, room, 1, "/quota all")?;
    comes(&mut runtime, 1)?;
    tap(&mut runtime, ".composer.input")?;
    away(&mut runtime, "/quota all")?;
    assert!(off(&runtime, room, 1)? > 1.0, "all of it fits");
    for thread in runtime
        .state
        .hub
        .try_borrow_mut()?
        .model
        .wire
        .threads
        .values_mut()
    {
        thread.suggestion = Suggestion::Showing("Größe behalten".to_owned());
    }
    answers(&sent);
    press(&mut runtime, Key::Enter);
    assert!(
        !asks(&runtime, "How stale may a read be?"),
        "answered unseen"
    );
    assert_eq!(answers(&sent), Vec::<String>::new());
    let held = ending(&runtime, ".composer.input")?.text;
    assert_eq!(held.as_deref(), Some("Größe behalten"));
    assert!(answer(&runtime, room, 1)? <= 1.0, "not shown");
    Ok(())
}

/// Dies with a command read in a wide room answered in a narrow one, where its lines wrap anew
/// and some of them are out of sight.
pub fn an_ask_that_wraps_anew_is_read_anew(
    app: &App,
    [wide, narrow]: [Room; 2],
    more: &str,
) -> Check {
    let lines = (1..=10).map(|n| format!("echo Größe {n}{more}"));
    let words = lines.collect::<Vec<_>>().join("\\n");
    let recording = APPROVAL.replace("echo one > one.txt", &words);
    let (mut runtime, sent) = playing(app, &recording, ASKS[0].1)?;
    runtime.on_key = Some(app.keys);
    runtime.set_system_reduced_motion(true);
    fit(&mut runtime, wide);
    let ask: Vec<&str> = recording.lines().take(ASKS[0].2).skip(ASKS[0].1).collect();
    plays(&mut runtime, &ask.join("\n"))?;
    let command = ending(&runtime, ".command")?.key.ok_or("no key")?;
    let past = hidden(&runtime, wide, &command)?;
    assert!(past <= 1.0, "not all of it was seen, by {past}");
    fit(&mut runtime, narrow);
    answers(&sent);
    chord(&mut runtime, Key::Enter, false);
    assert_eq!(answers(&sent), Vec::<String>::new());
    let (words, over) = (
        ending(&runtime, ".command")?,
        ending(&runtime, "above-the-box")?,
    );
    assert!(
        (words.rect[1] - over.rect[1]).abs() <= 1.0,
        "from its first line"
    );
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
        for _ in 0..3 {
            chord(&mut runtime, key.clone(), cmd);
        }
        let given = answers(&sent);
        assert!(given.len() == 1 && given[0].contains(sends), "{given:?}");
    }
    Ok(())
}
