use pulldown_cmark::{Event, Options, Parser, Tag};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::colors::{DiffRowKind, DiffRowStyle, Theme};
use crate::highlight::{self, Lang};
use crate::transcript::show_controls;

/// Invariant: the gutter never narrows below three digits. Sized from the widest number,
/// crossing line 100 would re-pad rows already in native scrollback, which cannot be rewritten.
const GUTTER_MIN: usize = 3;
const INDENT: &str = "    ";
const SEPARATOR: &str = "⋮";
const SAFETY_ROWS: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffBudget {
    pub hunks: usize,
    pub rows: usize,
}

impl DiffBudget {
    /// Collapsed limits: enough of a refactor to see its shape.
    pub const NORMAL: Self = Self { hunks: 8, rows: 40 };
    pub const FULL: Self = Self {
        hunks: usize::MAX,
        rows: SAFETY_ROWS,
    };
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    kind: DiffRowKind,
    number: u64,
    text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Hunk {
    rows: Vec<Row>,
    /// Invariant: only a hunk read from line one knows which of its rows sit in a fence.
    top: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileDiff {
    path: String,
    hunks: Vec<Hunk>,
}

/// A hunk header's `-old,n +new,m`. Absent counts default to one, which is what
/// a single-line range omits.
fn hunk_starts(header: &str) -> Option<(u64, u64)> {
    let body = header.strip_prefix("@@ ")?;
    let mut parts = body.split(' ');
    let old = parts.next()?.strip_prefix('-')?;
    let new = parts.next()?.strip_prefix('+')?;
    let start =
        |span: &str| -> Option<u64> { span.split(',').next().and_then(|n| n.parse::<u64>().ok()) };
    Some((start(old)?, start(new)?))
}

fn parse(patch: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let (mut old_no, mut new_no) = (0_u64, 0_u64);
    for line in patch.lines() {
        if let Some(path) = line.strip_prefix("+++ ") {
            files.push(FileDiff {
                path: show_controls(path.strip_prefix("b/").unwrap_or(path)),
                hunks: Vec::new(),
            });
            continue;
        }
        if line.starts_with("--- ") || line.starts_with('\\') {
            continue;
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        if line.starts_with("@@") {
            if let Some((old, new)) = hunk_starts(line) {
                old_no = old;
                new_no = new;
                file.hunks.push(Hunk {
                    rows: Vec::new(),
                    top: old <= 1 && new <= 1,
                });
            }
            continue;
        }
        let Some(hunk) = file.hunks.last_mut() else {
            continue;
        };
        // A deletion is numbered in the file it left, everything else in the
        // file that results — the only numbering under which both columns read.
        let (kind, number) = match line.as_bytes().first() {
            Some(b'+') => (DiffRowKind::Added, new_no),
            Some(b'-') => (DiffRowKind::Removed, old_no),
            _ => (DiffRowKind::Context, new_no),
        };
        match kind {
            DiffRowKind::Added => new_no = new_no.saturating_add(1),
            DiffRowKind::Removed => old_no = old_no.saturating_add(1),
            DiffRowKind::Context => {
                old_no = old_no.saturating_add(1);
                new_no = new_no.saturating_add(1);
            }
        }
        hunk.rows.push(Row {
            kind,
            number,
            text: show_controls(line.get(1..).unwrap_or_default()),
        });
    }
    files.retain(|file| !file.hunks.is_empty());
    files
}

struct Budgeted {
    files: Vec<FileDiff>,
    dropped_hunks: usize,
    dropped_rows: usize,
}

fn row_count(files: &[FileDiff]) -> usize {
    files
        .iter()
        .flat_map(|file| file.hunks.iter())
        .map(|hunk| hunk.rows.len())
        .sum()
}

fn hunk_count(files: &[FileDiff]) -> usize {
    files.iter().map(|file| file.hunks.len()).sum()
}

/// Later hunks are kept or dropped whole and the tail goes first; the first hunk always stays,
/// cut to the budget when it alone is past it. The footer names what went.
fn budgeted(files: Vec<FileDiff>, budget: DiffBudget) -> Budgeted {
    let (total_hunks, total_rows) = (hunk_count(&files), row_count(&files));
    let (mut hunks, mut rows) = (0_usize, 0_usize);
    let mut kept: Vec<FileDiff> = Vec::new();
    for file in files {
        let mut room = Vec::new();
        for mut hunk in file.hunks {
            // Incident: a written file is one hunk, so a 55-line write drew 83 rows where any
            // other result stops at its budget; the first hunk now stops there too.
            if hunks == 0 {
                hunk.rows.truncate(budget.rows.max(1));
            }
            let next = rows.saturating_add(hunk.rows.len());
            if hunks >= budget.hunks || (next > budget.rows && hunks > 0) {
                break;
            }
            hunks = hunks.saturating_add(1);
            rows = next;
            room.push(hunk);
        }
        if !room.is_empty() {
            kept.push(FileDiff {
                path: file.path,
                hunks: room,
            });
        }
    }
    Budgeted {
        dropped_hunks: total_hunks.saturating_sub(hunks),
        dropped_rows: total_rows.saturating_sub(rows),
        files: kept,
    }
}

/// Tokens keep their trailing spaces, so a rebuilt line is byte-identical.
fn tokens(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0_usize;
    let mut index = 0_usize;
    while index < bytes.len() {
        let boundary = bytes.get(index) == Some(&b' ');
        if boundary && bytes.get(index.saturating_add(1)) != Some(&b' ') {
            if let Some(token) = text.get(start..=index) {
                out.push(token);
            }
            start = index.saturating_add(1);
        }
        index = index.saturating_add(1);
    }
    if let Some(rest) = text.get(start..)
        && !rest.is_empty()
    {
        out.push(rest);
    }
    out
}

/// The span of `text` that differs from `other`, as a byte range. Indentation is excluded:
/// highlighting the leading whitespace of a changed line marks the one thing unchanged.
fn changed_span(text: &str, other: &str) -> Option<(usize, usize)> {
    let (mine, theirs) = (tokens(text), tokens(other));
    let (head, tail) = yi_types::diff::changed_edges(&mine, &theirs);
    if head.saturating_add(tail) >= mine.len() {
        return None;
    }
    let start: usize = mine.iter().take(head).map(|token| token.len()).sum();
    let end: usize = mine
        .iter()
        .take(mine.len().saturating_sub(tail))
        .map(|token| token.len())
        .sum();
    let indent = text.len().saturating_sub(text.trim_start().len());
    Some((start.max(indent), end.max(start.max(indent))))
}

/// Split on display width, never on words: a diff row wraps by column, and a
/// word-wrapped one loses the alignment that makes two versions comparable.
fn split_width(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![text.to_owned()];
    }
    let mut out = Vec::new();
    let mut current = String::new();
    let mut used = 0_usize;
    for ch in text.chars() {
        let w = UnicodeWidthStr::width(ch.to_string().as_str());
        if used.saturating_add(w) > width && !current.is_empty() {
            out.push(std::mem::take(&mut current));
            used = 0;
        }
        current.push(ch);
        used = used.saturating_add(w);
    }
    if out.is_empty() || !current.is_empty() {
        out.push(current);
    }
    out
}

fn pad(spans: &mut Vec<Span<'static>>, width: usize, style: &DiffRowStyle) {
    let Some(fill) = style.fill else { return };
    let used: usize = spans
        .iter()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .sum();
    spans.push(Span::styled(
        " ".repeat(width.saturating_sub(used)),
        Style::default().bg(fill),
    ));
}

fn sign_of(kind: DiffRowKind) -> char {
    match kind {
        DiffRowKind::Added => '+',
        DiffRowKind::Removed => '-',
        DiffRowKind::Context => ' ',
    }
}

/// The row less its chrome: indent + sign + number + `" │ "`.
fn content_width(gutter: usize, width: usize) -> usize {
    let chrome = INDENT
        .len()
        .saturating_add(1)
        .saturating_add(gutter)
        .saturating_add(3);
    width.saturating_sub(chrome).max(8)
}

/// The rows one line of a patch takes, and whether they are drawn as prose.
fn chunks(row: &Row, width: usize, theme: &Theme, prose: bool) -> (Vec<Line<'static>>, bool) {
    let drawn = prose.then(|| prose_lines(&row.text, width, theme));
    match drawn.filter(|lines| !lines.is_empty()) {
        Some(lines) => (lines, true),
        None => {
            let lines = split_width(&row.text, width).into_iter().map(Line::raw);
            (lines.collect(), false)
        }
    }
}

/// `rows` and `index` rather than the two decisions they imply: both the blank
/// number and the word emphasis are read off the neighbouring rows.
fn row_lines(
    rows: &[Row],
    index: usize,
    gutter_width: usize,
    width: usize,
    theme: &Theme,
    mut lang: Option<&mut Lang>,
    prose: bool,
) -> Vec<Line<'static>> {
    let Some(row) = rows.get(index) else {
        return Vec::new();
    };
    let emphasis = emphasis_for(rows, index);
    let style = theme.diff_row(row.kind);
    let gutter = if repeats_previous(rows, index) {
        " ".repeat(gutter_width)
    } else {
        format!("{:>width$}", row.number, width = gutter_width)
    };
    let mut out = Vec::new();
    let (chunks, markdown) = chunks(row, content_width(gutter_width, width), theme, prose);
    for (chunk_no, chunk) in chunks.into_iter().enumerate() {
        let first = chunk_no == 0;
        let mut spans = vec![
            Span::raw(INDENT.to_owned()),
            Span::styled(
                if first {
                    sign_of(row.kind).to_string()
                } else {
                    " ".to_owned()
                },
                style.sign,
            ),
            Span::styled(
                if first {
                    gutter.clone()
                } else {
                    " ".repeat(gutter_width)
                },
                style.gutter,
            ),
            Span::styled(" │ ".to_owned(), style.gutter),
        ];
        if markdown {
            let base = if row.kind == DiffRowKind::Removed {
                style.content.add_modifier(Modifier::DIM)
            } else {
                style.content
            };
            // The row's own colour wins, so polarity still reads where no fill is drawn.
            spans.extend(
                (chunk.spans.into_iter())
                    .map(|span| Span::styled(span.content, span.style.patch(base))),
            );
        } else {
            let chunk = chunk.to_string();
            match (emphasis.filter(|_| first), lang.as_deref_mut()) {
                (Some((start, end)), _) => {
                    spans.extend(emphasized(&row.text, &chunk, start, end, &style));
                }
                // A deletion keeps its syntax colours dimmed, so the polarity still
                // reads when both sides are highlighted.
                (None, Some(lang)) => {
                    let base = if row.kind == DiffRowKind::Removed {
                        style.content.add_modifier(Modifier::DIM)
                    } else {
                        style.content
                    };
                    spans.extend(highlight::spans(&chunk, lang, theme, base));
                }
                (None, None) => spans.push(Span::styled(chunk, style.content)),
            }
        }
        pad(&mut spans, width, &style);
        out.push(Line::from(spans));
    }
    out
}

/// A markdown row drawn as the chat draws it, less a heading's rule and the blank rows around
/// it; an indented row's meaning (nesting, continuation, code) is its neighbours', so it stays.
fn prose_lines(text: &str, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    if text.starts_with(char::is_whitespace) {
        return Vec::new();
    }
    crate::markdown::render(text, width, theme)
        .into_iter()
        .filter(|line| {
            let shown = line.to_string();
            !shown.trim().is_empty() && !shown.trim().chars().all(|ch| ch == '━')
        })
        .collect()
}

/// The range is over the whole row, so a wrapped row carries it on the first
/// chunk — where a one-for-one replacement's difference is.
fn emphasized(
    text: &str,
    chunk: &str,
    start: usize,
    end: usize,
    style: &DiffRowStyle,
) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let limit = chunk.len();
    let (start, end) = (start.min(limit), end.min(limit));
    for (range, mark) in [(0..start, false), (start..end, true), (end..limit, false)] {
        let Some(part) = text.get(range) else {
            continue;
        };
        if part.is_empty() {
            continue;
        }
        let style = if mark {
            style.content.add_modifier(Modifier::REVERSED)
        } else {
            style.content
        };
        out.push(Span::styled(part.to_owned(), style));
    }
    out
}

