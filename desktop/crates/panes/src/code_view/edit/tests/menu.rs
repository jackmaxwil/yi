//! The menu of the open file, by its dots: what it lists, and what its rows do.

use yd_core::command::tools::lsp;
use yd_ui::menu::command_box::install;

use super::*;
use crate::files::pane::menu;

/// The scene's file with a server that reads it in state `kind`, or with none, for a finger.
fn over(kind: Option<&str>) -> Result<Desk, Box<dyn Error>> {
    read(kind, true)
}

/// The same for a finger or for a Mac's pointer.
fn read(kind: Option<&str>, finger: bool) -> Result<Desk, Box<dyn Error>> {
    Desk::sized((402.0, 780.0), |hub, host| {
        install(hub, &[], |win, tx, command, target| {
            menu::carry(win, tx, command, target, |_, _, _| ())
        });
        if finger {
            hub.model.tokens = wide(hub.model.tokens.clone(), 1.0);
        }
        if let Some(kind) = kind {
            let server = format!(r#"{{"text":"rust-analyzer","detail":"Rust","kind":"{kind}"}}"#);
            host.find("diagnostics", "[]");
            host.find("servers", &format!("[{server}]"));
        }
    })
}

fn rows(desk: &mut Desk) -> Result<Vec<String>, Box<dyn Error>> {
    desk.tap("code-0.menu")?;
    desk.pass(500)?;
    let rows = desk.rt.elements().into_iter().filter(|e| {
        let key = e.key.as_deref().unwrap_or_default();
        !e.exiting && key.starts_with("window.context-menu.row.")
    });
    let (names, high): (Vec<String>, Vec<f32>) = rows
        .map(|e| (e.label.unwrap_or_default(), e.rect[3]))
        .unzip();
    assert!(
        high.iter().all(|high| *high >= 43.9),
        "for a finger: {high:?}"
    );
    Ok(names)
}

/// Dies with rows that answer nothing where no server reads the file, the rows a server answers
/// gone where one does, Find lost while Save has its place, or a Restart out of reach.
#[test]
fn the_files_menu_lists_what_works_on_it_now() -> Check {
    let mut desk = over(None)?;
    let none = ["Attach", "History", "Changes", "Copy path"];
    assert_eq!(rows(&mut desk)?, none);

    let mut desk = over(Some("ready"))?;
    assert!(
        !desk.says("rust-analyzer"),
        "a server that is well says nothing"
    );
    let read = ["Attach", "History", "Changes"];
    let helps = [
        "Outline",
        "Problems",
        "Go to symbol",
        "Restart",
        "Copy path",
    ];
    assert_eq!(rows(&mut desk)?, [&read[..], &helps].concat());
    desk.tap(&format!("window.context-menu.row.{}", lsp::RESTART.0))?;
    desk.pass(300)?;
    let asks = &desk.host.code_asks;
    assert!(asks.iter().any(|ask| ask.contains("restart")), "{asks:?}");

    let mut desk = over(Some("ready"))?;
    desk.finger_line(1)?;
    desk.typed("é");
    desk.pass(600)?;
    assert_eq!(rows(&mut desk)?.first().map(String::as_str), Some("Find"));
    Ok(())
}

/// Dies with nothing on a Mac's screen that offers Find in a file with no unsaved words, in its row
/// or in its menu, or with a row that opens none.
#[test]
fn a_file_offers_find_on_the_screen_with_a_finger_and_with_a_pointer() -> Check {
    for finger in [false, true] {
        let mut desk = read(None, finger)?;
        if finger {
            desk.tap("code-0.finds")?;
        } else {
            desk.tap("code-0.menu")?;
            desk.pass(500)?;
            desk.tap(&format!("window.context-menu.row.{}", FIND.0))?;
        }
        desk.pass(300)?;
        assert!(desk.rect("code-0.find.query").is_some(), "finger: {finger}");
        desk.typed("LIMIT");
        desk.pass(300)?;
        assert!(desk.says("1 of 2"), "finger: {finger}");
    }
    Ok(())
}
