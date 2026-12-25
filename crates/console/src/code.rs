//! Language help over a file: what hangs from the cursor, the box a name is typed in or an answer
//! is picked from, the words a problem is under, and the line that says how it stands.

use std::ops::Range;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph, Widget};
use unicode_width::UnicodeWidthStr;
use yi_tui::colors::{DiffRowKind, Theme};
use yi_types::acp_method::LspItem;
use yi_types::lang::{self, Ask, Found, Help, Offer};
use yi_types::search::{Finder, Piece, SearchFile, SearchHit, Tick};

use crate::app::App;
use crate::editor_view::{Tabs, cell, cursor_cell};
use crate::model::{Editor, Mode, PaneContent};
use crate::palette::{DISMISS, popup_in};
use crate::render::ViewState;

/// Completions seen at once; the rest scroll.
const SEEN: usize = 8;
/// Lines of a card before it is cut.
const CARD: usize = 14;
const WIDE: u16 = 64;

/// The words a problem is under, on one row.
struct Mark {
    row: usize,
    cols: Range<usize>,
    kind: String,
    says: String,
}

/// One editor's language help.
#[derive(Default)]
pub struct Code {
    pub(crate) help: Option<Help>,
    /// The change of the text and the cursor help was last told of.
    pub(crate) told: Option<(u64, (usize, usize))>,
    /// The connection or the worker started over.
    pub(crate) again: bool,
    /// The byte a card was asked for: its problem shows though the server knows no more.
    pub(crate) explained: Option<usize>,
    marks: Vec<Mark>,
    /// Where the last draw put the completions, and which was on its first row.
    offered: Option<(Rect, usize)>,
}

/// What a box over the editor is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// The new name of what is at this byte.
    Rename(usize),
    Symbols,
    Found,
    /// The lines of a change to several files.
    Change,
}

/// A box over the editor whose draft has this id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub editor: u64,
    pub what: What,
    pub words: String,
    pub selected: usize,
}

impl Asked {
    /// Whether the box has a field that letters go to.
    pub(crate) fn typed(&self) -> bool {
        matches!(self.what, What::Rename(_) | What::Symbols)
    }
}

/// The byte of `text` at a row and column of characters.
pub(crate) fn byte(text: &str, (row, col): (usize, usize)) -> usize {
    let start = match row.checked_sub(1) {
        None => 0,
        Some(nth) => {
            let ends = text.match_indices('\n').nth(nth);
            ends.map_or(text.len(), |(at, _)| at.saturating_add(1))
        }
    };
    let line = text.get(start..).unwrap_or_default();
    let line = line.split('\n').next().unwrap_or_default();
    let into = line.char_indices().nth(col);
    start.saturating_add(into.map_or(line.len(), |(at, _)| at))
}

fn ink(kind: &str, theme: &Theme) -> Color {
    match kind {
        "warning" => theme.warning,
        "info" | "hint" => theme.muted,
        _ => theme.error,
    }
}

impl Code {
    pub(crate) fn look(&mut self) {
        self.again = true;
    }

    /// Whether help answers for the file, and with that whether its folder is asked about.
    pub(crate) fn offers(&self) -> Option<bool> {
        let help = self.help.as_ref().filter(|help| help.ready())?;
        Some(help.asks_trust())
    }

    pub(crate) fn offer(&self) -> Option<&Offer> {
        self.help.as_ref()?.offer()
    }

    /// Places the problems on the rows of the text once, as every draw reads them.
    pub(crate) fn place(&mut self) {
        let Some(help) = &self.help else {
            return;
        };
        let mut problems: Vec<_> = help.problems().iter().collect();
        problems.sort_by_key(|(at, _)| at.start);
        let mut left = problems.into_iter().peekable();
        let (mut marks, mut start) = (Vec::new(), 0_usize);
        for (row, line) in help.text().split('\n').enumerate() {
            let end = start.saturating_add(line.len());
            let col = |byte: usize| {
                let head = line.get(..byte.saturating_sub(start));
                head.unwrap_or(line).chars().count()
            };
            while let Some((at, item)) = left.next_if(|(at, _)| at.start <= end) {
                let from = col(at.start);
                marks.push(Mark {
                    row,
                    cols: from..col(at.end.min(end)).max(from.saturating_add(1)),
                    kind: item.kind.clone().unwrap_or_default(),
                    says: item.text.clone(),
                });
            }
            if left.peek().is_none() {
                break;
            }
            start = end.saturating_add(1);
        }
        self.marks = marks;
    }

