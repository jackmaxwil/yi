//! What a person editing a file would notice if the server's marks broke, with no GPU.

use yd_core::feed::{FeedEvent, LSP};
use yd_core::msg::{Msg, step};
use yd_core::row::{Row, Tone, Value};
use yd_ui::code::doc::{Cols, Doc, Lang, LineNo};
use yd_ui::code::marks::{Glyph, Marks};
use yd_ui::win::Hub;

use super::of;

const PATH: &str = "src/limit.rs";
/// The second character of `café` is two bytes: every column after it differs by one.
const TEXT: &str = "let a = 1;\nlet café = tokens - 1;\n";

fn doc() -> Doc {
    Doc::new(TEXT, Lang::RUST, 1)
}

fn line(n: usize) -> LineNo {
    LineNo::from_index(n.saturating_sub(1))
}

fn problem(n: usize, words: &str, tone: Tone, cols: (usize, usize)) -> Row {
    Row::new(format!("problem:{PATH}:2:{n}"))
        .cell("severity", Value::Badge(words.to_owned(), tone))
        .text("message", "subtracting two values can panic")
        .text("path", PATH)
        .text("line", "2")
        .text("col", cols.0.to_string())
        .text("end_col", cols.1.to_string())
}

fn feed(hub: &mut Hub, rows: Vec<Row>) {
    for row in rows {
        step(&mut hub.model, Msg::Feed(LSP, FeedEvent::Upsert(row)));
    }
}

#[test]
fn a_problem_underlines_its_own_bytes_after_a_wide_character() {
    let hub = Hub::new(&[], Vec::new());
    let mut hub = hub.borrow_mut();
    let hub = &mut *hub;
    feed(hub, vec![problem(0, "Warn", Tone::Warn, (12, 22))]);
    let want = Marks::new().squiggle(line(2), Cols::new(12, 22), Tone::Need);
    assert_eq!(of(&hub.model, PATH, &doc()), want);
}

#[test]
fn an_error_is_drawn_in_the_error_colour_and_a_hint_is_not_an_error() {
    let hub = Hub::new(&[], Vec::new());
    let mut hub = hub.borrow_mut();
    let hub = &mut *hub;
    let rows = vec![
        problem(0, "Error", Tone::Bad, (12, 18)),
        problem(1, "Hint", Tone::Dim, (21, 22)),
    ];
    feed(hub, rows);
    let want = Marks::new()
        .squiggle(line(2), Cols::new(12, 18), Tone::Bad)
        .squiggle(line(2), Cols::new(21, 22), Tone::Dim);
    assert_eq!(of(&hub.model, PATH, &doc()), want);
}

#[test]
fn a_problem_at_the_end_of_a_line_marks_its_last_character() {
    let hub = Hub::new(&[], Vec::new());
    let mut hub = hub.borrow_mut();
    let hub = &mut *hub;
    feed(hub, vec![problem(0, "Error", Tone::Bad, (23, 23))]);
    let want = Marks::new().squiggle(line(2), Cols::new(22, 23), Tone::Bad);
    assert_eq!(of(&hub.model, PATH, &doc()), want);
}

#[test]
fn another_files_problem_and_a_line_the_text_lacks_mark_nothing() {
    let hub = Hub::new(&[], Vec::new());
    let mut hub = hub.borrow_mut();
    let hub = &mut *hub;
    let mut far = problem(0, "Error", Tone::Bad, (1, 3));
    far.id = yd_core::ids::RowId::new(format!("problem:{PATH}:9:0"));
    far = far.text("line", "9");
    feed(hub, vec![far]);
    let mut other = problem(0, "Error", Tone::Bad, (1, 3));
    other.id = yd_core::ids::RowId::new("problem:src/other.rs:2:0");
    feed(hub, vec![other]);
    assert_eq!(of(&hub.model, PATH, &doc()), Marks::new());
}

#[test]
fn a_hint_goes_in_before_its_character_and_a_fix_lights_its_line() {
    let hub = Hub::new(&[], Vec::new());
    let mut hub = hub.borrow_mut();
    let hub = &mut *hub;
    let rows = vec![
        problem(0, "Warn", Tone::Warn, (12, 22)),
        Row::new(format!("hint:{PATH}:2:12")).text("text", ": u32"),
        Row::new(format!("fix:{PATH}:2:0")).text("title", "Use checked_sub"),
    ];
    feed(hub, rows);
    let want = Marks::new()
        .squiggle(line(2), Cols::new(12, 22), Tone::Need)
        .glyph(line(2), Glyph::Fix)
        .hint(line(2), 12, ": u32");
    assert_eq!(of(&hub.model, PATH, &doc()), want);
}
