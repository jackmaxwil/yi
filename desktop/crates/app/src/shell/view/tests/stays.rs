//! A chat opens as it was left, in the real window: its own panels and no other's, there in one
//! step, the chat no less than half.

use yd_core::ids::ThreadId;
use yd_core::pane::PaneKind;
use yd_ui::grid_view::view::show_pane;

use super::ipython::{made, window};
use super::panes::kinds;
use super::*;

const FIRST: &str = include_str!("../../../../../../fixtures/wire/kernel-cells.jsonl");
const SECOND: &str = include_str!("../../../../../../fixtures/wire/tools-turn.jsonl");

/// Two sessions, the first shown with the chat alone.
fn two() -> Result<(Runtime<Win>, ThreadId, ThreadId), Box<dyn Error>> {
    let mut runtime = window(FIRST, usize::MAX)?;
    feed(&mut runtime, SECOND, 0, usize::MAX);
    Ok((runtime, made(FIRST)?, made(SECOND)?))
}

fn open(runtime: &mut Runtime<Win>, kind: PaneKind) {
    runtime.update(move |win, tx| {
        show_pane(win, tx, kind);
    });
    rest(runtime);
}

fn show(runtime: &mut Runtime<Win>, thread: &ThreadId) {
    let thread = thread.clone();
    runtime.update(move |win, _| yd_ui::shown::show(win, thread));
}

/// Every pane drawn, those on their way out too, where it is.
fn frames(runtime: &Runtime<Win>) -> Vec<(String, [f32; 4])> {
    let shown = runtime.elements();
    let frame = |e: ElementInfo| Some((e.key.filter(|k| k.ends_with(".pane-frame"))?, e.rect));
    shown.into_iter().filter_map(frame).collect()
}

/// Dies with the first chat's panels beside the second, a panel still sliding in or out after
/// the switch, or the first chat back with other panels than it was left with.
#[test]
fn a_chat_opens_as_it_was_left_in_one_step() -> Check {
    let (mut runtime, first, second) = two()?;
    open(&mut runtime, PaneKind::IPython);
    open(&mut runtime, PaneKind::Trace);
    let left = frames(&runtime);
    assert_eq!(left.len(), 3, "{left:?}");
    show(&mut runtime, &second);
    runtime.frame(1.0 / 60.0);
    runtime.frame(1.0 / 60.0);
    assert_eq!(kinds(&runtime)?, [PaneKind::Chat], "it was never opened in");
    let there = frames(&runtime);
    rest(&mut runtime);
    assert_eq!(there, frames(&runtime), "nothing slid after the switch");
    show(&mut runtime, &first);
    runtime.frame(1.0 / 60.0);
    runtime.frame(1.0 / 60.0);
    let back = frames(&runtime);
    rest(&mut runtime);
    assert_eq!(back, frames(&runtime), "nor on the way back");
    assert_eq!(back, left, "as it was left");
    Ok(())
}

/// Dies with a chat a quarter of its window once a few panels are open beside it.
#[test]
fn the_chat_is_half_the_grid_or_more_with_panels_open() -> Check {
    let (mut runtime, ..) = two()?;
    let across = |runtime: &Runtime<Win>| {
        let frames = frames(runtime);
        let mut chat = frames.iter().filter(|(key, _)| key.starts_with("chat-"));
        let left = frames.iter().map(|(_, at)| at[0]).fold(f32::MAX, f32::min);
        let right = frames.iter().map(|(_, at)| at[0] + at[2]);
        let whole = right.fold(0.0, f32::max) - left;
        chat.next().map(|(_, at)| at[2] / whole).ok_or("no chat")
    };
    assert!(across(&runtime)? > 0.99);
    for kind in [PaneKind::Trace, PaneKind::Agents, PaneKind::IPython] {
        open(&mut runtime, kind);
        let share = across(&runtime)?;
        assert!(share > 0.49, "{kind:?}: {share}");
    }
    Ok(())
}

/// The buttons over the message box, as they read.
fn made_here(runtime: &Runtime<Win>) -> Result<Vec<String>, Box<dyn Error>> {
    let shown = runtime.elements();
    let keys = keys(&shown);
    let chips = keys.iter().filter(|key| key.contains(".made."));
    chips.map(|key| row_text(&shown, key)).collect()
}

/// Dies with a chat's work found only by opening panels to look, or a button left over a panel
/// that is open already.
#[test]
fn what_a_chat_made_is_a_button_that_opens_it_until_it_is_open() -> Check {
    let (mut runtime, _, second) = two()?;
    assert_eq!(made_here(&runtime)?, ["IPython 1"]);
    show(&mut runtime, &second);
    rest(&mut runtime);
    assert_eq!(made_here(&runtime)?, ["Changes 1"]);
    let shown = runtime.elements();
    let keys = keys(&shown);
    let chip = keys.iter().find(|key| key.ends_with(".made.changes"));
    tap(&mut runtime, chip.ok_or("no button")?)?;
    assert_eq!(kinds(&runtime)?, [PaneKind::Chat, PaneKind::Changes]);
    assert!(made_here(&runtime)?.is_empty(), "it is open");
    open(&mut runtime, PaneKind::Files);
    open(&mut runtime, PaneKind::Changes);
    assert!(made_here(&runtime)?.is_empty(), "a tab behind is open too");
    Ok(())
}
