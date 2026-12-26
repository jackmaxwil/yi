//! The scenes a phone draws, at a phone's size: nothing a finger must hit is under 44 points, but
//! a conversation's own lines, which run its whole width and only open what they say.

use super::*;
use yd_ui::grid_view::view::narrow::{self, One};

/// Every scene drawn the way a phone draws it.
const PHONE: [&str; 11] = [
    "shell/thread-list",
    "shell/narrow",
    "shell/narrow-approval",
    "shell/narrow-keyboard",
    "shell/narrow-all",
    "shell/narrow-all-fed",
    "shell/narrow-file",
    "shell/narrow-file-typed",
    "shell/narrow-file-long",
    "shell/narrow-file-menu",
    "shell/narrow-file-failed",
];
/// An iPhone's window, in points.
const SIZE: (f32, f32) = (390.0, 844.0);
/// The smallest target a finger hits reliably (Apple's Human Interface Guidelines).
const FINGER: f32 = 44.0;
/// The least height of a line of a conversation: the owner asked for more of one on a screen.
const LINE: f32 = 32.0;
/// The roles a press acts on, as Rune's focus table lists them.
const PRESSED: [&str; 9] = [
    "button", "link", "tab", "checkbox", "switch", "radio", "combobox", "treeitem", "gridcell",
];

/// How many things a finger can hit in `name`, and each one too small for it.
fn small_hits(name: &str) -> Result<(usize, Vec<String>), Box<dyn Error>> {
    let mut runtime = unframed_at(name, SIZE)?;
    rest(&mut runtime);
    let (shown, zoom) = (runtime.elements(), runtime.zoom());
    let hits: Vec<&ElementInfo> = shown
        .iter()
        .filter(|e| !e.exiting && !e.inert)
        .filter(|e| e.focusable || PRESSED.contains(&e.role))
        .collect();
    // A phone's view is zoomed: an element's points times the zoom are the glass's.
    let small = hits
        .iter()
        .filter(|e| {
            let line = e.key.as_deref().is_some_and(is_line) && e.rect[2] * zoom > SIZE.0 * 0.9;
            let least = if line { LINE } else { FINGER };
            e.rect[2].min(e.rect[3]) * zoom < least - 0.01
        })
        .map(|e| format!("{} {:?}", e.key.as_deref().unwrap_or(&e.path), e.rect))
        .collect();
    Ok((hits.len(), small))
}

/// Whether `key` is a message's or a step's of a chat, not a thing beside them.
fn is_line(key: &str) -> bool {
    let of = key
        .strip_prefix("chat-")
        .and_then(|key| key.split_once('.'));
    of.is_some_and(|(_, part)| part.starts_with("message.") || part.starts_with("step."))
}

/// Dies with every thread row 20 points tall when the scene draws with the Mac's tokens.
#[test]
fn on_a_phone_nothing_a_finger_must_hit_is_under_44_points() -> Check {
    for name in PHONE {
        let (hits, small) = small_hits(name)?;
        assert!(hits > 0, "{name}: nothing to hit");
        assert_eq!(small, Vec::<String>::new(), "{name}");
    }
    Ok(())
}

/// The least of the transcript a phone keeps above the keyboard and an approval card: the
/// row the thought-orb gives back while the keyboard is up.
const ROOM: f32 = yd_panes::chat::orb::SIDE;

/// Dies when the keyboard, an approval card and what rides on the composer take every point
/// of a phone's transcript, which Rune refuses as a 0 pt scroll viewport.
#[test]
fn with_the_keyboard_up_the_transcript_keeps_room() -> Check {
    let mut runtime = unframed_at("shell/narrow-keyboard", SIZE)?;
    rest(&mut runtime);
    let shown = runtime.elements();
    let conversation = shown
        .iter()
        .filter(|e| !e.exiting)
        .find(|e| {
            e.key
                .as_deref()
                .is_some_and(|key| key.ends_with(".conversation"))
        })
        .ok_or("no conversation is drawn")?;
    let tall = conversation.rect[3];
    assert!(
        tall >= ROOM,
        "the transcript is {tall} pt tall above the keyboard"
    );
    Ok(())
}

/// Dies when the orb the keyboard hid keeps the phone drawing its loop at the display's rate,
/// as it did while an agent waited at an approval card.
#[test]
fn an_orb_the_keyboard_hides_asks_for_no_frames() -> Check {
    const FRAME: f64 = 1.0 / 60.0;
    let mut runtime = unframed_at("shell/narrow-approval", SIZE)?;
    let mut now = 0.0;
    // A caret blink wakes later; only the orb's loop asks for the very next frame.
    let mut next = |runtime: &mut Runtime<Win>| {
        for _ in 0..3 {
            runtime.frame(FRAME);
            now += FRAME;
        }
        runtime
            .wake_deadline()
            .is_some_and(|at| at <= now + FRAME / 2.0)
    };
    assert!(next(&mut runtime), "the orb on the approval card is still");
    {
        let mut hub = runtime.state.hub.try_borrow_mut()?;
        let keyboard = |one: &mut One| {
            one.insets = one
                .insets
                .map(|(safe, _)| (safe, crate::shell::view::scenes::KEYBOARD))
        };
        narrow::edit(&mut hub, crate::root::MAIN, keyboard);
    }
    runtime.invalidate();
    assert!(
        !next(&mut runtime),
        "the hidden orb asked for the next frame"
    );
    Ok(())
}