    /// The lines under the text: the problem on the cursor's row, else how help stands, then the
    /// one question about the folder until someone answers it in any app.
    pub(crate) fn lines(&self, row: usize, width: usize, theme: &Theme) -> Vec<Line<'static>> {
        let Some(help) = &self.help else {
            return Vec::new();
        };
        if matches!(help.state(), "" | "off") {
            return Vec::new();
        }
        let here = self.marks.iter().find(|mark| mark.row == row);
        let count = |of: &str| {
            let n = self.marks.iter().filter(|mark| mark.kind == of).count();
            let s = if n == 1 { "" } else { "s" };
            (n > 0).then(|| format!("{n} {of}{s}"))
        };
        let counts = [count("error"), count("warning")];
        let counts: Vec<String> = counts.into_iter().flatten().collect();
        let (said, style) = match (here, help.note()) {
            (Some(mark), _) => {
                let says = mark.says.lines().next().unwrap_or_default();
                let style = Style::default().fg(ink(&mark.kind, theme));
                (format!("● {says}"), style)
            }
            (None, Some(note)) => (note.to_owned(), theme.muted_style()),
            (None, None) => (counts.join(", "), theme.muted_style()),
        };
        let server = help.server().unwrap_or_default().to_owned();
        let room = width.saturating_sub(server.width()).saturating_sub(2);
        let said = clip(&said, room, "⌥i");
        let pad = width.saturating_sub(said.width().saturating_add(server.width()));
        let stands = Line::from(vec![
            Span::styled(said, style),
            Span::raw(" ".repeat(pad)),
            Span::styled(server, theme.dim_style()),
        ]);
        let ask = "Run this folder's code for more help?";
        let answer = "⌥c answers";
        let ask = clip(
            ask,
            width.saturating_sub(answer.width()).saturating_sub(1),
            "",
        );
        let ask = Line::from(vec![
            Span::styled(ask, theme.muted_style()),
            Span::styled(format!(" {answer}"), Style::default().fg(theme.warning)),
        ]);
        let ask = help.asks_trust().then_some(ask);
        std::iter::once(stands).chain(ask).collect()
    }
}

/// `text` on one row, cut with a `…` and the key that shows it whole.
fn clip(text: &str, room: usize, key: &str) -> String {
    if text.width() <= room {
        return text.to_owned();
    }
    let tail = format!("… {key}").trim_end().to_owned();
    let mut left = room.saturating_sub(tail.width());
    let kept = text.chars().take_while(|c| {
        let wide = unicode_width::UnicodeWidthChar::width(*c).unwrap_or(0);
        let fits = wide <= left;
        left = left.saturating_sub(wide);
        fits
    });
    format!("{}{tail}", kept.collect::<String>())
}

/// A box of `size` beside the cursor's row and never on it, on the side asked for when it fits.
fn beside(room: Rect, at: (u16, u16), size: (u16, u16), above: bool) -> Option<Rect> {
    let (x, y) = at;
    let under = room.bottom().saturating_sub(y.saturating_add(1));
    let over = y.saturating_sub(room.y);
    let (width, height) = (size.0.min(room.width), size.1);
    let above = match above {
        true => over >= height || over > under,
        false => under < height && over > under,
    };
    let height = height.min(if above { over } else { under });
    let top = match above {
        true => y.saturating_sub(height),
        false => y.saturating_add(1),
    };
    let left = x.min(room.right().saturating_sub(width)).max(room.x);
    (height >= 3 && width >= 8).then(|| Rect::new(left, top, width, height))
}

fn boxed(theme: &Theme) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme.muted_style())
        .style(Style::default().bg(theme.selection_bg()))
}

/// Draws the problems' marks in every file shown, and what hangs from the cursor of the one typed
/// into; gives back what it covers.
pub(crate) fn hung(
    app: &mut App,
    buffer: &mut Buffer,
    view: &ViewState,
    theme: &Theme,
) -> Option<Rect> {
    let mut covers = None;
    for pane in &view.panes {
        let Some(PaneContent::Editor(tabs)) =
            (app.state.panes.get_mut(&pane.id)).map(|pane| &mut pane.content)
        else {
            continue;
        };
        let area = pane.rect.inner(pane.margin);
        underline(tabs, area, buffer, theme);
        tabs.code.offered = None;
        if pane.focused {
            covers = hang(tabs, area, buffer, theme);
        }
    }
    covers
}

