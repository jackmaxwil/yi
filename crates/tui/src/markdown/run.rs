use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag, TagEnd};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::{Builder, OPTIONS, paint};
use crate::colors::Theme;
use crate::picture::Picture;

const RUN_CHIP: &str = " ▶ run ";
const VIEW_CHIP: &str = " ◆ view ";
const SHELL_LANGS: [&str; 4] = ["bash", "sh", "shell", "zsh"];
const PAGE_FILES: [&str; 6] = [".html", ".htm", ".svg", ".png", ".jpg", ".jpeg"];

/// What a pressed chip stands for: a shell block to run, an html or svg page to view, a linked
/// file to open as a page, or a tool result's picture as its mime and base64 body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Shell(String),
    Visual(&'static str, String),
    File(String),
    Picture(String, String),
}

/// A tool result's picture under its card: a view chip, then the cells its image is drawn over
/// when the surface draws pictures natively, or the rails it keeps otherwise.
pub fn picture_rows(picture: &Picture, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let label = match picture.side {
        Some((w, h)) => format!("picture {w}×{h}"),
        None => "picture".to_owned(),
    };
    let rail = Span::styled(crate::card::RAIL, theme.dim_style());
    let id = picture.id;
    let over = theme.pictures && picture.data.len() > crate::picture::MAX_CHARS;
    let broken = theme.pictures && picture.drawable && crate::picture::failed(id);
    let mut row = vec![rail.clone(), Span::styled(label, theme.muted_style())];
    if over {
        let cap = crate::picture::MAX_CHARS / (1024 * 1024);
        row.push(Span::styled(
            format!(
                "[…] not drawn: {} chars, cap {cap} MiB · press view",
                picture.data.len()
            ),
            theme.dim_style(),
        ));
    } else if broken {
        row.push(Span::styled(
            "[…] not drawn: the PNG could not be decoded · press view",
            theme.dim_style(),
        ));
    }
    row.extend(view_chip(theme));
    let mut rows = vec![Line::from(row)];
    let drawable = theme.pictures && picture.drawable && !broken;
    if drawable {
        let cols = crate::visual::cols(width);
        let cell = crate::chrome::cell_pixels().unwrap_or((8, 16));
        let (cols, height) = crate::visual::natural_side(picture.side, cols, cell);
        rows.extend(
            crate::visual::placeholder_rows("", id, cols, height)
                .into_iter()
                .map(|mut line| {
                    line.spans.insert(0, rail.clone());
                    line
                }),
        );
    } else {
        rows.extend(std::iter::repeat_n(Line::from(rail), VISUAL_ROWS));
    }
    rows
}

/// A linked file a page engine draws: an image link to one ends its paragraph in a view chip.
pub(super) fn is_page(dest: &str) -> bool {
    let path = dest.split(['?', '#']).next().unwrap_or_default();
    let lower = path.to_ascii_lowercase();
    !path.contains("://") && PAGE_FILES.iter().any(|ext| lower.ends_with(ext))
}

pub fn is_page_extension(extension: &str) -> bool {
    PAGE_FILES.iter().any(|ext| {
        ext.strip_prefix('.')
            .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
    })
}

pub(super) fn view_chip(theme: &Theme) -> [Span<'static>; 2] {
    let style = Style::default()
        .fg(theme.accent)
        .add_modifier(Modifier::REVERSED);
    [Span::raw(" "), Span::styled(VIEW_CHIP, style)]
}

/// An answer's rows, with a [`run_chip`] on each shell or visual fence's header when
/// `theme.run` says the surface can press one.
pub fn render_answer(source: &str, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    paint(source, width, theme, false, &mut None, false, theme.run)
}

/// Ends a fence's header row in its chip when the fence is a shell's or a page's.
pub(super) fn offer(head: &mut Line<'static>, info: &str, theme: &Theme) {
    let chip = match (is_shell(info), visual(info)) {
        (true, _) => RUN_CHIP,
        (false, Some(_)) => VIEW_CHIP,
        (false, None) => return,
    };
    let style = Style::default()
        .fg(theme.accent)
        .add_modifier(Modifier::REVERSED);
    head.spans.push(Span::raw(" "));
    head.spans.push(Span::styled(chip, style));
}

