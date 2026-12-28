//! A review's uncommitted work: what is ticked, the message, and how the last commit went.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use yi_tui::colors::Theme;
use yi_tui::composer::Composer;
use yi_tui::diffview::{self, DiffBudget};
use yi_types::commit::{ChangedFile, ChangesResult, CommitRun, Doing, Picks, PushTo, Tick};

use crate::model::SessionDiff;
use crate::panes::{Review, ReviewPick, scope_count};

/// Rows of a piece shown until → opens it.
const PIECE_ROWS: usize = 8;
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

/// Said of an answer typed ahead of its question, which stays asked.
pub(crate) const UNSEEN: &str = "the question was not on screen yet, so nothing was done";
/// Why a question is not on screen, in its place.
pub(crate) const TOO_SHORT: &str = "too short to ask here: make it taller";

/// What is asked about before it is done, a push by where it goes. The next key answers: `y`,
/// which no key held down since the question can be.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Armed {
    Push(PushTo),
    /// The commit is made and only its push waits, for a `p`: the `y` may still be held.
    Owed(PushTo),
    PutBack(String),
    /// The merge that is on its way is given up.
    Stop,
    /// The session's work goes to land under this title.
    Land(String),
}

/// A row the cursor can stand on: a file, or one hunk of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stop {
    pub(crate) file: usize,
    pub(crate) hunk: Option<usize>,
}

/// What a review shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReviewScope {
    #[default]
    Branch,
    Turn,
    Session,
    Uncommitted,
}

impl ReviewScope {
    /// The next chip; uncommitted work is one once the host has `told` of it.
    pub fn next(self, told: bool) -> Self {
        match self {
            Self::Branch => Self::Turn,
            Self::Turn => Self::Session,
            Self::Session if told => Self::Uncommitted,
            Self::Session | Self::Uncommitted => Self::Branch,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Branch => "branch",
            Self::Turn => "turn",
            Self::Session => "session",
            Self::Uncommitted => "uncommitted",
        }
    }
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
    /// Invariant: the last frame drew its question. No key answers one that it did not.
    pub(crate) seen: bool,
    drawn: Drawn,
    /// The main branch's name, once a person has said yes to a push to it.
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

    pub(crate) fn arm(&mut self, armed: Armed) {
        (self.armed, self.seen) = (Some(armed), false);
    }

    /// What is asked now; a commit's own questions only where its `live` view answers them.
    pub(crate) fn question(&self, live: bool) -> Option<String> {
        let live = live && !self.typing;
        let said = match self.armed.as_ref()? {
            Armed::Push(to) if live => format!("{} y pushes", to.question()),
            Armed::Owed(to) if live => format!("{} p pushes", to.question()),
            Armed::PutBack(_) if live => "y puts it back as the last commit has it".to_owned(),
            Armed::Stop => format!("{} y stops", yi_types::settle_screen::STOP),
            Armed::Land(title) => format!("y sends /land {title}"),
            _ => return None,
        };
        Some(format!("{said} · any other key cancels"))
    }

    /// Whether a draft can go into the message: it is empty, or Yi's own as drafted.
    pub(crate) fn draftable(&self) -> bool {
        self.drafted.is_some() || self.message.text().trim().is_empty()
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
        let Some((file, id)) = self.here() else {
            return;
        };
        let hunk = (id != file.id).then(|| id.to_owned());
        let path = file.path.clone();
        let files = self.shown.as_ref().map_or(&[][..], |shown| &shown.files);
        match hunk {
            Some(id) => self.picks.toggle_hunk(files, &path, &id),
            None => self.picks.toggle_file(files, &path),
        }
    }
}

/// The pieces as they were last drawn, by what they say and whether they are open. Incident: every
/// key drew the whole change anew, 30 s for one of 4 MB.
#[derive(Default)]
pub(crate) struct Drawn {
    palette: u64,
    width: usize,
    pieces: BTreeMap<(String, bool), Vec<Line<'static>>>,
}

