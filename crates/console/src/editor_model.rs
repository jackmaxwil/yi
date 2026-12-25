//! The editor pane's own model: the rows key it draws under, and the parse state it seeks.

use crate::draft::Draft;
use crate::model::Drawn;
use crate::primes::Primes;
use yi_types::testing::{Bench, Mark, may_test, outline};

/// What an editor panel's drawn rows depend on: nothing else redraws them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowsKey {
    pub rev: u64,
    pub scroll_top: usize,
    pub scroll_left: usize,
    pub width: u16,
    pub height: u16,
    pub selection: Option<((usize, usize), (usize, usize))>,
    pub turn: u64,
    pub signs: u64,
}

/// The tests of an open file and how each stood last, read again when the list moves and once the
/// typing rests; until then each stays with its own line.
#[derive(Default)]
pub struct Signs {
    /// Moves when what is drawn does.
    pub turn: u64,
    text: Option<u64>,
    /// How many lines the text had when `marks` were put on them.
    lines: usize,
    list: u64,
    /// Whether the words on screen were unsaved then, which leaves every result behind them.
    unsaved: bool,
    marks: Vec<Mark>,
}

impl Signs {
    /// Keeps each test on its line after an edit at `row` left the text `lines` long.
    pub(crate) fn moved(&mut self, row: usize, lines: usize) {
        let gone = self.lines.saturating_sub(lines);
        let more = lines.saturating_sub(self.lines);
        self.lines = lines;
        if (gone, more) == (0, 0) {
            return;
        }
        self.marks.retain_mut(|mark| {
            // `line` counts from 1, `row` from 0.
            let after = mark.found.line.saturating_sub(1) > row;
            let cut = after && mark.found.line.saturating_sub(1) <= row.saturating_add(gone);
            if after {
                mark.found.line = mark.found.line.saturating_sub(gone).saturating_add(more);
            }
            !cut
        });
        self.turn = self.turn.wrapping_add(1);
    }

    pub(crate) fn any(&self) -> bool {
        !self.marks.is_empty()
    }

    pub(crate) fn on(&self, line: usize) -> Option<&Mark> {
        let at = self
            .marks
            .binary_search_by_key(&line, |mark| mark.found.line);
        at.ok().and_then(|at| self.marks.get(at))
    }
}

pub struct Editor {
    pub path: String,
    /// `path` with its links followed, as the host names the file.
    pub real: String,
    pub debug: crate::app::FileMarks,
    pub text: Box<tui_textarea::TextArea<'static>>,
    pub draft: Draft,
    /// Its timeline, shown in place of the text while it is open.
    pub past: Option<Box<crate::past_view::PastPane>>,
    /// A line, from 1, and who wrote it, until the text or the cursor moves.
    pub wrote: Option<(usize, String)>,
    /// The timeline row that wrote it.
    pub(crate) wrote_row: Option<String>,
    pub signs: Signs,
    /// The last find and which match it is on.
    pub found: Option<(String, String)>,
    /// Where the last draw put the text, under the tabs and any bar.
    pub room: ratatui::layout::Rect,
    pub scroll_top: usize,
    /// Drawn columns scrolled off the left edge; a long line is reached by sliding, not wrapping.
    pub scroll_left: usize,
    pub widest: Option<usize>,
    pub lang: Option<String>,
    pub rev: u64,
    pub drawn: Drawn<RowsKey>,
    /// Incident: one parse state per editor replayed every row above the view, 1,978 ms at
    /// 20,000 rows; checkpoints make a seek replay at most one stride.
    pub primes: Primes,
    pub last_cursor: (usize, usize),
    pub(crate) code: crate::code::Code,
    pub workdir: String,
}

/// Edits one text takes back; the text area's own bound is 50.
const UNDO: usize = 1_000;

/// `source` with `\n` line ends, a final one being a last empty row, and no edit to take back.
pub(crate) fn area(source: &str) -> tui_textarea::TextArea<'static> {
    let mut text = tui_textarea::TextArea::from(source.split('\n'));
    text.set_cursor_line_style(ratatui::style::Style::default());
    text.set_max_histories(UNDO);
    text
}