fn is_shell(info: &str) -> bool {
    let lang = info.split_whitespace().next().unwrap_or_default();
    SHELL_LANGS
        .iter()
        .any(|shell| lang.eq_ignore_ascii_case(shell))
}

/// Rows a visual fence keeps under its header for the page drawn over it.
pub const VISUAL_ROWS: usize = 12;

pub(crate) fn visual(info: &str) -> Option<&'static str> {
    match info.split_whitespace().next().unwrap_or_default() {
        lang if lang.eq_ignore_ascii_case("html") => Some("text/html"),
        lang if lang.eq_ignore_ascii_case("svg") => Some("image/svg+xml"),
        _ => None,
    }
}

/// The body of each chipped fence in `source`, in the order [`render_answer`] draws chips.
pub fn chip_blocks(source: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut open: Option<(Option<&'static str>, String)> = None;
    for event in Parser::new_ext(source, OPTIONS) {
        match event {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(lang))) => {
                open = (is_shell(&lang) || visual(&lang).is_some())
                    .then(|| (visual(&lang), String::new()));
            }
            Event::Start(Tag::Image { dest_url, .. }) if is_page(&dest_url) => {
                blocks.push(Block::File(dest_url.to_string()));
            }
            Event::Text(text) => {
                if let Some((_, code)) = &mut open {
                    code.push_str(&text);
                }
            }
            Event::End(TagEnd::CodeBlock) => {
                blocks.extend(open.take().map(|(kind, code)| match kind {
                    Some(mime) => Block::Visual(mime, code),
                    None => Block::Shell(code),
                }))
            }
            _ => {}
        }
    }
    blocks
}

/// The columns a row's chip covers, when its last span is one; no markdown text is
/// reversed, so a paragraph that spells the chip is not mistaken for it.
pub fn run_chip(line: &Line<'_>) -> Option<(usize, usize)> {
    let (chip, before) = line.spans.split_last()?;
    let reversed = chip.style.add_modifier.contains(Modifier::REVERSED);
    let shown = chip.content.trim_end();
    let ours = shown == RUN_CHIP.trim_end() || shown == VIEW_CHIP.trim_end();
    (ours && reversed).then(|| {
        let start = (before.iter()).fold(0usize, |at, span| at.saturating_add(span.width()));
        (start, start.saturating_add(chip.width()))
    })
}

/// An image link draws as its alt text and address; a page or picture ends in a view chip.
pub(super) fn image(b: &mut Builder<'_>, event: Event<'_>) {
    match event {
        Event::Start(Tag::Image { dest_url, .. }) => {
            b.link = Some((dest_url.to_string(), String::new()));
            b.push_style(|s| s.add_modifier(Modifier::ITALIC));
        }
        _ => {
            b.pop_style();
            let Some((dest, _)) = b.link.take() else {
                return;
            };
            let url = b
                .theme
                .file_or(crate::colors::Over::MdLinkUrl, b.theme.dim_style());
            b.push(Span::styled(format!(" ({dest})"), url));
            if b.run && is_page(&dest) {
                for span in view_chip(b.theme) {
                    b.push(span);
                }
                b.hard_break();
                if b.table.is_none() {
                    b.visual_from = Some(b.out.len());
                    keep_visual_rows(b);
                }
            }
        }
    }
}

/// A visual fence's header was drawn: its rows are counted from here.
pub(super) fn mark_visual(b: &mut Builder<'_>, lang: &str) {
    if b.run && visual(lang).is_some() {
        b.visual_from = Some(b.out.len());
    }
}

/// A visual fence ended: it keeps [`VISUAL_ROWS`] rows for the page drawn over it.
pub(super) fn keep_visual_rows(b: &mut Builder<'_>) {
    if let Some(from) = b.visual_from.take() {
        while b.out.len().saturating_sub(from) < VISUAL_ROWS {
            let rail = Span::styled(b.prefix(), b.theme.dim_style());
            b.out.push(Line::from(rail));
        }
    }
}

/// What an html or svg fence draws as under [`Theme::visuals`]: its picture once closed, its
/// header alone while it arrives, or its code when it is too large or Moli could not draw it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Shown {
    Picture,
    Arriving,
    Code,
}

/// A fence's opening line and where its body starts, for the fence whose opener is at `at`;
/// `None` while that line is still arriving.
pub(super) fn opener(source: &str, at: usize) -> Option<(&str, usize)> {
    let end = (at.saturating_add(source.get(at..)?.find('\n')?)).saturating_add(1);
    Some((source.get(super::line_start(source, at)..end)?, end))
}

