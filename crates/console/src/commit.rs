//! A review's uncommitted work: what is ticked, the message, and how the last commit went.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use yi_tui::colors::Theme;
use yi_tui::composer::Composer;
use yi_tui::diffview::{self, DiffBudget};
use yi_types::commit::{ChangedFile, ChangesResult, CommitRun, Doing, Picks, PushTo, Tick};

use crate::model::{ReviewScope, SessionDiff};
use crate::panes::{Review, ReviewPick, scope_count};

/// Rows of a piece shown until → opens it.
const PIECE_ROWS: usize = 8;
/// Lines of a piece an open one shows.
const OPEN_LINES: usize = 2_000;
/// The last rows of what a hook printed; the whole of it is in the hook's own hands.
const OUTPUT_ROWS: usize = 6;

/// One verb of a commit on its way to the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    Changes,
    Draft,
    /// Commits, and pushes after when asked, to the main branch only by the name in it.
    Commit(Option<Push>),
    Push,
    PutBack,
    Stop,
}

/// The branch a push to the main branch is confirmed by; `None` for any other.
pub type Push = Option<String>;

/// What the next press of the same key does, said before it is done; a push by its question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Armed {
    Push(String),
    /// The commit is made, and only its push waits.
    Owed(String),
    PutBack(String),
}

/// A row the cursor can stand on: a file, or one hunk of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stop {
    pub(crate) file: usize,
    pub(crate) hunk: Option<usize>,
}

#[derive(Default)]
pub struct Uncommitted {
    /// The last answer that carried its files; `None` until the host has given one.
    pub(crate) shown: Option<ChangesResult>,
    pub(crate) picks: Picks,
    pub(crate) at: usize,
    /// The pieces shown whole, by id.
    pub(crate) open: BTreeSet<String>,
    pub(crate) message: Composer,
    pub(crate) typing: bool,
    /// The words Yi drafted, until a person changes them.
    pub(crate) drafted: Option<String>,
    pub(crate) drafting: bool,
    /// The message as it was when the draft was asked for: words typed since are kept.
    pub(crate) before: String,
    pub(crate) run: Option<CommitRun>,
    /// How the last ask ended, and whether that was well.
    pub(crate) said: Option<(bool, String)>,
    pub(crate) output: String,
    pub(crate) armed: Option<Armed>,
    pub(crate) laid: Laid,
    /// The main branch's name, once a person has pressed twice for a push to it.
    pub(crate) confirm: Push,
    /// The host answers no `_yi/changes`: it is an older Yi.
    pub(crate) older: bool,
    pub(crate) asked: Option<Instant>,
    /// What a press asked for, its words taken as it was pressed.
    pub(crate) asks: Vec<(Ask, &'static str, serde_json::Value)>,
}

impl Uncommitted {
    pub(crate) fn files(&self) -> &[ChangedFile] {
        self.shown.as_ref().map_or(&[], |shown| &shown.files)
    }

    pub(crate) fn push(&self) -> Option<&PushTo> {
        self.shown.as_ref()?.push.as_ref()
    }

    pub(crate) fn running(&self) -> Option<&CommitRun> {
        self.run.as_ref().filter(|run| run.running)
    }

    /// Every row the cursor walks: each file, and the hunks of one that has several.
    pub(crate) fn stops(&self) -> Vec<Stop> {
        let of = |(file, changed): (usize, &ChangedFile)| {
            let hunks = match changed.hunks.len() > 1 && !changed.editing {
                true => changed.hunks.len(),
                false => 0,
            };
            let hunk = move |hunk| Stop {
                file,
                hunk: Some(hunk),
            };
            std::iter::once(Stop { file, hunk: None }).chain((0..hunks).map(hunk))
        };
        self.files().iter().enumerate().flat_map(of).collect()
    }

    pub(crate) fn stop(&self) -> Option<Stop> {
        let stops = self.stops();
        let last = stops.len().checked_sub(1)?;
        stops.into_iter().nth(self.at.min(last))
    }

    /// The file and piece id under the cursor: a hunk's own, or the file's for a whole one.
    pub(crate) fn here(&self) -> Option<(&ChangedFile, &str)> {
        let stop = self.stop()?;
        let file = self.files().get(stop.file)?;
        let id = stop.hunk.and_then(|hunk| file.hunks.get(hunk));
        Some((file, id.unwrap_or(&file.id)))
    }

