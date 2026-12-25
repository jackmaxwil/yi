//! The editor pane's own model: the rows key it draws under, and the parse state it seeks.

use crate::draft::Draft;
use crate::model::Drawn;
use crate::primes::Primes;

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

    /// The columns before the text: a problem's mark in a file a language server helps with, its
    /// number, the debugger's mark in a file that has one, and the bar of a line not saved.
    pub fn gutter(&self) -> usize {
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
