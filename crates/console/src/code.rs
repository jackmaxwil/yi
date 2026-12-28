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
use yi_tui::colors::Theme;
use yi_tui::wrap::wrap_line;
use yi_types::acp_method::LspItem;
use yi_types::lang::{self, Ask, Found, Help, Offer};
use yi_types::search::Finder;

use crate::app::App;
use crate::editor_view::{Tabs, cell, cursor_cell};
use crate::model::{Editor, Mode, PaneContent};
use crate::palette::{DISMISS, popup_in};
use crate::render::ViewState;
use crate::search_view::{file_line, gutter, hit_line, picked_row};

/// Why the lines of a change are not on screen, where they are asked about.
const TOO_SHORT: &str = "too short to ask here: make it taller";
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
    /// Invariant: no key makes a change over several files that was not on screen yet.
    pub(crate) seen: std::cell::Cell<bool>,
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

    /// Whether the file has a language server, and with that whether its folder is asked about.
    pub(crate) fn offers(&self) -> Option<bool> {
        let help = self.help.as_ref();
        let help = help.filter(|help| !matches!(help.state(), "" | "off"))?;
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

    /// The mark in the margin of row `row`: the worst problem on it.
    pub(crate) fn mark(&self, row: usize, theme: &Theme) -> Span<'static> {
        let rank = |mark: &&Mark| match mark.kind.as_str() {
            "warning" => 1,
            "info" | "hint" => 2,
            _ => 0,
        };
        let here = self.marks.iter().filter(|mark| mark.row == row);
        let worst = here.min_by_key(rank);
        match worst {
            Some(worst) => Span::styled("!", Style::default().fg(ink(&worst.kind, theme))),
            None => Span::raw(" "),
        }
    }

    /// The lines under the text: why an ask was refused, else the problem on the cursor's row, else
    /// how help stands; then the one question about the folder until someone answers it in any app.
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
        let here = here.filter(|_| help.refusal().is_none());
        let (said, style) = match (here, help.note().or(help.lacks())) {
            (Some(mark), _) => {
                let says = mark.says.lines().next().unwrap_or_default();
                let style = Style::default().fg(ink(&mark.kind, theme));
                (format!("● {says}"), style)
            }
            (None, Some(note)) => {
                // What a person asked or did is answered alone.
                let counts = counts.into_iter().filter(|_| help.refusal().is_none());
                let said: Vec<_> = counts.chain([note.to_owned()]).collect();
                (said.join(" · "), theme.muted_style())
            }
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
        let ask = Line::from(vec![
            Span::styled(yi_types::lang::MAY_IT_RUN, theme.muted_style()),
            Span::styled(" ⌥c answers", Style::default().fg(theme.warning)),
        ]);
        // Whole in a narrow pane too: nobody can answer half a question.
        let ask = help
            .asks_trust()
            .then(|| yi_tui::wrap::wrap_line(&ask, width, ""));
        std::iter::once(stands)
            .chain(ask.into_iter().flatten())
            .collect()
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
    if !shown || editor.covered() {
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
    let tall = |lines: usize| u16::try_from(lines.saturating_add(2)).unwrap_or(u16::MAX);
    let inside = |rect: Rect| usize::from(rect.height.saturating_sub(2));
    let (rect, lines, first) = if let Some(offer) = tabs.code.offer() {
        let width = usize::from(wide.saturating_sub(2));
        let (all, _) = offered(offer, width, usize::MAX, theme);
        let rect = beside(room, at, (wide, tall(all.len())), false)?;
        let (lines, first) = offered(offer, width, inside(rect), theme);
        (rect, lines, Some(first))
    } else {
        let width = usize::from(wide.saturating_sub(4));
        let (lines, above, rest) = match carded(tabs, width, theme) {
            Some(lines) => (lines, false, "⌥o opens it"),
            None => {
                let line = called(tabs.code.help.as_ref()?.signature()?, theme);
                let rest = "a taller pane shows the rest";
                (wrap_line(&line, width, "  "), true, rest)
            }
        };
        let most = lines.len().min(CARD.saturating_add(1));
        let rect = beside(room, at, (wide, tall(most)), above)?;
        (rect, cut(lines, width, inside(rect), rest, theme), None)
    };
    let inset = Padding::horizontal(u16::from(first.is_none()));
    let block = boxed(theme).padding(inset);
    Clear.render(rect, buffer);
    Paragraph::new(lines).block(block).render(rect, buffer);
    let (y, rows) = (rect.y.saturating_add(1), rect.height.saturating_sub(2));
    let listed = Rect::new(rect.x, y, rect.width, rows);
    tabs.code.offered = first.map(|first| (listed, first));
    Some(rect)
}

/// The rows a list of `all` has room for in `tall` lines over its foot: the one picked in sight,
/// and a name given up before a word of the foot.
fn seen(all: usize, picked: usize, tall: usize, foot: usize) -> Range<usize> {
    let most = tall.saturating_sub(foot);
    let first = picked.saturating_add(1).saturating_sub(most);
    first..first.saturating_add(most).min(all)
}

/// A card's lines in the room for them, the last one saying what is left out.
fn cut(
    mut lines: Vec<Line<'static>>,
    width: usize,
    tall: usize,
    rest: &str,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let all = lines.len();
    if all <= tall.min(CARD) {
        return lines;
    }
    let says = |kept: usize, shown: &str| {
        let says = format!("[…] {kept} of {all}{shown} (limit {kept}); {rest}");
        wrap_line(&Line::styled(says, theme.muted_style()), width, "")
    };
    let kept = tall.saturating_sub(says(CARD, " lines shown").len());
    // Of two rows one is the card's, however little of the word on the rest is left then.
    let (kept, shown) = match kept {
        0 if tall > 1 => (1, ""),
        kept => (kept.min(CARD), " lines shown"),
    };
    lines.truncate(kept);
    lines.extend(says(kept, shown));
    lines.truncate(tall.max(1));
    lines
}

/// The completions around the chosen one, a line on how to take it last.
fn offered(offer: &Offer, width: usize, tall: usize, theme: &Theme) -> (Vec<Line<'static>>, usize) {
    let all = offer.count();
    let how = match offer.chosen {
        Some(at) => format!(" {} of {all} · ↵ or tab puts it in", at.saturating_add(1)),
        None => format!(" {all} · ↓ chooses, then ↵"),
    };
    let cut = offer.cut(usize::MAX);
    // Without room for it the word on the keys goes, never the one on what is left out.
    let foot = match &cut {
        None if tall < 2 => Vec::new(),
        None => vec![Line::raw(clip(&how, width, ""))],
        Some(cut) => wrap_line(&Line::raw(format!(" {cut}")), width, " "),
    };
    let most = tall.min(SEEN.saturating_add(foot.len()));
    let seen = seen(all, offer.chosen.unwrap_or(0), most, foot.len());
    let first = seen.start;
    let rows = offer.rows().enumerate().skip(first).take(seen.len());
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
    lines.extend(foot.into_iter().map(|line| line.style(theme.muted_style())));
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
            lines.extend(says.flat_map(|line| wrap_line(&line, width, "")));
        }
    }
    if let Some(said) = said {
        lines.extend(yi_tui::markdown::render(said, width, theme));
    }
    (!lines.is_empty()).then_some(lines)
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
        Ask::Problems => ("Problems", false),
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
    let mut title = match (asked.what, found) {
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
    let tall = usize::from(height).saturating_sub(lines.len().saturating_add(2));
    match (asked.what, found) {
        (What::Rename(_), _) => {
            lines.push(Line::styled(
                " ↵ renames it everywhere",
                theme.muted_style(),
            ));
        }
        (What::Change, _) => {
            let change = help.and_then(Help::change);
            let shown = change.map(|it| changes(it, asked.selected, inner, tall, theme));
            let (shown, seen) = shown.unwrap_or_default();
            lines.extend(shown);
            asked.seen.set(seen);
            let asks = change.is_some_and(|it| it.said().is_none() && !it.changing());
            if asks && !seen {
                // In the box's edge, the one part of it that every height has room for.
                (title, lines) = (TOO_SHORT, Vec::new());
            }
        }
        (_, Some(found)) => lines.extend(rows(found, asked.selected, inner, tall, theme)),
        (_, None) => {
            let waits = help.is_some_and(Help::waiting);
            let said = help.and_then(Help::note).filter(|_| !waits);
            let said = said.unwrap_or(if waits { "looking…" } else { "type its name" });
            let said = Line::styled(format!(" {said}"), theme.muted_style());
            lines.extend(wrap_line(&said, inner, " ").into_iter().take(tall));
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
    tall: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let (_, places) = head(found);
    let all = found.items.len();
    let picked = selected.min(all.saturating_sub(1));
    let foot = found.cut(usize::MAX).unwrap_or_else(|| {
        let at = picked.saturating_add(1);
        format!("{at} of {all} · ↵ takes it")
    });
    let foot = Line::styled(format!(" {foot}"), theme.muted_style());
    let foot = wrap_line(&foot, width, " ");
    let seen = seen(all, picked, tall, foot.len());
    let rows = found
        .items
        .iter()
        .enumerate()
        .skip(seen.start)
        .take(seen.len());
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
    lines.extend(foot);
    lines
}

/// A change that reaches several files: a tick for each line it touches and for each file.
/// The rows of a change over files with their foot, and whether any of the rows has room.
fn changes(
    change: &Finder,
    selected: usize,
    width: usize,
    tall: usize,
    theme: &Theme,
) -> (Vec<Line<'static>>, bool) {
    let all: Vec<_> = lang::rows(change).collect();
    let picked = selected.min(all.len().saturating_sub(1));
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
                "{} of {} in {} file{s} · {} · y changes them",
                chosen.matches,
                found.matches,
                chosen.files,
                lang::LEAVES_OUT
            )
        }),
    };
    let failed = change.said().is_some_and(|said| said.failed);
    let style = match failed {
        true => Style::default().fg(theme.error),
        false => theme.muted_style(),
    };
    let foot = wrap_line(&Line::styled(format!(" {end}"), style), width, " ");
    let gutter = gutter(change);
    // The rows, and none where one file's lines end and the next one starts.
    let gap = |at: usize| at > 0 && all.get(at).is_some_and(|(_, hit)| hit.is_none());
    let shown: Vec<Option<usize>> = (0..all.len())
        .flat_map(|at| gap(at).then_some(None).into_iter().chain([Some(at)]))
        .collect();
    let here = shown.iter().position(|at| *at == Some(picked)).unwrap_or(0);
    let row = |at: &Option<usize>| {
        let Some((n, (file, hit))) = at.and_then(|at| Some((at, all.get(at)?))) else {
            return Line::default();
        };
        let line = match hit {
            Some(hit) => hit_line(change, file, hit, gutter, width, theme),
            None => file_line(change, file, width, theme),
        };
        match n == picked {
            true => picked_row(line, width, theme),
            false => line,
        }
    };
    let seen = seen(shown.len(), here, tall, foot.len());
    let shown = shown.iter().skip(seen.start).take(seen.len());
    let any = shown.clone().any(Option::is_some);
    (shown.map(row).chain(foot).collect(), any)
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

    /// Dies with a refusal never seen on a line that has a problem, or with that problem gone for as
    /// long as a server works.
    #[test]
    fn a_refusal_shows_over_the_problem_of_its_line() {
        let theme = Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let refused = answered(Ask::Definition, 5, Vec::new(), None);
        let why = refused.refusal().unwrap_or_default().to_owned();
        assert!(!why.is_empty());
        let mut works = Help::new("a.rs", "test");
        works.look(TEXT, 0);
        for (_, sent) in works.next("s", 0) {
            let starting = AcpLspResult {
                state: "starting".to_owned(),
                note: Some("reads é".to_owned()),
                ..AcpLspResult::default()
            };
            works.answered(&sent.ticket.unwrap_or_default(), starting, 0);
        }
        assert_eq!(works.note(), Some("reads é"));
        for (help, says) in [(refused, why.as_str()), (works, "● no value é")] {
            let code = Code {
                help: Some(help),
                marks: vec![Mark {
                    row: 0,
                    cols: 4..5,
                    kind: "error".to_owned(),
                    says: "no value é".to_owned(),
                }],
                ..Code::default()
            };
            let shown = words(&code.lines(0, 60, &theme));
            assert!(shown[0].starts_with(says), "{shown:?}");
        }
    }

    /// Dies with how many problems a file has gone from its foot, for a server that has more to say.
    #[test]
    fn what_a_server_lacks_stands_beside_the_count() {
        let theme = Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut help = Help::new("a.rs", "test");
        help.look(TEXT, 0);
        for (_, sent) in help.next("s", 0) {
            let part = AcpLspResult {
                state: "ready".to_owned(),
                note: Some("Only 2 of the 3 é".to_owned()),
                ..AcpLspResult::default()
            };
            help.answered(&sent.ticket.unwrap_or_default(), part, 0);
        }
        let mark = |row| Mark {
            row,
            cols: 0..1,
            kind: "error".to_owned(),
            says: "é".to_owned(),
        };
        let code = Code {
            help: Some(help),
            marks: vec![mark(1), mark(2)],
            ..Code::default()
        };
        let shown = words(&code.lines(0, 60, &theme));
        assert!(
            shown[0].starts_with("2 errors · Only 2 of the 3 é"),
            "{shown:?}"
        );
    }

    /// Dies with a card that is cut without a word on it, or cut a line early.
    #[test]
    fn a_long_card_says_what_it_leaves_out() -> Result<(), Box<dyn std::error::Error>> {
        let theme = Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let rest = "⌥o opens it";
        // The lines there are, the room for them, how wide, and the last of what is shown.
        for (all, tall, width, last) in [
            (CARD, 99, 60, &["14 é"][..]),
            (
                CARD + 1,
                99,
                60,
                &["[…] 14 of 15 lines shown (limit 14); ⌥o opens it"],
            ),
            (3, 3, 60, &["3 é"]),
            (
                4,
                3,
                60,
                &["2 é", "[…] 2 of 4 lines shown (limit 2); ⌥o opens it"],
            ),
            (
                9,
                4,
                26,
                &["2 é", "[…] 2 of 9 lines shown", "(limit 2); ⌥o opens it"],
            ),
            (4, 2, 40, &["1 é", "[…] 1 of 4 (limit 1); ⌥o opens it"]),
            (4, 2, 26, &["1 é", "[…] 1 of 4 (limit 1); ⌥o"]),
        ] {
            let said: Vec<String> = (1..=all).map(|n| format!("{n} é  ")).collect();
            let mut editor = Editor::new("a.rs", TEXT, "/repo".to_owned());
            editor.code.help = Some(answered(Ask::Hover, 4, vec![says(&said.join("\n"))], None));
            let card = carded(&editor, width, &theme).ok_or("no card")?;
            let card = words(&cut(card, width, tall, rest, &theme));
            let card: Vec<_> = card.iter().map(|row| row.trim()).collect();
            assert!(card.ends_with(last), "{card:?}");
            assert!(card.len() <= tall);
        }
        Ok(())
    }

    /// Dies with completions a server cut shown as if they were all it has.
    #[test]
    fn a_cut_list_of_completions_says_so() -> Result<(), Box<dyn std::error::Error>> {
        let theme = Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let end = TEXT.len() - 1;
        // How many the server knows, the room, how wide, and all that is shown.
        let keys = " 2 · ↓ chooses, then ↵";
        for (total, tall, width, shown) in [
            (None, 9, 60, &["   né", "   漢字", keys][..]),
            (None, 2, 60, &["   né", keys]),
            (None, 1, 60, &["   né"]),
            (
                Some(9),
                9,
                60,
                &[
                    "   né",
                    "   漢字",
                    " […] 2 of 9 completions shown (limit 2); type more for the",
                    " others",
                ],
            ),
            (
                Some(9),
                4,
                34,
                &[
                    "   né",
                    " […] 2 of 9 completions shown",
                    " (limit 2); type more for the",
                    " others",
                ],
            ),
        ] {
            let items = vec![says("né"), says("漢字")];
            let help = answered(Ask::Complete(None), end, items, total);
            let (lines, _) = offered(help.offer().ok_or("no list")?, width, tall, &theme);
            let rows = words(&lines);
            let rows: Vec<_> = rows.iter().map(|row| row.trim_end()).collect();
            assert_eq!(rows, shown);
        }
        Ok(())
    }

    /// Dies with a list the host cut that reads as whole, or with the chosen row out of sight.
    #[test]
    fn a_cut_list_names_its_limit() -> Result<(), Box<dyn std::error::Error>> {
        let theme = Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        for (total, width, foot) in [
            (None, 70, &[" 3 of 3 · ↵ takes it"][..]),
            (
                Some(1001),
                40,
                &[
                    " […] 3 of 1001 references shown (limit",
                    " 3); Search finds the others as text",
                ],
            ),
        ] {
            let items = vec![says("a"), says("é"), says("日本")];
            let help = answered(Ask::References, 4, items, total);
            let tall = foot.len() + 2;
            let lines = rows(help.finding().ok_or("no list")?, 2, width, tall, &theme);
            let rows = words(&lines);
            assert_eq!(rows.len(), tall);
            let told: Vec<_> = rows[2..].iter().map(|row| row.trim_end()).collect();
            assert_eq!(told, foot);
            assert!(rows[1].starts_with(" ▸ 日本"), "{rows:?}");
        }
        Ok(())
    }
}
