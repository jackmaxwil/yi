use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::colors::Theme;
use crate::highlight::{self, Lang};

type CachedCommand = (String, String, u64, Style, Vec<Span<'static>>);

/// What a painted card was made from: the palette, how many rows it holds, and whether it runs.
type PaintedKey = (u64, usize, bool);

#[derive(Default)]
pub(crate) struct CommandCache {
    pub(crate) summary: Option<CachedCommand>,
    printed: Option<(String, Option<Lang>)>,
    painted: Option<(PaintedKey, Vec<Line<'static>>)>,
}

impl CommandCache {
    /// The rows already painted for this key, cloned out so the frame reads them for the cost of a
    /// copy; the body cost of a card is a syntect parse of every row it holds.
    pub(crate) fn painted(&self, key: PaintedKey) -> Option<Vec<Line<'static>>> {
        let (seen, rows) = self.painted.as_ref()?;
        (*seen == key).then(|| rows.clone())
    }

    pub(crate) fn keep_painted(&mut self, key: PaintedKey, rows: Vec<Line<'static>>) {
        self.painted = Some((key, rows));
    }
}

impl CommandCache {
    pub(crate) fn printed(&mut self, name: &str, subject: &str, theme: &Theme) -> Option<&Lang> {
        if name != "bash" || !theme.result_color {
            return None;
        }
        let command = subject.strip_prefix("$ ").unwrap_or(subject);
        if self.printed.as_ref().is_none_or(|(old, _)| old != command) {
            self.printed = Some((command.to_owned(), printed(command)));
        }
        self.printed.as_ref().and_then(|(_, lang)| lang.as_ref())
    }
}

/// `show_controls` stores ESC as its control picture, so colour codes stay inert until decoded.
const ESC: char = '\u{241b}';
const BEL: char = '\u{2407}';

/// Invariant: a break in the shown text (a gap, an elision, a clipped row, a parse error)
/// restarts the parse from the grammar's first state, so a wrong colour ends at the next break.
pub struct Painter {
    pristine: Option<Lang>,
    live: Option<Lang>,
    /// True where the rows are a program's output rather than a file's.
    output: bool,
    grey: bool,
}

impl Painter {
    pub fn new(lang: Option<Lang>) -> Self {
        Self {
            live: lang.clone(),
            pristine: lang,
            output: false,
            grey: false,
        }
    }

    pub fn card(lang: Option<Lang>, theme: &Theme, output: bool) -> Self {
        Self {
            output,
            grey: !theme.result_color,
            ..Self::new(lang.filter(|_| theme.result_color))
        }
    }

    pub fn restart(&mut self) {
        self.live.clone_from(&self.pristine);
    }

    fn plain(&self, row: &str, theme: &Theme, base: Style) -> Vec<Span<'static>> {
        if self.grey {
            grey(row, base)
        } else {
            text_spans(row, theme, base)
        }
    }

    pub fn row(&mut self, row: &str, theme: &Theme, base: Style) -> Vec<Span<'static>> {
        if self.live.is_some() {
            crate::metrics::grammar_row();
        } else {
            crate::metrics::prose_row();
        }
        if self.grey {
            return grey(row, base);
        }
        if row.starts_with('\u{2026}') || row.contains(ESC) {
            self.restart();
            return text_spans(row, theme, base);
        }
        let Some(lang) = self.live.as_mut() else {
            let lead = self.output.then(|| verdict(row, theme)).flatten();
            let (mut out, rest) = match lead {
                Some((word, rest)) => (vec![word], rest),
                None => (Vec::new(), row),
            };
            out.extend(text_spans(rest, theme, base));
            return out;
        };
        let spans = highlight::spans(row, lang, theme, base);
        if lang.poisoned() || row.ends_with('\u{2026}') {
            self.restart();
        }
        spans
    }
}

/// Invariant: a verdict is read at a row's first column and ends its word there, so the
/// "0 failed" of a passing summary and a file named `ok.txt` are not verdicts.
#[derive(Clone, Copy)]
enum Verdict {
    Bad,
    Warn,
    Good,
}

