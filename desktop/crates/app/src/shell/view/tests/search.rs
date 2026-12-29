//! The Search pane's key in the window the app runs.

use yd_core::command::by_kind::TIMELINE;
use yd_core::ids::PaneId;
use yd_core::pane::PaneKind;
use yd_ui::menu::context;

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

/// Dies with a found line shown behind the file's open timeline.
#[test]
fn going_to_a_found_line_puts_the_text_back_over_the_timeline() -> Check {
    let mut runtime = settled("shell/everything")?;
    let look = |runtime: &mut Runtime<Win>| {
        runtime.update(|win, tx| {
            yd_panes::search::pane::look(win, tx, PaneId(0), "/repo/src/é.rs", 2);
        });
        rest(runtime);
    };
    look(&mut runtime);
    let shown = runtime.elements();
    let mut dots = keys(&shown).into_iter();
    let dots = dots.find(|key| key.starts_with("code-") && key.ends_with(".menu"));
    let dots = dots.ok_or("no file with a menu")?.to_owned();
    let past = dots.replace(".menu", ".past");
    tap(&mut runtime, &dots)?;
    tap(
        &mut runtime,
        &format!("{}.row.{}", context::KEY, TIMELINE.0),
    )?;
    rest(&mut runtime);
    assert!(live(&runtime, &past), "the timeline shows");
    look(&mut runtime);
    assert!(!live(&runtime, &past), "the line's text shows again");
    Ok(())
}
