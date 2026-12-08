//! The session tree: Esc twice in the empty box or `/tree` opens it over a real rewound thread.

use std::error::Error;

use rune::{Key, Runtime};
use yd_core::reduce::threads::tree::Filter;
use yd_ui::pane::SCENE_PANE;
use yd_ui::win::Win;

use super::super::{Chat, scenes, tree};
use super::{draw, inside, key, press};

const TREE: &str = "chat-0.tree";

fn open(rt: &Runtime<Win>) -> Result<Option<tree::Open>, Box<dyn Error>> {
    let hub = rt.state.hub.try_borrow()?;
    let chat = hub
        .panes
        .get::<Chat>(Some(SCENE_PANE))
        .ok_or("no chat state")?;
    Ok(chat.tree.clone())
}

/// The words inside `key`, one space between each.
fn words(rt: &Runtime<Win>, key: &str) -> Result<String, Box<dyn Error>> {
    let found = inside(&rt.elements(), key)?;
    Ok(found.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn shows(rt: &Runtime<Win>) -> bool {
    let tree = rt.elements();
    tree.iter()
        .any(|e| !e.exiting && e.key.as_deref() == Some(TREE))
}

#[test]
fn esc_twice_in_the_empty_box_opens_the_tree_and_esc_closes_it() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(tree::rewound, (336.0, 750.0))?;
    press(&mut rt, "chat-0.composer.input")?;
    key(&mut rt, Key::Escape, false);
    assert!(!shows(&rt), "one Esc opens nothing");
    key(&mut rt, Key::Escape, false);
    assert!(shows(&rt), "the second does");
    let rows = words(&rt, TREE)?;
    for said in ["user: first question", "second question", "another way"] {
        assert!(rows.contains(said), "{said:?} in {rows:?}");
    }
    key(&mut rt, Key::Escape, false);
    assert!(!shows(&rt), "Esc closes it");
    Ok(())
}

#[test]
fn words_in_the_box_or_a_running_turn_keep_esc_esc_from_the_tree() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(tree::rewound, (336.0, 750.0))?;
    press(&mut rt, "chat-0.composer.input")?;
    key(&mut rt, Key::Text("a draft".into()), false);
    key(&mut rt, Key::Escape, false);
    key(&mut rt, Key::Escape, false);
    assert!(!shows(&rt), "a draft keeps the tree shut");
    let mut running = draw(scenes::mockup, (336.0, 750.0))?;
    press(&mut running, "chat-0.composer.input")?;
    key(&mut running, Key::Escape, false);
    key(&mut running, Key::Escape, false);
    assert!(
        !shows(&running),
        "Esc Esc in a running turn stops it, and opens nothing"
    );
    Ok(())
}

#[test]
fn the_tree_moves_filters_and_searches_as_the_terminal_does() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(tree::scene, (336.0, 750.0))?;
    rt.update(|_, tx| tx.focus(TREE, false));
    rt.frame(0.016);
    key(&mut rt, Key::Up, false);
    let picked = open(&rt)?.and_then(|open| open.picked);
    let rows = words(&rt, &format!("{TREE}.row.{}", picked.ok_or("none picked")?))?;
    assert_eq!(
        rows, "└─ ● user: another way",
        "Up picks the row above the leaf's newest"
    );
    key(&mut rt, Key::Tab, false);
    assert_eq!(open(&rt)?.map(|open| open.filter), Some(Filter::User));
    key(&mut rt, Key::Text("second".into()), false);
    let shown = words(&rt, TREE)?;
    assert!(shown.contains("Search: second"), "{shown:?}");
    assert!(
        shown.contains("user: second question") && !shown.contains("another way"),
        "{shown:?}"
    );
    assert!(
        shown.contains("[user]"),
        "the filter says itself: {shown:?}"
    );
    Ok(())
}

#[test]
fn a_typed_tree_command_opens_the_tree() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(tree::rewound, (336.0, 750.0))?;
    press(&mut rt, "chat-0.composer.input")?;
    key(&mut rt, Key::Text("/tree".into()), false);
    key(&mut rt, Key::Enter, false);
    for _ in 0..3 {
        rt.frame(0.016);
    }
    assert!(
        shows(&rt),
        "/tree opens the tree, not Yi's unknown-command note"
    );
    Ok(())
}

/// A real plan's two turns, every row shown: more than the panel draws at once.
fn life_all(hub: &mut yd_ui::win::Hub) {
    let _ = yd_core::wire::replay::play(&mut hub.model, scenes::LIFE);
    if let Some(chat) = hub.panes.get_mut::<Chat>(Some(SCENE_PANE)) {
        chat.tree = Some(tree::Open {
            filter: Filter::All,
            ..tree::Open::default()
        });
    }
}

#[test]
fn a_tree_longer_than_the_panel_names_the_rows_it_shows_and_how_to_reach_the_rest()
-> Result<(), Box<dyn Error>> {
    let rt = draw(life_all, (336.0, 750.0))?;
    let total = {
        let hub = rt.state.hub.try_borrow()?;
        let thread = hub.model.wire.threads.values().next().ok_or("no thread")?;
        let rows = thread.entries.rows();
        yd_core::reduce::threads::tree::shown(&rows, Filter::All, "").len()
    };
    assert!(total > 12, "the recording lists {total} rows");
    let drawn = rt.elements();
    let rows = drawn.iter().filter(|e| {
        !e.exiting
            && e.key
                .as_deref()
                .is_some_and(|k| k.starts_with("chat-0.tree.row."))
    });
    assert_eq!(rows.count(), 12, "the panel draws twelve rows");
    let cut = words(&rt, "chat-0.tree.cut")?;
    let from = total - 11;
    assert_eq!(
        cut,
        format!("[…] rows {from}–{total} of {total} · ↑↓ PgUp PgDn reach the rest")
    );
    Ok(())
}