/// A `-N` answered by `+N`, or an addition answered by the context line it
/// pushed down, repeats a number the eye already read.
fn repeats_previous(rows: &[Row], index: usize) -> bool {
    let Some(row) = rows.get(index) else {
        return false;
    };
    let Some(previous) = index.checked_sub(1).and_then(|i| rows.get(i)) else {
        return false;
    };
    if previous.number != row.number {
        return false;
    }
    matches!(
        (previous.kind, row.kind),
        (DiffRowKind::Removed, DiffRowKind::Added) | (DiffRowKind::Added, DiffRowKind::Context)
    )
}

/// A removal run and an addition run of one line each is a replacement, so the
/// changed tokens are marked; longer runs are a rewrite, where marking is noise.
fn emphasis_for(rows: &[Row], index: usize) -> Option<(usize, usize)> {
    let row = rows.get(index)?;
    if row.kind != DiffRowKind::Added {
        return None;
    }
    let previous = index.checked_sub(1).and_then(|i| rows.get(i))?;
    if previous.kind != DiffRowKind::Removed {
        return None;
    }
    let before_run = index
        .checked_sub(2)
        .and_then(|i| rows.get(i))
        .is_some_and(|r| r.kind == DiffRowKind::Removed);
    let after_run = rows
        .get(index.saturating_add(1))
        .is_some_and(|r| r.kind == DiffRowKind::Added);
    if before_run || after_run {
        return None;
    }
    changed_span(&row.text, &previous.text)
}

