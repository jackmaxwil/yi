//! The editor pane's own model: the rows key it draws under, and the parse state it seeks.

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
    pub stale: bool,
}
pub struct Editor {
    pub path: String,
    pub text: Box<tui_textarea::TextArea<'static>>,
    pub dirty: bool,
    pub mtime: Option<std::time::SystemTime>,
    pub stale: bool,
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
    pub crlf: bool,
    pub final_newline: bool,
    pub workdir: String,
}

impl Editor {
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

    pub fn gutter(&self) -> usize {
        self.text
            .lines()
            .len()
            .max(1)
            .to_string()
            .len()
            .saturating_add(1)
    }
}
