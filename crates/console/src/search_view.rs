//! The Search pane: its fields, the lines found with their ticks, the picked line in its file, and
//! where the last draw put each of them.

use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use tui_textarea::TextArea;
use unicode_width::UnicodeWidthStr;
use yi_tui::colors::{DiffRowKind, Theme};
use yi_tui::markdown::expand_tabs_at;
use yi_types::search::{Finder, Piece, Query, SearchFile, SearchHit, Tick};
use yi_types::text::plural;

use crate::model::{Editor, SessionId};

/// Typing pauses this long before it is searched for.
const PAUSE: Duration = Duration::from_millis(150);
/// Rows of the file shown round the picked line, and the least a pane has to be to show them.
const AROUND: u16 = 5;
const PREVIEW_FROM: u16 = 20;
const LABEL: usize = 8;

/// Where the keys go; Tab walks them in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    Find,
    Replace,
    In,
    Skip,
    Case,
    Word,
    Regex,
    List,
}

const STOPS: [Stop; 8] = [
    Stop::Find,
    Stop::Replace,
    Stop::In,
    Stop::Skip,
    Stop::Case,
    Stop::Word,
    Stop::Regex,
    Stop::List,
];

/// What a press landed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    Stop(Stop),
    Row(usize),
    Tick(usize),
}

/// What a key asks of the app around the pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Open,
    AddToChat,
    Replace,
    Undo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Gap,
    File(usize),
    Hit(usize, usize),
    /// A row of what was cut from the hit above, wrapped.
    Short(usize, usize, usize),
    Cut(usize),
}

/// The file of the picked line, as the host reads it: the unsaved text where there is one.
pub(crate) struct Looked {
    pub path: String,
    hash: String,
    text: Option<Editor>,
}

pub struct SearchPane {
    pub(crate) id: u64,
    pub(crate) session: SessionId,
    /// The folder searched, as this machine names it.
    pub(crate) root: String,
    pub(crate) finder: Finder,
    find: TextArea<'static>,
    replace: TextArea<'static>,
    only: TextArea<'static>,
    skip: TextArea<'static>,
    switches: (bool, bool, bool),
    at: Stop,
    row: usize,
    top: usize,
    /// Nothing is asked for before this.
    due: Option<Instant>,
    /// The `[…]` rows, wrapped to the last width drawn.
    cuts: Vec<Line<'static>>,
    width: usize,
    rows: Arc<[Row]>,
    /// What `rows` was made from: the files, how many `[…]` rows and the width.
    made: (Weak<Vec<SearchFile>>, usize, usize),
    pub(crate) looked: Option<Looked>,
    pub(crate) drawn: Vec<(Rect, Spot)>,
    cursor: Option<(u16, u16)>,
}

fn field(text: &TextArea<'_>) -> String {
    text.lines().first().cloned().unwrap_or_default()
}

impl SearchPane {
    pub(crate) fn new(id: u64, session: SessionId, root: String) -> Self {
        Self {
            id,
            session,
            root,
            finder: Finder::new(format!("console-{}-{id}", std::process::id())),
            find: TextArea::default(),
            replace: TextArea::default(),
            only: TextArea::default(),
            skip: TextArea::default(),
            switches: (false, false, false),
            at: Stop::Find,
            row: 0,
            top: 0,
            due: None,
            cuts: Vec::new(),
            width: 0,
            rows: Arc::default(),
            made: (Weak::new(), 0, 0),
            looked: None,
            drawn: Vec::new(),
            cursor: None,
        }
    }

