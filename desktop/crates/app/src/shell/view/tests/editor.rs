//! Ctrl-G in a chat's composer opens the draft in the user's editor in a Terminal tab, and the
//! saved file comes back into the box when the editor exits, as Ctrl-G does in the terminal.

use std::path::PathBuf;
use std::rc::Rc;

use yd_core::feed::FeedEvent;
use yd_core::ids::{FeedId, Millis, PaneId};
use yd_core::inbox::inbox;
use yd_core::pane::PaneKind;
use yd_core::row::Row;
use yd_core::wire::client::Clock;
use yd_panes::chat::composer::editor;
use yd_panes::settings::pane::file::Disk;
use yd_ui::term::view::state::Shells;

use super::*;

const BOX: &str = "chat-8.composer.input";

fn ctrl() -> Mods {
    Mods {
        ctrl: true,
        cmd: !cfg!(target_os = "macos"),
        ..Mods::default()
    }
}

/// The window, its Terminal pane, the editor tab's feed and the draft file it edits.
type Opened = (Runtime<Win>, PaneId, FeedId, PathBuf);

/// The window with its app folder under `target/<name>`, the draft typed and Ctrl-G pressed.
fn opened(name: &str) -> Result<Opened, Box<dyn Error>> {
    opened_by(name, "fix the limiter", &[(Key::Text("g".into()), ctrl())])
}

/// As [`opened`], with `typed` written in the box and then `keys` struck.
fn opened_by(name: &str, typed: &str, keys: &[(Key, Mods)]) -> Result<Opened, Box<dyn Error>> {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(name);
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder)?;
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    if let Some(disk) = runtime
        .state
        .hub
        .try_borrow_mut()?
        .panes
        .get_mut::<Disk>(None)
    {
        *disk = Disk::at(folder.join("settings.json"));
    }
    tap(&mut runtime, BOX)?;
    strike(&mut runtime, Key::Text(typed.into()), Mods::default());
    for (key, mods) in keys {
        strike(&mut runtime, key.clone(), *mods);
    }
    let hub = runtime.state.hub.try_borrow()?;
    let terminal = hub
        .model
        .grid
        .panes
        .iter()
        .find(|p| p.kind == PaneKind::Terminal);
    let terminal = terminal
        .map(|p| p.id)
        .ok_or("Ctrl-G shows no Terminal pane")?;
    let shells = hub.panes.get::<Shells>(Some(terminal)).ok_or("no shells")?;
    let tab = shells.tabs.iter().find(|shell| shell.name() == "editor");
    let tab = tab.ok_or("no editor tab")?;
    let path = PathBuf::from(tab.args.last().ok_or("no draft path")?);
    let feed = tab.feed;
    drop(hub);
    Ok((runtime, terminal, feed, path))
}

fn exits(runtime: &mut Runtime<Win>, feed: FeedId, code: &'static str) {
    runtime.update(move |win, _| {
        // The row the PTY source sends once it has reaped the shell.
        let row = Row::new("shell").text("exit", code);
        yd_ui::win::dispatch(win, yd_core::msg::Msg::Feed(feed, FeedEvent::Upsert(row)));
    });
    rest(runtime);
}

#[test]
fn ctrl_g_opens_the_draft_in_an_editor_tab_and_the_saved_file_comes_back() -> Check {
    let (mut runtime, terminal, feed, path) = opened("editor-draft")?;
    assert_eq!(std::fs::read_to_string(&path)?, "fix the limiter");
    let (sender, _inbox) = inbox(|| {});
    let clock: Clock = std::sync::Arc::new(|| Millis(0));
    let hub = Rc::downgrade(&runtime.state.hub);
    let running = crate::start::Running::new(hub, sender, clock);
    let (_, spawn) = running.shell(feed).ok_or("no spawn")?;
    let args: Vec<String> = spawn
        .args
        .iter()
        .map(|a| a.to_string_lossy().into())
        .collect();
    assert_eq!(
        args,
        editor::args(&path),
        "the login shell runs the editor on the draft"
    );
    std::fs::write(&path, "fix the limiter\nand its 429 test\n")?;
    exits(&mut runtime, feed, "0");
    let field = by_key(&runtime.elements(), BOX).and_then(|e| e.text.clone());
    assert_eq!(field.as_deref(), Some("fix the limiter\nand its 429 test"));
    assert!(!path.exists(), "the draft file goes once read");
    let hub = runtime.state.hub.try_borrow()?;
    let shells = hub.panes.get::<Shells>(Some(terminal)).ok_or("no shells")?;
    assert!(shells.shell(feed).is_none(), "its tab closes");
    Ok(())
}

#[test]
fn an_editor_that_fails_leaves_the_draft_and_its_tab() -> Check {
    let (mut runtime, terminal, feed, path) = opened("editor-failed")?;
    std::fs::write(&path, "half written")?;
    exits(&mut runtime, feed, "1");
    let field = by_key(&runtime.elements(), BOX).and_then(|e| e.text.clone());
    assert_eq!(field.as_deref(), Some("fix the limiter"));
    let hub = runtime.state.hub.try_borrow()?;
    let shells = hub.panes.get::<Shells>(Some(terminal)).ok_or("no shells")?;
    assert!(
        shells.shell(feed).is_some(),
        "the tab stays, saying how it exited"
    );
    Ok(())
}

#[test]
fn slash_editor_opens_an_editor_tab_as_ctrl_g_does() -> Check {
    let enter = [(Key::Enter, Mods::default())];
    let (_runtime, _terminal, _feed, path) = opened_by("editor-slash", "/editor", &enter)?;
    assert_eq!(
        std::fs::read_to_string(&path)?,
        "",
        "the slash line is no draft"
    );
    Ok(())
}
