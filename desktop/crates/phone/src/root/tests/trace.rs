//! "Show the trace of this answer", on a phone and over the grid of an iPad.

use yd_core::command::by_kind::ANSWER_TRACE;
use yd_core::command::table::Target;
use yd_core::pane::PaneKind;
use yd_core::reduce::step::commands::message_address;
use yd_core::wire::replay::play_line;

use super::*;

/// Two prompts, each answered, in its first [`ALL`] lines.
const TWO: &str = include_str!("../../../../../fixtures/wire/session-tree.jsonl");
const ALL: usize = 45;
/// The lines before the one that holds both turns as stored.
const REPLAY: usize = 43;

/// The app at `size` with the recording's session shown, its first `lines` played.
fn played(size: (f32, f32), lines: usize) -> Result<Runtime<Win>, Box<dyn Error>> {
    let win = init();
    plays(&win, 0, lines)?;
    shows(win, size)
}

fn shows(mut win: Win, size: (f32, f32)) -> Result<Runtime<Win>, Box<dyn Error>> {
    let id = {
        let hub = win.hub.try_borrow()?;
        let first = hub.model.wire.threads.keys().next();
        first.ok_or("no session")?.clone()
    };
    shown::show(&mut win, id);
    let mut runtime = Runtime::new(win, view, size, Env::new(true, 3.0));
    runtime.poll = Some(poll);
    pass(&mut runtime)?;
    frames(&mut runtime, size);
    Ok(runtime)
}

fn plays(win: &Win, from: usize, to: usize) -> Check {
    let mut hub = win.hub.try_borrow_mut()?;
    for line in TWO.lines().take(to).skip(from) {
        play_line(&mut hub.model, line)?;
    }
    Ok(())
}

/// The recording's session with six turns more, each answer a screen or two of words: taller
/// than a turn not drawn yet is taken to be.
fn long_answers() -> Result<Win, Box<dyn Error>> {
    let win = init();
    plays(&win, 0, REPLAY)?;
    let replay = TWO.lines().nth(REPLAY).ok_or("no replay")?;
    let replay = replay.replace("faux: ", &"Äpfel wiegen und die Kisten zählen. ".repeat(40));
    let mut line: serde_json::Value = serde_json::from_str(&replay)?;
    let update = &mut line["frame"]["params"]["update"];
    let entries = update["entries"].as_array().ok_or("no entries")?;
    let said = entries.iter().filter(|entry| entry["type"] == "message");
    let turn: Vec<_> = said.take(2).cloned().collect();
    let mut all = entries.clone();
    for n in 0..12 {
        let mut entry = turn.get(n % 2).ok_or("no turn")?.clone();
        entry["parentId"] = update["leafId"].take();
        entry["id"] = format!("more-{n}").into();
        update["leafId"] = entry["id"].clone();
        all.push(entry);
    }
    update["entries"] = all.into();
    play_line(&mut win.hub.try_borrow_mut()?.model, &line.to_string())?;
    Ok(win)
}

/// Runs the menu's row on the first answer.
fn asks(runtime: &mut Runtime<Win>, size: (f32, f32)) -> Check {
    let to = {
        let hub = runtime.state.hub.try_borrow()?;
        let thread = hub.model.wire.threads.values().next().ok_or("no thread")?;
        let answer = thread.transcript.messages.get(1).ok_or("no answer")?;
        message_address(&thread.id, answer.entry.as_ref().ok_or("not stored")?)?
    };
    runtime.update(|win: &mut Win, tx| {
        yd_panes::chat::pane::carry(win, tx, ANSWER_TRACE, &Target::Thing(to.clone()));
    });
    frames(runtime, size);
    let hub = runtime.state.hub.try_borrow()?;
    let front = yd_ui::grid_view::view::focused(&hub, MAIN).and_then(|p| hub.model.grid.kind(p));
    assert_eq!(front, Some(PaneKind::Trace));
    Ok(())
}

fn titled(runtime: &Runtime<Win>, turn: &str) -> bool {
    let shown = runtime.elements();
    let mut shown = shown.iter().filter(|e| !e.exiting);
    shown.any(|e| e.text.as_deref() == Some(turn))
}

#[test]
fn the_trace_of_an_earlier_answer_is_its_turns_not_the_newest() -> Check {
    for size in [SIZE, WIDE] {
        let mut runtime = played(size, ALL)?;
        asks(&mut runtime, size)?;
        assert!(titled(&runtime, "Turn 1"), "at {size:?}");
        assert!(!titled(&runtime, "Turn 2"), "at {size:?}");
    }
    Ok(())
}