    fn text(&mut self) -> Option<&mut TextArea<'static>> {
        match self.at {
            Stop::Find => Some(&mut self.find),
            Stop::Replace => Some(&mut self.replace),
            Stop::In => Some(&mut self.only),
            Stop::Skip => Some(&mut self.skip),
            Stop::Case | Stop::Word | Stop::Regex | Stop::List => None,
        }
    }

    fn typed(&mut self, now: Instant) {
        let (case, word, regex) = self.switches;
        let wanted = self.finder.want(Query {
            query: field(&self.find),
            include: field(&self.only),
            exclude: field(&self.skip),
            case,
            word,
            regex,
            replace: Some(field(&self.replace)).filter(|put| !put.is_empty()),
        });
        if wanted {
            self.rest(now + PAUSE);
        }
    }

    pub(crate) fn go(&mut self, stop: Stop, now: Instant) {
        match stop {
            Stop::Case => self.switches.0 ^= true,
            Stop::Word => self.switches.1 ^= true,
            Stop::Regex => self.switches.2 ^= true,
            _ => self.at = stop,
        }
        self.typed(now);
    }

    pub(crate) fn find(&mut self, text: &str, now: Instant) {
        if field(&self.find) != text {
            self.find = TextArea::from([text]);
            self.find.move_cursor(tui_textarea::CursorMove::End);
            self.typed(now);
        }
    }

    pub(crate) fn paste(&mut self, text: &str, now: Instant) {
        let line: String = text.chars().filter(|c| !c.is_control()).collect();
        if let Some(field) = self.text() {
            field.insert_str(line);
            self.typed(now);
        }
    }

    fn step(&mut self, back: bool) {
        let at = STOPS.iter().position(|stop| *stop == self.at).unwrap_or(0);
        let next = if back {
            at.saturating_add(STOPS.len()).saturating_sub(1)
        } else {
            at.saturating_add(1)
        };
        self.at = next
            .checked_rem(STOPS.len())
            .and_then(|at| STOPS.get(at).copied())
            .unwrap_or(Stop::Find);
    }

    pub(crate) fn key(&mut self, key: KeyEvent, now: Instant) -> Option<Ask> {
        let held = key.modifiers - KeyModifiers::SHIFT;
        match key.code {
            KeyCode::Enter if held == KeyModifiers::SUPER || held == KeyModifiers::CONTROL => {
                return Some(Ask::Replace);
            }
            KeyCode::Tab => self.step(false),
            KeyCode::BackTab => self.step(true),
            // A letter with Ctrl, Alt or Cmd held is another command, and none of the list's.
            _ if self.at == Stop::List && !held.is_empty() => {}
            _ if self.at == Stop::List => return self.list_key(key, now),
            KeyCode::Down => self.at = Stop::List,
            KeyCode::Enter if self.text().is_some() => {
                self.finder.again();
                self.at = Stop::List;
            }
            KeyCode::Enter | KeyCode::Char(' ') if self.text().is_none() && held.is_empty() => {
                self.go(self.at, now);
            }
            _ => {
                if let Some(field) = self.text()
                    && yi_tui::composer::edit_key(field, key)
                {
                    self.typed(now);
                }
            }
        }
        None
    }

    fn list_key(&mut self, key: KeyEvent, now: Instant) -> Option<Ask> {
        match key.code {
            KeyCode::Up if self.row == 0 => self.at = Stop::Find,
            KeyCode::Up => self.walk(1, true),
            KeyCode::Down => self.walk(1, false),
            KeyCode::PageUp => self.walk(10, true),
            KeyCode::PageDown => self.walk(10, false),
            KeyCode::Home => self.walk(usize::MAX, true),
            KeyCode::End => self.walk(usize::MAX, false),
            KeyCode::Char(' ') => self.toggle(self.row),
            KeyCode::Enter => return Some(Ask::Open),
            KeyCode::Char('@') => return Some(Ask::AddToChat),
            KeyCode::Char('r') => return Some(Ask::Replace),
            KeyCode::Char('u') => return Some(Ask::Undo),
            KeyCode::Char('/') | KeyCode::Esc => self.at = Stop::Find,
            KeyCode::Char('c') => self.go(Stop::Case, now),
            KeyCode::Char('w') => self.go(Stop::Word, now),
            KeyCode::Char('x') => self.go(Stop::Regex, now),
            _ => {}
        }
        None
    }

    /// Each cut line is wrapped to be counted, too slow to do again for every draw and key.
    fn rows(&mut self) -> Arc<[Row]> {
        let files = Arc::downgrade(self.finder.files());
        let (cuts, width) = (self.cuts.len(), self.width);
        if self.made.0.ptr_eq(&files) && (self.made.1, self.made.2) == (cuts, width) {
            return Arc::clone(&self.rows);
        }
        let mut rows = Vec::new();
        for (at, file) in self.finder.files().iter().enumerate() {
            if at > 0 {
                rows.push(Row::Gap);
            }
            rows.push(Row::File(at));
            for (hit, found) in file.hits.iter().enumerate() {
                rows.push(Row::Hit(at, hit));
                rows.extend((0..self.short(found).len()).map(|part| Row::Short(at, hit, part)));
            }
        }
        rows.extend((0..cuts).map(Row::Cut));
        self.made = (files, cuts, width);
        self.rows = rows.into();
        Arc::clone(&self.rows)
    }

    fn short(&self, hit: &SearchHit) -> Vec<Line<'static>> {
        let wrapped = |cut: &String| {
            let indent = "       ";
            yi_tui::wrap::wrap_line(&Line::raw([indent, cut].concat()), self.width, indent)
        };
        hit.cut.as_ref().map_or_else(Vec::new, wrapped)
    }

    fn lands(row: &Row) -> bool {
        matches!(row, Row::File(_) | Row::Hit(..))
    }

    /// Moves `by` rows that can be picked, stopping at the end.
    pub(crate) fn walk(&mut self, by: usize, back: bool) {
        let rows = self.rows();
        let picks = rows.iter().enumerate().filter(|(_, row)| Self::lands(row));
        let picks: Vec<usize> = picks.map(|(at, _)| at).collect();
        let here = picks.partition_point(|at| *at < self.row);
        let to = if back {
            here.saturating_sub(by)
        } else {
            here.saturating_add(by).min(picks.len().saturating_sub(1))
        };
        self.row = picks.get(to).copied().unwrap_or(0);
    }

    pub(crate) fn pick(&mut self, row: usize) {
        (self.at, self.row) = (Stop::List, row);
    }

    pub(crate) fn toggle(&mut self, row: usize) {
        let Some((file, hit)) = self.named(row) else {
            return;
        };
        let (path, line) = (file.path.clone(), hit.map(|hit| hit.line));
        self.finder.toggle(&path, line);
    }

    fn named(&mut self, row: usize) -> Option<(&SearchFile, Option<&SearchHit>)> {
        match self.rows().get(row)? {
            Row::File(at) => Some((self.finder.files().get(*at)?, None)),
            Row::Hit(at, hit) => {
                let file = self.finder.files().get(*at)?;
                Some((file, file.hits.get(*hit)))
            }
            Row::Gap | Row::Short(..) | Row::Cut(_) => None,
        }
    }

    /// The file and line the picked row stands for; a file stands for its first.
    pub(crate) fn picked(&mut self) -> Option<(&SearchFile, &SearchHit)> {
        let (file, hit) = self.named(self.row)?;
        Some((file, hit.or_else(|| file.hits.first())?))
    }

    pub(crate) fn rest(&mut self, until: Instant) {
        self.due = Some(until);
    }

    /// Whether what is typed has rested long enough to be asked for.
    pub(crate) fn rested(&self, now: Instant) -> bool {
        self.due.is_none_or(|at| now >= at)
    }

    /// The file to read for the preview, once: the one the picked line is in, as it was searched.
    pub(crate) fn look(&mut self) -> Option<String> {
        let (file, _) = self.picked()?;
        let (path, hash) = (file.path.clone(), file.hash.clone());
        let have = |looked: &Looked| looked.path == path && looked.hash == hash;
        if self.looked.as_ref().is_some_and(have) {
            return None;
        }
        self.looked = Some(Looked {
            path: path.clone(),
            hash,
            text: None,
        });
        Some(path)
    }

    pub(crate) fn seen(&mut self, path: &str, hash: &str, text: &str) {
        if let Some(looked) = self.looked.as_mut()
            && looked.path == path
            && hash == looked.hash
        {
            looked.text = Some(Editor::new(path, text, String::new()));
        }
    }
}

