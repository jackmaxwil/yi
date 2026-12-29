//! How far a file's words stand from a phone's left edge, read and typed into.

use std::error::Error;
use std::rc::Rc;
use std::sync::Arc;

use rune::render::{KIND_GLYPH, Kind};
use rune::{El, Runtime, col};
use yd_core::ids::PaneId;
use yd_core::row::Tone;

use super::super::Over;
use super::{Check, root, shown};
use crate::code::colour::Pending;
use crate::code::doc::{Cols, Doc, Lang, LineNo};
use crate::code::marks::{GutterMark, Marks};
use crate::code::pointer::CodeEvent;
use crate::code::view::{CodeView, Gutter};
use crate::kit::signs::Sign;
use crate::theme::scale::{code_line, phone, zoom};
use crate::win::{Hub, Win};

const LINE: &str = "let a = 1;\n";
const PANE: PaneId = PaneId(4);

/// A file of `lines` and its marks, each on its 0-based line, read or typed into.
#[derive(Clone, Default)]
struct Has {
    lines: usize,
    problem: Option<usize>,
    stop: Option<usize>,
    test: Option<(usize, Sign)>,
    typing: bool,
}

/// What the reading view was pressed on.
#[derive(Default)]
struct Told(Vec<CodeEvent>);

fn draw(win: &Win) -> El {
    let Ok(hub) = win.hub.try_borrow() else {
        return col();
    };
    let Some(has) = hub.panes.get::<Has>(Some(PANE)) else {
        return col();
    };
    if has.typing {
        let wave = |at: usize| (at * LINE.len()..at * LINE.len() + 3, Tone::Bad);
        let test = |(at, sign): (usize, Sign)| (at, "é".to_owned(), sign);
        let over = Over {
            waves: has.problem.map(wave).into_iter().collect(),
            problems: true,
            breakpoints: has.stop.map(|at| vec![(at, GutterMark::Breakpoint)]),
            tests: has.test.map(test).into_iter().collect(),
            ..Over::default()
        };
        return root(win, over);
    }
    let doc = Arc::new(Doc::new(LINE.repeat(has.lines), Lang::RUST, 0));
    let colours = Pending::of(&doc, None);
    let no = LineNo::from_index;
    let mut marks = Marks::new();
    if let Some(at) = has.problem {
        marks = marks.squiggle(no(at), Cols::new(0, 3), Tone::Bad);
    }
    if let Some(at) = has.stop {
        marks = marks.gutter(no(at), GutterMark::Breakpoint);
    }
    if let Some((at, sign)) = has.test {
        marks = marks.test(no(at), sign);
    }
    let gutter = Gutter {
        problems: true,
        marks: has.stop.is_some(),
        tests: has.test.is_some(),
        signs: true,
    };
    CodeView::new("e", &hub.model.tokens, doc, colours)
        .marks(Rc::new(marks))
        .gutter(gutter)
        .on_event(|win, event, _| {
            if let Ok(mut hub) = win.hub.try_borrow_mut()
                && let Some(told) = hub.panes.get_mut::<Told>(Some(PANE))
            {
                told.0.push(event);
            }
        })
        .build()
}

/// The file on a phone 402 points wide, and how many of its points one of the view's is.
fn on_phone(has: Has) -> Result<(Runtime<Win>, f32), Box<dyn Error>> {
    let hub = Hub::new(&[], Vec::new());
    let text = LINE.repeat(has.lines);
    let k = {
        let mut held = hub.try_borrow_mut()?;
        held.model.tokens = phone(held.model.tokens.clone(), 1.0);
        *held.panes.get_mut::<Has>(Some(PANE)).ok_or("no pane")? = has;
        zoom(&held.model.tokens)
    };
    Ok((shown(hub, &text, 402.0 / k, |win, _| draw(win)), k))
}

fn glyphs(rt: &Runtime<Win>) -> impl Iterator<Item = [f32; 4]> {
    let glyphs = rt.instances.iter();
    let glyphs = glyphs.filter(|i| i.kind().map(Kind::as_f32) == Some(KIND_GLYPH));
    glyphs.map(|i| i.rect)
}

/// The glyphs on the 0-based `line`, from its left.
fn row(rt: &Runtime<Win>, line: usize) -> Result<Vec<[f32; 4]>, Box<dyn Error>> {
    let tall = code_line(&rt.state.hub.try_borrow()?.model.tokens).line_px();
    let (top, low) = (tall * line as f32, tall * (line + 1) as f32);
    let on = |r: &[f32; 4]| r[1] + r[3] / 2.0 > top && r[1] + r[3] / 2.0 < low;
    let mut on: Vec<_> = glyphs(rt).filter(on).collect();
    on.sort_by(|a, b| a[0].total_cmp(&b[0]));
    Ok(on)
}

