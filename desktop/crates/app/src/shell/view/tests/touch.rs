//! The scenes a phone draws, at a phone's size: nothing a finger must hit is under 44 points.

use super::*;

/// Every scene drawn the way a phone draws it.
const PHONE: [&str; 6] = [
    "shell/thread-list",
    "shell/narrow",
    "shell/narrow-approval",
    "shell/narrow-keyboard",
    "shell/narrow-all",
    "shell/narrow-all-fed",
];
/// An iPhone's window, in points.
const SIZE: (f32, f32) = (390.0, 844.0);
/// The smallest target a finger hits reliably (Apple's Human Interface Guidelines).
const FINGER: f32 = 44.0;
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
        .filter(|e| e.rect[2].min(e.rect[3]) * zoom < FINGER - 0.01)
        .map(|e| format!("{} {:?}", e.key.as_deref().unwrap_or(&e.path), e.rect))
        .collect();
    Ok((hits.len(), small))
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