pub(crate) fn cursor(pane: &SearchPane) -> Option<(u16, u16)> {
    pane.cursor
}

/// How many were found, where and how fast, beside the pane's title.
pub(crate) fn aside(pane: &SearchPane) -> String {
    let finder = &pane.finder;
    if finder.query().query.is_empty() || finder.refused().is_some() {
        return String::new();
    }
    let found = finder.found();
    if finder.searching() && found.matches == 0 {
        return "searching…".to_owned();
    }
    let matches = plural(found.matches, "match");
    let files = plural(found.files, "file");
    let took = match finder.searching() {
        true => "searching…".to_owned(),
        false => seconds(finder.ms()),
    };
    format!(
        "{} {matches} · {} {files} · {took}",
        found.matches, found.files
    )
}

fn seconds(ms: u64) -> String {
    format!("{}.{:02} s", ms / 1000, ms % 1000 / 10)
}

type Drawn = (String, Vec<Line<'static>>, Option<(usize, usize)>);

pub(crate) fn view(pane: &mut SearchPane, area: Rect, theme: &Theme, cmd: bool) -> Drawn {
    pane.drawn.clear();
    pane.cursor = None;
    let width = usize::from(area.width);
    pane.width = width;
    let cut = |cut: &String| {
        let line = Line::styled(cut.clone(), theme.muted_style());
        yi_tui::wrap::wrap_line(&line, width, "  ")
    };
    pane.cuts = pane.finder.cut().iter().flat_map(cut).collect();
    let mut out = fields(pane, area, theme);
    let rule = || Line::styled("─".repeat(width), theme.dim_style());
    out.push(rule());
    let foot = foot(pane, width, theme, cmd);
    let picked = (area.height >= PREVIEW_FROM).then(|| preview(pane, area, theme));
    let below = picked.flatten().unwrap_or_default();
    let taken = out
        .len()
        .saturating_add(foot.len())
        .saturating_add(below.len());
    let height = usize::from(area.height).saturating_sub(taken);
    let extent = list(pane, area, height, theme, &mut out);
    out.extend(below);
    out.extend(foot);
    ("⌕ Search".to_owned(), out, extent)
}

fn row_at(area: Rect, row: usize) -> u16 {
    area.y
        .saturating_add(u16::try_from(row).unwrap_or(u16::MAX))
}

fn fields(pane: &mut SearchPane, area: Rect, theme: &Theme) -> Vec<Line<'static>> {
    let width = usize::from(area.width);
    let toggles = toggles(pane, theme);
    let wide: usize = toggles.iter().map(|(_, span)| span.width() + 1).sum();
    let beside = width >= wide + 24;
    let label = |text: &str| Span::styled(format!("{text:<LABEL$} "), theme.muted_style());
    let room = width.saturating_sub(LABEL + 1);
    let half = width / 2;
    let mut out = Vec::new();
    let put = |pane: &mut SearchPane, x: usize, room: usize, stop: Stop, hint: &str| {
        let y = row_at(
            area,
            if stop == Stop::Find {
                0
            } else if stop == Stop::Replace {
                1
            } else {
                2
            },
        );
        let x = area.x.saturating_add(u16::try_from(x).unwrap_or(u16::MAX));
        let rect = Rect::new(x, y, u16::try_from(room).unwrap_or(u16::MAX), 1);
        pane.drawn.push((rect.intersection(area), Spot::Stop(stop)));
        let showing = pane.at == stop;
        let here = pane.at;
        pane.at = stop;
        let (text, at) = pane
            .text()
            .map_or_else(Default::default, |text| (field(text), text.cursor().1));
        pane.at = here;
        let left: String = text.chars().take(at).collect();
        let mut skip = 0_usize;
        while left.chars().skip(skip).collect::<String>().width() >= room.max(1) {
            skip = skip.saturating_add(1);
        }
        let shown: String = text.chars().skip(skip).collect();
        if showing {
            let col = u16::try_from(left.chars().skip(skip).collect::<String>().width())
                .unwrap_or(u16::MAX);
            pane.cursor = Some((rect.x.saturating_add(col), rect.y));
        }
        let (text, style) = match shown.is_empty() && !showing {
            true => (hint.to_owned(), theme.dim_style()),
            false => (shown, Style::default().fg(theme.text)),
        };
        yi_tui::wrap::fit(Line::from(Span::styled(text, style)), room)
    };
    let find = put(
        pane,
        LABEL + 1,
        if beside { room - wide } else { room },
        Stop::Find,
        "",
    );
    let mut line = Line::from(vec![label("find")]);
    line.spans.extend(find.spans);
    if beside {
        line.push_span(" ".repeat(width.saturating_sub(wide).saturating_sub(line.width())));
        push_toggles(pane, &mut line, toggles.clone(), row_at(area, 0), area);
    }
    out.push(line);
    let mut line = Line::from(vec![label("replace")]);
    line.spans
        .extend(put(pane, LABEL + 1, room, Stop::Replace, "nothing").spans);
    out.push(line);
    let mut line = Line::from(vec![label("in")]);
    let only = half.saturating_sub(LABEL + 2);
    line.spans
        .extend(put(pane, LABEL + 1, only, Stop::In, "all files").spans);
    line.push_span(" ".repeat(half.saturating_sub(line.width())));
    line.push_span(Span::styled("skip  ", theme.muted_style()));
    let rest = width.saturating_sub(half + 6);
    line.spans
        .extend(put(pane, half + 6, rest, Stop::Skip, "nothing").spans);
    out.push(line);
    if !beside {
        let mut line = Line::from(vec![label("match")]);
        push_toggles(pane, &mut line, toggles, row_at(area, 3), area);
        out.push(line);
    }
    out
}