const VERDICTS: [(&str, Verdict); 11] = [
    ("error", Verdict::Bad),
    ("Error", Verdict::Bad),
    ("ERROR", Verdict::Bad),
    ("FAIL", Verdict::Bad),
    ("FAILED", Verdict::Bad),
    ("fatal", Verdict::Bad),
    ("warning", Verdict::Warn),
    ("Warning", Verdict::Warn),
    ("WARN", Verdict::Warn),
    ("ok", Verdict::Good),
    ("PASS", Verdict::Good),
];

fn verdict<'a>(row: &'a str, theme: &Theme) -> Option<(Span<'static>, &'a str)> {
    VERDICTS.iter().find_map(|(word, kind)| {
        let rest = row.strip_prefix(word)?;
        let ends = rest
            .chars()
            .next()
            .is_none_or(|next| ": [(\t".contains(next));
        let hue = match kind {
            Verdict::Bad => theme.error,
            Verdict::Warn => theme.warning,
            Verdict::Good => theme.success,
        };
        let style = Style::default().fg(hue).add_modifier(Modifier::BOLD);
        ends.then(|| (Span::styled(*word, style), rest))
    })
}

/// Invariant: a grey card holds no colour at all, its own or the program's, so the setting has
/// two sides and no mix. The owner: "if config off, grey, no highlights".
fn grey(row: &str, tone: Style) -> Vec<Span<'static>> {
    vec![Span::styled(strip_escapes(row), tone)]
}

fn file_lang(word: &str) -> Option<Lang> {
    let name = word.rsplit('/').next().unwrap_or(word);
    let known = name.contains('.') || highlight::named_grammar(name);
    known.then(|| highlight::lang_for(word)).flatten()
}

/// ponytail: one language per command, the one most of its printed files are written in; a
/// chain that prints two paints the fewer in the other's grammar. Per-stage output needs a marker.
pub(crate) fn printed(command: &str) -> Option<Lang> {
    let mut tally: Vec<(&str, usize)> = Vec::new();
    let chain = command.replace("&&", ";").replace("||", ";");
    for stage in chain.split([';', '\n']) {
        let mut words = stage.split('|').next().unwrap_or(stage).split_whitespace();
        let program = words.next().unwrap_or_default();
        // Incident: `sed -i` rewrites its file and prints nothing; read as a printer it painted
        // a gate's `FAIL` row in the grammar of the Markdown file the chain had edited.
        let rewrites = program == "sed" && words.clone().any(|word| word.starts_with("-i"));
        if !(yi_types::VIEW_VERBS.contains(&program)
            || ["nl", "bat", "egrep", "fgrep"].contains(&program))
            || rewrites
        {
            continue;
        }
        let explicit_pattern = words.clone().any(|word| {
            (word.starts_with("-e") || word.starts_with("-f")) && word.len() > 2
                || word.starts_with("--regexp=")
                || word.starts_with("--file=")
        });
        let mut skip_pattern =
            matches!(program, "grep" | "egrep" | "fgrep" | "rg") && !explicit_pattern;
        let mut quote: Option<char> = None;
        for word in words {
            // Invariant: a quoted span is one argument, so no word of `"see README.md"` is a file.
            if let Some(open) = quote {
                quote = (!word.ends_with(open)).then_some(open);
                continue;
            }
            if let Some(open) = word.chars().next().filter(|c| matches!(c, '"' | '\''))
                && (word.len() == 1 || !word.ends_with(open))
            {
                quote = Some(open);
                skip_pattern = false;
                continue;
            }
            if word.starts_with(['-', '<', '>']) {
                continue;
            }
            if skip_pattern {
                skip_pattern = false;
                continue;
            }
            let word = word.trim_matches(['"', '\'']);
            let kind = word.rsplit('.').next().unwrap_or(word);
            match tally.iter_mut().find(|(seen, _)| *seen == kind) {
                Some((_, count)) => *count = count.saturating_add(1),
                None if file_lang(word).is_some() => tally.push((kind, 1)),
                None => {}
            }
        }
    }
    let (kind, _) = tally.iter().rev().max_by_key(|(_, count)| *count)?;
    highlight::lang_for(kind)
}