fn underline(editor: &Editor, area: Rect, buffer: &mut Buffer, theme: &Theme) {
    let shown = editor.code.told.is_some_and(|(rev, _)| rev == editor.rev);
    if !shown || editor.draft.compare.is_some() {
        return;
    }
    let last = editor
        .scroll_top
        .saturating_add(usize::from(editor.room.height));
    let seen = |mark: &&Mark| (editor.scroll_top..last).contains(&mark.row);
    for mark in editor.code.marks.iter().filter(seen) {
        let style = Style::default()
            .fg(ink(&mark.kind, theme))
            .add_modifier(Modifier::UNDERLINED);
        for col in mark.cols.clone().take(usize::from(area.width)) {
            if let Some((x, y)) = cell(editor, area, (mark.row, col)) {
                buffer.set_style(Rect::new(x, y, 1, 1), style);
            }
        }
    }
}

fn hang(tabs: &mut Tabs, area: Rect, buffer: &mut Buffer, theme: &Theme) -> Option<Rect> {
    let at = cursor_cell(tabs, area)?;
    let room = Rect {
        x: area.x,
        width: area.width,
        ..tabs.room
    };
    let wide = WIDE.min(room.width);
    let (rect, lines, first) = if let Some(offer) = tabs.code.offer() {
        let (lines, first) = offered(offer, usize::from(wide.saturating_sub(2)), theme);
        let tall = u16::try_from(lines.len())
            .unwrap_or(u16::MAX)
            .saturating_add(2);
        (beside(room, at, (wide, tall), false)?, lines, Some(first))
    } else if let Some(lines) = carded(tabs, usize::from(wide.saturating_sub(4)), theme) {
        let tall = u16::try_from(lines.len())
            .unwrap_or(u16::MAX)
            .saturating_add(2);
        (beside(room, at, (wide, tall), false)?, lines, None)
    } else {
        let call = tabs.code.help.as_ref()?.signature()?;
        let line = called(call, theme);
        let lines = yi_tui::wrap::wrap_line(&line, usize::from(wide.saturating_sub(4)), "  ");
        let tall = u16::try_from(lines.len())
            .unwrap_or(u16::MAX)
            .saturating_add(2);
        (beside(room, at, (wide, tall), true)?, lines, None)
    };
    let inset = Padding::horizontal(u16::from(first.is_none()));
    let block = boxed(theme).padding(inset);
    Clear.render(rect, buffer);
    Paragraph::new(lines).block(block).render(rect, buffer);
    let rows = rect.height.saturating_sub(3);
    let listed = Rect::new(rect.x, rect.y.saturating_add(1), rect.width, rows);
    tabs.code.offered = first.map(|first| (listed, first));
    Some(rect)
}

/// The completions around the chosen one, a line on how to take it last.
fn offered(offer: &Offer, width: usize, theme: &Theme) -> (Vec<Line<'static>>, usize) {
    let first = offer
        .chosen
        .unwrap_or(0)
        .saturating_sub(SEEN.saturating_sub(1));
    let rows = offer.rows().enumerate().skip(first).take(SEEN);
    let mut lines: Vec<Line<'static>> = rows
        .map(|(n, item)| {
            let chosen = offer.chosen == Some(n);
            let name = Style::default().fg(theme.text);
            let name = if chosen {
                name.add_modifier(Modifier::BOLD)
            } else {
                name
            };
            let words = format!("{}{}", if chosen { " ▸ " } else { "   " }, item.text);
            let words = clip(&words, width, "");
            let detail = item
                .detail
                .as_deref()
                .or(item.kind.as_deref())
                .unwrap_or_default();
            let left = width.saturating_sub(words.width()).saturating_sub(3);
            let detail = clip(detail.lines().next().unwrap_or_default(), left, "");
            let pad = width.saturating_sub(words.width().saturating_add(detail.width()));
            let line = Line::from(vec![
                Span::styled(words, name),
                Span::raw(" ".repeat(pad.saturating_sub(1))),
                Span::styled(detail, theme.dim_style()),
            ]);
            match chosen {
                true => line.style(Style::default().add_modifier(Modifier::REVERSED)),
                false => line,
            }
        })
        .collect();
    let all = offer.count();
    let how = match offer.chosen {
        Some(at) => format!(" {} of {all} · ↵ or tab puts it in", at.saturating_add(1)),
        None => format!(" {all} · ↓ chooses, then ↵"),
    };
    let left = match offer.part() {
        true => format!(" […] the best {all} shown; type more for others"),
        false => how,
    };
    lines.push(Line::styled(clip(&left, width, ""), theme.muted_style()));
    (lines, first)
}

