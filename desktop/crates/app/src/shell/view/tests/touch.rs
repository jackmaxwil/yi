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

/// An iPad's window at its full width, in points.
const IPAD: (f32, f32) = (1024.0, 768.0);
/// What a finger presses in the grid's own chrome: a thread's row and the sidebar's heads, a tab
/// and its cross, the new-tab button, and the pane's split, pull-out and close.
const GRID_PARTS: [&str; 9] = [
    ".sidebar-row",
    ".sidebar.new-chat",
    ".sidebar.new-project",
    ".pane-tab",
    ".pane-tab-close",
    ".pane-tab-new",
    ".pane-split",
    ".pane-out",
    ".pane-close",
];

/// How many of the grid's parts `name` draws at an iPad's size, and each too small for a finger,
/// with the wide touch tokens or, for the Mac, the theme's own.
fn grid_hits(name: &str, touch: bool) -> Result<(usize, Vec<String>), Box<dyn Error>> {
    let mut win = root::init();
    let index = scenes::all().iter().position(|scene| scene.name == name);
    show_scene(&mut win, index.ok_or_else(|| format!("no scene {name:?}"))?);
    if touch {
        let mut hub = win.hub.try_borrow_mut()?;
        hub.model.tokens = yd_ui::theme::scale::wide(hub.model.tokens.clone(), 1.0);
    }
    let mut runtime = Runtime::new(win, root::view, IPAD, Env::new(true, 1.0));
    runtime.poll = Some(root::poll);
    rest(&mut runtime);
    let shown = runtime.elements();
    let parts: Vec<&ElementInfo> = shown
        .iter()
        .filter(|e| !e.exiting && !e.inert)
        .filter(|e| {
            let key = e.key.as_deref().unwrap_or_default();
            GRID_PARTS.iter().any(|part| key.ends_with(part))
        })
        .collect();
    // The wide grid is not zoomed: its points are the glass's.
    assert!((runtime.zoom() - 1.0).abs() < 0.001, "{name}: zoomed");
    let small = parts
        .iter()
        .filter(|e| e.rect[2].min(e.rect[3]) < FINGER - 0.01)
        .map(|e| format!("{} {:?}", e.key.as_deref().unwrap_or(&e.path), e.rect))
        .collect();
    Ok((parts.len(), small))
}

/// Dies with every tab 19 points and every thread row 20 tall when the wide grid keeps the Mac's
/// sizes under touch tokens; the same scene with the Mac's tokens finds the small ones.
#[test]
fn in_the_wide_grid_the_sidebar_and_the_tab_strip_follow_touch_sizes() -> Check {
    let (parts, small) = grid_hits("shell/everything", true)?;
    assert!(
        parts >= 9,
        "the sidebar and the tab strip are drawn: {parts}"
    );
    assert_eq!(small, Vec::<String>::new());
    let (_, mac) = grid_hits("shell/everything", false)?;
    assert!(mac.len() >= 9, "the Mac's own sizes are small: {mac:?}");
    Ok(())
}
