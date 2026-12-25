//! The text area's undo steps: it keeps its last fifty to itself, so they are read by walking them
//! and written by making the same edits again, which copies no text and holds up no key press.

use tui_textarea::{CursorMove, TextArea};
use yi_types::draft::Splice;
use yi_types::steps::{Step, carry};

pub(crate) fn area(text: &str) -> TextArea<'static> {
    let mut area = TextArea::from(text.split('\n'));
    area.set_cursor_line_style(ratatui::style::Style::default());
    area
}

/// The row byte `at` of `lines` is in, and the byte within it.
fn row_of(lines: &[String], mut at: usize) -> (usize, usize) {
    for (row, line) in lines.iter().enumerate() {
        match at.checked_sub(line.len().saturating_add(1)) {
            Some(rest) => at = rest,
            None => return (row, at),
        }
    }
    (lines.len(), 0)
}

/// The row and column, in characters, of byte `at`.
pub(crate) fn place(lines: &[String], at: usize) -> (usize, usize) {
    let (row, at) = row_of(lines, at);
    let head = lines.get(row).and_then(|line| line.get(..at));
    (row, head.map_or(0, |head| head.chars().count()))
}

/// The byte of a row and a column.
pub(crate) fn byte(lines: &[String], (row, col): (usize, usize)) -> usize {
    let above = lines
        .iter()
        .take(row)
        .map(|line| line.len().saturating_add(1));
    let line = lines.get(row).map_or("", String::as_str);
    let within: usize = line.chars().take(col).map(char::len_utf8).sum();
    above.sum::<usize>().saturating_add(within)
}

fn len(lines: &[String]) -> usize {
    byte(lines, (lines.len(), 0))
}

fn part(lines: &[String], at: usize, len: usize) -> String {
    let (row, at) = row_of(lines, at);
    let mut out = String::new();
    for line in lines.iter().skip(row) {
        if out.len() >= at.saturating_add(len) {
            break;
        }
        out.push_str(line);
        out.push('\n');
    }
    let part = out.get(at..at.saturating_add(len));
    part.unwrap_or_default().to_owned()
}

/// Every step `area` would take, back or again, the next one first; it is left past the last.
fn walk(area: &mut TextArea<'_>, back: bool) -> Vec<Step> {
    let go = |area: &mut TextArea<'_>, back| if back { area.undo() } else { area.redo() };
    let mut steps = Vec::new();
    let mut was = len(area.lines());
    while go(area, back) {
        let is = len(area.lines());
        let (gone, grown) = (was.saturating_sub(is), is.saturating_sub(was));
        // Invariant: a step only puts in or only takes out, and what it puts in ends at the cursor.
        let at = byte(area.lines(), area.cursor()).saturating_sub(grown);
        let there = part(area.lines(), at, grown);
        go(area, !back);
        let here = part(area.lines(), at, gone);
        go(area, back);
        steps.push(Step::one(at, &here, &there));
        was = is;
    }
    steps
}

/// Types `step` into `area`; says how many of the area's own steps it is.
fn play(area: &mut TextArea<'_>, step: &Step) -> usize {
    let mut made = 0_usize;
    for swap in step.0.iter().rev() {
        let (row, col) = place(area.lines(), swap.at);
        area.move_cursor(CursorMove::Jump(
            u16::try_from(row).unwrap_or(u16::MAX),
            u16::try_from(col).unwrap_or(u16::MAX),
        ));
        for did in [
            area.delete_str(swap.here.chars().count()),
            area.insert_str(&swap.there),
        ] {
            made = made.saturating_add(usize::from(did));
        }
    }
    made
}

/// Makes `area` hold `text` as one more edit, or, where it cannot be made, with no steps.
pub(crate) fn put(area: &mut TextArea<'static>, text: &str) {
    let now = area.lines().join("\n");
    let Splice { at, cut, put } = Splice::between(&now, text);
    let yank = area.yank_text();
    play(area, &Step::one(at, &part(area.lines(), at, cut), &put));
    if area.lines().join("\n") != text {
        *area = self::area(text);
    }
    area.set_yank_text(yank);
}