/// The problem under the cursor and what the server says of the word, when a card was asked for.
fn carded(editor: &Editor, width: usize, theme: &Theme) -> Option<Vec<Line<'static>>> {
    let help = editor.code.help.as_ref()?;
    let explained = editor.code.explained;
    let said = help.card().map(|(_, said)| said);
    let (row, col) = editor.text.cursor();
    let mut lines = Vec::new();
    let marks = editor.code.marks.iter().filter(|_| explained.is_some());
    for mark in marks.filter(|mark| mark.row == row) {
        if (mark.cols.start..=mark.cols.end).contains(&col) || said.is_none() {
            let style = Style::default().fg(ink(&mark.kind, theme));
            let says = mark
                .says
                .lines()
                .map(|says| Line::styled(says.to_owned(), style));
            lines.extend(says.flat_map(|line| yi_tui::wrap::wrap_line(&line, width, "")));
        }
    }
    if let Some(said) = said {
        lines.extend(yi_tui::markdown::render(said, width, theme));
    }
    let all = lines.len();
    if all > CARD {
        lines.truncate(CARD);
        let cut = format!("[…] {CARD} of {all} lines shown (limit {CARD}); ⌥o opens it");
        lines.push(Line::styled(cut, theme.muted_style()));
    }
    (all > 0).then_some(lines)
}

/// The call being typed, its next part in bold.
fn called(item: &LspItem, theme: &Theme) -> Line<'static> {
    let count = |n: u32| usize::try_from(n).unwrap_or(usize::MAX);
    let [from, to] = item.mark.map_or([0, 0], |mark| mark.map(count));
    let part =
        |skip: usize, take: usize| -> String { item.text.chars().skip(skip).take(take).collect() };
    let bold = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
    Line::from(vec![
        Span::styled(part(0, from), theme.muted_style()),
        Span::styled(part(from, to.saturating_sub(from)), bold),
        Span::styled(part(to, usize::MAX), theme.muted_style()),
    ])
}

/// What a list of `found` is called, and whether its rows say which file they are in.
fn head(found: &Found) -> (&'static str, bool) {
    match found.ask {
        Ask::Definition => ("Definitions", true),
        Ask::References => ("References", true),
        Ask::Symbols(_) => ("Symbols", true),
        Ask::Outline => ("Outline", false),
        Ask::Fixes => ("Quick fixes", false),
        _ => ("Changes", true),
    }
}

/// The box a name is typed in, or what was found is picked from.
pub(crate) fn asked(
    app: &App,
    asked: &Asked,
    frame: &mut Frame<'_>,
    view: &ViewState,
    theme: &Theme,
) -> Option<Rect> {
    let area = view.panes_area;
    let width = area.width.saturating_sub(8).clamp(44, 96).min(area.width);
    let inner = usize::from(width.saturating_sub(4));
    let help = app.code_help(asked.editor);
    let found = help.and_then(Help::finding);
    let title = match (asked.what, found) {
        (What::Rename(_), _) => "Rename",
        (What::Symbols, _) => "Go to a symbol",
        (What::Found, Some(found)) => head(found).0,
        (What::Found, None) => "Code",
        (What::Change, _) => "Changes",
    };
    let mut lines = Vec::new();
    if asked.typed() {
        let amber = Style::default().fg(theme.warning);
        lines.push(Line::from(vec![
            Span::styled(" › ", amber),
            Span::styled(asked.words.clone(), Style::default().fg(theme.text)),
            Span::styled("▌", amber),
        ]));
    }
    let height = area.height.saturating_sub(4).clamp(4, 24).min(area.height);
    let visible = usize::from(height)
        .saturating_sub(lines.len().saturating_add(3))
        .max(1);
    match (asked.what, found) {
        (What::Rename(_), _) => {
            lines.push(Line::styled(
                " ↵ renames it everywhere",
                theme.muted_style(),
            ));
        }
        (What::Change, _) => {
            let change = help.and_then(Help::change);
            let shown = change.map(|it| changes(it, asked.selected, inner, visible, theme));
            lines.extend(shown.into_iter().flatten());
        }
        (_, Some(found)) => lines.extend(rows(found, asked.selected, inner, visible, theme)),
        (_, None) => {
            let waits = help.is_some_and(Help::waiting);
            let said = help.and_then(Help::note).filter(|_| !waits);
            let said = said.unwrap_or(if waits { "looking…" } else { "type its name" });
            lines.push(Line::styled(format!(" {said}"), theme.muted_style()));
        }
    }
    let tall = u16::try_from(lines.len())
        .unwrap_or(u16::MAX)
        .saturating_add(2);
    let popup = popup_in(area, width, tall);
    frame.render_widget(Clear, popup);
    let block = boxed(theme)
        .title(format!(" {title} "))
        .title_top(Line::from(DISMISS).right_aligned());
    frame.render_widget(Paragraph::new(lines).block(block), popup);
    Some(popup)
}