fn widest(files: &[FileDiff]) -> usize {
    let max = files
        .iter()
        .flat_map(|file| file.hunks.iter())
        .flat_map(|hunk| hunk.rows.iter())
        .map(|row| row.number)
        .max()
        .unwrap_or(0);
    max.to_string().len().max(GUTTER_MIN)
}

/// Rows of a markdown hunk kept as source: a fence, a table, html, front matter or a two-row
/// heading, whose one row alone renders as something it is not. Each side parses as its own file.
fn markdown_raw(rows: &[Row]) -> Vec<bool> {
    let mut raw = vec![false; rows.len()];
    for skipped in [DiffRowKind::Added, DiffRowKind::Removed] {
        let (mut source, mut starts, mut kept) = (String::new(), Vec::new(), Vec::new());
        for (index, row) in rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.kind != skipped)
        {
            kept.push(index);
            starts.push(source.len());
            source.push_str(&row.text);
            source.push('\n');
        }
        let options = Options::ENABLE_TABLES | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
        for (event, range) in Parser::new_ext(&source, options).into_offset_iter() {
            let line = crate::markdown::line_start(&source, range.start);
            let first = starts.partition_point(|start| *start < line);
            let end = starts.partition_point(|start| *start < range.end);
            let whole = match event {
                Event::Start(Tag::Heading { .. }) => end.saturating_sub(first) > 1,
                Event::Start(
                    Tag::CodeBlock(_) | Tag::Table(_) | Tag::HtmlBlock | Tag::MetadataBlock(_),
                ) => true,
                _ => false,
            };
            if !whole {
                continue;
            }
            for &index in kept.get(first..end).unwrap_or_default() {
                if let Some(slot) = raw.get_mut(index) {
                    *slot = true;
                }
            }
        }
    }
    raw
}