/// The boxes of the marks whose name begins so.
fn marks(rt: &Runtime<Win>, named: &str) -> Vec<[f32; 4]> {
    let all = rt.elements();
    let live = all.iter().filter(|e| !e.exiting);
    let named = live.filter(|e| e.label.as_deref().is_some_and(|own| own.starts_with(named)));
    named.map(|e| e.rect).collect()
}

/// Dies with a phone's words pushed to the right by a column for each kind of mark, with a number
/// under a mark, or with words that jump as Edit is pressed.
#[test]
fn a_phones_words_begin_right_after_one_column_and_the_numbers() -> Check {
    for (lines, most) in [(7, 60.0), (50, 60.0), (500, 67.0), (5_000, 74.0)] {
        let mut begins = Vec::new();
        for typing in [false, true] {
            let (mut rt, k) = on_phone(Has {
                lines,
                problem: Some(0),
                stop: Some(1),
                test: Some((2, Sign::Run)),
                typing,
            })?;
            let at = format!("{lines} lines, typing {typing}");
            // The fifth line has no mark: its number, then its words.
            let line = row(&rt, 4)?;
            let [number, first, ..] = &line[..] else {
                return Err(format!("{at}: {line:?}").into());
            };
            let begin = first[0] * k;
            assert!(begin <= most, "{at}: the words begin at {begin}");
            assert!(
                first[0] >= number[0] + number[2] + 6.0,
                "{at}: clear of the number: {line:?}"
            );
            begins.push(begin);
            for named in ["Problem", "Breakpoint", "Run "] {
                let [mark] = marks(&rt, named)[..] else {
                    return Err(format!("{at}: {named}").into());
                };
                let middle = mark[0] + mark[2] / 2.0;
                assert!((middle - 14.0).abs() < 1.0, "{at}: {named} is at {mark:?}");
            }
            // At the end stand the widest numbers and no mark, which is twelve wide.
            rt.wheel(100.0, 100.0, -1.0e6);
            for _ in 0..60 {
                rt.frame(1.0 / 60.0);
            }
            let seen = glyphs(&rt).filter(|r| r[1] > 100.0);
            let left = seen.map(|r| r[0]).fold(f32::MAX, f32::min);
            let past = if lines > 40 { 20.0 } else { 0.0 };
            assert!(left >= past, "{at}: a number at {left} is under the marks");
        }
        let [reads, types] = begins[..] else {
            return Err("two views".into());
        };
        assert!(
            (reads - types).abs() < 2.0,
            "{lines} lines: {reads} to {types}"
        );
    }
    for typing in [false, true] {
        let (rt, k) = on_phone(Has {
            lines: 50,
            typing,
            ..Has::default()
        })?;
        let begin = row(&rt, 4)?.get(1).map(|r| r[0] * k).ok_or("no words")?;
        assert!(begin <= 46.0, "nothing to mark, typing {typing}: {begin}");
    }
    Ok(())
}

/// Dies with two marks drawn over each other on one line of a phone, with the one that says less,
/// or with a press that does the other's work.
#[test]
fn a_phones_line_with_two_marks_shows_the_one_that_says_more() -> Check {
    for (sign, stays, goes) in [
        (Sign::Run, "Breakpoint", "Run "),
        (Sign::Passed, "Breakpoint", "Run "),
        (Sign::Failed, "Run ", "Breakpoint"),
    ] {
        for typing in [false, true] {
            let (mut rt, _) = on_phone(Has {
                lines: 50,
                problem: Some(1),
                stop: Some(1),
                test: Some((1, sign)),
                typing,
            })?;
            let hidden = [marks(&rt, goes), marks(&rt, "Problem")].concat();
            assert!(hidden.is_empty(), "{sign:?}, typing {typing}: {hidden:?}");
            let [x, y, w, h] = *marks(&rt, stays).first().ok_or("no mark")?;
            if typing {
                continue;
            }
            let (x, y) = (x + w / 2.0, y + h / 2.0);
            rt.pointer_move(x, y);
            rt.frame(1.0 / 60.0);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1.0 / 60.0);
            let hub = rt.state.hub.try_borrow()?;
            let told = hub.panes.get::<Told>(Some(PANE)).ok_or("nobody hears")?;
            let ran = |event: &CodeEvent| matches!(event, CodeEvent::TestPress(_));
            let turned = |event: &CodeEvent| matches!(event, CodeEvent::GutterPress(_));
            assert_eq!(
                (told.0.iter().any(ran), told.0.iter().any(turned)),
                (stays == "Run ", stays == "Breakpoint"),
                "{sign:?}: {:?}",
                told.0
            );
        }
    }
    Ok(())
}