fn rows(
    found: &Found,
    selected: usize,
    width: usize,
    visible: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let (_, places) = head(found);
    let all = found.items.len();
    let picked = selected.min(all.saturating_sub(1));
    let first = picked.saturating_sub(visible.saturating_sub(1));
    let rows = found.items.iter().enumerate().skip(first).take(visible);
    let mut lines: Vec<Line<'static>> = rows
        .map(|(n, item)| {
            let line = item.at.map(|at| at.line);
            let place = match line.filter(|_| found.ask != Ask::Fixes) {
                Some(line) if places => format!("{}:{line}", item.path),
                Some(line) => line.to_string(),
                None => String::new(),
            };
            let deep = usize::try_from(item.depth).unwrap_or(0).min(12);
            let mark = if n == picked { " ▸ " } else { "   " };
            let words = format!("{mark}{}{}", "  ".repeat(deep), item.text.trim());
            let left = width.saturating_sub(place.width()).saturating_sub(2);
            let words = clip(&words, left.max(width / 3), "");
            let room = width.saturating_sub(words.width()).saturating_sub(1);
            let place = clip(&place, room, "");
            let pad = width.saturating_sub(words.width().saturating_add(place.width()));
            let line = Line::from(vec![
                Span::styled(words, Style::default().fg(theme.text)),
                Span::raw(" ".repeat(pad)),
                Span::styled(place, theme.dim_style()),
            ]);
            match n == picked {
                true => {
                    line.style(Style::default().add_modifier(Modifier::BOLD | Modifier::REVERSED))
                }
                false => line,
            }
        })
        .collect();
    let known = found
        .total
        .and_then(|all| usize::try_from(all).ok())
        .unwrap_or(all);
    let end = match known > all {
        true => {
            format!(" […] {all} of {known} shown (limit {all}); ask for a rarer name for the rest")
        }
        false => format!(" {} of {all} · ↵ takes it", picked.saturating_add(1)),
    };
    lines.push(Line::styled(clip(&end, width, ""), theme.muted_style()));
    lines
}