/// A row a search printed into a shell result: `path:12:text`, `path-12-text`, or `12:text`
/// with one file searched. Gives where its text starts, whether it names a file, and the grammar.
fn shell_hit(raw: &str, printed: Option<&Lang>) -> Option<(usize, bool, Lang)> {
    let pathed = crate::rows::grep_row(raw)
        .map(|hit| (hit, true))
        .or_else(|| crate::rows::grep_context_row(raw).map(|hit| (hit, false)));
    if let Some(((path, _, text), hit)) = pathed {
        let lang = file_lang(path).filter(|_| !path.contains(char::is_whitespace))?;
        let column = crate::rows::numbered(text).filter(|_| hit);
        let text = column.map_or(text, |(_, rest)| rest);
        return Some((raw.len().saturating_sub(text.len()), true, lang));
    }
    let (_, text) = crate::rows::numbered(raw).or_else(|| crate::rows::context_numbered(raw))?;
    Some((
        raw.len().saturating_sub(text.len()),
        false,
        printed?.clone(),
    ))
}

/// A row Yi wrote into a result, `[grep answers this: ...]`: prose, so no grammar reads it.
fn noted(raw: &str) -> bool {
    let inner = raw
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'));
    inner.is_some_and(|inner| {
        inner.contains(' ') && inner.starts_with(|c: char| c.is_lowercase() || c == '\u{2026}')
    })
}

/// A result's grammar, read off the first twenty non-empty rows: a patch names itself, then JSON,
/// then a line only a grammar answers to.
pub fn sniff(rows: &[String]) -> Option<Lang> {
    let head: Vec<&str> = rows
        .iter()
        .map(|row| row.trim())
        .filter(|row| !row.is_empty())
        .take(20)
        .collect();
    let first = *head.first()?;
    let leads = ["diff --git", "--- a/", "+++ b/", "@@ "];
    if head
        .iter()
        .any(|row| leads.iter().any(|lead| row.starts_with(lead)))
    {
        return highlight::lang_for("diff");
    }
    let opens_array = first
        .strip_prefix('[')
        .is_some_and(|rest| rest.trim_start().starts_with(['{', '"']));
    let parses = || serde_json::from_str::<serde_json::Value>(&rows.join("\n")).is_ok();
    if first.starts_with('{') || opens_array || (first.starts_with('[') && parses()) {
        return highlight::lang_for("json");
    }
    highlight::lang_for_first_line(first).filter(|_| !first.starts_with("--- "))
}

pub fn text_spans(row: &str, theme: &Theme, base: Style) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    for (text, style) in decode(row, base) {
        if style == base {
            out.extend(crate::markdown::words::marked_words(&text, base, theme));
        } else {
            out.push(Span::styled(text, style));
        }
    }
    if out.is_empty() {
        out.push(Span::styled(String::new(), base));
    }
    out
}

pub fn strip_escapes(row: &str) -> String {
    decode(row, Style::default())
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

/// Invariant: a wrapped row's continuation is the caller's own lead width, so a row that
/// overflows stays inside its gutter instead of restarting under the card's rail.
pub fn paint_rows(
    rows: &[String],
    painter: &mut Painter,
    lead: Span<'static>,
    base: Style,
    width: usize,
    indent: &str,
    theme: &Theme,
) -> Vec<Line<'static>> {
    rows.iter()
        .flat_map(|row| {
            let mut spans = std::vec![lead.clone()];
            spans.extend(painter.row(row, theme, base));
            crate::wrap::wrap_line(&Line::from(spans), width, indent)
        })
        .collect()
}