    pub(crate) fn toggle(&mut self) {
        let Some((path, hunk)) = self.stop().and_then(|stop| {
            let file = self.files().get(stop.file)?;
            let hunk = stop.hunk.and_then(|hunk| file.hunks.get(hunk).cloned());
            Some((file.path.clone(), hunk))
        }) else {
            return;
        };
        let files = self.shown.as_ref().map_or(&[][..], |shown| &shown.files);
        match hunk {
            Some(id) => self.picks.toggle_hunk(files, &path, &id),
            None => self.picks.toggle_file(files, &path),
        }
    }
}

/// The body of the uncommitted view as it is laid out for one answer and width. Incident: every
/// key drew the whole change anew, 30 s for one of 4 MB; now only the rows in view are drawn.
#[derive(Default)]
pub(crate) struct Laid {
    key: Option<(String, u64, usize)>,
    blocks: Vec<Block>,
    /// The first row of each block, then the row past the last.
    starts: Vec<usize>,
    /// The row each stop's own line is on.
    heads: Vec<usize>,
    /// The pieces last in view, drawn, by their block and whether they were open and ticked.
    drawn: BTreeMap<(usize, bool, bool), Vec<Line<'static>>>,
}

enum Block {
    File(usize),
    /// One hunk's own line: its file, its place in it, and its first changed line.
    Hunk(usize, usize, u64),
    Piece(Piece),
    Row(Line<'static>),
}

struct Piece {
    file: usize,
    id: String,
    /// Its bytes in the file's patch, and how many lines they are after the first.
    range: Range<usize>,
    lines: usize,
    /// Rows while closed, and how many lines are then left out.
    closed: usize,
    more: usize,
    /// Rows once open; zero until it was.
    opened: usize,
}

impl Piece {
    fn new(
        file: usize,
        changed: &ChangedFile,
        id: &str,
        range: Range<usize>,
        width: usize,
        theme: &Theme,
    ) -> Self {
        let lines = changed.patch.get(range.clone()).unwrap_or_default();
        let mut piece = Self {
            file,
            id: id.to_owned(),
            range,
            // Git's word on a missing last newline is no line of the file, and is not drawn.
            lines: (lines.lines().skip(1))
                .filter(|line| !line.starts_with('\\'))
                .count(),
            closed: 0,
            more: 0,
            opened: 0,
        };
        let heights = diffview::heights(&piece.text(changed, width, false), width, theme);
        let total: usize = heights.iter().sum();
        let room = PIECE_ROWS.saturating_add(1);
        (piece.closed, piece.more) = match total > room || piece.lines > room {
            false => (total, 0),
            true => {
                let mut left = PIECE_ROWS;
                let whole = heights.iter().take_while(|rows| {
                    let fits = **rows <= left;
                    left = left.saturating_sub(**rows);
                    fits
                });
                (room, piece.lines.saturating_sub(whole.count()))
            }
        };
        piece
    }

    /// As much of the patch as its rows are drawn from, under the header that names its file.
    fn text(&self, file: &ChangedFile, width: usize, open: bool) -> String {
        let room = PIECE_ROWS.saturating_add(1);
        // Closed, no line need fill more than one row past those shown.
        let (lines, wide) = match open {
            true => (OPEN_LINES, usize::MAX),
            false => (room, room.saturating_add(1).saturating_mul(width)),
        };
        let mut text = format!("--- a/{0}\n+++ b/{0}\n", file.path);
        let patch = file.patch.get(self.range.clone()).unwrap_or_default();
        for line in patch.lines().take(lines.saturating_add(1)) {
            text.extend(line.chars().take(wide));
            text.push('\n');
        }
        text
    }

