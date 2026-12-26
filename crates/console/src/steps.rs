//! The editor's undo steps. The text area keeps its own to itself, as single cuts and puts, so each
//! edit is read out of it as it is typed and held here, where a change made elsewhere can move it.

use tui_textarea::{CursorMove, TextArea};
use yi_types::draft::{MAX_DRAFT, Splice};
use yi_types::steps::{Step, Swap, carry};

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

/// Edits one text takes back.
const MOST: usize = 1_000;
/// Bytes of words all of them hold: four pastes over a whole file of the largest size edited.
const BYTES: usize = 8 * MAX_DRAFT;
/// The area's own history holds only what [`Steps::read`] has yet to take over.
const UNREAD: usize = 50;

/// What undo and redo do next, the nearest last, each leading on from the text as it is.
#[derive(Default)]
pub(crate) struct Steps {
    back: Vec<Step>,
    again: Vec<Step>,
}

impl Steps {
    /// Takes over the edit just typed into `area` as one step, though the area made it as two when
    /// words were put in place of others.
    pub(crate) fn read(&mut self, area: &mut TextArea<'_>) {
        let mut made = Vec::new();
        let mut was = len(area.lines());
        while area.undo() {
            let is = len(area.lines());
            let (gone, grown) = (was.saturating_sub(is), is.saturating_sub(was));
            // Invariant: an edit only puts in or only takes out, and undone it ends at the cursor.
            let at = byte(area.lines(), area.cursor()).saturating_sub(grown);
            let there = part(area.lines(), at, grown);
            area.redo();
            let here = part(area.lines(), at, gone);
            area.undo();
            made.push(Swap { at, here, there });
            was = is;
        }
        if made.is_empty() {
            return;
        }
        while area.redo() {}
        area.set_max_histories(UNREAD);
        made.dedup_by(|cut, put| {
            let one = cut.at == put.at && cut.here.is_empty() && put.there.is_empty();
            if one {
                put.there = std::mem::take(&mut cut.there);
            }
            one
        });
        made.reverse();
        self.back
            .extend(made.into_iter().map(|swap| Step(vec![swap])));
        self.trim();
    }

    /// After an edit: nothing is left to redo, and the oldest steps past a limit go.
    fn trim(&mut self) {
        self.again.clear();
        let mut bytes = 0_usize;
        let newest = self.back.iter().rev().take(MOST);
        let kept = newest.take_while(|step| {
            bytes = bytes.saturating_add(step.bytes());
            bytes <= BYTES
        });
        let over = self.back.len().saturating_sub(kept.count());
        self.back.drain(..over);
    }

    /// One undo, or one redo; whether there was one.
    pub(crate) fn step(&mut self, area: &mut TextArea<'static>, undo: bool) -> bool {
        self.read(area);
        let (from, to) = match undo {
            true => (&mut self.back, &mut self.again),
            false => (&mut self.again, &mut self.back),
        };
        let text = area.lines().join("\n");
        let Some((step, text)) = from.pop().and_then(|step| {
            let text = step.apply(&text)?;
            Some((step, text))
        }) else {
            return false;
        };
        set(area, &text);
        let first = step.0.first();
        let at = first.map_or(0, |swap| swap.at.saturating_add(swap.there.len()));
        let (row, col) = place(area.lines(), at);
        area.move_cursor(CursorMove::Jump(
            u16::try_from(row).unwrap_or(u16::MAX),
            u16::try_from(col).unwrap_or(u16::MAX),
        ));
        to.push(step.back());
        true
    }

    /// Makes `area` hold `text` as one more edit of the person's.
    pub(crate) fn put(&mut self, area: &mut TextArea<'static>, text: &str) {
        self.read(area);
        let now = area.lines().join("\n");
        let Splice { at, cut, put } = Splice::between(&now, text);
        let was = part(area.lines(), at, cut);
        if was != put {
            self.back.push(Step::one(at, &put, &was));
            self.trim();
        }
        set(area, text);
    }