/// Invariant: only SGR styles; any other CSI or OSC sequence, or one cut off by a clip, is dropped.
fn decode(row: &str, base: Style) -> Vec<(String, Style)> {
    let mut out: Vec<(String, Style)> = Vec::new();
    let mut style = base;
    let mut text = String::new();
    let mut chars = row.chars().peekable();
    while let Some(c) = chars.next() {
        if c != ESC {
            text.push(c);
            continue;
        }
        match chars.peek() {
            Some('[') => {
                chars.next();
                let mut params = String::new();
                let mut fin = None;
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        fin = Some(c);
                        break;
                    }
                    params.push(c);
                }
                if fin == Some('m') {
                    if !text.is_empty() {
                        out.push((std::mem::take(&mut text), style));
                    }
                    style = sgr(&params, style, base);
                }
            }
            Some(']') => {
                chars.next();
                while let Some(c) = chars.next() {
                    if c == BEL || (c == ESC && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            _ => {
                while chars.next_if(|c| (' '..='/').contains(c)).is_some() {}
                chars.next_if(|c| ('0'..='~').contains(c));
            }
        }
    }
    if !text.is_empty() {
        out.push((text, style));
    }
    out
}

fn sgr(params: &str, mut style: Style, base: Style) -> Style {
    let codes: Vec<u16> = params
        .split([';', ':'])
        .map(|code| match code {
            "" => 0,
            code => code.parse().unwrap_or(u16::MAX),
        })
        .collect();
    let mut codes = codes.iter().copied();
    while let Some(code) = codes.next() {
        style = match code {
            0 => base,
            1 => style.add_modifier(Modifier::BOLD),
            2 => style.add_modifier(Modifier::DIM),
            3 => style.add_modifier(Modifier::ITALIC),
            4 => style.add_modifier(Modifier::UNDERLINED),
            7 => style.add_modifier(Modifier::REVERSED),
            22 => style.remove_modifier(Modifier::BOLD | Modifier::DIM),
            23 => style.remove_modifier(Modifier::ITALIC),
            24 => style.remove_modifier(Modifier::UNDERLINED),
            27 => style.remove_modifier(Modifier::REVERSED),
            30..=37 => style.fg(indexed(code - 30)),
            90..=97 => style.fg(indexed(code - 82)),
            40..=47 => style.bg(indexed(code - 40)),
            100..=107 => style.bg(indexed(code - 92)),
            39 => Style {
                fg: base.fg,
                ..style
            },
            49 => Style {
                bg: base.bg,
                ..style
            },
            38 | 48 => {
                let color = match codes.next() {
                    Some(5) => codes.next().map(indexed),
                    Some(2) => match (codes.next(), codes.next(), codes.next()) {
                        (Some(r), Some(g), Some(b)) => Some(Color::Rgb(byte(r), byte(g), byte(b))),
                        _ => None,
                    },
                    _ => None,
                };
                match (code, color) {
                    (38, Some(color)) => style.fg(color),
                    (_, Some(color)) => style.bg(color),
                    _ => style,
                }
            }
            _ => style,
        };
    }
    style
}

fn byte(code: u16) -> u8 {
    u8::try_from(code).unwrap_or(u8::MAX)
}

fn indexed(code: u16) -> Color {
    Color::Indexed(byte(code))
}

/// What a row of a result is, decided once. The painter reads this and nothing else: a new row
/// shape is a variant here, not a branch in the loop.
enum Shape<'a> {
    Header(&'a str),
    Pathed {
        path: &'a str,
        number: &'a str,
        sep: char,
        text: &'a str,
    },
    Hit {
        at: usize,
        pathed: bool,
        lang: Lang,
    },
    Numbered {
        number: &'a str,
        sep: char,
        text: &'a str,
    },
    Break,
    Hidden,
    Note,
    Plain,
}

fn shape<'a>(
    raw: &'a str,
    anchored: bool,
    searchy: bool,
    shell: bool,
    printed: Option<&Lang>,
) -> Shape<'a> {
    if searchy && let Some(path) = header_path(raw) {
        return Shape::Header(path);
    }
    if searchy {
        if let Some((path, number, row)) = crate::rows::grep_row(raw) {
            return Shape::Pathed {
                path,
                number,
                sep: ':',
                text: row,
            };
        }
        if let Some((path, number, row)) = crate::rows::grep_context_row(raw) {
            return Shape::Pathed {
                path,
                number,
                sep: '-',
                text: row,
            };
        }
    }
    if shell && let Some((at, pathed, lang)) = shell_hit(raw, printed) {
        return Shape::Hit { at, pathed, lang };
    }
    let numbered = crate::rows::numbered(raw)
        .map(|(number, row)| (number, ':', row))
        .or_else(|| {
            searchy
                .then(|| crate::rows::context_numbered(raw))
                .flatten()
                .map(|(number, row)| (number, '-', row))
        })
        .filter(|_| anchored || searchy);
    if let Some((number, sep, text)) = numbered {
        return Shape::Numbered { number, sep, text };
    }
    if raw.starts_with('\u{2026}') || raw == "--" {
        return Shape::Break;
    }
    if anchored {
        return Shape::Hidden;
    }
    if noted(raw) || (searchy && raw.trim() == "--") {
        return Shape::Note;
    }
    Shape::Plain
}

