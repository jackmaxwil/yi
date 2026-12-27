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

/// Dies with a key that answers a long ask with a line never on screen, or not once all were.
/// Each is a room, which of [`ASKS`], how many lines, and whether the person jumps to the end.
pub fn a_long_ask_is_read_to_its_end(app: &App, asks_in: &[(Room, usize, usize, bool)]) -> Check {
    for (room, nth, lines, jumps) in asks_in.iter().copied() {
        let said = format!("ask {nth} of {lines} lines in {room:?}, jumps {jumps}");
        let words = (1..=lines).map(|n| match n {
            8 => "rm -rf ~/work".to_owned(),
            n => format!("echo Größe {n}"),
        });
        let words = words.collect::<Vec<_>>().join("\\n");
        let (recording, from, to, _) = ASKS[nth];
        let was = ["echo one > one.txt", "Keep the reader's cache, or drop it?"][nth];
        let recording = recording.replace(was, &words);
        let (mut runtime, sent) = playing(app, &recording, from)?;
        runtime.on_key = Some(app.keys);
        runtime.set_system_reduced_motion(true);
        fit(&mut runtime, room);
        tap(&mut runtime, ".composer.input")?;
        let ask: Vec<&str> = recording.lines().take(to).skip(from).collect();
        plays(&mut runtime, &ask.join("\n"))?;
        if nth == 1 {
            write(&mut runtime, "Größe behalten");
        }
        answers(&sent);
        let mut unread = None;
        see(&runtime, (room, nth), "$ echo Größe 1", &mut unread)?;
        for part in [".first", ".words"].iter().filter(|_| jumps) {
            let key = ending(&runtime, part)?.key.ok_or("no key")?;
            runtime.update(move |_, tx| tx.scroll_key_to(key, -1e6));
            super::does::settle(&mut runtime);
        }
        let begins = "$ echo Größe 1";
        reads(&mut runtime, &sent, (room, nth), begins, &mut unread, false)
            .map_err(|e| format!("{e}: {said}"))?;
    }
    Ok(())
}

/// Takes what is on screen of the words that begin with `begins` from the lines `unread`, all of
/// them at first, and says what is still off the screen of the button Return stands for.
fn see(
    runtime: &Runtime<Win>,
    (room, nth): (Room, usize),
    begins: &str,
    unread: &mut Option<Vec<f32>>,
) -> Result<f32, Fault> {
    let high = match (nth, begins.starts_with('$'), room.document) {
        (0, false, _) => yd_ui::theme::look::META.line_height,
        (0, _, false) => 20.0,
        (0, _, true) => 26.0,
        _ => yd_ui::theme::look::BODY.line_height,
    };
    let own = |e: &rune::ElementInfo| {
        let prompt = e.key.as_deref();
        let prompt = prompt.is_some_and(|k| k.ends_with(".question.prompt"));
        let words = e.text.as_deref().unwrap_or_default();
        !e.exiting && (prompt || words.starts_with(begins))
    };
    let all = runtime.elements();
    let text = all.iter().find(|e| own(e)).ok_or("no words")?;
    let ([_, top, _, tall], [_, from, _, seen]) = (text.rect, text.visible);
    let unread = unread.get_or_insert_with(|| {
        let lines = (tall / high).round() as u16;
        (0..lines).map(|n| f32::from(n) * high).collect()
    });
    // What is on screen of a line, less what whole pixels take.
    unread.retain(|line| {
        let line = top + line;
        seen == 0.0 || line + 1.0 < from || line + high - 1.0 > from + seen
    });
    answer(runtime, room, nth)
}

