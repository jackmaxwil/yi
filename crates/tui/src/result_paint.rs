use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::colors::Theme;
use crate::highlight::{self, Lang};

/// `show_controls` stores ESC as its control picture, so colour codes stay inert until decoded.
const ESC: char = '\u{241b}';
const BEL: char = '\u{2407}';

/// Invariant: a break in the shown text (a gap, an elision, a clipped row, a parse error)
/// restarts the parse from the grammar's first state, so a wrong colour ends at the next break.
pub struct Painter {
    pristine: Option<Lang>,
    live: Option<Lang>,
    /// Set on a grey card, and true where its rows are a program's output rather than a file's.
    quiet: Option<bool>,
}

impl Painter {
    pub fn new(lang: Option<Lang>) -> Self {
        Self {
            live: lang.clone(),
            pristine: lang,
            quiet: None,
        }
    }

    pub(crate) fn card(lang: Option<Lang>, theme: &Theme, output: bool) -> Self {
        Self {
            quiet: (!theme.tool_color).then_some(output),
            ..Self::new(lang.filter(|_| theme.tool_color))
        }
    }

    pub fn restart(&mut self) {
        self.live.clone_from(&self.pristine);
    }

    pub fn row(&mut self, row: &str, theme: &Theme, base: Style) -> Vec<Span<'static>> {
        if let Some(output) = self.quiet {
            return quiet(row, theme, base, output);
        }
        if row.starts_with('\u{2026}') || row.contains(ESC) {
            self.restart();
            return text_spans(row, theme, base);
        }
        let Some(lang) = self.live.as_mut() else {
            return text_spans(row, theme, base);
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

fn quiet(row: &str, theme: &Theme, tone: Style, output: bool) -> Vec<Span<'static>> {
    let row = strip_escapes(row);
    let lead = output.then(|| verdict(&row, theme)).flatten();
    let (mut out, rest) = match lead {
        Some((word, rest)) => (vec![word], rest),
        None => (Vec::new(), row.as_str()),
    };
    out.extend(crate::markdown::words::marked_words(rest, tone, theme));
    out
}

pub fn sniff(rows: &[String]) -> Option<Lang> {
    let first = rows
        .iter()
        .map(|row| row.trim())
        .find(|row| !row.is_empty())?;
    if ["diff --git", "--- a/", "@@ "]
        .iter()
        .any(|lead| first.starts_with(lead))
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

pub(crate) fn body(
    name: &str,
    subject: &str,
    preview: &[String],
    running: bool,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let dim = theme.dim_style();
    let text = theme.tool_text();
    let searchy = name == "grep";
    let anchored = matches!(name, "read" | "edit");
    let streamed = running && matches!(name, "write" | "ipython");
    let lang = match name {
        "ipython" if streamed => highlight::lang_for("py"),
        _ if anchored || streamed => highlight::lang_for(subject)
            .filter(|_| !subject.is_empty())
            .or_else(|| sniff(&bodies(preview))),
        _ if theme.tool_color => sniff(preview),
        _ => None,
    };
    let mut painter = Painter::card(lang, theme, !anchored && !searchy);
    let mut next: Option<u64> = None;
    let mut out = Vec::new();
    let mut file: Option<&str> = None;
    let open = |path: &str, out: &mut Vec<Line<'static>>, painter: &mut Painter| {
        out.push(Line::from(text_spans(path, theme, dim)));
        *painter = Painter::card(highlight::lang_for(path), theme, false);
    };
    for raw in preview {
        // Incident: grep marks a hit `:` and the lines around it `-`, so a gutter that drops
        // the separator paints a block of rows the matched line cannot be found in.
        let marker = |number: &str, sep: char| {
            let sep = if sep == ':' { ' ' } else { sep };
            Span::styled(format!("{number:>4}{sep}"), dim)
        };
        if searchy && let Some(path) = header_path(raw) {
            open(path, &mut out, &mut painter);
            next = None;
            continue;
        }
        let pathed = searchy
            .then(|| {
                crate::rows::grep_row(raw)
                    .map(|(path, number, row)| (path, number, ':', row))
                    .or_else(|| {
                        crate::rows::grep_context_row(raw)
                            .map(|(path, number, row)| (path, number, '-', row))
                    })
            })
            .flatten();
        if let Some((path, number, sep, row)) = pathed {
            if file != Some(path) {
                open(path, &mut out, &mut painter);
                file = Some(path);
            }
            painter.restart();
            let mut spans = vec![marker(number, sep)];
            spans.extend(painter.row(row, theme, text));
            out.push(Line::from(spans));
            continue;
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
        if let Some((number, sep, row)) = numbered {
            let at = number.parse::<u64>().ok();
            if at.is_none() || at != next {
                painter.restart();
            }
            next = at.map(|at| at.saturating_add(1));
            let mut spans = std::vec![marker(number, sep)];
            spans.extend(painter.row(row, theme, text));
            out.push(Line::from(spans));
            continue;
        }
        if raw.starts_with('\u{2026}') || raw == "--" {
            painter.restart();
            next = None;
            out.push(Line::from(Span::styled(raw.clone(), dim)));
            continue;
        }
        // The hashline header repeats the path the head line already names, and the verb
        // line is the digest above it.
        if anchored {
            continue;
        }
        if searchy {
            painter.restart();
            out.push(Line::from(text_spans(raw, theme, dim)));
            continue;
        }
        out.push(Line::from(painter.row(raw, theme, text)));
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