    /// Its rows: the first [`PIECE_ROWS`] until it is opened, dimmed while unticked.
    fn draw(
        &self,
        file: &ChangedFile,
        width: usize,
        (open, ticked): (bool, bool),
        theme: &Theme,
    ) -> Vec<Line<'static>> {
        let text = self.text(file, width, open);
        let mut rows = diffview::render(&text, width, theme, DiffBudget::FULL);
        if !open && self.more > 0 {
            rows.truncate(PIECE_ROWS);
            let more = self.more;
            let noun = if more == 1 { "line" } else { "lines" };
            let said = format!("     {more} more {noun} · → opens");
            rows.push(Line::styled(said, theme.dim_style()));
        }
        if open && self.lines > OPEN_LINES {
            rows.push(Line::styled(self.past(), theme.muted_style()));
        }
        if !ticked {
            let dim = theme.dim_style();
            for row in &mut rows {
                row.style = dim;
                row.spans.iter_mut().for_each(|span| span.style = dim);
            }
        }
        rows
    }

    fn past(&self) -> String {
        format!(
            "[… {OPEN_LINES} of {} lines shown (OPEN_LINES); open the file for the rest]",
            self.lines
        )
    }
}

/// `text` over as many rows as `width` cells ask for.
fn wrapped(text: &str, indent: &str, width: usize, style: Style) -> Vec<Line<'static>> {
    let rows = text.lines().flat_map(|line| {
        let line = yi_tui::transcript::show_controls(line);
        yi_tui::wrap::wrap_line(&Line::raw(format!("{indent}{line}")), width, indent)
    });
    rows.map(|row| row.style(style)).collect()
}

/// Everything there is to show of `shown`, measured and not drawn.
fn blocks(shown: &ChangesResult, width: usize, theme: &Theme) -> Vec<Block> {
    let mut out = Vec::new();
    for (at, file) in shown.files.iter().enumerate() {
        out.push(Block::File(at));
        if file.unsaved {
            let said = "has unsaved text; a commit takes the saved file";
            let warning = Style::default().fg(theme.warning);
            out.extend(
                wrapped(said, "    ", width, warning)
                    .into_iter()
                    .map(Block::Row),
            );
        }
        if let Some(note) = &file.note {
            let rows = wrapped(note, "    ", width, theme.muted_style());
            out.extend(rows.into_iter().map(Block::Row));
        }
        if !file.editing {
            let (patches, lines) = (file.hunk_patches(), file.lines());
            let held: usize = patches.iter().map(|patch| patch.len()).sum();
            let mut start = file.patch.len().saturating_sub(held);
            for (hunk, patch) in patches.into_iter().enumerate() {
                if file.hunks.len() > 1 {
                    out.push(Block::Hunk(at, hunk, lines.get(hunk).copied().unwrap_or(0)));
                }
                let end = start.saturating_add(patch.len());
                let id = file.hunks.get(hunk).unwrap_or(&file.id);
                let piece = Piece::new(at, file, id, start..end, width, theme);
                out.push(Block::Piece(piece));
                start = end;
            }
        }
        out.push(Block::Row(Line::default()));
    }
    if let Some(cut) = &shown.cut {
        let rows = wrapped(cut, "", width, theme.muted_style());
        out.extend(rows.into_iter().map(Block::Row));
    }
    if shown.files.is_empty() && shown.refused.is_none() {
        out.push(Block::Row(Line::default()));
        let said = Line::styled("everything is committed", theme.dim_style());
        out.push(Block::Row(said));
    }
    out
}

#[cfg(test)]
impl Laid {
    pub(crate) fn drawn(&self) -> usize {
        self.drawn.len()
    }
}

impl Uncommitted {
    /// Says how many rows the body has at `width`. Each answer is measured once; after that only
    /// a piece opened for the first time is.
    pub(crate) fn lay(&mut self, width: usize, theme: &Theme) -> usize {
        let Some(shown) = &self.shown else { return 0 };
        let key = Some((shown.id.clone(), theme.palette(), width));
        let laid = &mut self.laid;
        if laid.key != key {
            *laid = Laid {
                key,
                blocks: blocks(shown, width, theme),
                ..Laid::default()
            };
        }
        laid.starts.clear();
        laid.heads.clear();
        let mut at = 0_usize;
        for block in &mut laid.blocks {
            laid.starts.push(at);
            let rows = match block {
                Block::Piece(piece) if self.open.contains(&piece.id) => {
                    if piece.opened == 0
                        && let Some(file) = shown.files.get(piece.file)
                    {
                        let text = piece.text(file, width, true);
                        let rows = diffview::heights(&text, width, theme)
                            .into_iter()
                            .sum::<usize>();
                        let past = usize::from(piece.lines > OPEN_LINES);
                        piece.opened = rows.saturating_add(past);
                    }
                    piece.opened
                }
                Block::Piece(piece) => piece.closed,
                Block::File(_) | Block::Hunk(..) => {
                    laid.heads.push(at);
                    1
                }
                Block::Row(_) => 1,
            };
            at = at.saturating_add(rows);
        }
        laid.starts.push(at);
        at
    }