/// Presses Return until it answers, or to where one more would with `stop`. Dies with a press
/// that answers with a line never on screen, or that does not once all were.
fn reads(
    runtime: &mut Runtime<Win>,
    sent: &Sent,
    (room, nth): (Room, usize),
    begins: &str,
    unread: &mut Option<Vec<f32>>,
    stop: bool,
) -> Check {
    let asked = |runtime: &Runtime<Win>| Some(ending(runtime, ".question.prompt").ok()?.text);
    for press in 0..60 {
        let past = see(runtime, (room, nth), begins, unread)?;
        let ready = past <= 1.0 && unread.as_ref().is_some_and(Vec::is_empty);
        if ready && stop {
            return Ok(());
        }
        let was = asked(runtime);
        chord(runtime, Key::Enter, false);
        let gave = !answers(sent).is_empty() || (nth == 1 && asked(runtime) != was);
        if gave != ready {
            return Err(format!("press {press} gave {gave}: {unread:?}, {past}").into());
        }
        if gave {
            return Ok(());
        }
    }
    Err(format!("no end: {unread:?}").into())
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

/// Dies with what was read in a wide room answered in a narrow one, or with a long reason in its
/// place, while some of its lines, which now stand elsewhere, were never on screen.
pub fn an_ask_that_wraps_anew_is_read_anew(
    app: &App,
    [wide, narrow]: [Room; 2],
    (lines, more): (usize, &str),
) -> Check {
    let words = (1..=lines).map(|n| format!("echo Größe {n}{more}"));
    let words = words.collect::<Vec<_>>().join("\\n");
    for (nth, reason) in [(0, false), (1, false), (0, true)] {
        let (mut runtime, sent) = asking(app, wide, nth, [[COMMAND, QUESTION][nth], &words])?;
        if nth == 1 {
            tap(&mut runtime, ".composer.input")?;
            write(&mut runtime, "Größe behalten");
        }
        let tall = ending(&runtime, ".words")?.rect[3];
        let mut begins = "$ echo Größe 1";
        let mut unread = None;
        reads(&mut runtime, &sent, (wide, nth), begins, &mut unread, true)?;
        let room = if reason {
            let mut hub = runtime.state.hub.try_borrow_mut()?;
            let threads = hub.model.wire.threads.values_mut();
            threads.for_each(|thread| thread.transcript.tools.clear());
            for ask in &mut hub.model.wire.asks {
                ask.description = Some("größe ".repeat(300));
            }
            begins = "größe";
            wide
        } else {
            narrow
        };
        fit(&mut runtime, room);
        let now = ending(&runtime, ".words")?.rect[3];
        assert!((now - tall).abs() > 1.0 || reason, "it wraps as it did");
        reads(&mut runtime, &sent, (room, nth), begins, &mut None, false)
            .map_err(|e| format!("{e}: ask {nth}, a reason {reason}, in {room:?}"))?;
    }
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
/// The folder an ask's own arguments name, as its card says it.
const ELSEWHERE: &str = "cwd /Volumes/Größe";

/// Dies with a key that allows a call before the folder it names was on screen.
pub fn a_folder_is_read_before_a_key_allows(app: &App, rooms: &[Room]) -> Check {
    let was = format!("\"command\":\"{COMMAND}\"");
    for (room, lines) in rooms.iter().flat_map(|room| [(room, 1), (room, 8)]) {
        let step = vec!["echo step 0"; lines].join("\\n");
        let is = format!("\"command\":\"{step}\",\"cwd\":\"/Volumes/Größe\"");
        let (mut runtime, sent) = asking(app, *room, 0, [&was, &is])?;
        let mut seen = false;
        for press in 0.. {
            assert!(press < 9, "never allowed in {room:?}");
            seen |= hidden(&runtime, *room, ELSEWHERE)? <= 1.0;
            chord(&mut runtime, Key::Enter, false);
            if !answers(&sent).is_empty() {
                break;
            }
        }
        assert!(seen, "allowed with its folder unseen in {room:?}");
    }
    Ok(())
}

/// Dies with a key that answers a command or a question whose end is cut, a card that does not
/// say so, or one whose buttons, Send and refusing keys are deaf too.
pub fn a_key_answers_nothing_cut(app: &App, rooms: &[Room]) -> Check {
    let end = " rm -rf ~";
    for (room, nth) in rooms.iter().flat_map(|room| [(room, 0), (room, 1)]) {
        let come = |chars: usize| {
            let words = format!("{:ß<1$}{end}", "", chars - end.len());
            asking(app, *room, nth, [[COMMAND, QUESTION][nth], &words])
        };
        let given = |runtime: &Runtime<Win>, sent: &Sent| match nth {
            0 => !answers(sent).is_empty(),
            _ => asks(runtime, NEXT),
        };
        let yes = [Key::Enter, Key::Text("1".to_owned())][nth].clone();
        let no = [Key::Escape, Key::Text("s".to_owned())][nth].clone();
        // How many presses of `key` it takes until it answers, up to `most`.
        let presses = |ask: &mut (Runtime<Win>, Sent), key: &Key, cmd: bool, most: usize| {
            (1..=most).find(|_| {
                chord(&mut ask.0, key.clone(), cmd);
                given(&ask.0, &ask.1)
            })
        };
        let said = format!("ask {nth} in {room:?}");
        let whole = presses(&mut come(2_000)?, &yes, false, 60);
        let whole = whole.ok_or_else(|| format!("a whole one: {said}"))?;
        assert!(
            presses(&mut come(2_001)?, &no, false, 60).is_some(),
            "{said}"
        );
        let mut cut = come(2_001)?;
        for (cmd, most) in [(false, whole + 2), (nth == 0, 2)] {
            let press = presses(&mut cut, &yes, cmd, most);
            assert_eq!(press, None, "a key, ⌘ {cmd}: {said}");
        }
        let top = ending(&cut.0, ".first")?.key.ok_or("no key")?;
        cut.0.update(move |_, tx| tx.scroll_key_to(top, 0.0));
        super::does::settle(&mut cut.0);
        assert!(answer(&cut.0, *room, nth)? > 1.0, "all in view: {said}");
        chord(&mut cut.0, yes, false);
        let button = ending(&cut.0, ASKS[nth].3[1])?.key.ok_or("no key")?;
        let notice = "[…] 2000 of 2001 characters shown; only a button says yes";
        for part in [&button, notice] {
            let past = hidden(&cut.0, *room, part)?;
            assert!(past <= 1.0, "{part} is off by {past}: {said}");
        }
        if nth == 1 {
            tap(&mut cut.0, ".composer.input")?;
            write(&mut cut.0, "Größe behalten");
            let press = presses(&mut cut, &Key::Enter, false, 2);
            assert_eq!(press, None, "typed: {said}");
            tap(&mut cut.0, ".composer.send")?;
            assert!(given(&cut.0, &cut.1), "Send is deaf: {said}");
            continue;
        }
        tap(&mut cut.0, &button)?;
        assert!(given(&cut.0, &cut.1), "the button is deaf: {said}");
    }
    Ok(())
}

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

/// A command of `lines` lines on its card in `room`, read so far that one Return more allows it.
fn all_read(app: &App, room: Room, lines: usize) -> Result<(Runtime<Win>, Sent), Fault> {
    let words = (1..=lines).map(|n| format!("echo {n:08}"));
    let words = words.collect::<Vec<_>>().join("\\n");
    let come = || asking(app, room, 0, [COMMAND, &words]);
    let (mut tried, sent) = come()?;
    let presses = (0..60).take_while(|_| {
        chord(&mut tried, Key::Enter, false);
        answers(&sent).is_empty()
    });
    let presses = presses.count();
    let (mut runtime, sent) = come()?;
    (0..presses).for_each(|_| chord(&mut runtime, Key::Enter, false));
    assert!(answers(&sent).is_empty() && presses < 60);
    Ok((runtime, sent))
}

/// Dies with Return allowing a command whose words changed since they were read, at one height.
pub fn words_that_change_are_read_anew(app: &App, room: Room) -> Check {
    let (mut runtime, sent) = all_read(app, room, 40)?;
    let mut hub = runtime.state.hub.try_borrow_mut()?;
    let threads = hub.model.wire.threads.values_mut();
    for call in threads.flat_map(|thread| thread.transcript.tools.values_mut()) {
        let words = call.args["command"].as_str().ok_or("no command")?;
        call.args["command"] = words.replace("echo 00000020", "rm -rf ~/work").into();
    }
    drop(hub);
    super::does::settle(&mut runtime);
    chord(&mut runtime, Key::Enter, false);
    assert_eq!(answers(&sent), Vec::<String>::new());
    Ok(())
}

/// Dies with Return allowing a command that was read while its button is off the screen, or not
/// bringing the button back.
pub fn a_button_out_of_view_is_shown_first(app: &App, room: Room) -> Check {
    let (mut runtime, sent) = all_read(app, room, 10)?;
    let top = ending(&runtime, ".first")?.key.ok_or("no key")?;
    runtime.update(move |_, tx| tx.scroll_key_to(top, 0.0));
    super::does::settle(&mut runtime);
    assert!(answer(&runtime, room, 0)? > 1.0, "the button is in view");
    chord(&mut runtime, Key::Enter, false);
    assert_eq!(answers(&sent), Vec::<String>::new());
    assert!(answer(&runtime, room, 0)? <= 1.0, "it is not shown");
    chord(&mut runtime, Key::Enter, false);
    assert_eq!(answers(&sent).len(), 1);
    Ok(())
}

/// Dies with an ask of whose call nothing can be shown, as it is not known or names nothing,
/// drawn without all the server says of it among the words a key waits for.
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