fn toggles(pane: &SearchPane, theme: &Theme) -> [(Stop, Span<'static>); 3] {
    let (case, word, regex) = pane.switches;
    let one = |stop: Stop, name: &str, on: bool| {
        let mut style = match on {
            true => Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::REVERSED),
            false => theme.muted_style(),
        };
        if pane.at == stop {
            style = style.add_modifier(Modifier::UNDERLINED | Modifier::BOLD);
        }
        (stop, Span::styled(format!(" {name} "), style))
    };
    [
        one(Stop::Case, "Aa", case),
        one(Stop::Word, "word", word),
        one(Stop::Regex, "regex", regex),
    ]
}

fn push_toggles(
    pane: &mut SearchPane,
    line: &mut Line<'static>,
    toggles: [(Stop, Span<'static>); 3],
    y: u16,
    area: Rect,
) {
    for (stop, span) in toggles {
        line.push_span(" ");
        let x = u16::try_from(line.width()).unwrap_or(u16::MAX);
        let wide = u16::try_from(span.width()).unwrap_or(u16::MAX);
        let rect = Rect::new(area.x.saturating_add(x), y, wide, 1);
        pane.drawn.push((rect.intersection(area), Spot::Stop(stop)));
        line.push_span(span);
    }
}

/// The room the line numbers take.
pub(crate) fn gutter(finder: &Finder) -> usize {
    let widest = finder.files().iter().filter_map(|file| file.hits.last());
    let widest = widest.map(|hit| hit.line).max().unwrap_or(0);
    widest.to_string().len().max(3)
}

/// The window of the found lines that keeps the picked one in sight.
fn list(
    pane: &mut SearchPane,
    area: Rect,
    height: usize,
    theme: &Theme,
    out: &mut Vec<Line<'static>>,
) -> Option<(usize, usize)> {
    let above = out.len();
    let end = above.saturating_add(height);
    if let Some(why) = quiet(pane) {
        let style = match pane.finder.refused() {
            Some(_) => Style::default().fg(theme.warning),
            None => theme.muted_style(),
        };
        let said = Line::styled(why, style);
        out.extend(
            yi_tui::wrap::wrap_line(&said, usize::from(area.width).max(1), "")
                .into_iter()
                .take(height),
        );
        let room = end.saturating_sub(out.len());
        out.extend(pane.cuts.iter().take(room).cloned());
        out.resize(end, Line::default());
        return None;
    }
    let rows = pane.rows();
    if !rows.get(pane.row).is_some_and(SearchPane::lands) {
        let row = pane.row.min(rows.len());
        let near = rows.iter().take(row).rposition(SearchPane::lands);
        pane.row = near
            .or_else(|| rows.iter().position(SearchPane::lands))
            .unwrap_or(0);
    }
    pane.top = pane
        .top
        .min(rows.len().saturating_sub(height))
        .min(pane.row)
        .max(pane.row.saturating_add(1).saturating_sub(height));
    let gutter = gutter(&pane.finder);
    for (at, row) in rows.iter().enumerate().skip(pane.top).take(height) {
        let y = row_at(area, out.len());
        let mut line = row_line(pane, *row, gutter, usize::from(area.width), theme);
        if SearchPane::lands(row) {
            let tick = Rect::new(area.x, y, 5, 1).intersection(area);
            pane.drawn.push((tick, Spot::Tick(at)));
            pane.drawn.push((
                Rect {
                    y,
                    height: 1,
                    ..area
                },
                Spot::Row(at),
            ));
        }
        if at == pane.row && pane.at == Stop::List {
            line = picked_row(line, usize::from(area.width), theme);
        }
        out.push(line);
    }
    out.resize(end, Line::default());
    (rows.len() > height).then_some((rows.len(), pane.top))
}

/// What the list says when it has no line to show.
fn quiet(pane: &SearchPane) -> Option<String> {
    let finder = &pane.finder;
    if let Some(why) = finder.refused() {
        return Some(why.to_owned());
    }
    if finder.query().query.is_empty() {
        return Some("Type what to find in this folder.".to_owned());
    }
    (finder.files().is_empty() && finder.settled()).then(|| "Nothing found.".to_owned())
}

fn row_line(
    pane: &SearchPane,
    row: Row,
    gutter: usize,
    width: usize,
    theme: &Theme,
) -> Line<'static> {
    let named = |at: usize| pane.finder.files().get(at);
    match row {
        Row::Gap => Line::default(),
        Row::Cut(at) => pane.cuts.get(at).cloned().unwrap_or_default(),
        Row::File(at) => {
            let line = |file| file_line(&pane.finder, file, width, theme);
            named(at).map(line).unwrap_or_default()
        }
        Row::Short(at, hit, part) => {
            let hit = named(at).and_then(|file| file.hits.get(hit));
            let row = hit.and_then(|hit| pane.short(hit).into_iter().nth(part));
            row.unwrap_or_default().patch_style(theme.muted_style())
        }
        Row::Hit(at, hit) => {
            let hit = named(at).and_then(|file| Some((file, file.hits.get(hit)?)));
            let line = |(file, hit)| hit_line(&pane.finder, file, hit, gutter, width, theme);
            hit.map(line).unwrap_or_default()
        }
    }
}

/// A file of a change or a search, its tick and how many places it has.
pub(crate) fn file_line(
    finder: &Finder,
    file: &SearchFile,
    width: usize,
    theme: &Theme,
) -> Line<'static> {
    let accent = Style::default().fg(theme.accent);
    let (mark, style) = match finder.tick(file) {
        Tick::All => ("[x] ", accent),
        Tick::Some => ("[-] ", accent),
        Tick::None => ("[ ] ", theme.muted_style()),
    };
    let bold = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
    let count: usize = file.hits.iter().map(|hit| hit.ranges.len()).sum();
    let count = count.to_string();
    let mut line = Line::from(vec![
        Span::styled(mark, style),
        Span::styled(file.path.clone(), bold),
    ]);
    if finder.changed_since(&file.path) {
        let warning = Style::default().fg(theme.warning);
        line.push_span(Span::styled("  changed · tick again", warning));
    }
    if file.unsaved {
        line.push_span(Span::styled("  unsaved text included", theme.muted_style()));
    }
    let room = width.saturating_sub(count.len().saturating_add(2));
    let mut line = yi_tui::wrap::fit(line, room);
    line.push_span(" ".repeat(room.saturating_sub(line.width()).saturating_add(1)));
    line.push_span(Span::styled(count, theme.muted_style()));
    line
}

