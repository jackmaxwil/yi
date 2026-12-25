//! The Search pane's key in the window the app runs.

use yd_core::pane::PaneKind;

use super::*;

/// Dies with the keyboard left in the chat, where the word is typed at Yi, or with Tab stopped at
/// a switch, which the first space typed for the replacement turns on.
#[test]
fn the_search_key_goes_to_the_find_field_and_tab_to_what_replaces_it() -> Check {
    let mut runtime = runtime("shell/mockup")?;
    let held = Mods {
        shift: true,
        ..cmd()
    };
    strike(&mut runtime, Key::Text("f".into()), held);
    rest(&mut runtime);
    let pane = {
        let hub = runtime.state.hub.try_borrow()?;
        let mut panes = hub.model.grid.panes.iter();
        let search = panes.find(|pane| pane.kind == PaneKind::Search);
        search.ok_or("no Search pane")?.id
    };
    strike(&mut runtime, Key::Text("日本".into()), Mods::default());
    strike(&mut runtime, Key::Tab, Mods::default());
    strike(&mut runtime, Key::Text(" é".into()), Mods::default());
    rest(&mut runtime);
    let shown = runtime.elements();
    let words = |name: &str| row_text(&shown, &format!("search-{}.{name}", pane.0));
    assert_eq!(words("find")?, "日本");
    assert_eq!(words("replace")?, " é");
    Ok(())
}
