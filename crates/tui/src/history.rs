use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use ratatui::text::Line;

use crate::cell::{Cell, TranscriptMode};
use crate::colors::Theme;

/// The source a resize rebuild renders from (§17.3). The bound is the reflow row cap, not a
/// cell count, since cells differ in height by two orders of magnitude.
#[derive(Default)]
pub struct History {
    cells: VecDeque<Cell>,
    revision: u64,
    epoch: u64,
    /// Cells before this index are closed: a new message never merges into the last one's.
    sealed: usize,
    /// Cells a press opened: each draws as the verbose mode draws it, whatever the mode is.
    opened: std::collections::BTreeSet<usize>,
    rendered: Mutex<Rendered>,
    /// The working folder of the session this history belongs to, for absolute paths.
    cwd: std::sync::Mutex<String>,
}

/// Incident: a scrolled pane re-rendered every cell each frame, 114 ms deep in a session.
#[derive(Default)]
struct Rendered {
    key: Option<(usize, TranscriptMode, u64, usize)>,
    start: usize,
    rows: VecDeque<Vec<Line<'static>>>,
    growing: Option<Growing>,
}

/// Incident: every slice merged into a streaming answer re-rendered and re-highlighted
/// the whole answer, 40-90 ms a commit. Its rows now grow past the settled prefix.
struct Growing {
    index: usize,
    settled: crate::markdown::Settled,
    stash: Vec<Line<'static>>,
    kept: usize,
    marked: bool,
}

impl History {
    /// Records the working folder paths in history are shown against.
    pub fn set_cwd(&self, cwd: &str) {
        if let Ok(mut held) = self.cwd.lock()
            && *held != cwd
        {
            *held = cwd.to_owned();
        }
    }

    fn cwd(&self) -> String {
        self.cwd.lock().map(|held| held.clone()).unwrap_or_default()
    }
}

impl Rendered {
    fn cell_rows(
        &mut self,
        (cells, index): (&VecDeque<Cell>, usize),
        width: usize,
        theme: &Theme,
        mode: TranscriptMode,
        open: bool,
        cwd: &str,
    ) -> Vec<Line<'static>> {
        let Some(cell) = cells.get(index) else {
            return Vec::new();
        };
        if matches!(cell, Cell::Assistant { markdown } if markdown.is_empty()) {
            return Vec::new();
        }
        let (Cell::Assistant { markdown }, true) = (cell, open && index + 1 == cells.len()) else {
            return cell.lines(width, theme, mode, 0, cwd);
        };
        let _span = yi_types::trace::span("tui.cell_grow").arg("bytes", markdown.len());
        let grow = match self.growing.take() {
            Some(grow) if grow.index == index && !grow.stash.is_empty() => {
                self.growing.insert(grow)
            }
            _ => self.growing.insert(Growing {
                index,
                settled: crate::markdown::Settled::default(),
                stash: Vec::new(),
                kept: 0,
                marked: true,
            }),
        };
        let inner = width.saturating_sub(crate::cell::gutter_cols());
        let Some((settled, tail)) = grow.settled.advance(markdown, inner, theme) else {
            self.growing = None;
            return cell.lines(width, theme, mode, 0, cwd);
        };
        let mut rows = std::mem::take(&mut grow.stash);
        rows.truncate(grow.kept.max(1));
        if rows.is_empty() {
            rows.push(Line::default());
        }
        let marked = grow.marked && settled.iter().all(is_blank);
        rows.extend(crate::cell::gutter(settled, grow.marked, theme));
        (grow.kept, grow.marked) = (rows.len(), marked);
        rows.extend(crate::cell::gutter(tail, marked, theme));
        rows
    }
}

pub(crate) fn is_blank(line: &Line<'_>) -> bool {
    line.spans.iter().all(|span| span.content.trim().is_empty())
}