pub(crate) fn body(
    name: &str,
    subject: &str,
    preview: &[String],
    running: bool,
    theme: &Theme,
    printed: Option<&Lang>,
    cwd: &str,
) -> Vec<Line<'static>> {
    let dim = theme.dim_style();
    let text = theme.tool_text();
    let searchy = name == "grep";
    let anchored = matches!(name, "read" | "edit");
    let streamed = running && matches!(name, "write" | "ipython");
    let shell = name == "bash" && theme.result_color;
    let lang = match name {
        "ipython" if streamed => highlight::lang_for("py"),
        _ if anchored || streamed => highlight::lang_for(subject)
            .filter(|_| !subject.is_empty())
            .or_else(|| sniff(&bodies(preview))),
        _ if theme.result_color => printed.cloned().or_else(|| sniff(preview)),
        _ => None,
    };
    let mut painter = Painter::card(lang, theme, !anchored && !searchy);
    let mut next: Option<u64> = None;
    let mut out = Vec::new();
    let mut file: Option<&str> = None;
    let open = |path: &str, out: &mut Vec<Line<'static>>, painter: &mut Painter| {
        let full = yi_types::path::absolute(path, cwd);
        out.push(Line::from(painter.plain(full.as_str(), theme, dim)));
        *painter = Painter::card(highlight::lang_for(full.as_str()), theme, false);
    };
    for raw in preview {
        // Incident: grep marks a hit `:` and the lines around it `-`, so a gutter that drops
        // the separator paints a block of rows the matched line cannot be found in.
        let marker = |number: &str, sep: char| {
            let sep = if sep == ':' { ' ' } else { sep };
            Span::styled(format!("{number:>4}{sep}"), dim)
        };
        match shape(raw, anchored, searchy, shell, printed) {
            Shape::Header(path) => {
                open(path, &mut out, &mut painter);
                next = None;
            }
            Shape::Pathed {
                path,
                number,
                sep,
                text: row,
            } => {
                if file != Some(path) {
                    open(path, &mut out, &mut painter);
                    file = Some(path);
                }
                painter.restart();
                let mut spans = vec![marker(number, sep)];
                spans.extend(painter.row(row, theme, text));
                out.push(Line::from(spans));
            }
            Shape::Hit {
                at,
                pathed,
                mut lang,
            } => {
                painter.restart();
                let Some((head, row)) = raw.split_at_checked(at) else {
                    continue;
                };
                let cut = head.len().saturating_sub(1);
                let (location, sep) = head.split_at_checked(cut).unwrap_or((head, ""));
                let mut spans = match pathed {
                    true => vec![
                        Span::styled(location.to_owned(), text.fg(theme.cyan)),
                        Span::styled(sep.to_owned(), dim),
                    ],
                    false => vec![Span::styled(head.to_owned(), dim)],
                };
                spans.extend(highlight::spans(row, &mut lang, theme, text));
                out.push(Line::from(spans));
            }
            Shape::Numbered {
                number,
                sep,
                text: row,
            } => {
                let at = number.parse::<u64>().ok();
                if at.is_none() || at != next {
                    painter.restart();
                }
                next = at.map(|at| at.saturating_add(1));
                let mut spans = std::vec![marker(number, sep)];
                spans.extend(painter.row(row, theme, text));
                out.push(Line::from(spans));
            }
            Shape::Break => {
                painter.restart();
                next = None;
                out.push(Line::from(Span::styled(raw.clone(), dim)));
            }
            Shape::Hidden => {}
            Shape::Note => {
                painter.restart();
                out.push(Line::from(painter.plain(raw, theme, dim)));
            }
            Shape::Plain => {
                if searchy {
                    painter.restart();
                }
                let base = if searchy { dim } else { text };
                out.push(Line::from(painter.row(raw, theme, base)));
            }
        }
    }
    out
}

fn bodies(preview: &[String]) -> Vec<String> {
    preview
        .iter()
        .filter_map(|raw| crate::rows::numbered(raw).map(|(_, row)| row.to_owned()))
        .collect()
}