    /// The `visible` rows from `top` on, of the body [`Self::lay`] measured.
    pub(crate) fn rows(
        &mut self,
        top: usize,
        visible: usize,
        width: usize,
        theme: &Theme,
    ) -> Vec<Line<'static>> {
        let here = self.stop();
        let here = here.as_ref().map(|stop| (stop.file, stop.hunk));
        let mut before = std::mem::take(&mut self.laid.drawn);
        let (mut drawn, mut out) = (BTreeMap::new(), Vec::new());
        let bottom = top.saturating_add(visible);
        let first = self
            .laid
            .starts
            .partition_point(|start| *start <= top)
            .saturating_sub(1);
        let blocks = self.laid.blocks.iter().enumerate().skip(first);
        for ((at, block), start) in blocks.zip(self.laid.starts.iter().skip(first)) {
            if *start >= bottom {
                break;
            }
            let file = |at: &usize| self.files().get(*at);
            match block {
                Block::Row(row) => out.push(row.clone()),
                Block::File(at) => {
                    let row = file(at)
                        .map(|file| file_row(self, file, here == Some((*at, None)), width, theme));
                    out.push(row.unwrap_or_default());
                }
                Block::Hunk(at, hunk, line) => {
                    let ticked = file(at).is_some_and(|file| {
                        let id = file.hunks.get(*hunk).unwrap_or(&file.id);
                        self.picks.has(file, id)
                    });
                    let on = here == Some((*at, Some(*hunk)));
                    out.push(hunk_row(*hunk, *line, (on, ticked), width, theme));
                }
                Block::Piece(piece) => {
                    let Some(file) = file(&piece.file) else {
                        continue;
                    };
                    let open = self.open.contains(&piece.id);
                    let ticked = self.picks.has(file, &piece.id);
                    let key = (at, open, ticked);
                    let rows = (before.remove(&key))
                        .unwrap_or_else(|| piece.draw(file, width, (open, ticked), theme));
                    let skip = top.saturating_sub(*start);
                    let room = bottom.saturating_sub((*start).max(top));
                    out.extend(rows.iter().skip(skip).take(room).cloned());
                    drawn.insert(key, rows);
                }
            }
        }
        self.laid.drawn = drawn;
        out
    }
}

fn hunk_row(
    hunk: usize,
    line: u64,
    (on, ticked): (bool, bool),
    width: usize,
    theme: &Theme,
) -> Line<'static> {
    let band = band(on, theme);
    let left = vec![
        Span::styled("  ", band),
        tick(if ticked { Tick::On } else { Tick::Off }, band, theme),
        Span::styled(
            format!(" piece {} · line {line}", hunk.saturating_add(1)),
            band.fg(if ticked { theme.text } else { theme.muted }),
        ),
    ];
    padded(left, Vec::new(), band, width)
}

fn band(on: bool, theme: &Theme) -> Style {
    match on {
        true => Style::default().bg(theme.selection_bg()),
        false => Style::default(),
    }
}

/// `left` and `right` at the two ends of one row, `style` across the gap.
fn padded(
    left: Vec<Span<'static>>,
    right: Vec<Span<'static>>,
    style: Style,
    width: usize,
) -> Line<'static> {
    let taken = |spans: &[Span<'_>]| spans.iter().map(Span::width).sum::<usize>();
    let gap = width.saturating_sub(taken(&left).saturating_add(taken(&right)));
    let mut spans = left;
    spans.push(Span::styled(" ".repeat(gap), style));
    spans.extend(right);
    Line::from(spans)
}

fn tick(tick: Tick, band: Style, theme: &Theme) -> Span<'static> {
    let (mark, color) = match tick {
        Tick::On => ("[x]", theme.accent),
        Tick::Part => ("[-]", theme.accent),
        Tick::Off => ("[ ]", theme.muted),
    };
    Span::styled(mark, band.fg(color))
}