/// One piece's rows: all of them once it is opened, and the first [`PIECE_ROWS`] until then.
fn piece(path: &str, patch: &str, open: bool, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let room = PIECE_ROWS.saturating_add(1);
    let rows = |lines: usize, wide: usize| {
        let mut text = format!("--- a/{path}\n+++ b/{path}\n");
        for line in patch.lines().take(lines.saturating_add(1)) {
            text.extend(line.chars().take(wide));
            text.push('\n');
        }
        diffview::render(&text, width, theme, DiffBudget::FULL)
    };
    if open {
        return rows(usize::MAX, usize::MAX);
    }
    // No line need fill more than one row past those shown.
    let wide = room.saturating_add(1).saturating_mul(width);
    let mut out = rows(room, wide);
    // Git's word on a missing last newline is no line of the file, and is not drawn.
    let lines = patch.lines().skip(1).filter(|line| !line.starts_with('\\'));
    let lines = lines.count();
    if lines > room || out.len() > room {
        let one_each = out.len() == lines.min(room);
        let whole = |shown: &usize| one_each || rows(*shown, wide).len() <= PIECE_ROWS;
        let shown = (1..=PIECE_ROWS).rev().find(whole).unwrap_or(0);
        let more = lines.saturating_sub(shown);
        let noun = if more == 1 { "line" } else { "lines" };
        out.truncate(PIECE_ROWS);
        let said = format!("     {more} more {noun} · → opens");
        out.push(Line::styled(said, theme.dim_style()));
    }
    out
}

/// `text` over as many rows as `width` cells ask for.
fn wrapped(text: &str, indent: &str, width: usize, style: Style) -> Vec<Line<'static>> {
    let rows = text.lines().flat_map(|line| {
        let line = yi_tui::transcript::show_controls(line);
        yi_tui::wrap::wrap_line(&Line::raw(format!("{indent}{line}")), width, indent)
    });
    rows.map(|row| row.style(style)).collect()
}

