//! The editor pane's own model: the rows key it draws under, and the parse state it seeks.

use crate::draft::Draft;
use crate::model::Drawn;
use crate::primes::Primes;
use yi_types::testing::{Bench, Mark, TestState, may_test, outline};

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

/// The tests of an open file and how each stood last, read again when its text or the list moves.
#[derive(Default)]
pub struct Signs {
    /// Moves when what is drawn does.
    pub turn: u64,
    text: Option<u64>,
    list: u64,
    marks: Vec<Mark>,
}

impl Signs {
    pub(crate) fn any(&self) -> bool {
        !self.marks.is_empty()
    }

    pub(crate) fn on(&self, line: usize) -> Option<&TestState> {
        let at = self
            .marks
            .binary_search_by_key(&line, |mark| mark.found.line);
        at.ok()
            .and_then(|at| self.marks.get(at))
            .map(|mark| &mark.state)
    }
}

pub struct Editor {
    pub path: String,
    /// `path` with its links followed, as the host names the file.
    pub real: String,
    pub debug: crate::app::FileMarks,
    pub text: Box<tui_textarea::TextArea<'static>>,
    pub draft: Draft,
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
    pub workdir: String,
}

impl Editor {
    /// `source` with `\n` line ends, a final one being a last empty row.
    pub fn new(path: &str, source: &str, workdir: String) -> Self {
        let mut text = tui_textarea::TextArea::from(source.split('\n'));
        text.set_cursor_line_style(ratatui::style::Style::default());
        Self {
            path: path.to_owned(),
            real: std::fs::canonicalize(path).map_or_else(
                |_| path.to_owned(),
                |real| real.to_string_lossy().into_owned(),
            ),
            debug: Default::default(),
            text: Box::new(text),
            draft: Draft::new(),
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
        let read = self.signs.text == Some(self.rev);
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
        if read && self.signs.list == list {
            return;
        }
        let found = if read {
            let marks = std::mem::take(&mut self.signs.marks);
            marks.into_iter().map(|mark| mark.found).collect()
        } else {
            outline(place, &self.text.lines().join("\n"))
        };
        self.signs.marks = match bench {
            Some(bench) => bench.marks(place, found),
            None => Bench::default().marks(place, found),
        };
        (self.signs.text, self.signs.list) = (Some(self.rev), list);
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
        if self.draft.compare.is_some() {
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

    /// The columns before the text: a test's sign in a file with tests, then the line's number.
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
    }
}
