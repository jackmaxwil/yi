//! What a person typing into a file would notice if it broke.

use std::error::Error;

use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, TextEdit, col};
use yd_core::ids::{PaneId, WindowId};

use super::{Hears, Over, editor, unit};
use crate::code::doc::Lang;
use crate::win::{Field, Hub, Win};

type Check = Result<(), Box<dyn Error>>;

const FIELD: Field = (None, "code");

fn root(win: &Win, _: &mut Cx<Win>) -> El {
    let (Ok(hub), Some(edit)) = (win.hub.try_borrow(), win.edits.get(&FIELD)) else {
        return col();
    };
    let tokens = &hub.model.tokens;
    let hears = Hears {
        pane: PaneId(0),
        typed: |_, _, _| {},
        keys: |_, _, _, _| false,
        point: |_, _, _, _| {},
        follow: |_, _, _, _| false,
        menu: |_, _| Vec::new(),
        pick: |_, _, _, _, _| {},
    };
    editor(tokens, "e", FIELD, edit, Lang::RUST, Over::default(), hears)
}

fn open(text: &str) -> Runtime<Win> {
    let mut win = Win::new(Hub::new(&[], Vec::new()), WindowId(0));
    win.edits.insert(FIELD, TextEdit::new(text));
    let mut rt = Runtime::new(win, root, (600.0, 420.0), Env::new(true, 1.0));
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    rt
}

/// The caret's place in the window, by the editor's own line and the viewport's scroll.
fn in_view(rt: &mut Runtime<Win>) -> Result<bool, Box<dyn Error>> {
    let all = rt.elements();
    let rect = |key: &str| {
        let mut live = all.iter().filter(|e| !e.exiting);
        live.find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect)
    };
    let [_, top, _, tall] = rect("e.code").ok_or("no viewport")?;
    let [_, text, _, whole] = rect("e.edit").ok_or("no editor")?;
    let edit = rt.state.edits.get(&FIELD).ok_or("no text")?;
    let lines = edit.text.matches('\n').count().saturating_add(1);
    let before = edit.text.get(..edit.focus).ok_or("no caret")?;
    let at = before.matches('\n').count();
    let y = text + whole * (at as f32 + 0.5) / lines as f32;
    Ok(y >= top && y <= top + tall)
}

/// Dies with a caret that walks or types itself out of the viewport, which is the pane's own
/// and not the editor's.
#[test]
fn the_caret_stays_in_view_as_it_moves_and_types() -> Check {
    let mut rt = open(&"    let limit = 3;\n".repeat(400));
    rt.pointer_move(300.0, 200.0);
    rt.pointer_down(300.0, 200.0);
    rt.pointer_up(300.0, 200.0);
    rt.frame(1.0 / 60.0);
    let key = |rt: &mut Runtime<Win>, key: Key, times: usize| {
        for _ in 0..times {
            let mods = Mods::default();
            rt.key(KeyEvent {
                key: key.clone(),
                mods,
            });
            rt.frame(1.0 / 60.0);
        }
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
    };
    let at = |rt: &Runtime<Win>| rt.state.edits.get(&FIELD).map_or(0, |edit| edit.focus);
    let began = at(&rt);
    key(&mut rt, Key::Down, 60);
    assert!(at(&rt) > began && in_view(&mut rt)?, "sixty lines down");
    key(&mut rt, Key::Enter, 40);
    assert!(in_view(&mut rt)?, "forty lines typed");
    key(&mut rt, Key::Up, 130);
    assert!(in_view(&mut rt)?, "and back up");
    Ok(())
}

/// Dies with spaces typed into a Makefile, where they break the build, or four into a file of two.
#[test]
fn one_step_in_is_the_files_own() {
    assert_eq!(unit("all:\n\tcargo build\n"), "\t");
    assert_eq!(unit("fn a() {\n    b();\n        c();\n}\n"), "    ");
    assert_eq!(unit("/*\n * é\n */\nif (a) {\n  b();\n}\n"), "  ");
    assert_eq!(unit(""), "    ");
}