fn sums(added: u64, removed: u64, band: Style, theme: &Theme) -> Vec<Span<'static>> {
    let one = |mark: &str, count: u64, color| {
        (count > 0).then(|| Span::styled(format!("{mark}{count} "), band.fg(color)))
    };
    let both = [
        one("+", added, theme.success),
        one("−", removed, theme.error),
    ];
    both.into_iter().flatten().collect()
}

fn file_row(
    commit: &Uncommitted,
    file: &ChangedFile,
    on: bool,
    width: usize,
    theme: &Theme,
) -> Line<'static> {
    let band = band(on, theme);
    let box_of = commit.picks.file(file);
    let name = match box_of {
        Tick::Off => band.fg(theme.muted),
        _ => band.fg(theme.text).add_modifier(Modifier::BOLD),
    };
    let mut said = Vec::new();
    said.extend((!file.label().is_empty()).then(|| file.label().to_owned()));
    said.extend((file.from.as_ref()).map(|from| format!("from {from}")));
    if file.hunks.len() > 1 && !file.editing {
        let on = file.hunks.iter().filter(|id| commit.picks.has(file, id));
        said.push(format!("{} of {} pieces", on.count(), file.hunks.len()));
    }
    said.extend(file.editing.then(|| "Yi is still editing".to_owned()));
    let left = vec![
        tick(box_of, band, theme),
        Span::styled(format!(" {}", file.path), name),
        Span::styled(format!("  {}", said.join(" · ")), band.fg(theme.muted)),
    ];
    let right = sums(file.added, file.removed, band, theme);
    padded(left, right, band, width)
}

/// The rows pinned under the scroll: the message, what is ticked, how it went and the keys.
pub(crate) fn foot(
    commit: &mut Uncommitted,
    width: usize,
    visible: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    if commit.shown.is_none() || commit.files().is_empty() && commit.push().is_none() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if !commit.files().is_empty() {
        out.extend(message(commit, width, visible, theme));
    }
    let tally = commit.picks.tally(commit.files());
    let mut spans = Vec::new();
    if !commit.files().is_empty() {
        let said = format!("{} · {} · ", tally.pieces_line(), tally.files_line());
        spans.push(Span::styled(said, theme.muted_style()));
        spans.extend(sums(tally.added, tally.removed, Style::default(), theme));
    }
    if !spans.is_empty() {
        out.push(Line::from(spans));
    }
    if let Some(run) = commit.running() {
        let what = match run.doing {
            Doing::Push => "Pushing",
            _ => "Committing",
        };
        out.extend(tail(&run.output, theme));
        out.push(Line::from(vec![
            Span::styled(format!("{what}…  "), Style::default().fg(theme.warning)),
            key("x", theme),
            Span::styled(" stop", theme.muted_style()),
        ]));
        return out;
    }
    if let Some((well, said)) = &commit.said {
        if !well {
            out.extend(tail(&commit.output, theme));
        }
        let color = if *well { theme.success } else { theme.error };
        out.extend(wrapped(said, "", width, Style::default().fg(color)));
    }
    if let Some(armed) = &commit.armed {
        let said = match armed {
            Armed::Push(question) | Armed::Owed(question) => {
                format!("{question} p again pushes")
            }
            Armed::PutBack(_) => "u again puts it back as the last commit has it".to_owned(),
        };
        let said = format!("{said} · any other key cancels");
        let warning = Style::default().fg(theme.warning);
        out.extend(wrapped(&said, "", width, warning));
    }
    out.extend(keys(commit, width, theme));
    out
}

/// The last rows a hook printed, and how many came before them.
fn tail(output: &str, theme: &Theme) -> Vec<Line<'static>> {
    let lines: Vec<&str> = output.lines().collect();
    let cut = lines.len().saturating_sub(OUTPUT_ROWS);
    let mut out = Vec::new();
    if cut > 0 {
        let said = format!("  the last {OUTPUT_ROWS} of {} lines", lines.len());
        out.push(Line::styled(said, theme.dim_style()));
    }
    let shown = lines.into_iter().skip(cut);
    out.extend(shown.map(|line| {
        let line = yi_tui::transcript::show_controls(line);
        Line::styled(format!("  {line}"), theme.muted_style())
    }));
    out
}