/// The fence opened at `at`, read from `from` with `chars` already counted: where that read
/// began, where its last complete line ends, where it closes if it has, and its body's chars.
fn measure(
    source: &str,
    at: usize,
    (from, chars): (usize, usize),
    end: usize,
) -> Option<(usize, usize, Option<usize>, usize)> {
    let (line, body_at) = opener(source, at)?;
    let from = from.max(body_at);
    let (last, closed) = super::fence_lines(source, line, from, end, true);
    let last = last.max(from);
    let read = source.get(from..last)?.chars().count();
    Some((from, last, closed, chars.saturating_add(read)))
}

/// The rule [`shown`] and [`holds`] share: a closed fence draws unless it failed, an open one
/// waits, and one past the size cap is code either way.
fn class(closed: Option<usize>, chars: usize, failed: impl FnOnce() -> bool) -> Shown {
    match (closed, chars <= yi_runtime::MAX_FENCE) {
        (_, false) => Shown::Code,
        (Some(_), true) if failed() => Shown::Code,
        (Some(_), true) => Shown::Picture,
        (None, true) => Shown::Arriving,
    }
}

/// Whether the stream holds its commit at the fence opened at `at`, the [`Shown::Arriving`] of
/// [`shown`]; resumes from `read`, what an earlier call returned for this fence.
pub(crate) fn holds(source: &str, at: usize, read: (usize, usize)) -> Option<(usize, usize)> {
    let (_, last, closed, chars) = measure(source, at, read, source.len())?;
    (class(closed, chars, || false) == Shown::Arriving).then_some((last, chars))
}

fn shown(source: &str, range: std::ops::Range<usize>) -> Shown {
    let Some((from, last, closed, chars)) = measure(source, range.start, (0, 0), range.end) else {
        return Shown::Arriving;
    };
    class(closed, chars, || {
        crate::visual::failed(source.get(from..last).unwrap_or_default())
    })
}

/// A fence line without the container indent and quote marks around it.
pub(crate) fn unquote(line: &str) -> &str {
    line.trim_start_matches([' ', '\t', '>'])
}

/// Invariant: only a transcript commit asks for a fence's picture, so every other surface (a
/// thought, a child's answer, a slice reopening a fence too large to draw) keeps it as code.
pub(crate) fn quiet(theme: &Theme) -> Theme {
    Theme {
        visuals: false,
        ..*theme
    }
}

/// Under [`Theme::visuals`] an html or svg fence draws as its header over picture rows naming
/// the image its exact body is drawn as; true when the event was taken.
pub(super) fn visual_event(
    b: &mut Builder<'_>,
    event: &Event<'_>,
    source: &str,
    range: std::ops::Range<usize>,
) -> bool {
    if !b.theme.visuals {
        return false;
    }
    if let Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(lang))) = event
        && let Some(mime) = visual(lang)
    {
        let shown = shown(source, range);
        if shown == Shown::Code {
            return false;
        }
        b.visual_body = Some((mime, shown, String::new()));
        return true;
    }
    match (event, b.visual_body.as_mut()) {
        (Event::Text(text), Some((.., body))) => {
            body.push_str(text);
            true
        }
        (Event::End(TagEnd::CodeBlock), Some(_)) => {
            let Some((mime, shown, body)) = b.visual_body.take() else {
                return false;
            };
            draw_visual(b, mime, &body, shown == Shown::Picture);
            true
        }
        _ => false,
    }
}

fn draw_visual(b: &mut Builder<'_>, mime: &str, body: &str, picture: bool) {
    b.settle_marker();
    b.blank();
    let lead = b.prefix();
    let kind = if mime == "image/svg+xml" {
        "svg"
    } else {
        "html"
    };
    let note = if picture { "" } else { " …" };
    let head = format!("{lead}◆ {kind} visual{note}");
    b.out.push(Line::styled(head, b.theme.dim_style()));
    if picture {
        let (id, cols) = (crate::visual::id_for(body), crate::visual::cols(b.width));
        let rows = crate::visual::placeholder_rows(&lead, id, cols, crate::visual::ROWS);
        b.out.extend(rows);
    }
}
