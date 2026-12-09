//! The scenes a phone draws, at a phone's size: nothing a finger must hit is under 44 points.

use super::*;

/// Every scene drawn the way a phone draws it.
const PHONE: [&str; 1] = ["shell/thread-list"];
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
    let shown = runtime.elements();
    let hits: Vec<&ElementInfo> = shown
        .iter()
        .filter(|e| !e.exiting && !e.inert && e.visible[2] > 0.0 && e.visible[3] > 0.0)
        .filter(|e| e.focusable || PRESSED.contains(&e.role))
        .collect();
    let small = hits
        .iter()
        .filter(|e| e.rect[2].min(e.rect[3]) < FINGER)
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