fn header_path(raw: &str) -> Option<&str> {
    let inner = raw.strip_prefix('[')?.strip_suffix(']')?;
    let (path, tag) = inner.rsplit_once('#')?;
    (!path.is_empty() && !tag.is_empty() && tag.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then_some(path)
}

#[cfg(test)]
mod shape_tests {
    use super::*;

    /// Dies with a row shape that no longer resolves: every shape a tool result can print has one
    /// place that names it, and the painter reads that place.
    #[test]
    fn every_row_shape_resolves_from_the_table() {
        let printed = highlight::lang_for("rs");
        let lang = printed.as_ref();
        assert!(matches!(
            shape("[a/b.rs#1]", false, true, false, lang),
            Shape::Header("a/b.rs")
        ));
        assert!(matches!(
            shape("a/b.rs:12:let x = 1;", false, true, false, lang),
            Shape::Pathed { sep: ':', .. }
        ));
        assert!(matches!(
            shape("a/b.rs-12-let x = 1;", false, true, false, lang),
            Shape::Pathed { sep: '-', .. }
        ));
        assert!(matches!(
            shape("12:let x = 1;", true, false, false, lang),
            Shape::Numbered { sep: ':', .. }
        ));
        assert!(matches!(
            shape("19-impl Palette {", false, true, false, lang),
            Shape::Numbered { sep: '-', .. }
        ));
        assert!(matches!(
            shape("… 3 more lines", false, false, false, lang),
            Shape::Break
        ));
        assert!(matches!(
            shape("crates/tui/src/lib.rs", true, false, false, lang),
            Shape::Hidden
        ));
        assert!(matches!(
            shape("[a note: plain text]", false, false, false, lang),
            Shape::Note
        ));
        assert!(matches!(
            shape("let x = 1;", false, false, false, lang),
            Shape::Plain
        ));
        assert!(matches!(
            shape(
                "crates/tui/src/lib.rs:12:pub fn main() {",
                false,
                false,
                true,
                lang
            ),
            Shape::Hit { pathed: true, .. }
        ));
    }
    /// Dies with a row of a result vanishing from the card: a padded line number once did exactly
    /// that, and the whole suite noticed nothing because every case fed the shape it expected.
    fn core_of(row: &str) -> &str {
        let trimmed = row.trim();
        header_path(trimmed)
            .or_else(|| crate::rows::context_numbered(trimmed).map(|(_, text)| text))
            .unwrap_or_else(|| crate::rows::strip_hashline(trimmed))
    }

    #[test]
    fn every_row_a_card_is_given_reaches_the_screen() {
        assert_eq!(core_of("[a note: plain text]"), "[a note: plain text]");
        let cases: [(&str, &str, &[&str]); 4] = [
            (
                "read",
                "crates/tui/src/lib.rs",
                &["  4:pub fn main() {", "5:let n = 1;", "… 22 more lines"],
            ),
            (
                "grep",
                "fn new",
                &[
                    "[crates/tui/src/lib.rs#1]",
                    "19-impl Palette {",
                    "20:    pub fn new() -> Self {",
                    "[a note: plain text]",
                    " --",
                ],
            ),
            (
                "bash",
                "git log -p -1",
                &[
                    "commit 6cb476b59",
                    "diff --git a/x.rs b/x.rs",
                    "@@ -1 +1 @@",
                    "-let a = 1;",
                    "+let a = 2;",
                ],
            ),
            (
                "bash",
                "echo hi",
                &["wrote crates/tui/src/highlight.rs", "plain row, no grammar"],
            ),
        ];
        for (name, arg, rows) in cases {
            let cell = crate::cell::ToolCell {
                name: name.to_owned(),
                call_id: String::new(),
                status: crate::cell::ToolStatus::Done,
                summary: crate::cell::ToolCell::summary_of(name, arg),
                digest: None,
                preview: rows
                    .iter()
                    .map(|row| crate::transcript::show_controls(row))
                    .collect(),
                elapsed_ms: 0,
                calls: 1,
                details: serde_json::json!({}),
                pictures: Vec::new(),
            };
            let lines = crate::cell::Cell::Tool(cell).lines(
                100,
                &Theme::new(crate::colors::ColorTier::TrueColor, true),
                crate::cell::TranscriptMode::Verbose,
                0,
                "",
            );
            let text: String = lines
                .iter()
                .flat_map(|line| &line.spans)
                .map(|span| span.content.as_ref())
                .collect();
            for row in rows {
                let core = core_of(row);
                if core.trim().is_empty() {
                    continue;
                }
                assert!(
                    text.contains(core.trim()),
                    "{name}: lost {row:?} (looking for {core:?}) in {text}"
                );
            }
        }
    }
}