fn key(name: &'static str, theme: &Theme) -> Span<'static> {
    let style = Style::default().fg(theme.orange);
    Span::styled(name, style.add_modifier(Modifier::BOLD))
}

/// The keys of the moment, on as many rows as the pane needs to name every one.
fn keys(commit: &Uncommitted, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let ahead = commit.push().map_or(0, |push| push.ahead);
    let words: &[(&'static str, &'static str)] = match (commit.typing, commit.files().is_empty()) {
        (true, _) => &[("esc", "done"), ("enter", "new line")],
        (false, true) if ahead > 0 => &[("p", "push"), ("s", "scope")],
        (false, true) => &[("s", "scope")],
        (false, false) => &[
            ("space", "pick"),
            ("a", "all"),
            ("e", "edit message"),
            match (commit.drafting, commit.message.is_empty()) {
                (true, _) => ("x", "stop drafting"),
                (false, true) => ("d", "draft it"),
                (false, false) => ("d", "draft again"),
            },
            ("c", "commit"),
            ("p", "commit and push"),
            ("u", "put back"),
        ],
    };
    let mut rows = vec![Line::default()];
    for (name, does) in words {
        let words = [
            key(name, theme),
            Span::styled(format!(" {does}  "), theme.muted_style()),
        ];
        let wide: usize = words.iter().map(Span::width).sum();
        let full = rows.last().map_or(0, Line::width);
        if full > 0 && full.saturating_add(wide).saturating_sub(2) > width {
            rows.push(Line::default());
        }
        if let Some(row) = rows.last_mut() {
            row.spans.extend(words);
        }
    }
    rows
}

/// The message box, painted by the composer that edits it.
fn message(
    commit: &mut Uncommitted,
    width: usize,
    visible: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let cells = u16::try_from(width).unwrap_or(u16::MAX);
    let rows = u16::try_from(visible).unwrap_or(u16::MAX);
    let drafted = commit.drafted.is_some();
    let border = match commit.typing {
        true => Style::default().fg(theme.accent),
        false => theme.dim_style(),
    };
    let cursor = match commit.typing {
        true => Style::default().add_modifier(Modifier::REVERSED),
        false => Style::default(),
    };
    let title = Line::styled(" message ", theme.muted_style());
    let empty = commit.message.is_empty();
    let area = Rect::new(0, 0, cells, commit.message.layout(cells, rows));
    let mut buffer = Buffer::empty(area);
    commit
        .message
        .set_frame(border, theme.dim_style(), cursor, Some(title));
    commit.message.render(area, &mut buffer);
    let right = match (commit.drafting, drafted) {
        (true, _) => Some((" Yi is drafting… ", theme.purple)),
        (false, true) => Some((" drafted by Yi ", theme.purple)),
        (false, false) => None,
    };
    if let Some((said, color)) = right {
        let wide = u16::try_from(said.chars().count()).unwrap_or(0);
        let x = cells.saturating_sub(wide.saturating_add(2));
        buffer.set_string(x, 0, said, Style::default().fg(color));
    }
    if empty && !commit.typing && !commit.drafting {
        let said = "e writes the message · d has Yi draft one";
        let room = width.saturating_sub(4);
        buffer.set_stringn(2, 1, said, room, theme.dim_style());
    }
    if let (Some(area), false) = (area.rows().nth(1), empty) {
        buffer.set_style(area, Style::default().add_modifier(Modifier::BOLD));
    }
    area.rows().map(|row| line_of(&buffer, row)).collect()
}

fn line_of(buffer: &Buffer, row: Rect) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut skip = 0_usize;
    for at in row.positions() {
        let Some(cell) = buffer.cell(at) else {
            continue;
        };
        if skip > 0 {
            skip = skip.saturating_sub(1);
            continue;
        }
        let span = Span::styled(cell.symbol().to_owned(), cell.style());
        skip = span.width().saturating_sub(1);
        match spans.last_mut().filter(|last| last.style == span.style) {
            Some(last) => last.content.to_mut().push_str(cell.symbol()),
            None => spans.push(span),
        }
    }
    Line::from(spans)
}