/// A change that reaches several files: a tick for each line it touches and for each file.
fn changes(
    change: &Finder,
    selected: usize,
    width: usize,
    visible: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let all: Vec<_> = lang::rows(change).collect();
    let picked = selected.min(all.len().saturating_sub(1));
    let first = picked.saturating_sub(visible.saturating_sub(1));
    let gutter = (all.iter().filter_map(|(_, hit)| *hit))
        .map(|hit| hit.line.to_string().len())
        .max()
        .unwrap_or(1);
    let row = |(n, (file, hit)): (usize, &(&SearchFile, Option<&SearchHit>))| {
        let tick = match hit {
            Some(hit) if change.keeps(&file.path, hit.line) => Tick::All,
            Some(_) => Tick::None,
            None => change.tick(file),
        };
        let mark = match tick {
            Tick::All => "[x] ",
            Tick::Some => "[-] ",
            Tick::None => "[ ] ",
        };
        let on = if n == picked { " ▸ " } else { "   " };
        let mut spans = vec![Span::styled(on, Style::default().fg(theme.text))];
        let marked = match tick {
            Tick::None => theme.muted_style(),
            _ => Style::default().fg(theme.warning),
        };
        match hit {
            None => {
                let bold = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
                spans.push(Span::styled(mark, marked));
                spans.push(Span::styled(file.path.clone(), bold));
                if file.unsaved {
                    spans.push(Span::styled("  its unsaved text", theme.muted_style()));
                }
            }
            Some(hit) => {
                spans.push(Span::styled(format!("  {mark}"), marked));
                let line = format!("{:>gutter$}  ", hit.line);
                spans.push(Span::styled(line, theme.dim_style()));
                spans.extend(becomes(hit, tick == Tick::All, width / 2, theme));
            }
        }
        let line = yi_tui::wrap::fit(Line::from(spans), width);
        match n == picked {
            true => line.style(
                Style::default()
                    .bg(theme.selection_bg())
                    .add_modifier(Modifier::BOLD),
            ),
            false => line,
        }
    };
    let rows = all.iter().enumerate().skip(first).take(visible);
    let mut lines: Vec<Line<'static>> = rows.map(row).collect();
    let (chosen, found) = (change.chosen(), change.found());
    let cut = all
        .get(picked)
        .and_then(|(_, hit)| hit.as_ref()?.cut.clone());
    let s = if chosen.files == 1 { "" } else { "s" };
    let end = match change.said() {
        _ if change.changing() => "changing them…".to_owned(),
        Some(said) if change.can_undo() => format!("{} · u puts it back", said.text),
        Some(said) => said.text.clone(),
        None => cut.unwrap_or_else(|| {
            format!(
                "{} of {} in {} file{s} · space leaves one out · ↵ changes them",
                chosen.matches, found.matches, chosen.files
            )
        }),
    };
    let failed = change.said().is_some_and(|said| said.failed);
    let style = match failed {
        true => Style::default().fg(theme.error),
        false => theme.muted_style(),
    };
    let end = Line::styled(format!(" {end}"), style);
    lines.extend(yi_tui::wrap::wrap_line(&end, width, " "));
    lines
}

/// The line with what goes struck and what comes beside it; one left out stays as it is.
fn becomes(hit: &SearchHit, kept: bool, room: usize, theme: &Theme) -> Vec<Span<'static>> {
    let plain = match kept {
        true => Style::default().fg(theme.text),
        false => theme.muted_style(),
    };
    let gone = Style::default()
        .fg(theme.error)
        .add_modifier(Modifier::CROSSED_OUT);
    let come = theme.diff_row(DiffRowKind::Added).content;
    let words = |text: &str| text.replace('\n', "⏎").replace('\t', " ");
    let pieces = hit.pieces();
    let pieces = pieces.iter().enumerate().filter_map(|(at, piece)| {
        Some(match piece {
            // An edit far along a line would be off the box, so what is before it is cut.
            Piece::Plain(text) if at == 0 && text.chars().count() > room => {
                let past = text.chars().count().saturating_sub(room / 2);
                Span::styled(
                    format!("…{}", words(text).chars().skip(past).collect::<String>()),
                    plain,
                )
            }
            Piece::Plain(text) => Span::styled(words(text), plain),
            Piece::Match(text) => Span::styled(words(text), if kept { gone } else { plain }),
            Piece::Put(text) if kept && !text.is_empty() => Span::styled(words(text), come),
            Piece::Put(_) => return None,
        })
    });
    pieces.collect()
}

impl App {
    /// The language help of the editor whose draft has this id.
    pub(crate) fn code_help(&self, id: u64) -> Option<&Help> {
        let panes = self.state.panes.values();
        let files = panes.filter_map(|pane| match &pane.content {
            PaneContent::Editor(tabs) => Some(tabs.files()),
            _ => None,
        });
        let mut files = files.flatten();
        files
            .find(|editor| editor.draft.id == id)?
            .code
            .help
            .as_ref()
    }

    /// Whether a press landed on a completion: it is put in.
    pub(crate) fn code_press(&mut self, x: u16, y: u16) -> bool {
        if !matches!(self.state.mode, Mode::Normal) {
            return false;
        }
        let at = Position::new(x, y);
        let row = self
            .state
            .focused_pane()
            .and_then(|pane| match &pane.content {
                PaneContent::Editor(tabs) => {
                    let (rect, first) = tabs.code.offered.filter(|(rect, _)| rect.contains(at))?;
                    Some(first.saturating_add(usize::from(y.saturating_sub(rect.y))))
                }
                _ => None,
            });
        let Some(row) = row else {
            return false;
        };
        self.code_take(Some(row));
        true
    }
}