/// A line of that file with its tick and its number.
pub(crate) fn hit_line(
    finder: &Finder,
    file: &SearchFile,
    hit: &SearchHit,
    gutter: usize,
    width: usize,
    theme: &Theme,
) -> Line<'static> {
    let accent = Style::default().fg(theme.accent);
    let keeps = finder.keeps(&file.path, hit.line);
    let (mark, style) = match keeps {
        true => ("  [x] ", accent),
        false => ("  [ ] ", theme.muted_style()),
    };
    let mut line = Line::from(vec![
        Span::styled(mark, style),
        Span::styled(format!("{:>gutter$}  ", hit.line), theme.muted_style()),
    ]);
    let room = width.saturating_sub(line.width());
    line.spans.extend(hit_spans(hit, keeps, room, theme));
    yi_tui::wrap::fit(line, width)
}

/// The line with each match struck and what it would become beside it; a dropped line stays as it is.
pub(crate) fn hit_spans(
    hit: &SearchHit,
    keeps: bool,
    room: usize,
    theme: &Theme,
) -> Vec<Span<'static>> {
    let gone = Style::default()
        .fg(theme.error)
        .add_modifier(Modifier::CROSSED_OUT);
    let new = theme.diff_row(DiffRowKind::Added).content;
    let found = Style::default()
        .fg(theme.warning)
        .add_modifier(Modifier::BOLD);
    let plain = match keeps {
        true => Style::default().fg(theme.text),
        false => theme.muted_style(),
    };
    let shown = |text: &str| expand_tabs_at(&text.replace('\n', "⏎"), 0);
    let mut spans = Vec::new();
    let mut first = true;
    let pieces = hit.pieces();
    for (at, piece) in pieces.iter().enumerate() {
        let becomes = matches!(pieces.get(at.saturating_add(1)), Some(Piece::Put(_)));
        match piece {
            Piece::Plain(text) => {
                let text = expand_tabs_at(text, 0);
                // A match far along a line would be off the pane, so what is before it is cut.
                let over = text.chars().count().saturating_sub(room / 2);
                let text = match first && over > 0 && pieces.len() > 1 {
                    true => std::iter::once('…')
                        .chain(text.chars().skip(over.saturating_add(1)))
                        .collect(),
                    false => text,
                };
                spans.push(Span::styled(text, plain));
            }
            Piece::Match(text) => {
                let style = match (keeps, becomes) {
                    (false, _) => plain,
                    (true, true) => gone,
                    (true, false) => found,
                };
                spans.push(Span::styled(shown(text), style));
            }
            Piece::Put(text) if keeps && !text.is_empty() => {
                spans.push(Span::raw(" "));
                spans.push(Span::styled(shown(text), new));
            }
            Piece::Put(_) => {}
        }
        first = false;
    }
    spans
}

