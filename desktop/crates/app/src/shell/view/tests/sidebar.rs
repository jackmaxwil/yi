//! The sidebar's own controls: its edge resizes it, and New chat and New project head it.

use rune::{Cursor, FileDialogKind};
use yd_core::command::table::OPEN_FOLDER;
use yd_core::ids::{Millis, ThreadId};
use yd_core::reduce::step::commands::NEW;
use yd_core::reduce::threads::Thread;
use yd_ui::menu::command_box;

use super::*;

/// Dies with "left: None" when picking a thread takes the keys from the pane that had them,
/// as a narrow window's own reset did in every window.
#[test]
fn a_thread_picked_in_the_sidebar_leaves_the_keys_with_the_pane_that_had_them() -> Check {
    use yd_core::pane::PaneKind;
    use yd_ui::grid_view::view::{Act, Grips, act};
    let mut runtime = runtime("shell/everything")?;
    let files = {
        let hub = runtime.state.hub.try_borrow()?;
        let mut panes = hub.model.grid.panes.iter();
        panes
            .find(|pane| pane.kind == PaneKind::Files)
            .map(|pane| pane.id)
    };
    let files = files.ok_or("no Files pane")?;
    runtime.update(move |win, tx| act(win, tx, Act::Focus(files)));
    rest(&mut runtime);
    tap(&mut runtime, "shell.thread.tidy-ci-cache-keys.sidebar-row")?;
    let hub = runtime.state.hub.try_borrow()?;
    let grips = hub.panes.get::<Grips>(None).ok_or("no grips")?;
    assert_eq!(grips.of(root::MAIN).focus, Some(files));
    Ok(())
}

const EDGE: &str = "shell.sidebar.edge";

fn width(runtime: &Runtime<Win>) -> Option<f32> {
    let shown = runtime.elements();
    let live = shown.iter().filter(|e| !e.exiting);
    let sidebar = live
        .into_iter()
        .find(|e| e.key.as_deref() == Some("shell.sidebar"));
    sidebar.map(|e| e.rect[2])
}

/// Presses the sidebar's edge and lets go `by` points along, in steps as a hand moves.
fn drag(runtime: &mut Runtime<Win>, by: f32) -> Check {
    let (x, y) = centre(runtime, EDGE)?;
    let to = x + by;
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.frame(1.0 / 60.0);
    for step in 1..=8u8 {
        let at = x + (to - x) * f32::from(step) / 8.0;
        runtime.pointer_move(at, y);
        runtime.frame(1.0 / 60.0);
    }
    runtime.pointer_up(to, y);
    rest(runtime);
    Ok(())
}

#[test]
fn the_sidebar_edge_resizes_it_within_its_bounds_and_a_double_click_resets_it() -> Check {
    let mut runtime = runtime("shell/everything")?;
    assert_eq!(width(&runtime), Some(196.0), "the default");
    let (x, y) = centre(&runtime, EDGE)?;
    runtime.pointer_move(x, y);
    runtime.frame(1.0 / 60.0);
    assert_eq!(runtime.cursor(), Cursor::ResizeColumn, "on the edge");
    drag(&mut runtime, 100.0)?;
    assert_eq!(width(&runtime), Some(296.0), "follows the pointer");
    drag(&mut runtime, 500.0)?;
    assert_eq!(
        width(&runtime),
        Some(400.0),
        "a third of the window at most"
    );
    drag(&mut runtime, -300.0)?;
    assert_eq!(width(&runtime), Some(160.0), "never so narrow names go");
    let (x, y) = centre(&runtime, EDGE)?;
    for _ in 0..2 {
        runtime.pointer_down(x, y);
        runtime.frame(1.0 / 60.0);
        runtime.pointer_up(x, y);
        runtime.frame(1.0 / 60.0);
    }
    rest(&mut runtime);
    assert_eq!(width(&runtime), Some(196.0), "a double-click resets it");
    drag(&mut runtime, 64.0)?;
    let held = Mods { alt: true, ..cmd() };
    strike(&mut runtime, Key::Text("s".into()), held);
    assert_eq!(width(&runtime), None, "hidden stays hidden");
    strike(&mut runtime, Key::Text("s".into()), held);
    assert_eq!(width(&runtime), Some(260.0), "and comes back as wide");
    Ok(())
}