#[cfg(test)]
mod tests {
    use yi_types::acp_method::{AcpLspResult, LspSpan};

    use super::*;

    const TEXT: &str = "let é = 日本;\nlet b = é.\n";

    /// Help whose server has answered `ask` at byte `at` with `items`.
    fn answered(ask: Ask, at: usize, items: Vec<LspItem>, total: Option<u64>) -> Help {
        let mut help = Help::new("a.rs", "test");
        help.look(TEXT, 0);
        help.typed(TEXT, at, 0);
        let ready = |items, total| AcpLspResult {
            state: "ready".to_owned(),
            items,
            total,
            ..AcpLspResult::default()
        };
        for (_, sent) in help.next("s", 0) {
            let ticket = sent.ticket.unwrap_or_default();
            help.answered(&ticket, ready(Vec::new(), None), 0);
        }
        help.ask(ask, at, 1);
        for (_, sent) in help.next("s", 1_000) {
            let ticket = sent.ticket.unwrap_or_default();
            help.answered(&ticket, ready(items.clone(), total), 1_000);
        }
        help
    }

    fn says(text: &str) -> LspItem {
        LspItem {
            text: text.to_owned(),
            at: Some(LspSpan {
                line: 1,
                col: 5,
                end_line: 1,
                end_col: 6,
            }),
            ..LspItem::default()
        }
    }

    fn words(lines: &[Line<'_>]) -> Vec<String> {
        lines.iter().map(ToString::to_string).collect()
    }

    /// Dies with a card that is cut without a word on it, or cut a line early.
    #[test]
    fn a_long_card_says_what_it_leaves_out() -> Result<(), Box<dyn std::error::Error>> {
        let theme = Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        for (lines, last) in [
            (CARD, "14 é"),
            (CARD + 1, "[…] 14 of 15 lines shown (limit 14); ⌥o opens it"),
        ] {
            let said: Vec<String> = (1..=lines).map(|n| format!("{n} é  ")).collect();
            let mut editor = Editor::new("a.rs", TEXT, "/repo".to_owned());
            editor.code.help = Some(answered(Ask::Hover, 4, vec![says(&said.join("\n"))], None));
            let card = carded(&editor, 60, &theme).ok_or("no card")?;
            assert_eq!(words(&card).last().map(|row| row.trim()), Some(last));
        }
        Ok(())
    }

    /// Dies with completions a server cut shown as if they were all it has.
    #[test]
    fn a_cut_list_of_completions_says_so() -> Result<(), Box<dyn std::error::Error>> {
        let theme = Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let end = TEXT.len() - 1;
        for (total, last) in [
            (None, " 2 · ↓ chooses, then ↵"),
            (Some(9), " […] the best 2 shown; type more for others"),
        ] {
            let items = vec![says("né"), says("漢字")];
            let help = answered(Ask::Complete(None), end, items, total);
            let (lines, _) = offered(help.offer().ok_or("no list")?, 60, &theme);
            let rows = words(&lines);
            assert_eq!(rows.last().map(String::as_str), Some(last));
            assert_eq!(rows[1].trim(), "漢字");
        }
        Ok(())
    }

    /// Dies with a list the host cut that reads as whole, or with the chosen row out of sight.
    #[test]
    fn a_cut_list_names_its_limit() -> Result<(), Box<dyn std::error::Error>> {
        let theme = Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        for (total, last) in [
            (None, " 3 of 3 · ↵ takes it"),
            (
                Some(1001),
                " […] 3 of 1001 shown (limit 3); ask for a rarer name for the rest",
            ),
        ] {
            let items = vec![says("a"), says("é"), says("日本")];
            let help = answered(Ask::References, 4, items, total);
            let lines = rows(help.finding().ok_or("no list")?, 2, 70, 2, &theme);
            let rows = words(&lines);
            assert_eq!(rows.last().map(String::as_str), Some(last));
            assert!(rows[1].starts_with(" ▸ 日本"), "{rows:?}");
        }
        Ok(())
    }
}