impl Uncommitted {
    /// The rows of the whole list, and which of them each stop's own line is on.
    fn body(&mut self, width: usize, theme: &Theme) -> (Vec<Line<'static>>, Vec<usize>) {
        let (mut out, mut heads) = (Vec::new(), Vec::new());
        let mut before = std::mem::take(&mut self.drawn);
        let mut drawn = Drawn {
            palette: theme.palette(),
            width,
            ..Drawn::default()
        };
        if (before.palette, before.width) != (drawn.palette, width) {
            before.pieces.clear();
        }
        let Some(shown) = &self.shown else {
            return (out, heads);
        };
        let here = self.stop();
        let here = here.as_ref().map(|stop| (stop.file, stop.hunk));
        for (at, file) in shown.files.iter().enumerate() {
            heads.push(out.len());
            out.push(file_row(self, file, here == Some((at, None)), width, theme));
            if file.unsaved {
                let said = "has unsaved text; a commit takes the saved file";
                let warning = Style::default().fg(theme.warning);
                out.extend(wrapped(said, "    ", width, warning));
            }
            if let Some(note) = &file.note {
                out.extend(wrapped(note, "    ", width, theme.muted_style()));
            }
            let (patches, lines) = match file.editing {
                true => (Vec::new(), Vec::new()),
                false => (file.hunk_patches(), file.lines()),
            };
            for (hunk, patch) in patches.into_iter().enumerate() {
                let id = file.hunks.get(hunk).unwrap_or(&file.id);
                let ticked = self.picks.has(file, id);
                if file.hunks.len() > 1 {
                    let line = lines.get(hunk).copied().unwrap_or(0);
                    let on = here == Some((at, Some(hunk)));
                    heads.push(out.len());
                    out.push(hunk_row(hunk, line, (on, ticked), width, theme));
                }
                let open = self.open.contains(id);
                // An id moves when its text does, and its first line when its place does.
                let place = patch.lines().next().unwrap_or_default();
                let key = (format!("{}\0{id}\0{place}", file.path), open);
                let rows = (before.pieces.remove(&key))
                    .unwrap_or_else(|| piece(&file.path, patch, open, width, theme));
                let first = out.len();
                out.extend_from_slice(&rows);
                drawn.pieces.insert(key, rows);
                for row in out.iter_mut().skip(first).filter(|_| !ticked) {
                    let dim = theme.dim_style();
                    row.style = dim;
                    row.spans.iter_mut().for_each(|span| span.style = dim);
                }
            }
            out.push(Line::default());
        }
        if let Some(cut) = &shown.cut {
            out.extend(wrapped(cut, "", width, theme.muted_style()));
        }
        if shown.files.is_empty() && shown.refused.is_none() {
            out.push(Line::default());
            let said = Line::styled("everything is committed", theme.dim_style());
            out.push(said);
        }
        self.drawn = drawn;
        (out, heads)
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

/// The rows of a question, and whether they fit in `room`: one that does not is not asked.
pub(crate) fn question(
    said: &str,
    (width, room): (usize, usize),
    theme: &Theme,
) -> (Vec<Line<'static>>, bool) {
    let warning = Style::default().fg(theme.warning);
    let rows = wrapped(said, "", width, warning);
    match rows.len() <= room {
        true => (rows, true),
        false => (vec![Line::styled(TOO_SHORT, warning)], false),
    }
}

/// The rows pinned under a review's scroll. A question is drawn over whatever else a short pane
/// holds, and only then is it one that a key answers.
pub(crate) fn pinned(
    diff: &mut SessionDiff,
    live: bool,
    (width, visible, under): (usize, usize, usize),
    theme: &Theme,
) -> Vec<Line<'static>> {
    let asked = diff.commit.question(live);
    let mut foot = match live {
        true => foot(diff, asked.is_some(), (width, visible), theme),
        false => Vec::new(),
    };
    if let Some(said) = asked {
        let (rows, whole) = question(&said, (width, visible), theme);
        diff.commit.seen |= whole;
        let least = rows.len().saturating_add(1);
        if !whole || least > visible {
            return rows;
        }
        foot.extend(rows);
        let room = (under / 2).max(least);
        return fitted(foot, false, "the pane is short", room, theme);
    }
    // A short pane keeps half its body, but for the message while it is typed.
    match diff.commit.typing {
        true => fitted(foot, true, "the pane is short", under, theme),
        false => fitted(foot, false, "half the pane", under / 2, theme),
    }
}

/// The rows of an uncommitted view's own: the message, what is ticked, how it went and the keys,
/// which a question `asked` under them takes.
fn foot(
    diff: &mut SessionDiff,
    asked: bool,
    (width, visible): (usize, usize),
    theme: &Theme,
) -> Vec<Line<'static>> {
    let brings = diff.bring.offered();
    let commit = &mut diff.commit;
    let clean = commit.files().is_empty();
    if !commit.typing && (commit.shown.is_none() || clean && commit.push().is_none()) {
        return Vec::new();
    }
    let mut out = Vec::new();
    if commit.typing || !clean {
        out.extend(message(commit, width, visible, theme));
    }
    let tally = commit.picks.tally(commit.files());
    if !clean {
        let said = format!("{} · {} ", tally.pieces_line(), tally.files_line());
        let mut spans = vec![Span::styled(said, theme.muted_style())];
        spans.extend(sums(tally.added, tally.removed, Style::default(), theme));
        out.push(Line::from(spans));
    }
    if let Some(run) = commit.running() {
        let what = match run.doing {
            Doing::Push => "Pushing",
            _ => "Committing",
        };
        out.extend(tail(&run.output, width, theme));
        out.push(Line::from(vec![
            Span::styled(format!("{what}…  "), Style::default().fg(theme.warning)),
            key("x", theme),
            Span::styled(" stop", theme.muted_style()),
        ]));
        return out;
    }
    if let Some((well, said)) = &commit.said {
        if !well {
            out.extend(tail(&commit.output, width, theme));
        }
        let color = if *well { theme.success } else { theme.error };
        out.extend(wrapped(said, "", width, Style::default().fg(color)));
    }
    if !asked {
        out.extend(keys(commit, brings, width, theme));
    }
    out
}