#[test]
fn new_chat_and_new_project_head_the_sidebar_with_their_keys() -> Check {
    let mut runtime = runtime("shell/mockup")?;
    let keys = {
        let hub = runtime.state.hub.try_borrow()?;
        let map = command_box::keymap(&hub);
        (
            map.hint(NEW).ok_or("no key")?,
            map.hint(OPEN_FOLDER).ok_or("no key")?,
        )
    };
    let shown = runtime.elements();
    let chat = by_key(&shown, "shell.sidebar.new-chat").ok_or("no New chat")?;
    assert_eq!(chat.label.as_deref(), Some("New chat"));
    assert_eq!(
        chat.help.as_deref(),
        Some(format!("New chat {}", keys.0).as_str())
    );
    let project = by_key(&shown, "shell.sidebar.new-project").ok_or("no New project")?;
    assert_eq!(project.label.as_deref(), Some("New project"));
    assert_eq!(
        project.help.as_deref(),
        Some(format!("New project {}", keys.1).as_str())
    );
    tap(&mut runtime, "shell.sidebar.new-chat")?;
    assert!(live(&runtime, "new-chat.chat-column"), "New chat shows");
    let label = by_key(&runtime.elements(), "new-chat.project").and_then(|e| e.label.clone());
    assert_eq!(
        label.as_deref(),
        Some("Project: atlas-api"),
        "on the shown project"
    );
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/df15/tally");
    std::fs::create_dir_all(&dir)?;
    tap(&mut runtime, "shell.sidebar.new-project")?;
    let kind = runtime.file_dialog().map(|(kind, _)| kind);
    assert_eq!(kind, Some(FileDialogKind::Folder), "the folder chooser");
    runtime.resolve_file_dialog(Some(dir.canonicalize()?))?;
    rest(&mut runtime);
    let label = by_key(&runtime.elements(), "new-chat.project").and_then(|e| e.label.clone());
    assert_eq!(label.as_deref(), Some("Project: tally"), "New chat on it");
    assert!(
        live(&runtime, "shell.group.tally.sidebar-label"),
        "and the sidebar lists it as a project"
    );
    Ok(())
}

/// The owner's 306 threads in one project, after every thread the scene has: the oldest last.
fn hundreds(runtime: &mut Runtime<Win>, count: u64) {
    runtime.update(move |win, _| {
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            for n in 0..count {
                let mut thread = Thread::new(ThreadId::new(format!("many-{n:04}")));
                thread.cwd = "/Users/owner/Development/many".to_owned();
                thread.title = Some(format!("Thread {n}"));
                thread.last_activity = Millis(1_000_000_u64.saturating_sub(n * 1000));
                hub.model.wire.threads.insert(thread.id.clone(), thread);
            }
        }
    });
    rest(runtime);
}

fn drawn_rows(runtime: &Runtime<Win>) -> usize {
    let shown = runtime.elements();
    let rows = shown.iter().filter(|e| !e.exiting);
    let keys = rows.filter_map(|e| e.key.as_deref());
    keys.filter(|key| key.ends_with(".sidebar-row")).count()
}

/// Incident: every thread was built and drawn each view run, so with 306 a frame took more than
/// half a refresh and the window drew at 60 frames a second on a 120 Hz display.
#[test]
fn a_long_thread_list_builds_only_the_rows_near_its_view_and_still_reaches_the_oldest() -> Check {
    let mut runtime = runtime("shell/everything")?;
    hundreds(&mut runtime, 306);
    let rows = drawn_rows(&runtime);
    assert!(
        rows > 20,
        "the first screen of the tree is drawn: {rows} rows"
    );
    assert!(rows < 200, "{rows} thread rows are built for 325 threads");
    assert!(!live(&runtime, "shell.thread.many-0305.sidebar-row"));
    let (x, y) = centre(&runtime, "shell.sidebar.scroll")?;
    for _ in 0..120 {
        runtime.wheel_xy(x, y, 0.0, -200.0);
        runtime.frame(1.0 / 60.0);
    }
    rest(&mut runtime);
    assert!(
        live(&runtime, "shell.thread.many-0305.sidebar-row"),
        "scrolled to its end, the tree shows the oldest thread"
    );
    tap(&mut runtime, "shell.thread.many-0305.sidebar-row")?;
    let hub = runtime.state.hub.try_borrow()?;
    let shown = view::current(&hub, runtime.state.window).map(|t| t.id.as_str().to_owned());
    assert_eq!(
        shown.as_deref(),
        Some("many-0305"),
        "and picking it shows it"
    );
    Ok(())
}

/// Dies with every project's threads open under it and no way to fold one: a press on a
/// project's heading folds its threads away and keeps the fold in the settings, so the list
/// opens folded at the next launch; a second press opens it again.
#[test]
fn a_projects_heading_folds_its_threads_and_the_fold_is_kept() -> Check {
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    let shown = runtime.elements();
    let heading = shown.iter().find(|e| {
        e.key.as_deref().is_some_and(|k| {
            k.starts_with("shell.group.") && k.ends_with(".sidebar-label") && e.role == "button"
        })
    });
    let heading = heading.ok_or("no project heading a press folds")?;
    let key = heading.key.clone().unwrap_or_default();
    let project = key
        .trim_start_matches("shell.group.")
        .trim_end_matches(".sidebar-label")
        .to_owned();
    let rows = |runtime: &Runtime<Win>| {
        let shown = runtime.elements();
        let live = shown.iter().filter(|e| !e.exiting);
        let rows = live.filter(|e| {
            e.key
                .as_deref()
                .is_some_and(|k| k.ends_with(".sidebar-row"))
        });
        rows.count()
    };
    let open = rows(&runtime);
    tap(&mut runtime, &key)?;
    let folded = rows(&runtime);
    assert!(folded < open, "{project} folded: {folded} rows of {open}");
    let kept = runtime.state.hub.try_borrow()?.model.settings.folded();
    assert_eq!(
        kept,
        std::slice::from_ref(&project),
        "the fold is in the settings"
    );
    tap(&mut runtime, &key)?;
    assert_eq!(rows(&runtime), open, "a second press opens it");
    let kept = runtime.state.hub.try_borrow()?.model.settings.folded();
    assert_eq!(kept, Vec::<String>::new());
    Ok(())
}