    /// Makes `area` hold `text`, which came from elsewhere, with the steps moved through that
    /// change. Says how many of them no longer take back all they did.
    pub(crate) fn take_in(&mut self, area: &mut TextArea<'static>, text: &str) -> usize {
        self.read(area);
        let now = area.lines().join("\n");
        let less = [&mut self.back, &mut self.again].map(|steps| {
            steps.reverse();
            let less = carry(steps, &now, text);
            steps.reverse();
            less
        });
        set(area, text);
        less.iter().sum()
    }
}

fn set(area: &mut TextArea<'static>, text: &str) {
    let yank = area.yank_text();
    *area = self::area(text);
    area.set_yank_text(yank);
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use yi_tui::composer::edit_key;

    use super::*;

    struct Pane(TextArea<'static>, Steps);

    impl Pane {
        fn new(text: &str) -> Self {
            Self(area(text), Steps::default())
        }

        fn text(&self) -> String {
            self.0.lines().join("\n")
        }

        fn key(&mut self, key: impl Into<KeyEvent>) {
            edit_key(&mut self.0, key.into());
            self.1.read(&mut self.0);
        }

        fn paste(&mut self, words: &str) {
            self.0.insert_str(words);
            self.1.read(&mut self.0);
        }

        fn at(&mut self, row: usize, col: usize) {
            self.0.move_cursor(CursorMove::Jump(row as u16, col as u16));
        }

        fn step(&mut self, undo: bool) -> bool {
            self.1.step(&mut self.0, undo)
        }

        fn theirs(&mut self, text: &str) -> usize {
            self.1.take_in(&mut self.0, text)
        }

        fn all_undone(&mut self) -> String {
            while self.step(true) {}
            self.text()
        }
    }

    /// Dies with a step of any key read wrong, or lost, by a change made elsewhere, or with one
    /// edit taking more than one press to undo.
    #[test]
    fn every_kind_of_edit_is_taken_back_past_a_change_made_elsewhere() {
        use KeyCode::{Backspace, Char, Delete, Down, End, Enter, Home, Tab};
        let old = "一 one\r\ntwo\nthree 🦀\n\nend";
        let mut pane = Pane::new(old);
        let mut texts = vec![pane.text()];
        let keys = [
            End,
            Char('é'),
            Enter,
            Char('🦀'),
            Tab,
            Backspace,
            Down,
            Home,
            Backspace,
            Delete,
            End,
            Delete,
        ];
        for key in keys {
            pane.key(key);
            texts.push(pane.text());
        }
        pane.paste("pasted\nthree\nlines");
        texts.push(pane.text());
        pane.key(KeyEvent::new(Char('u'), KeyModifiers::CONTROL));
        texts.push(pane.text());
        pane.0.start_selection();
        pane.0.move_cursor(CursorMove::Up);
        pane.0.move_cursor(CursorMove::Up);
        for words in ["x", "a\r"] {
            pane.paste(words);
            texts.push(pane.text());
        }
        texts.dedup();
        let all = pane.text();
        pane.step(true);
        pane.step(true);
        let (typed, yank) = (pane.text(), pane.0.yank_text());
        let wrap = |text: &str| format!("new\n{text}\nlast");
        assert_eq!(pane.theirs(&wrap(&typed)), 0);
        assert_eq!((pane.text(), pane.0.yank_text()), (wrap(&typed), yank));
        while pane.step(false) {}
        assert_eq!(pane.text(), wrap(&all));
        for text in texts.iter().rev().skip(1) {
            assert!(pane.step(true));
            assert_eq!(pane.text(), wrap(text));
        }
        assert!(!pane.step(true));
    }

    /// Dies with undo stuck once another app put back some of the lines of a deletion that had an
    /// empty one among them.
    #[test]
    fn undo_goes_on_past_a_deletion_with_an_empty_line_in_it() {
        let mut pane = Pane::new("één\ntwé\nüdrei\n\n日本\n");
        for (from, to) in [((1, 0), (3, 0)), ((0, 0), (2, 2)), ((0, 0), (1, 0))] {
            pane.at(from.0, from.1);
            pane.0.start_selection();
            pane.at(to.0, to.1);
            pane.key(KeyCode::Backspace);
        }
        assert_eq!(pane.text(), "");
        let theirs = "NEW\néén\n日本\n";
        pane.theirs(theirs);
        let undone = pane.all_undone();
        assert!(undone.contains("twé\nüdrei\n"), "{undone:?}");
        while pane.step(false) {}
        assert_eq!(pane.text(), theirs);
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
            let mut pane = Pane::new("一 one\r\ntwo\nthree 🦀\n");
            for _ in 0..30 {
                let now = pane.text();
                let at = roll(now.chars().count() + 1);
                match roll(5) {
                    0 | 1 => {
                        let line_end = now.chars().nth(at.wrapping_sub(1)) == Some('\r');
                        let at: usize = now.chars().take(at).map(char::len_utf8).sum();
                        let at = at.saturating_sub(usize::from(line_end));
                        let (row, col) = place(pane.0.lines(), at);
                        pane.at(row, col);
                        pane.paste(["A", "BC", "DEF"][roll(3)]);
                    }
                    2 => _ = pane.step(true),
                    3 => _ = pane.step(false),
                    _ => {
                        let mut text: Vec<char> = now.chars().collect();
                        if roll(3) == 0 && text.get(at).is_some_and(|c| !c.is_ascii()) {
                            text.remove(at);
                        } else {
                            text.splice(at..at, others[roll(others.len())].chars());
                        }
                        let text: String = text.into_iter().collect();
                        pane.theirs(&text);
                        assert_eq!(pane.text(), text, "round {round}");
                    }
                }
            }
            let typed_here = |c: &char| matches!(c, 'A'..='F');
            let theirs: String = pane.text().chars().filter(|c| !typed_here(c)).collect();
            assert_eq!(pane.all_undone(), theirs, "round {round}");
        }
    }

    /// Dies with pasted blocks held without end, or with one lost while they still fit.
    #[test]
    fn the_steps_kept_are_held_to_a_size_and_the_oldest_go_first() {
        let block = format!("{}\n", "x".repeat(MAX_DRAFT - 1));
        for (one_more, kept) in [(false, 8), (true, 8)] {
            let mut pane = Pane::new("");
            for _ in 0..8 {
                pane.paste(&block);
            }
            if one_more {
                pane.key(KeyCode::Char('Q'));
            }
            let mut undone = 0;
            while pane.step(true) {
                undone += 1;
            }
            assert_eq!(undone, kept);
            let left = if one_more { block.as_str() } else { "" };
            assert!(pane.text() == left, "one more: {one_more}");
        }
        // The file's text taken over one's words is held to it too.
        let mut pane = Pane::new("");
        for n in 0..5 {
            let text = n.to_string().repeat(MAX_DRAFT);
            pane.1.put(&mut pane.0, &text);
        }
        let mut undone = 0;
        while pane.step(true) {
            undone += 1;
        }
        assert_eq!(undone, 4);
    }

    /// Dies with a key or a change made elsewhere holding the window up, however much was typed, or
    /// with one of the last thousand steps lost to it.
    #[test]
    fn a_long_history_moves_quickly_and_keeps_the_last_thousand() {
        let old: String = (0..10_000)
            .map(|n| format!("let line_{n} = {n};\n"))
            .collect();
        for typed in [1_000, 1_001] {
            let mut pane = Pane::new(&old);
            let began = std::time::Instant::now();
            for n in 0..typed {
                pane.at(n * 7 % 9_000, 0);
                pane.key(KeyCode::Char('Q'));
            }
            let a_key = began.elapsed() / typed as u32;
            let mut best = std::time::Duration::MAX;
            for _ in 0..5 {
                let theirs = format!("// one more\n{}", pane.text());
                let began = std::time::Instant::now();
                assert_eq!(pane.theirs(&theirs), 0);
                best = best.min(began.elapsed());
            }
            eprintln!("{typed} typed: {best:?}, a key {a_key:?}");
            assert!(best.as_millis() < 400, "{typed} typed: {best:?}");
            assert!(a_key.as_millis() < 16, "{a_key:?}");
            let left = pane.all_undone();
            assert_eq!(left.matches('Q').count(), typed - 1_000);
        }
    }
}