/// `foot` in `room` rows, cut by `cap`: its end, where the keys and a question are, or its
/// message while that is typed.
fn fitted(
    mut foot: Vec<Line<'static>>,
    typing: bool,
    cap: &str,
    room: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let total = foot.len();
    if total <= room || room == 0 {
        foot.truncate(room);
        return foot;
    }
    let kept = room.saturating_sub(1);
    let said = |end: &str| {
        let what = format!("the {end} {kept} of {total} rows");
        crate::panes::cap_row(&what, cap, "make it taller to see the rest", theme)
    };
    if typing {
        foot.truncate(kept);
        foot.push(said("first"));
    } else {
        foot.drain(..total.saturating_sub(kept));
        foot.insert(0, said("last"));
    }
    foot
}

/// The last rows a hook printed, and how many came before them.
fn tail(output: &str, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let lines: Vec<&str> = output.lines().collect();
    let cut = lines.len().saturating_sub(OUTPUT_ROWS);
    let mut out = Vec::new();
    if cut > 0 {
        let what = format!("the last {OUTPUT_ROWS} of {} lines", lines.len());
        let cap = format!("{OUTPUT_ROWS} at most");
        let next = "commit in a terminal to read them all";
        out.push(crate::panes::cap_row(&what, &cap, next, theme));
    }
    let shown = lines.into_iter().skip(cut);
    out.extend(shown.flat_map(|line| wrapped(line, "  ", width, theme.muted_style())));
    out
}

fn key(name: &'static str, theme: &Theme) -> Span<'static> {
    let style = Style::default().fg(theme.orange);
    Span::styled(name, style.add_modifier(Modifier::BOLD))
}

const BRING: (&str, &str) = ("b", "bring main in");
const LAND: (&str, &str) = ("l", "land");

/// The keys of the moment, on as many rows as the pane needs to name every one.
fn keys(commit: &Uncommitted, brings: bool, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let ahead = commit.push().map_or(0, |push| push.ahead);
    let mut words = match (commit.typing, commit.files().is_empty()) {
        (true, _) => vec![("esc", "done"), ("enter", "new line")],
        (false, true) if ahead > 0 => vec![("p", "push"), ("s", "scope"), BRING, LAND],
        (false, true) => vec![("s", "scope"), BRING, LAND],
        (false, false) => vec![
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
            BRING,
            LAND,
            ("u", "put back"),
        ],
    };
    words.retain(|word| (word.0 != "d" || commit.draftable()) && (*word != BRING || brings));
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

/// A landing that waits for its `y`, and main on its way in: over every scope, since `l` and `b`
/// are pressed in each.
pub(crate) fn bringing(
    diff: Option<&SessionDiff>,
    width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let Some(diff) = diff else {
        return Vec::new();
    };
    let rows = crate::app::draft::settle::bring_rows(&diff.bring);
    let rows = rows.into_iter().enumerate();
    rows.flat_map(|(at, row)| {
        let color = if at == 0 { theme.warning } else { theme.text };
        wrapped(&row, "", width, Style::default().fg(color))
    })
    .collect()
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

/// The review of the uncommitted work.
pub(crate) fn review(diff: &mut SessionDiff, note: &str, width: usize, theme: &Theme) -> Review {
    let (body, heads) = diff.commit.body(width, theme);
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
    head.extend(bringing(Some(diff), width, theme));
    let noun = if files.len() == 1 { "file" } else { "files" };
    let (added, removed) = sums;
    Review {
        title: format!(
            "Review · {} · {} {noun} +{added} −{removed}{note}",
            scope.label(),
            files.len()
        ),
        head,
        body,
        scopes,
        files: Vec::new(),
        heads,
        lines: Vec::new(),
        cursor: None,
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
