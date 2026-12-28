//! What the Language servers panel says of the file in front when it lists no problem.

use rune::{Cx, El, Env, Runtime, col};
use yd_core::feed::{FeedStatus, LSP};
use yd_core::ids::WindowId;
use yd_ui::pane::PaneCx;
use yd_ui::win::{Hub, Shared, Win};

use super::*;
use crate::lsp::pane::{DEF, Show, State};

fn root(win: &Win, cx: &mut Cx<Win>) -> El {
    let Ok(hub) = win.hub.try_borrow() else {
        return col();
    };
    let edits = Some(&win.edits);
    let (hub, pane, focused) = (&*hub, SCENE_PANE, true);
    let context = PaneCx {
        hub,
        pane,
        focused,
        edits,
    };
    (DEF.view)(&context, cx)
}

/// Every word of the panel in the desk's window, with `show` in front, on a screen `wide` wide.
fn panel(desk: &Desk, show: Show, wide: f32) -> Result<Vec<String>, Box<dyn Error>> {
    let hub = desk.rt.state.hub.clone();
    words_of(&hub, show, wide)
}

fn words_of(hub: &Shared, show: Show, wide: f32) -> Result<Vec<String>, Box<dyn Error>> {
    let hub = hub.clone();
    let mut held = hub.try_borrow_mut()?;
    let state = held.panes.get_mut::<State>(Some(SCENE_PANE));
    state.ok_or("no panel")?.show = show;
    drop(held);
    let win = Win::new(hub, WindowId(0));
    let mut rt = Runtime::new(win, root, (wide, 700.0), Env::new(true, 1.0));
    for _ in 0..4 {
        rt.frame(0.016);
    }
    let all = rt.elements();
    let live = all.into_iter().filter(|e| !e.exiting);
    Ok(live.filter_map(|e| e.text).collect())
}

/// Dies with "No problems" in the panel of a file nobody checked: it counted the rows it had, so
/// it said that beside "Still checking this file." and with no server at all.
#[test]
fn an_empty_problems_panel_says_what_is_known_of_the_file_in_front() -> Check {
    const NONE: &str = "No problems in this file.";
    let whole = |state: &str, note: &str| format!(r#"{{"state":"{state}","note":"{note}"}}"#);
    let (missing, part) = (
        whole("missing", "gopls is not installed"),
        whole("ready", "Only 2 of the 4 files are watched"),
    );
    let states = [
        (None, "Still checking this file."),
        (Some("[]"), NONE),
        (Some(missing.as_str()), "gopls is not installed"),
        (Some(part.as_str()), "Only 2 of the 4 files are watched"),
    ];
    for (answer, says) in states {
        let desk = Desk::open(|_, host| match answer {
            Some(answer) => host.find("diagnostics", answer),
            None => _ = host.finds.remove("diagnostics"),
        })?;
        for show in [Show::Servers, Show::Problems] {
            for wide in [334.0, 390.0] {
                let words = panel(&desk, show, wide)?;
                let said = words.iter().filter(|word| word.contains(says)).count();
                assert_eq!(said, 1, "{says} of {show:?}: {words:?}");
                let clean = words.iter().any(|word| word.contains("No problems"));
                let clean = clean && !words.iter().any(|word| word == "No problems reported");
                assert_eq!(clean, says == NONE, "{show:?}: {words:?}");
            }
        }
    }
    Ok(())
}

/// Dies with the panel sure of a clean project while no file is in front, or with a list of
/// problems that also says there are none.
#[test]
fn a_problems_panel_with_no_file_in_front_says_only_what_was_reported() -> Check {
    let hub = Hub::new(&[&DEF], Vec::new());
    let live = FeedEvent::Status(FeedStatus::Live);
    step(&mut hub.try_borrow_mut()?.model, Msg::Feed(LSP, live));
    let words = words_of(&hub, Show::Problems, 334.0)?;
    let none = words.iter().filter(|word| word.contains("No problems"));
    assert_eq!(none.collect::<Vec<_>>(), ["No problems reported"]);
    let words = panel(&warned()?, Show::Problems, 334.0)?;
    assert!(!words.iter().any(|word| word.contains("No problems")));
    assert!(words.iter().any(|word| word == "1 warning"), "{words:?}");
    Ok(())
}
