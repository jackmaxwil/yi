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

/// The app at `size` with the recording's session shown, its first `lines` played.
fn played(size: (f32, f32), lines: usize) -> Result<Runtime<Win>, Box<dyn Error>> {
    let mut win = init();
    plays(&win, 0, lines)?;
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

/// Dies with a phone left on Trace, or back on its newest line: a chat not drawn for a while is
/// forgotten by the framework, so the test stays on Trace longer than a panel takes to go.
#[test]
fn back_from_an_answers_trace_is_the_chat_where_it_was_left() -> Check {
    let low = (SIZE.0, 420.0);
    for by in ["narrow.back", "narrow.bar.chat"] {
        let mut runtime = played(low, ALL)?;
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
            "{by}: {back} where {left} was read"
        );
    }
    Ok(())
}
