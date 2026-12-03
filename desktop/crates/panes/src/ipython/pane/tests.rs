//! What a reader of the IPython pane would notice if it broke, on Rune's in-process runtime.

use std::error::Error;

use rune::{Cx, El, ElementInfo, Env, Runtime, col};
use yd_core::ids::WindowId;
use yd_core::pane::PaneKind;
use yd_ui::grid_view::view::alone;
use yd_ui::pane::{PaneDef, Stage};
use yd_ui::win::{Hub, Win};

use super::{DEF, scenes};
use crate::test_support::tap;

static DEFS: &[&PaneDef] = &[&DEF];

type Check = Result<(), Box<dyn Error>>;
type Window = Runtime<Win>;

fn root(win: &Win, cx: &mut Cx<Win>) -> El {
    let Ok(hub) = win.hub.try_borrow() else {
        return col();
    };
    alone(win, &hub, cx, PaneKind::IPython)
}

/// The recorded cells, each with `lines` lines of Python as its code, in a 900 by 700 window.
fn cells_of(lines: usize) -> Result<(Window, String), Box<dyn Error>> {
    let code: String = (1..=lines).map(|n| format!("x_{n} = {n}\n")).collect();
    let hub = Hub::new(DEFS, Vec::new());
    {
        let mut hub = hub.try_borrow_mut()?;
        hub.stage = Stage::Pane(PaneKind::IPython);
        scenes::cells(&mut hub);
        let calls = hub.model.wire.threads.values_mut();
        let calls = calls.flat_map(|thread| thread.transcript.tools.values_mut());
        for call in calls.filter(|call| call.name == "ipython") {
            if let Some(args) = call.args.as_object_mut() {
                args.insert("code".into(), code.clone().into());
            }
        }
    }
    let mut rt = Runtime::new(
        Win::new(hub, WindowId(0)),
        root,
        (900.0, 700.0),
        Env::new(true, 1.0),
    );
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
    Ok((rt, code))
}

fn cuts(rt: &Window) -> Vec<ElementInfo> {
    let keyed = |e: &ElementInfo| e.key.as_deref().is_some_and(|k| k.ends_with(".input.cut"));
    rt.elements()
        .into_iter()
        .filter(|e| !e.exiting && keyed(e))
        .collect()
}

#[test]
fn a_cell_of_five_hundred_lines_is_drawn_whole() -> Check {
    let (rt, _) = cells_of(500)?;
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("x_500 = 500")),
        "the last line is drawn"
    );
    assert_eq!(cuts(&rt).len(), 0, "no cut is named under the cap");
    Ok(())
}

#[test]
fn a_cell_past_the_cap_names_the_cut_and_copies_every_line() -> Check {
    let (mut rt, code) = cells_of(501)?;
    let drawn = |rt: &Window, line: &str| {
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some(line))
    };
    assert!(drawn(&rt, "x_500 = 500"), "the 500th line is drawn");
    assert!(!drawn(&rt, "x_501 = 501"), "the 501st is not");
    let on_screen = |e: &ElementInfo| e.rect[1] >= 0.0 && e.rect[1] + e.rect[3] <= 700.0;
    let cut = cuts(&rt)
        .into_iter()
        .find(on_screen)
        .ok_or("no cut is named in view")?;
    let words = cut.text.clone().unwrap_or_default();
    assert!(
        words.contains("500 of 501 lines shown") && words.contains("copy all 501"),
        "the notice says what was kept, of how many: {words}"
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let key = cut.key.ok_or("the cut has no key")?;
    tap(&mut rt, &key, |rt| {
        rt.frame(1.0 / 60.0);
    })?;
    let copied = clipboard.text().map(|text| text.to_string());
    assert_eq!(
        copied.as_deref(),
        Some(code.as_str()),
        "the press copies the whole cell"
    );
    Ok(())
}