/// The picked line where it stands in its file, under a rule that names the file.
fn preview(pane: &mut SearchPane, area: Rect, theme: &Theme) -> Option<Vec<Line<'static>>> {
    let (file, hit) = pane.picked()?;
    let (path, line) = (file.path.clone(), hit.line);
    let ranges: Vec<(usize, usize)> = (hit.ranges.iter())
        .map(|range| (range.at.saturating_sub(hit.at), range.cut))
        .collect();
    let shown = hit.text.clone();
    let width = usize::from(area.width);
    let head = yi_tui::wrap::fit(
        Line::styled(format!("─ {path} "), theme.muted_style()),
        width,
    );
    let mut rule = Line::from(
        head.spans
            .into_iter()
            .map(|span| span.style(theme.muted_style()))
            .collect::<Vec<_>>(),
    );
    rule.push_span(Span::styled(
        "─".repeat(width.saturating_sub(rule.width())),
        theme.dim_style(),
    ));
    let mut out = vec![rule];
    let looked = pane.looked.as_mut().filter(|looked| looked.path == path);
    if let Some(editor) = looked.and_then(|looked| looked.text.as_mut()) {
        let row = line.saturating_sub(1);
        let last = editor
            .text
            .lines()
            .len()
            .saturating_sub(usize::from(AROUND));
        editor.scroll_top = row
            .saturating_sub(usize::from(AROUND).saturating_sub(2))
            .min(last);
        let rows = crate::editor_view::body(
            editor,
            Rect {
                height: AROUND,
                ..area
            },
            theme,
        );
        let whole = editor.text.lines().get(row).cloned().unwrap_or_default();
        let from = whole.find(&shown).unwrap_or(0);
        // A line can hold thousands of matches, and only those on the pane are painted.
        let edge = whole
            .char_indices()
            .nth(width)
            .map_or(whole.len(), |(at, _)| at);
        for (at, mut line) in rows.into_iter().enumerate() {
            if at == row.saturating_sub(editor.scroll_top) {
                for (start, cut) in &ranges {
                    let start = from.saturating_add(*start);
                    if start >= edge {
                        break;
                    }
                    let chars =
                        |to: usize| Some(expand_tabs_at(whole.get(..to)?, 0).chars().count());
                    if let (Some(start), Some(end)) =
                        (chars(start), chars(start.saturating_add(*cut).min(edge)))
                    {
                        line = marked(line, start, end, theme);
                    }
                }
                line = picked_row(yi_tui::wrap::fit(line, width), width, theme);
            }
            out.push(line);
        }
    }
    out.resize(usize::from(AROUND).saturating_add(1), Line::default());
    Some(out)
}