/// The rows of `hunk` that are drawn as prose, by their place; none in a file that is not.
fn prose_rows(file: &FileDiff, hunk: &Hunk) -> Vec<bool> {
    let path = file.path.to_ascii_lowercase();
    if !hunk.top || !(path.ends_with(".md") || path.ends_with(".markdown")) {
        return Vec::new();
    }
    let raw = markdown_raw(&hunk.rows);
    raw.into_iter().map(|raw| !raw).collect()
}

/// How many rows [`render`] gives each line of a one-hunk patch, with none of them drawn.
pub fn heights(patch: &str, width: usize, theme: &Theme) -> Vec<usize> {
    let parsed = parse(patch);
    let wide = content_width(widest(&parsed), width);
    let hunks = parsed
        .iter()
        .flat_map(|file| file.hunks.iter().map(move |hunk| (file, hunk)));
    let of = |(file, hunk): (&FileDiff, &Hunk)| -> Vec<usize> {
        let prose = prose_rows(file, hunk);
        let rows = hunk.rows.iter().enumerate();
        rows.map(|(at, row)| {
            chunks(row, wide, theme, prose.get(at) == Some(&true))
                .0
                .len()
        })
        .collect()
    };
    hunks.flat_map(of).collect()
}

/// Renders a unified patch as transcript rows. `budget` decides how much of a
/// long change survives; the footer names what it dropped.
pub fn render(patch: &str, width: usize, theme: &Theme, budget: DiffBudget) -> Vec<Line<'static>> {
    let parsed = parse(patch);
    if parsed.is_empty() {
        return Vec::new();
    }
    let named = parsed.len() > 1;
    let gutter_width = widest(&parsed);
    let cut = budgeted(parsed, budget);
    let mut out = Vec::new();
    for file in &cut.files {
        let mut lang = highlight::lang_for(&file.path);
        if named {
            out.push(Line::from(Span::styled(
                format!("{INDENT}{}", file.path),
                theme.muted_style(),
            )));
        }
        for (index, hunk) in file.hunks.iter().enumerate() {
            if index > 0 {
                out.push(Line::from(Span::styled(
                    format!("{INDENT} {:>width$} {SEPARATOR}", "", width = gutter_width),
                    theme.dim_style(),
                )));
            }
            let prose = prose_rows(file, hunk);
            for position in 0..hunk.rows.len() {
                out.extend(row_lines(
                    &hunk.rows,
                    position,
                    gutter_width,
                    width,
                    theme,
                    lang.as_mut(),
                    prose.get(position) == Some(&true),
                ));
            }
        }
    }
    if cut.dropped_rows > 0 {
        let lines = crate::cell::count_label(cut.dropped_rows, "more line");
        let said = match cut.dropped_hunks {
            0 => format!("{INDENT}… {lines} · ctrl+o"),
            hunks => format!(
                "{INDENT}… {}, {lines} · ctrl+o",
                crate::cell::count_label(hunks, "more hunk")
            ),
        };
        out.push(Line::from(Span::styled(said, theme.dim_style())));
    }
    out
}
