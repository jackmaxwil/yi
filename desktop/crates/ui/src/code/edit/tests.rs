//! What a person typing into a file would notice if it broke.

use std::error::Error;

use rune::render::{KIND_GLYPH, Kind};
use rune::{Color, Cx, El, Env, Key, KeyEvent, Mods, Runtime, TextEdit, col};
use yd_core::ids::{PaneId, WindowId};
use yd_core::row::Tone;

use super::{Hears, Over, editor, unit};
use crate::code::doc::Lang;
use crate::code::marks::GutterMark;
use crate::theme::files::Library;
use crate::theme::look::colour;
use crate::win::{Field, Hub, Shared, Win};

mod margin;

type Check = Result<(), Box<dyn Error>>;

const FIELD: Field = (None, "code");

fn root(win: &Win, over: Over) -> El {
    let (Ok(hub), Some(edit)) = (win.hub.try_borrow(), win.edits.get(&FIELD)) else {
        return col();
    };
    let tokens = &hub.model.tokens;
    let hears = Hears {
        pane: PaneId(0),
        typed: |_, _, _| {},
        keys: |_, _, _, _| false,
        test: |_, _, _| {},
        gutter: |_, _, _| {},
        point: |_, _, _, _| {},
        follow: |_, _, _, _| false,
        menu: |_, _| Vec::new(),
        pick: |_, _, _, _, _| {},
    };
    editor(tokens, "e", FIELD, edit, Lang::RUST, over, hears)
}

fn open(text: &str) -> Runtime<Win> {
    opened(text, 600.0, |win, _| root(win, Over::default()))
}

fn opened(text: &str, wide: f32, view: fn(&Win, &mut Cx<Win>) -> El) -> Runtime<Win> {
    shown(Hub::new(&[], Vec::new()), text, wide, view)
}

fn shown(hub: Shared, text: &str, wide: f32, view: fn(&Win, &mut Cx<Win>) -> El) -> Runtime<Win> {
    let mut win = Win::new(hub, WindowId(0));
    win.edits.insert(FIELD, TextEdit::new(text));
    let mut rt = Runtime::new(win, view, (wide, 420.0), Env::new(true, 1.0));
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

/// Dies with a line's problem drawn over its number or over its breakpoint, for a number of two
/// digits up to four, as wide as a phone and as narrow as a pane beside another.
#[test]
fn a_problem_a_breakpoint_and_the_number_each_have_their_own_place() -> Check {
    for (lines, wide) in [(99, 402.0), (999, 320.0), (1_200, 320.0)] {
        let rt = opened(&"let a = 1;\n".repeat(lines), wide, |win, _| {
            let over = Over {
                // The second line's words: an error and a warning on them make one mark.
                waves: vec![(11..14, Tone::Need), (15..16, Tone::Bad)],
                problems: true,
                breakpoints: Some(vec![(1, GutterMark::Breakpoint)]),
                changed: vec![1..2, 4..5],
                ..Over::default()
            };
            root(win, over)
        });
        let all = rt.elements();
        let marks = |label: &str| {
            let live = all.iter().filter(|e| !e.exiting);
            let found = live.filter(|e| e.label.as_deref() == Some(label));
            found.map(|e| e.rect).collect::<Vec<_>>()
        };
        let (problems, stops) = (marks("Problem"), marks("Breakpoint"));
        let ([problem], [stop]) = (&problems[..], &stops[..]) else {
            return Err(format!("{lines} lines: {problems:?} {stops:?}").into());
        };
        assert!(
            problem[0] >= 2.0 && problem[0] + problem[2] <= stop[0],
            "{lines} lines: the bar, the problem, then the breakpoint: {problem:?} {stop:?}"
        );
        let (top, low) = (stop[1], stop[1] + stop[3]);
        let glyphs = rt.instances.iter();
        let glyphs = glyphs.filter(|i| i.kind().map(Kind::as_f32) == Some(KIND_GLYPH));
        let on = |r: &[f32; 4]| r[1] + r[3] / 2.0 > top && r[1] + r[3] / 2.0 < low;
        let left = glyphs.map(|i| i.rect).filter(on).map(|r| r[0]);
        let left = left.filter(|x| *x < stop[0] + stop[2]).count();
        assert_eq!(
            left, 2,
            "{lines} lines: two marks, and no number under them"
        );
    }
    Ok(())
}

/// Dies with the match a find shows in letters hard to read on its fill, in any theme.
#[test]
fn the_match_a_find_shows_is_read_in_every_theme() -> Check {
    const TEXT: &str = "/// café\npub fn x() -> u32 { \"é\"; 60 }\n";
    let found = |win: &Win, _: &mut Cx<Win>| {
        let over = Over {
            found: vec![0..9, 10..TEXT.len()],
            ..Over::default()
        };
        root(win, over)
    };
    for theme in &Library::default().themes {
        let hub = Hub::new(&[], Vec::new());
        let tokens = theme.tokens();
        let window = colour(tokens.window).premul_srgb(1.0);
        hub.try_borrow_mut()?.model.tokens = tokens;
        let rt = shown(hub, TEXT, 600.0, found);
        let light = |c: [f32; 4]| {
            let k = 1.0 - c[3];
            let on = |i: usize| ((c[i] + window[i] * k) * 255.0).round() as u8;
            Color::srgb_u8(on(0), on(1), on(2)).luminance() + 0.05
        };
        let all = rt.elements();
        let marks: Vec<_> = all.iter().filter(|e| e.role == "mark").collect();
        assert!(!marks.is_empty(), "no match is drawn");
        for mark in marks {
            let ([x, y, w, h], fill) = (mark.rect, light(mark.fill.premul_srgb(1.0)));
            let within = |r: &[f32; 4]| {
                let (cx, cy) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
                cx > x && cx < x + w && cy > y && cy < y + h
            };
            let glyphs = rt.instances.iter();
            let glyphs = glyphs.filter(|i| i.kind().map(Kind::as_f32) == Some(KIND_GLYPH));
            let inks: Vec<f32> = glyphs
                .filter(|i| within(&i.rect))
                .map(|i| light(i.fill))
                .collect();
            assert!(!inks.is_empty(), "the match has no letters");
            for ink in inks {
                let ratio = ink.max(fill) / ink.min(fill);
                assert!(ratio >= 4.5, "{}: {ratio:.2}", theme.id());
            }
        }
    }
    Ok(())
}