/// The row the cursor is on, its ground across the pane. Ink the colour of the ground, as a
/// 16-colour terminal has for punctuation, is drawn as plain text.
pub(crate) fn picked_row(mut line: Line<'static>, width: usize, theme: &Theme) -> Line<'static> {
    let ground = theme.selection_bg();
    for span in &mut line.spans {
        if span.style.fg == Some(ground) {
            span.style = span.style.fg(theme.text);
        }
    }
    line.push_span(" ".repeat(width.saturating_sub(line.width())));
    line.patch_style(Style::default().bg(ground))
}

/// Characters `from..to` of a file row's text painted as a match; the first two spans are its gutter.
fn marked(mut line: Line<'static>, from: usize, to: usize, theme: &Theme) -> Line<'static> {
    let paint = Style::default()
        .fg(theme.warning)
        .add_modifier(Modifier::REVERSED);
    let text = line.spans.split_off(line.spans.len().min(2));
    let mut at = 0_usize;
    for span in text {
        let chars = span.content.chars().count();
        let cut = |skip: usize, take: usize| {
            span.content
                .chars()
                .skip(skip)
                .take(take)
                .collect::<String>()
        };
        let start = from.saturating_sub(at).min(chars);
        let end = to.saturating_sub(at).min(chars).max(start);
        for (text, style) in [
            (cut(0, start), span.style),
            (cut(start, end.saturating_sub(start)), paint),
            (cut(end, chars), span.style),
        ] {
            if !text.is_empty() {
                line.push_span(Span::styled(text, style));
            }
        }
        at = at.saturating_add(chars);
    }
    line
}

/// What is chosen, what the last change did, and the keys that act on it.
fn foot(pane: &SearchPane, width: usize, theme: &Theme, cmd: bool) -> Vec<Line<'static>> {
    let finder = &pane.finder;
    let mut out = Vec::new();
    let found = finder.found();
    if finder.changing() {
        out.push(Line::styled("Replacing…", theme.muted_style()));
    } else if let Some(said) = finder.said() {
        let style = match said.failed {
            true => Style::default().fg(theme.warning),
            false => Style::default().fg(theme.success),
        };
        let mut line = Line::from(Span::styled(said.text.clone(), style));
        if finder.can_undo() {
            // The letter is the list's; in a field it is typed.
            let key = if pane.at == Stop::List { "u" } else { "↓ u" };
            line.push_span(Span::styled(format!("  {key}"), theme.accent));
            line.push_span(Span::styled(" undo", theme.muted_style()));
        }
        out.extend(yi_tui::wrap::wrap_line(&line, width.max(1), ""));
    }
    if found.matches > 0 {
        let chosen = finder.chosen();
        let bold = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
        let files = plural(chosen.files, "file");
        out.push(Line::from(vec![
            Span::styled(
                format!("{} of {} chosen", chosen.matches, found.matches),
                bold,
            ),
            Span::styled(format!(" · {} {files}", chosen.files), theme.muted_style()),
        ]));
    }
    let send = if cmd { "⌘↵" } else { "ctrl+↵" };
    let send = if pane.at == Stop::List && !cmd {
        "r"
    } else {
        send
    };
    let replace = finder
        .replaces()
        .map(|count| format!("replace {}", count.matches));
    let mut keys = Vec::new();
    if pane.at == Stop::List && found.matches > 0 {
        keys.extend([("space", "keep or drop"), ("↵", "open")]);
    } else if found.matches > 0 {
        keys.push(("↓", "to the lines"));
    }
    keys.extend(replace.as_deref().map(|what| (send, what)));
    if pane.at == Stop::List && found.matches > 0 && !finder.old() {
        keys.push(("@", "add to chat"));
    }
    keys.push(("tab", "fields"));
    out.extend(crate::editor_view::hints(&keys, width, theme));
    let mut rows = vec![Line::styled("─".repeat(width), theme.dim_style())];
    rows.extend(out);
    rows
}

/// Each field, switch, tick and line the panes on screen drew is a control.
pub(crate) fn offer(app: &mut crate::app::App) {
    let mut found = Vec::new();
    for id in crate::hit::drawn(app) {
        let content = app.state.panes.get(&id).map(|pane| &pane.content);
        if let Some(crate::model::PaneContent::Search(pane)) = content {
            found.extend(
                (pane.drawn.iter()).map(|(rect, spot)| (*rect, crate::hit::Hit::Finder(id, *spot))),
            );
        }
    }
    crate::hit::offer(app, found);
}

#[cfg(test)]
mod tests {
    use super::*;
    use yi_tui::colors::ColorTier;
    use yi_types::edits::EditsResult;
    use yi_types::search::{SearchAfter, SearchRange, SearchResult};

    /// Dies with a character of the picked row drawn in the colour of its ground: `x = é` read as
    /// `x   é` where 16 colours are all there are.
    #[test]
    fn no_ink_on_the_picked_row_is_the_colour_of_its_ground() {
        for tier in [ColorTier::Ansi16, ColorTier::Ansi256, ColorTier::TrueColor] {
            let theme = Theme::new(tier, true);
            let ink = |said: &'static str, ink| Span::styled(said, Style::default().fg(ink));
            let code = vec![
                ink("x", theme.text),
                ink(" = ", theme.muted),
                ink("é;", theme.dim),
            ];
            let row = picked_row(Line::from(code), 12, &theme);
            assert_eq!(row.width(), 12);
            assert_eq!(row.style.bg, Some(theme.selection_bg()));
            for span in &row.spans {
                assert_ne!(span.style.fg, row.style.bg, "{:?}", span.content);
            }
        }
    }

    /// `files` of ten matches each, a line of `all` characters cut to 400 where it is longer.
    fn page(files: std::ops::Range<usize>, all: usize) -> SearchResult {
        let hit = |line: usize| {
            SearchHit {
            line,
            at: line * 2_000,
            text: format!("{:<400}", "let upload = LIMIT.min(self.最大);"),
            ranges: vec![SearchRange {
                at: line * 2_000 + 13,
                cut: 5,
                put: None,
            }],
            cut: (all > 400).then(|| {
                format!("[… 400 of {all} characters shown (SEARCH_LINE 400); open the file for the rest]")
            }),
        }
        };
        let file = |at: usize| SearchFile {
            path: format!("src/module_{at}.rs"),
            hits: (1..=10).map(hit).collect(),
            ..SearchFile::default()
        };
        SearchResult {
            files: files.map(file).collect(),
            ..SearchResult::default()
        }
    }

    fn answer(pane: &mut SearchPane, page: SearchResult) -> Result<(), &'static str> {
        let (ask, _) = pane.finder.ask("s").ok_or("a search")?;
        pane.finder.answered(ask, Ok(page));
        Ok(())
    }

    fn typed(pane: &mut SearchPane, words: &str) {
        let query = words.to_owned();
        pane.finder.want(Query {
            query,
            ..Query::default()
        });
    }

    fn empty() -> SearchPane {
        SearchPane::new(1, SessionId("s".into()), "/repo".to_owned())
    }

    fn drawn(pane: &mut SearchPane, width: u16) -> Drawn {
        let theme = Theme::new(ColorTier::TrueColor, true);
        view(pane, Rect::new(0, 0, width, 60), &theme, true)
    }

    /// Dies with every cut line of a full answer wrapped again for each draw: 40 ms a frame in the
    /// binary that ships.
    #[test]
    fn five_thousand_cut_lines_are_drawn_as_fast_as_whole_ones() -> Result<(), &'static str> {
        let frame = |all: usize| -> Result<Duration, &'static str> {
            let mut pane = empty();
            typed(&mut pane, "LIMIT");
            answer(&mut pane, page(0..500, all))?;
            drawn(&mut pane, 100);
            let one = |_| {
                let began = Instant::now();
                pane.look();
                drawn(&mut pane, 100);
                began.elapsed()
            };
            (0..5).map(one).min().ok_or("a frame")
        };
        // Held to the same answer with no line cut, so a busy machine slows both.
        let (whole, cut) = (frame(400)?, frame(1_260)?);
        assert!(cut < whole * 4, "{cut:?} for a frame, and {whole:?} whole");
        Ok(())
    }

    /// Dies with Add to chat offered for lines that read as they did before a change was made.
    #[test]
    fn lines_are_offered_to_the_chat_once_they_are_found_again() -> Result<(), &'static str> {
        let offers = |pane: &mut SearchPane| {
            let lines = drawn(pane, 100).1;
            lines.iter().any(|line| line.to_string().contains("@ add"))
        };
        let mut pane = empty();
        pane.finder.want(Query {
            query: "LIMIT".to_owned(),
            replace: Some("é".to_owned()),
            ..Query::default()
        });
        pane.pick(1);
        answer(&mut pane, page(0..1, 40))?;
        assert!(offers(&mut pane));
        pane.finder.replace("s").ok_or("a replace")?;
        pane.finder.changed(Ok(EditsResult::default()));
        assert!(!offers(&mut pane));
        answer(&mut pane, page(0..1, 40))?;
        assert!(offers(&mut pane));
        Ok(())
    }

    /// Dies with rows of an older answer or another width drawn, or picked from, after either
    /// changed.
    #[test]
    fn the_rows_are_those_of_the_answer_and_the_width_on_screen() -> Result<(), &'static str> {
        let same = |pane: &mut SearchPane, width: u16, when: &str| {
            let mut fresh = empty();
            fresh.finder = pane.finder.clone();
            drawn(&mut fresh, width);
            // A key can land between an answer and the draw of it.
            assert_eq!(pane.picked(), fresh.picked(), "picked {when}");
            assert_eq!(drawn(pane, width), drawn(&mut fresh, width), "{when}");
        };
        let mut pane = empty();
        typed(&mut pane, "LIMIT");
        let next = Some(SearchAfter::default());
        answer(
            &mut pane,
            SearchResult {
                next,
                ..page(0..1, 1_260)
            },
        )?;
        same(&mut pane, 100, "at first");
        same(&mut pane, 40, "narrower");
        let cut = vec!["[… 1 file not UTF-8 text]".to_owned()];
        answer(
            &mut pane,
            SearchResult {
                cut,
                ..page(1..2, 1_260)
            },
        )?;
        same(&mut pane, 40, "after another page");
        pane.finder.again();
        answer(&mut pane, page(2..4, 400))?;
        same(&mut pane, 40, "searched again");
        pane.finder.again();
        answer(&mut pane, page(4..7, 1_260))?;
        same(&mut pane, 40, "searched again, with more found");
        typed(&mut pane, "");
        same(&mut pane, 40, "with nothing typed");
        assert_eq!(pane.picked(), None);
        Ok(())
    }
}