/// Makes `area` hold `text`, which came from elsewhere, with its steps moved through that change.
/// Says how many of them are lost.
pub(crate) fn take_in(area: &mut TextArea<'static>, text: &str) -> usize {
    let now = area.lines().join("\n");
    let mut again = walk(area, false);
    for _ in &again {
        area.undo();
    }
    let mut back = walk(area, true);
    let had = back.len().saturating_add(again.len());
    carry(&mut back, &now, text);
    carry(&mut again, &now, text);
    let mut made = self::area(text);
    for step in &back {
        play(&mut made, step);
    }
    // The way there is no step of the person's.
    made.set_max_histories(area.max_histories());
    for step in back.iter().rev() {
        play(&mut made, &step.back());
    }
    let ahead: usize = again.iter().map(|step| play(&mut made, step)).sum();
    for _ in 0..ahead {
        made.undo();
    }
    // A row or a column the area cannot jump to, or a `\r` it will not take: none are kept.
    let held = made.lines().join("\n") == text;
    let yank = area.yank_text();
    *area = if held { made } else { self::area(text) };
    area.set_yank_text(yank);
    let kept = back.len().saturating_add(again.len());
    had.saturating_sub(if held { kept } else { 0 })
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use yi_tui::composer::edit_key;

    use super::*;

    fn text_of(area: &TextArea<'_>) -> String {
        area.lines().join("\n")
    }

    fn keys(area: &mut TextArea<'_>, keys: &[KeyCode]) {
        for key in keys {
            edit_key(area, KeyEvent::from(*key));
        }
    }

    fn all_undone(area: &mut TextArea<'_>) -> String {
        while area.undo() {}
        text_of(area)
    }

    /// Dies with a step of any key read wrong, or lost, by a change made elsewhere.
    #[test]
    fn every_kind_of_edit_is_taken_back_past_a_change_made_elsewhere() {
        use KeyCode::{Backspace, Char, Delete, Down, End, Enter, Home, Tab, Up};
        let old = "一 one\r\ntwo\nthree 🦀\n\nend";
        let mut area = area(old);
        keys(
            &mut area,
            &[End, Char('é'), Enter, Char('🦀'), Tab, Backspace],
        );
        keys(&mut area, &[Down, Home, Backspace, Delete, End, Delete]);
        area.insert_str("pasted\nthree\nlines");
        edit_key(&mut area, KeyEvent::new(Char('u'), KeyModifiers::CONTROL));
        area.start_selection();
        keys(&mut area, &[Up, Up, Char('x')]);
        area.insert_str("a\r");
        let all = text_of(&area);
        area.undo();
        area.undo();
        let (typed, yank) = (text_of(&area), area.yank_text());
        let theirs = format!("new\n{typed}\nlast");
        assert_eq!(take_in(&mut area, &theirs), 0);
        assert_eq!((text_of(&area), area.yank_text()), (theirs, yank));
        assert_eq!(all_undone(&mut area), format!("new\n{old}\nlast"));
        while area.redo() {}
        assert_eq!(text_of(&area), format!("new\n{all}\nlast"));
        area.undo();
        area.undo();
        assert_eq!(text_of(&area), format!("new\n{typed}\nlast"));
    }

    /// Dies with a letter of another app's moved, taken or left behind by this app's undo, or one
    /// typed here past it. Capitals are typed here; the rest is the other app's.
    #[test]
    fn undo_leaves_exactly_the_other_apps_text() {
        let mut dice = 20_261_225_u64;
        let mut roll = move |sides: usize| {
            dice = dice.wrapping_mul(6_364_136_223_846_793_005);
            dice = dice.wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(dice >> 33).unwrap_or(0) % sides.max(1)
        };
        let others = ["é", "日本", "z\n", "\n", "🦀", "q\r\n"];
        for round in 0..300 {
            let mut area = area("一 one\r\ntwo\nthree 🦀\n");
            for _ in 0..30 {
                let now = text_of(&area);
                let at = roll(now.chars().count() + 1);
                match roll(5) {
                    0 | 1 => {
                        let line_end = now.chars().nth(at.wrapping_sub(1)) == Some('\r');
                        let at: usize = now.chars().take(at).map(char::len_utf8).sum();
                        let at = at.saturating_sub(usize::from(line_end));
                        let (row, col) = place(area.lines(), at);
                        area.move_cursor(CursorMove::Jump(row as u16, col as u16));
                        area.insert_str(["A", "BC", "DEF"][roll(3)]);
                    }
                    2 => _ = area.undo(),
                    3 => _ = area.redo(),
                    _ => {
                        let mut text: Vec<char> = now.chars().collect();
                        if roll(3) == 0 && text.get(at).is_some_and(|c| !c.is_ascii()) {
                            text.remove(at);
                        } else {
                            text.splice(at..at, others[roll(others.len())].chars());
                        }
                        let text: String = text.into_iter().collect();
                        take_in(&mut area, &text);
                        assert_eq!(text_of(&area), text, "round {round}");
                    }
                }
            }
            let typed_here = |c: &char| matches!(c, 'A'..='F');
            let theirs: String = text_of(&area).chars().filter(|c| !typed_here(c)).collect();
            assert_eq!(all_undone(&mut area), theirs, "round {round}");
        }
    }

    /// Dies with a change made elsewhere holding a key press up, however much was typed, or with a
    /// step within the fifty the area keeps lost to it. The time is of the whole change taken in.
    #[test]
    fn a_long_history_moves_within_a_frame_and_keeps_the_last_fifty() {
        for typed in [50, 51, 5_000] {
            let old: String = (0..10_000)
                .map(|n| format!("let line_{n} = {n};\n"))
                .collect();
            let mut area = area(&old);
            for n in 0..typed {
                area.move_cursor(CursorMove::Jump((n * 7 % 9_000) as u16, 0));
                area.insert_char('Q');
            }
            let mut best = std::time::Duration::MAX;
            for _ in 0..5 {
                let theirs = format!("// one more\n{}", text_of(&area));
                let began = std::time::Instant::now();
                assert_eq!(take_in(&mut area, &theirs), 0);
                best = best.min(began.elapsed());
            }
            let mut undone = 0;
            while area.undo() {
                undone += 1;
            }
            assert_eq!(undone, 50, "of {typed}");
            assert_eq!(text_of(&area).matches('Q').count(), typed - 50);
            eprintln!("{typed} typed: {best:?}");
            assert!(best.as_millis() < 400, "{typed} typed: {best:?}");
        }
    }
}