/// Else the pane would stand on an old turn while the work it is for goes on.
#[test]
fn a_turn_begun_after_an_answers_trace_was_opened_takes_its_place() -> Check {
    let begins = |lines: &usize| -> bool {
        let mut model = Model::default();
        let mut played = TWO.lines().take(*lines);
        let bad = played.any(|line| play_line(&mut model, line).is_err());
        let mut threads = model.wire.threads.values();
        !bad && threads.any(|thread| thread.transcript.turns().len() == 2)
    };
    let second = (1..ALL).find(begins).ok_or("no second turn")?;
    let mut runtime = played(WIDE, second - 1)?;
    asks(&mut runtime, WIDE)?;
    assert!(titled(&runtime, "Turn 1"));
    plays(&runtime.state, second - 1, ALL)?;
    frames(&mut runtime, WIDE);
    assert!(titled(&runtime, "Turn 2"));
    Ok(())
}

/// Dies with a phone left on Trace, or back on its newest line, for a chat of long answers alone:
/// one not drawn for a while is forgotten, so the test stays longer than a panel takes to go.
#[test]
fn back_from_an_answers_trace_is_the_chat_where_it_was_left() -> Check {
    let low = (SIZE.0, 420.0);
    for (by, long) in [
        ("narrow.back", false),
        ("narrow.bar.chat", false),
        ("narrow.back", true),
    ] {
        let mut runtime = match long {
            true => shows(long_answers()?, low)?,
            false => played(low, ALL)?,
        };
        let [x, y, w, h] = place(&runtime, ".conversation")?;
        let newest = offset(&runtime)?;
        runtime.wheel(x + w / 2.0, y + h / 2.0, newest / 2.0);
        frames(&mut runtime, low);
        let left = offset(&runtime)?;
        assert!(left > 0.0 && left < newest, "{left} of {newest}");
        asks(&mut runtime, low)?;
        for _ in 0..20 {
            frames(&mut runtime, low);
        }
        press(&mut runtime, by)?;
        for _ in 0..20 {
            frames(&mut runtime, low);
        }
        let hub = runtime.state.hub.try_borrow()?;
        let front = yd_ui::grid_view::view::focused(&hub, MAIN);
        let front = front.and_then(|pane| hub.model.grid.kind(pane));
        assert_eq!(front, Some(PaneKind::Chat));
        drop(hub);
        let back = offset(&runtime)?;
        assert!(
            (back - left).abs() < 1.0,
            "{by}, long {long}: {back} where {left} was read"
        );
    }
    Ok(())
}

/// Dies with a file opened from a chat whose back is the chat's newest line, not the answer the
/// file was named in.
#[test]
fn back_from_a_file_opened_in_a_chat_is_where_the_chat_was_read() -> Check {
    let low = (SIZE.0, 420.0);
    let mut runtime = shows(long_answers()?, low)?;
    let [x, y, w, h] = place(&runtime, ".conversation")?;
    let newest = offset(&runtime)?;
    runtime.wheel(x + w / 2.0, y + h / 2.0, newest / 2.0);
    frames(&mut runtime, low);
    let left = offset(&runtime)?;
    let file = yd_core::address::uri::Address::new(Kind::File, "src/é.rs")?;
    runtime.update(move |win, tx| yd_ui::grid_view::view::open_here(win, tx, file));
    for _ in 0..20 {
        frames(&mut runtime, low);
    }
    assert!(offset(&runtime).is_err(), "the file is over the chat");
    press(&mut runtime, "narrow.back")?;
    for _ in 0..20 {
        frames(&mut runtime, low);
    }
    let back = offset(&runtime)?;
    assert!((back - left).abs() < 1.0, "{back} where {left} was read");
    Ok(())
}

/// Dies with a Trace that has no back once another chat is picked over it: the window's chat is
/// that one now.
#[test]
fn a_trace_goes_back_to_the_chat_that_was_picked_over_it() -> Check {
    let mut runtime = played(SIZE, ALL)?;
    asks(&mut runtime, SIZE)?;
    let other = ThreadId::new("another");
    {
        let mut hub = runtime.state.hub.try_borrow_mut()?;
        let threads = &mut hub.model.wire.threads;
        let mut thread = threads.values().next().ok_or("no thread")?.clone();
        thread.id = other.clone();
        threads.insert(other.clone(), thread);
    }
    let front = |runtime: &Runtime<Win>| -> Result<_, Box<dyn Error>> {
        let hub = runtime.state.hub.try_borrow()?;
        let front = yd_ui::grid_view::view::focused(&hub, MAIN);
        let front = front.and_then(|pane| hub.model.grid.kind(pane));
        let shows = shown::thread(&hub, MAIN).map(|thread| thread.id.clone());
        Ok((front, shows))
    };
    press(&mut runtime, "narrow.session")?;
    frames(&mut runtime, SIZE);
    press(&mut runtime, "narrow.sessions.another")?;
    frames(&mut runtime, SIZE);
    assert_eq!(
        front(&runtime)?,
        (Some(PaneKind::Trace), Some(other.clone()))
    );
    press(&mut runtime, "narrow.back")?;
    frames(&mut runtime, SIZE);
    assert_eq!(front(&runtime)?, (Some(PaneKind::Chat), Some(other)));
    Ok(())
}