impl Editor {
    pub fn new(path: &str, source: &str, workdir: String) -> Self {
        Self {
            path: path.to_owned(),
            real: std::fs::canonicalize(path).map_or_else(
                |_| path.to_owned(),
                |real| real.to_string_lossy().into_owned(),
            ),
            debug: Default::default(),
            text: Box::new(area(source)),
            draft: Draft::new(),
            past: None,
            wrote: None,
            wrote_row: None,
            signs: Signs::default(),
            found: None,
            room: ratatui::layout::Rect::default(),
            scroll_top: 0,
            scroll_left: 0,
            widest: None,
            lang: std::path::Path::new(path)
                .extension()
                .map(|ext| ext.to_string_lossy().into_owned()),
            rev: 0,
            drawn: None,
            primes: Primes::default(),
            last_cursor: (0, 0),
            code: crate::code::Code::default(),
            workdir,
        }
    }

    /// Whether this is the file at `path`, by the name it was opened by or its real one.
    pub fn is(&self, path: &str) -> bool {
        self.path == path || self.real == path
    }

    pub fn primed_lang(&mut self) -> Option<yi_tui::highlight::Lang> {
        let Editor {
            primes,
            text,
            lang,
            scroll_top,
            ..
        } = self;
        let fresh = || lang.as_deref().and_then(yi_tui::highlight::lang_for);
        primes.seek(text.lines(), *scroll_top, fresh)
    }

    /// Reads the file's tests once a change of its text, and their states once a change of the list.
    pub(crate) fn sign(&mut self, bench: Option<&Bench>) {
        let list = bench.map_or(0, Bench::stamp);
        // A key waits for its pause: a long file read at each one is a late screen at each one.
        let typing = self.draft.typing() && self.signs.text.is_some();
        let read = typing || self.signs.text == Some(self.rev);
        // A checkout's session reads the project folder's own file by its whole path, and no run
        // of that session is of it.
        let place = self
            .draft
            .place
            .as_deref()
            .filter(|place| !place.starts_with('/'));
        let Some(place) = place.filter(|place| may_test(place)) else {
            return;
        };
        let unsaved = self.draft.dirty;
        if read && (self.signs.list, self.signs.unsaved) == (list, unsaved) {
            return;
        }
        let found = if read {
            let marks = std::mem::take(&mut self.signs.marks);
            marks.into_iter().map(|mark| mark.found).collect()
        } else {
            self.signs.text = Some(self.rev);
            self.signs.lines = self.text.lines().len();
            outline(place, &self.text.lines().join("\n"))
        };
        self.signs.marks = match bench {
            Some(bench) => bench.marks(place, found, unsaved),
            None => Bench::default().marks(place, found, unsaved),
        };
        (self.signs.list, self.signs.unsaved) = (list, unsaved);
        self.signs.turn = self.signs.turn.wrapping_add(1);
    }

    /// The path and name of the file's test `at` among its own, as a run is asked for it.
    pub(crate) fn test_at(&self, at: usize) -> Option<(String, String)> {
        let mark = self.signs.marks.get(at)?;
        Some((self.draft.place.clone()?, mark.found.name.clone()))
    }

    /// The test the cursor is in: the last that begins at or over its line.
    pub(crate) fn test_here(&self) -> Option<(String, String)> {
        let line = self.text.cursor().0.saturating_add(1);
        let after = self
            .signs
            .marks
            .partition_point(|mark| mark.found.line <= line);
        self.test_at(after.checked_sub(1)?)
    }

    /// Where the signs on screen are, each by its test's place among the file's.
    pub(crate) fn signs_drawn(&self) -> Vec<(ratatui::layout::Rect, usize)> {
        if self.draft.text_hidden() || self.past.is_some() {
            return Vec::new();
        }
        let room = self.room;
        let marks = self.signs.marks.iter().enumerate();
        let shown = marks.filter_map(|(at, mark)| {
            let row = mark
                .found
                .line
                .checked_sub(self.scroll_top)?
                .checked_sub(1)?;
            let row = u16::try_from(row).ok().filter(|row| *row < room.height)?;
            let sign = ratatui::layout::Rect::new(room.x, room.y.saturating_add(row), 2, 1);
            Some((sign.intersection(room), at))
        });
        shown.collect()
    }