/// The rows above the scroll beside the chips: why nothing can be committed now, or the branch and
/// where a push of it goes, and what else holds of the whole list.
fn place(commit: &Uncommitted, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let Some(shown) = &commit.shown else {
        return Vec::new();
    };
    let mut rows = match &shown.refused {
        Some(why) => wrapped(why, "", width, Style::default().fg(theme.warning)),
        None => wrapped(&shown.place(), "", width, theme.dim_style()),
    };
    if let Some(note) = &shown.note {
        rows.extend(wrapped(note, "", width, theme.muted_style()));
    }
    rows
}

/// The scope chips: each scope and how many files it holds, the live one lit; the uncommitted one
/// is there once the host has told of it.
pub(crate) fn chips(
    diff: Option<&SessionDiff>,
    scope: ReviewScope,
    (added, removed): (u64, u64),
    width: usize,
    theme: &Theme,
) -> (Line<'static>, Vec<(u16, u16, ReviewScope)>) {
    let told = diff.is_some_and(|diff| diff.commit.shown.is_some());
    let first = told.then_some(ReviewScope::Uncommitted);
    let rest = [ReviewScope::Branch, ReviewScope::Turn, ReviewScope::Session];
    let mut chips: Vec<Span<'static>> = Vec::new();
    let mut scopes = Vec::new();
    let mut at = 0_u16;
    for chip in first.into_iter().chain(rest) {
        let label = format!(" {} {} ", chip.label(), scope_count(diff, chip));
        let span = u16::try_from(label.chars().count()).unwrap_or(0);
        let style = if chip == scope {
            Style::default()
                .fg(theme.text)
                .bg(theme.selection_bg())
                .add_modifier(Modifier::BOLD)
        } else {
            theme.muted_style()
        };
        chips.push(Span::styled(label, style));
        chips.push(Span::raw(" "));
        scopes.push((at, span, chip));
        at = at.saturating_add(span).saturating_add(1);
    }
    let sums = format!("+{added} −{removed} ");
    let pad = width
        .saturating_sub(usize::from(at))
        .saturating_sub(sums.chars().count());
    chips.push(Span::raw(" ".repeat(pad)));
    chips.push(Span::styled(
        format!("+{added} "),
        Style::default().fg(theme.success),
    ));
    chips.push(Span::styled(
        format!("−{removed} "),
        Style::default().fg(theme.error),
    ));
    (Line::from(chips), scopes)
}

/// The head of the review of the uncommitted work; its body is [`Uncommitted::rows`].
pub(crate) fn review(diff: &SessionDiff, note: &str, width: usize, theme: &Theme) -> Review {
    let scope = ReviewScope::Uncommitted;
    let files = diff.commit.files();
    let sums = files.iter().fold((0_u64, 0_u64), |(added, removed), file| {
        (
            added.saturating_add(file.added),
            removed.saturating_add(file.removed),
        )
    });
    let (chips, scopes) = chips(Some(diff), scope, sums, width, theme);
    let mut head = vec![chips];
    head.extend(place(&diff.commit, width, theme));
    let noun = if files.len() == 1 { "file" } else { "files" };
    let (added, removed) = sums;
    Review {
        title: format!(
            "Review · {} · {} {noun} +{added} −{removed}{note}",
            scope.label(),
            files.len()
        ),
        head,
        body: Vec::new(),
        scopes,
        files: Vec::new(),
        heads: diff.commit.laid.heads.clone(),
    }
}

/// Where each uncommitted row in view sits, its box before the rest of it, `top` the first body
/// row shown under a header that ends at `inner`'s top.
pub(crate) fn tick_hits(review: &Review, top: usize, inner: Rect) -> Vec<(Rect, ReviewPick)> {
    /// `  [x]`, the deepest box there is.
    const BOX: u16 = 5;
    let rows = review.heads.iter().enumerate();
    let seen = rows.filter_map(|(at, row)| {
        let y = u16::try_from(row.checked_sub(top)?).ok()?;
        (y < inner.height).then(|| (at, inner.y.saturating_add(y)))
    });
    seen.flat_map(|(at, y)| {
        let left = Rect::new(inner.x, y, BOX.min(inner.width), 1);
        let row = Rect::new(inner.x, y, inner.width, 1);
        [(left, ReviewPick::Tick(at)), (row, ReviewPick::File(at))]
    })
    .collect()
}
