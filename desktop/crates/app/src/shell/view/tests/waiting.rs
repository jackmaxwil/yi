//! The sidebar's Waits on you group: a session that holds an approval or an open question
//! heads the sidebar, and one that starts waiting after the list was drawn moves up to it.

use yd_core::wire::replay::play;

use super::*;

const RECORDED: &str = include_str!("../../../../../../fixtures/wire/approval-allow.jsonl");
const THREAD: &str = "01a1de97-c166-7d2e-9ca8-5dee496589e1";
/// The line that asks for the bash call's permission, as the recording holds it (1-based).
const ASKED: usize = 27;
const GROUP: &str = "shell.waits.sidebar-label";

/// The main window over the recording's first `to` lines, as a running window draws them.
fn window(to: usize) -> Result<Runtime<Win>, Box<dyn Error>> {
    let win = root::init();
    {
        let mut hub = win.hub.try_borrow_mut()?;
        play(&mut hub.model, &lines(RECORDED, 0, to))?;
        root::blank(&mut hub, root::MAIN);
    }
    let mut runtime = Runtime::new(win, root::view, (1200.0, 750.0), Env::new(true, 1.0));
    runtime.poll = Some(root::poll);
    runtime.on_key = Some(root::on_key);
    rest(&mut runtime);
    Ok(runtime)
}

/// The sidebar's group heads and thread rows, top to bottom.
fn sidebar(runtime: &Runtime<Win>) -> Vec<String> {
    let shown = runtime.elements();
    let mut rows: Vec<_> = shown
        .iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| Some((e.rect[1], e.key.as_deref()?)))
        .filter(|(_, key)| {
            key.starts_with("shell.thread.")
                || key.starts_with("shell.group.")
                || key.starts_with("shell.waits.")
                || key.starts_with("shell.pinned.")
        })
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows.into_iter().map(|(_, key)| key.to_owned()).collect()
}

#[test]
fn a_session_that_starts_waiting_after_the_list_was_drawn_heads_the_sidebar() -> Check {
    let mut runtime = window(ASKED - 1)?;
    assert!(!live(&runtime, GROUP), "nothing waits before the ask");
    feed(&mut runtime, RECORDED, ASKED - 1, ASKED + 1);
    assert!(live(&runtime, GROUP), "the group heads the sidebar");
    let order = sidebar(&runtime);
    let row = format!("shell.waits.{THREAD}.sidebar-row");
    assert_eq!(order.first().map(String::as_str), Some(GROUP), "{order:?}");
    assert_eq!(order.get(1), Some(&row), "{order:?}");
    Ok(())
}

#[test]
fn a_session_that_needs_you_without_an_approval_waits_and_stays_under_its_project() -> Check {
    let mut runtime = window(ASKED - 1)?;
    // The server's requires_action line alone: no approval is queued for it.
    feed(&mut runtime, RECORDED, ASKED + 1, ASKED + 2);
    assert!(live(&runtime, GROUP), "the group heads the sidebar");
    let order = sidebar(&runtime);
    let row = format!("shell.waits.{THREAD}.sidebar-row");
    assert_eq!(order.get(1), Some(&row), "{order:?}");
    let listed = format!("shell.thread.{THREAD}.sidebar-row");
    assert!(live(&runtime, &listed), "still listed under its project");
    Ok(())
}