    /// The columns before the text: a test's sign in a file with tests, a problem's mark in one a
    /// language server helps with, its number, the debugger's mark, and the bar of a line not saved.
    pub fn gutter(&self) -> usize {
        let signs = if self.signs.any() { 2 } else { 0 };
        self.numbers().saturating_add(signs)
    }

    pub(crate) fn numbers(&self) -> usize {
        self.text
            .lines()
            .len()
            .max(1)
            .to_string()
            .len()
            .saturating_add(1)
            .saturating_add(usize::from(!self.debug.is_empty()))
            .saturating_add(usize::from(self.code.offers().is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Dies with a sign left on its old line while the person types, or the file read for its
    /// tests at every key and not once they rest.
    #[test]
    fn a_sign_stays_with_its_test_and_the_file_is_read_once_the_typing_rests() {
        let text = "#[test]\nfn one() {}\n#[test]\nfn été() {}\n";
        let mut editor = Editor::new("src/a.rs", text, "/repo".to_owned());
        editor.draft.place = Some("src/a.rs".to_owned());
        let signs = |editor: &mut Editor| -> Vec<(String, usize)> {
            editor.sign(None);
            let marks = editor.signs.marks.iter();
            marks
                .map(|mark| (mark.found.name.clone(), mark.found.line))
                .collect()
        };
        let at = |found: &[(&str, usize)]| -> Vec<(String, usize)> {
            found
                .iter()
                .map(|(name, line)| ((*name).to_owned(), *line))
                .collect()
        };
        assert_eq!(signs(&mut editor), at(&[("one", 2), ("été", 4)]));
        let now = Instant::now();
        editor.jump(1, 0);
        editor.text.move_cursor(tui_textarea::CursorMove::End);
        editor.text.insert_str("\n#[test]\nfn new() {}");
        editor.touched(1, now);
        assert_eq!(signs(&mut editor), at(&[("one", 2), ("été", 6)]));
        editor.next_ask(now + Duration::from_secs(1));
        let read = at(&[("one", 2), ("new", 4), ("été", 6)]);
        assert_eq!(signs(&mut editor), read);
        editor.jump(1, 0);
        editor.text.start_selection();
        editor.jump(5, 0);
        editor.text.cut();
        editor.touched(1, now);
        assert_eq!(signs(&mut editor), at(&[("one", 2)]));
        editor.next_ask(now + Duration::from_secs(1));
        assert_eq!(signs(&mut editor), at(&[("été", 2)]));
    }

    /// Dies with a sign still green over words that were typed after its test ran.
    #[test]
    fn a_sign_is_of_an_earlier_text_from_the_first_unsaved_key() {
        use yi_types::testing::{AcpTestsChanged, Test, TestFile, TestState};
        let mut editor = Editor::new("src/a.rs", "#[test]\nfn one() {}\n", "/repo".to_owned());
        editor.draft.place = Some("src/a.rs".to_owned());
        let mut bench = Bench::default();
        bench.want();
        let test = Test {
            name: "one".to_owned(),
            state: TestState::Failed,
            ..Test::default()
        };
        let list = AcpTestsChanged {
            full: true,
            files: vec![TestFile {
                path: "src/a.rs".to_owned(),
                tests: vec![test],
                ..TestFile::default()
            }],
            ..AcpTestsChanged::default()
        };
        if let Some((ask, _)) = bench.ask("s") {
            bench.answered(ask, Ok(list));
        }
        for unsaved in [false, true, false] {
            editor.draft.dirty = unsaved;
            editor.sign(Some(&bench));
            let mark = editor.signs.on(2).map(|mark| (&mark.state, mark.old));
            assert_eq!(mark, Some((&TestState::Failed, unsaved)));
        }
    }
}