/// Invariant: a cell keeps at least this many rows once joined (a join collapses blank runs and
/// may drop its leading blank), so a read that must fill a height counts these, not its length.
fn kept_rows(rows: &[Line<'_>]) -> usize {
    let runs = rows
        .windows(2)
        .filter(|pair| pair.iter().all(is_blank))
        .count();
    let lead = usize::from(rows.first().is_some_and(is_blank));
    rows.len().saturating_sub(runs).saturating_sub(lead)
}

/// A blank row separates two blocks of more than one row; one rule for scrollback and rebuild.
pub(crate) fn separated(rows_above: usize, above: (bool, bool), next: &[Line<'_>]) -> bool {
    let parted = |first: &Line<'_>| is_blank(first) || crate::section::is_rule(first);
    let block = next.len() > 1 || crate::section::is_thought(next);
    rows_above > 1 && block && above == (false, false) && !next.first().is_some_and(parted)
}

pub(crate) fn edge(last: &Line<'_>) -> (bool, bool) {
    (is_blank(last), crate::section::is_rule(last))
}

/// Incident: a rebuild dropped every separator row scrollback had, so a resize moved rows.
/// One blank row separates, wherever it came from; a separator is owned by the cell below it.
fn join(
    cells: &[Vec<Line<'static>>],
    first: usize,
    keep: usize,
    (bare, shown): (usize, usize),
) -> (Vec<Line<'static>>, Vec<usize>) {
    let blank = Line::default();
    let mut out: Vec<(usize, &Line<'static>)> = Vec::new();
    let mut above: Option<&Vec<Line<'static>>> = None;
    for (owner, rows) in (first..).zip(cells).filter(|(_, rows)| !rows.is_empty()) {
        if let Some(above) = above
            && separated(above.len(), above.last().map_or((false, false), edge), rows)
        {
            out.push((owner, &blank));
        }
        for line in rows {
            if !(is_blank(line) && out.last().is_some_and(|(_, last)| is_blank(last))) {
                out.push((owner, line));
            }
        }
        above = Some(rows);
    }
    let skip = out.len().saturating_sub(keep);
    // Invariant: the `bare` rows before the last, sparing the first `shown`, are never drawn and
    // come back blank; the last stays because join_live reads its blankness to place the seam.
    let last = out.len().saturating_sub(1);
    let bare = last.saturating_sub(bare.min(last.saturating_sub(shown)))..last;
    (out.into_iter().enumerate().skip(skip))
        .map(|(at, (owner, line))| match bare.contains(&at) {
            true => (Line::default(), owner),
            false => (line.clone(), owner),
        })
        .unzip()
}

impl History {
    pub fn clear(&mut self) {
        self.revision = self.revision.saturating_add(1);
        self.epoch = self.epoch.saturating_add(1);
        self.cells.clear();
        self.opened.clear();
        self.sealed = 0;
        *self
            .rendered
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner) = Rendered::default();
    }

    fn forget_last(&mut self, rows: Option<(usize, &[Line<'static>])>) {
        let rendered = self
            .rendered
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        if rendered.start.saturating_add(rendered.rows.len()) != self.cells.len() {
            return;
        }
        let width = rendered.key.map(|key| key.0);
        if let (Some((at, rows)), Some(last)) = (rows, rendered.rows.back_mut())
            && Some(at) == width
        {
            return last.extend_from_slice(rows);
        }
        if let Some(rows) = rendered.rows.pop_back()
            && let Some(grow) = &mut rendered.growing
            && grow.index + 1 == self.cells.len()
        {
            grow.stash = rows;
        }
    }

    pub fn seal(&mut self) {
        let unsealed = self.cells.len() > self.sealed;
        self.sealed = self.cells.len();
        if unsealed && matches!(self.cells.back(), Some(Cell::Assistant { .. })) {
            self.forget_last(None);
        }
    }

    fn rendered<R>(
        &self,
        width: usize,
        theme: &Theme,
        mode: TranscriptMode,
        (cap, back_to): (usize, usize),
        read: impl FnOnce(usize, &[Vec<Line<'static>>]) -> R,
    ) -> R {
        let mut rendered = self.rendered.lock().unwrap_or_else(PoisonError::into_inner);
        // Incident: a sealed answer left in the growing render never drew its run chips, whose
        // closed fences only the whole-cell render knows; a surface with chips renders it whole.
        let open = !theme.run || self.cells.len() > self.sealed;
        let key = Some((
            width,
            mode,
            theme.palette(),
            crate::budget::card_rows(theme.rows, false),
        ));
        if rendered.key != key {
            *rendered = Rendered {
                key,
                start: self.cells.len(),
                ..Rendered::default()
            };
        }
        // Appended cells render newest-first up to the cap, never a whole replay chunk.
        let mode = |index: usize| {
            if self.opened.contains(&index) {
                TranscriptMode::Verbose
            } else {
                mode
            }
        };
        let done = rendered.start.saturating_add(rendered.rows.len());
        let mut fresh = VecDeque::new();
        let (mut index, mut held) = (self.cells.len(), 0_usize);
        while index > done && held <= cap {
            index -= 1;
            let cwd = self.cwd();
            let rows =
                rendered.cell_rows((&self.cells, index), width, theme, mode(index), open, &cwd);
            held = held.saturating_add(kept_rows(&rows));
            fresh.push_front(rows);
        }
        if index > done {
            rendered.start = index;
            rendered.rows = fresh;
        } else {
            rendered.rows.extend(fresh);
        }
        // Invariant: the loop below only asks whether the cap is passed, so the sum stops there.
        let mut held = 0_usize;
        for rows in rendered.rows.iter().rev() {
            held = held.saturating_add(kept_rows(rows));
            if held > cap {
                break;
            }
        }
        while (held <= cap || rendered.start > back_to) && rendered.start > 0 {
            rendered.start -= 1;
            let start = rendered.start;
            let cwd = self.cwd();
            let rows =
                rendered.cell_rows((&self.cells, start), width, theme, mode(start), open, &cwd);
            held = held.saturating_add(kept_rows(&rows));
            rendered.rows.push_front(rows);
        }
        let start = rendered.start;
        read(start, rendered.rows.make_contiguous())
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// Empties the prose cells at `indices` in place, so no other cell's index moves; true when
    /// one changed, so the screen owes a repaint.
    pub fn blank_prose(&mut self, indices: &[usize]) -> bool {
        let mut blanked = false;
        for &index in indices {
            if let Some(Cell::Assistant { markdown }) = self.cells.get_mut(index)
                && !markdown.is_empty()
            {
                markdown.clear();
                blanked = true;
            }
        }
        if blanked {
            self.revision = self.revision.saturating_add(1);
            *self
                .rendered
                .get_mut()
                .unwrap_or_else(PoisonError::into_inner) = Rendered::default();
        }
        blanked
    }

    pub fn prose_text(&self, indices: &[usize]) -> String {
        let mut text = String::new();
        for &index in indices {
            if let Some(Cell::Assistant { markdown }) = self.cells.get(index) {
                text.push_str(markdown);
            }
        }
        text
    }

    pub fn replace_prose(&mut self, indices: &[usize], text: &str) -> bool {
        let mut replaced = false;
        for &index in indices {
            if let Some(Cell::Assistant { markdown }) = self.cells.get_mut(index) {
                if replaced {
                    markdown.clear();
                } else {
                    *markdown = text.to_owned();
                    replaced = true;
                }
            }
        }
        if replaced {
            self.revision = self.revision.saturating_add(1);
            *self
                .rendered
                .get_mut()
                .unwrap_or_else(PoisonError::into_inner) = Rendered::default();
        }
        replaced
    }

    pub fn cell(&self, index: usize) -> Option<&Cell> {
        self.cells.get(index)
    }

    /// Whether a press on the cell at `index` opens it: a call and a thought hold more than they show.
    pub fn can_open(&self, index: usize) -> bool {
        matches!(
            self.cells.get(index),
            Some(Cell::Tool(_) | Cell::Thought { .. })
        )
    }

    /// Opens the cell at `index` whole where it stands, or folds it back; every row is redrawn.
    pub fn toggle(&mut self, index: usize) {
        if !self.can_open(index) {
            return;
        }
        if !self.opened.remove(&index) {
            self.opened.insert(index);
        }
        *self
            .rendered
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner) = Rendered::default();
    }

    pub fn last(&self) -> Option<&Cell> {
        self.cells.back()
    }

    /// The job `job`, or the newest one, and the command it was started with: the card of the
    /// call that became it holds the only copy this side of the tool.
    pub(crate) fn job_started(&self, job: Option<u64>) -> Option<(u64, &str)> {
        let starts = self
            .cells
            .iter()
            .enumerate()
            .filter_map(|(at, cell)| match cell {
                Cell::Tool(tool) if yi_types::job::became(&tool.details) => {
                    let started = tool.details.get("job")?.as_u64()?;
                    Some((started, at, tool.details.get("command")?.as_str()?))
                }
                _ => None,
            });
        yi_types::job::starter(starts, job, None)
    }

    pub fn retain(&mut self, cell: Cell) {
        self.retain_slice(cell, None);
    }

    /// Consecutive slices merge back into their message: alone, each took a fresh bullet gutter.
    /// A thought's `rows` extend its cached rows; an answer's grow past its settled prefix.
    pub fn retain_slice(&mut self, cell: Cell, rows: Option<(usize, &[Line<'static>])>) {
        self.revision = self.revision.saturating_add(1);
        let open = self.cells.len() > self.sealed;
        if let Cell::Assistant { markdown } = &cell
            && open
            && let Some(Cell::Assistant { markdown: head }) = self.cells.back_mut()
        {
            head.push_str(markdown);
            return self.forget_last(rows);
        }
        // Thought merges for the same reason plus one of its own: folded, it renders as one
        // counted row, and a per-slice count would name the last paragraph, not the thought.
        if let Cell::Thought { markdown, took } = &cell
            && open
            && let Some(Cell::Thought {
                markdown: head,
                took: kept,
            }) = self.cells.back_mut()
        {
            head.push_str(markdown);
            *kept = took.or(*kept);
            return self.forget_last(rows);
        }
        if let Cell::Assistant { markdown } | Cell::Thought { markdown, .. } = &cell
            && markdown.trim().is_empty()
        {
            return;
        }
        if let Cell::Advisory { source, text } = &cell
            && let Some(Cell::Advisory {
                source: head_source,
                text: head,
            }) = self.cells.back_mut()
            && head_source == source
        {
            head.push('\n');
            head.push_str(text);
            return self.forget_last(None);
        }
        self.cells.push_back(cell);
    }

    /// The last cell's row count and whether its last row is blank, as a rebuild renders it.
    pub(crate) fn last_rows(
        &self,
        width: usize,
        theme: &Theme,
        mode: TranscriptMode,
    ) -> (usize, bool, bool) {
        self.rendered(width, theme, mode, (1, usize::MAX), |_, cells| {
            let rows = cells.last().map_or(&[][..], Vec::as_slice);
            let (blank, rule) = rows.last().map_or((false, false), edge);
            (rows.len(), blank, rule)
        })
    }

    /// Newest-first until the row cap is exceeded, enforced here while rendering from source:
    /// rows the terminal will not retain are rows nobody can scroll back to.
    pub fn replay(
        &self,
        width: usize,
        theme: &Theme,
        mode: TranscriptMode,
        cap: usize,
    ) -> Vec<Line<'static>> {
        self.replay_last(width, theme, mode, cap, usize::MAX).0
    }

    fn replay_last(
        &self,
        width: usize,
        theme: &Theme,
        mode: TranscriptMode,
        cap: usize,
        keep: usize,
    ) -> (Vec<Line<'static>>, Vec<usize>) {
        self.rendered(width, theme, mode, (cap, usize::MAX), |start, cells| {
            let mut rows = 0usize;
            let mut from = cells.len();
            for cell in cells.iter().rev() {
                rows = rows.saturating_add(kept_rows(cell));
                from = from.saturating_sub(1);
                if rows > cap {
                    break;
                }
            }
            let first = start.saturating_add(from);
            join(cells.get(from..).unwrap_or_default(), first, keep, (0, 0))
        })
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn stamp(&self) -> (u64, u64) {
        (self.revision, self.epoch)
    }

    pub fn tail(
        &self,
        width: usize,
        theme: &Theme,
        mode: TranscriptMode,
        (rows, at_most): (usize, usize),
        bare: (usize, usize),
    ) -> (usize, Vec<Line<'static>>, Vec<usize>) {
        self.rendered(width, theme, mode, (rows, at_most), |start, cells| {
            let mut held = 0usize;
            let mut from = start.saturating_add(cells.len());
            for cell in cells.iter().rev() {
                from = from.saturating_sub(1);
                held = held.saturating_add(kept_rows(cell));
                if from <= at_most && held > rows {
                    break;
                }
            }
            let tail = cells.get(from.saturating_sub(start)..).unwrap_or_default();
            let (lines, owners) = join(tail, from, usize::MAX, bare);
            (from, lines, owners)
        })
    }

    pub fn said(&self, index: usize) -> Option<(crate::transcript::Said, &str)> {
        use crate::transcript::Said;
        match self.cells.get(index)? {
            Cell::User { text } => Some((Said::User, text)),
            Cell::Assistant { markdown } => Some((Said::Assistant, markdown)),
            Cell::Thought { markdown, .. } => Some((Said::Thought, markdown)),
            _ => None,
        }
    }

    pub fn pictures(&self, index: usize) -> &[yi_types::message::Content] {
        match self.cells.get(index) {
            Some(Cell::Tool(tool)) => &tool.pictures,
            _ => &[],
        }
    }

    pub fn source(&self, index: usize) -> Option<&str> {
        match self.cells.get(index)? {
            Cell::User { text } => Some(text),
            Cell::Assistant { markdown } | Cell::Thought { markdown, .. } => Some(markdown),
            _ => None,
        }
    }
    pub(crate) fn tool_cell(&self, index: usize) -> Option<&crate::cell::ToolCell> {
        match self.cells.get(index)? {
            Cell::Tool(tool) => Some(tool),
            _ => None,
        }
    }

    pub fn lines(
        &self,
        width: usize,
        theme: &Theme,
        mode: TranscriptMode,
        rows: usize,
    ) -> (Vec<Line<'static>>, Vec<usize>) {
        self.replay_last(width, theme, mode, rows.max(1), rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;

    fn ink(lines: &[Line<'static>]) -> Option<Color> {
        lines
            .iter()
            .flat_map(|line| &line.spans)
            .find_map(|span| span.style.fg)
    }

    #[test]
    fn a_new_palette_repaints_a_row_the_cache_already_holds() {
        let mut history = History::default();
        history.retain(Cell::Advisory {
            source: "kernel".to_owned(),
            text: "hello".to_owned(),
        });
        let mut theme = Theme::new(crate::colors::ColorTier::TrueColor, true);
        let first = history.replay(40, &theme, TranscriptMode::default(), 20);
        assert_eq!(ink(&first), Some(theme.warning));
        theme.warning = Color::Rgb(1, 2, 3);
        let second = history.replay(40, &theme, TranscriptMode::default(), 20);
        assert_eq!(ink(&second), Some(Color::Rgb(1, 2, 3)));
    }
}
