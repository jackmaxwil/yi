//! A review's uncommitted work: what is ticked, the message, and how the last commit went.

use std::collections::BTreeSet;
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

/// What the next press of the same key does, said before it is done.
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

/// The body of the uncommitted view: its rows, and the row each stop's own line is on.
pub(crate) fn body(
    commit: &Uncommitted,
    width: usize,
    theme: &Theme,
) -> (Vec<Line<'static>>, Vec<usize>) {
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut heads = Vec::new();
    let here = commit.stop();
    for (at, file) in commit.files().iter().enumerate() {
        let on = here.as_ref()
            == Some(&Stop {
                file: at,
                hunk: None,
            });
        heads.push(out.len());
        out.push(file_row(commit, file, on, width, theme));
        if file.unsaved {
            let said = "    has unsaved text; a commit takes the saved file";
            out.push(Line::styled(said, Style::default().fg(theme.warning)));
        }
        if let Some(note) = &file.note {
            out.push(Line::styled(format!("    {note}"), theme.muted_style()));
        }
        if file.editing {
            out.push(Line::default());
            continue;
        }
        let patches = file.hunk_patches();
        let lines = file.lines();
        for (hunk, patch) in patches.into_iter().enumerate() {
            let several = file.hunks.len() > 1;
            let id = file.hunks.get(hunk).unwrap_or(&file.id);
            let ticked = commit.picks.has(file, id);
            if several {
                let this = Stop {
                    file: at,
                    hunk: Some(hunk),
                };
                let band = band(here.as_ref() == Some(&this), theme);
                let line = lines.get(hunk).copied().unwrap_or(0);
                heads.push(out.len());
                out.push(padded(
                    vec![
                        Span::styled("  ", band),
                        tick(if ticked { Tick::On } else { Tick::Off }, band, theme),
                        Span::styled(
                            format!(" piece {} · line {line}", hunk.saturating_add(1)),
                            band.fg(if ticked { theme.text } else { theme.muted }),
                        ),
                    ],
                    Vec::new(),
                    band,
                    width,
                ));
            }
            out.extend(piece(commit, file, (id, patch), ticked, width, theme));
        }
        out.push(Line::default());
    }
    if let Some(cut) = commit.shown.as_ref().and_then(|shown| shown.cut.clone()) {
        out.push(Line::styled(cut, theme.muted_style()));
    }
    (out, heads)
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

/// One piece's rows: the first [`PIECE_ROWS`] until it is opened, dimmed while unticked.
fn piece(
    commit: &Uncommitted,
    file: &ChangedFile,
    (id, patch): (&str, &str),
    ticked: bool,
    width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let patch = format!("--- a/{0}\n+++ b/{0}\n{patch}", file.path);
    let mut rows = diffview::render(&patch, width, theme, DiffBudget::FULL);
    let total = rows.len();
    if !commit.open.contains(id) && total > PIECE_ROWS.saturating_add(1) {
        rows.truncate(PIECE_ROWS);
        let more = total.saturating_sub(PIECE_ROWS);
        let said = format!("     {more} more lines · → opens");
        rows.push(Line::styled(said, theme.dim_style()));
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
        out.extend(said.lines().map(|line| {
            let line: String = line.chars().take(width).collect();
            Line::styled(line, Style::default().fg(color))
        }));
    }
    if let Some(armed) = &commit.armed {
        let said = match armed {
            Armed::Push(to) | Armed::Owed(to) => {
                format!("p again to push to {to}, the main branch")
            }
            Armed::PutBack(_) => "u again puts it back as the last commit has it".to_owned(),
        };
        let said = format!("{said} · any other key cancels");
        out.push(Line::styled(said, Style::default().fg(theme.warning)));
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
            (
                "d",
                if commit.message.is_empty() {
                    "draft it"
                } else {
                    "draft again"
                },
            ),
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

/// The rows above the scroll beside the chips: the branch, and where a push of it goes.
pub(crate) fn place(commit: &Uncommitted) -> String {
    let Some(shown) = &commit.shown else {
        return String::new();
    };
    if let Some(why) = &shown.refused {
        return why.clone();
    }
    let on = match &shown.branch {
        Some(branch) => format!("on {branch}"),
        None => "on no branch: a commit is kept, but there is nowhere to push it".to_owned(),
    };
    let Some(push) = &shown.push else { return on };
    let new = if push.new { ", a new branch there" } else { "" };
    let ahead = match push.ahead {
        0 => String::new(),
        1 => " · 1 commit not pushed".to_owned(),
        many => format!(" · {many} commits not pushed"),
    };
    format!(
        "{on} · pushes to {}/{}{new}{ahead}",
        push.remote, push.branch
    )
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

/// The review of the uncommitted work, each piece of it with a box to tick.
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
    let refused = diff
        .commit
        .shown
        .as_ref()
        .is_some_and(|shown| shown.refused.is_some());
    let tone = match refused {
        true => Style::default().fg(theme.warning),
        false => theme.dim_style(),
    };
    let place = Line::styled(place(&diff.commit), tone);
    let (mut body, heads) = body(&diff.commit, width, theme);
    if files.is_empty() && !refused {
        body.push(Line::default());
        body.push(Line::styled("everything is committed", theme.dim_style()));
    }
    let noun = if files.len() == 1 { "file" } else { "files" };
    let (added, removed) = sums;
    Review {
        title: format!(
            "Review · {} · {} {noun} +{added} −{removed}{note}",
            scope.label(),
            files.len()
        ),
        head: vec![chips, place],
        body,
        scopes,
        files: Vec::new(),
        heads,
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
