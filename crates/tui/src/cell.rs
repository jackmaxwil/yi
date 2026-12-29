use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;
use unicode_width::UnicodeWidthStr;

use crate::callout::callout;
use crate::colors::{Theme, name_accent};
use crate::diffview;
use crate::markdown;
use crate::result_paint::CommandCache;
use crate::wrap::{capped, clipped, wrap_line};
use yi_types::message::Content;
use yi_types::status_mark::StatusMark;
use yi_types::subagent::{ChildActivity, ChildFlag};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptMode {
    Normal,
    Thinking,
    Verbose,
}

/// The default streams a thought in a budgeted window and folds it to one line once settled
/// (#2094); `normal` also folds every card body away, and `verbose` keeps every thought whole.
impl Default for TranscriptMode {
    fn default() -> Self {
        Self::Thinking
    }
}

impl TranscriptMode {
    pub fn next(self) -> Self {
        match self {
            Self::Normal => Self::Thinking,
            Self::Thinking => Self::Verbose,
            Self::Verbose => Self::Normal,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Thinking => "thinking",
            Self::Verbose => "verbose",
        }
    }
}

pub const SPINNER_FRAMES: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

pub fn spinner_frame(phase: usize) -> char {
    SPINNER_FRAMES
        .get(phase % SPINNER_FRAMES.len())
        .copied()
        .unwrap_or('⠋')
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    Running,
    /// Held at the permission gate: the call itself is coloured, not only the
    /// prompt, so the row that is waiting says so.
    Awaiting,
    Done,
    Failed,
    Denied,
}

#[derive(Debug, Clone)]
pub struct ToolCell {
    pub name: String,
    /// The runtime's handle for this call: what a permission event names, and
    /// the only exact way to pair a result with the cell that started it.
    pub call_id: String,
    pub status: ToolStatus,
    pub summary: String,
    pub digest: Option<String>,
    pub preview: Vec<String>,
    pub elapsed_ms: u64,
    pub calls: u32,
    /// The tool's own typed record — an edit's patch, a kernel cell's streams —
    /// merged from the call's arguments and its result.
    pub details: Value,
    pub pictures: Vec<crate::picture::Picture>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone)]
pub struct TaskCell {
    pub child_id: String,
    pub description: String,
    pub status: TaskStatus,
    pub last_tool: Option<String>,
    pub toolcalls: u32,
    pub tokens: u64,
    pub elapsed_ms: u64,
    pub error: Option<String>,
    /// The spawning cell's code preview; None for a child born outside a drawn cell.
    pub spawn: Option<String>,
    pub answer: Option<String>,
    pub activity: ChildActivity,
    pub flag: Option<ChildFlag>,
    /// How the run ended where that says more than failed: `stopped`, `reaped`.
    pub outcome: Option<&'static str>,
    pub cost: Option<f64>,
}

#[derive(Debug, Clone)]
pub enum Cell {
    User {
        text: String,
    },
    Assistant {
        markdown: String,
    },
    Thought {
        markdown: String,
        took: Option<u64>,
    },
    Tool(ToolCell),
    Explored(Vec<ToolCell>),
    Advisory {
        source: String,
        text: String,
    },
    Notice {
        text: String,
    },
    /// The Hosts card: the snapshot `/host` took, and the note a switch left above it.
    Hosts {
        state: Box<yi_types::place_state::PlaceState>,
        note: Option<String>,
    },
    SecretOutcome {
        ok: bool,
        text: String,
    },
    Recap {
        summary: String,
        next: Option<String>,
    },
    Footer {
        text: String,
    },
    Rule {
        text: String,
        accent_name: String,
    },
    Section(crate::section::Mark),
    Divider,
}

pub const GUTTER: &str = "• ";
pub const CALLOUT_RAIL: &str = "▌";
const GUTTER_CONTINUATION: &str = "  ";

/// The gutter's width in columns: [`GUTTER`]`.len()` counts its bytes.
pub fn gutter_cols() -> usize {
    UnicodeWidthStr::width(GUTTER)
}

/// Assistant prose hangs off a dim `• ` on its first line and a two-column
/// gutter after it, so it is attributable without a box or a colour band.
pub fn gutter(lines: Vec<Line<'static>>, first: bool, theme: &Theme) -> Vec<Line<'static>> {
    let mut marked = first;
    lines
        .into_iter()
        .map(|line| {
            let content = !line.spans.iter().all(|s| s.content.trim().is_empty());
            // A callout carries its own rail; a dot beside it marks the same block twice.
            let railed = line
                .spans
                .first()
                .is_some_and(|s| s.content.trim_start().starts_with(CALLOUT_RAIL));
            let prefix = if marked && content && !railed {
                marked = false;
                Span::styled(GUTTER.to_owned(), theme.dim_style())
            } else {
                marked = marked && !content;
                Span::raw(GUTTER_CONTINUATION.to_owned())
            };
            let mut spans = vec![prefix];
            spans.extend(line.spans);
            Line::from(spans)
        })
        .collect()
}

/// Pad every row to the full width and paint the block style across it, so the
/// tint reads as one band instead of ragged per-line highlights.
fn tint(lines: Vec<Line<'static>>, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let style = theme.user_style();
    if style == Style::default() {
        return lines;
    }
    lines
        .into_iter()
        .map(|line| {
            let used: usize = line
                .spans
                .iter()
                .map(|s| unicode_width::UnicodeWidthStr::width(s.content.as_ref()))
                .sum();
            let mut spans: Vec<Span<'static>> = line
                .spans
                .into_iter()
                .map(|s| Span::styled(s.content, style.patch(s.style)))
                .collect();
            spans.push(Span::styled(" ".repeat(width.saturating_sub(used)), style));
            Line::from(spans)
        })
        .collect()
}

/// The user turn carries a heavy left bar in the session accent over a panel
/// fill. The bar is what survives at 16 colors, where the tint degrades away.
pub const USER_BAR: &str = "┃";

fn bar(lines: Vec<Line<'static>>, theme: &Theme) -> Vec<Line<'static>> {
    let style = theme.user_style().fg(theme.accent);
    lines
        .into_iter()
        .map(|line| {
            let mut spans = vec![Span::styled(USER_BAR.to_owned(), style)];
            spans.extend(line.spans);
            Line::from(spans)
        })
        .collect()
}

/// The tool's name as a card reads it, `Read`, the way the Explored verb column already does.
pub fn label(tool: &str) -> String {
    let mut chars = tool.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The summary opens with the tool's own glyph and label; what is left is the source.
pub(crate) fn subject_of<'a>(name: &str, summary: &'a str) -> &'a str {
    summary
        .split_once(label(name).as_str())
        .map(|(_, rest)| rest.trim())
        .unwrap_or(summary)
}

pub(crate) const ELIDED_ROWS: usize = 2;
pub(crate) const REVEAL_ROWS: usize = 24;

pub(crate) fn glyph(tool: &str) -> char {
    match tool {
        "bash" => '$',
        "read" | "get_context" => '→',
        "edit" | "write" => '←',
        "grep" => '✱',
        "web_search" => '⌕',
        "ipython" => '⊙',
        "todo" | "plan" => '≡',
        "answer" => '»',
        "ask_user" => '?',
        "advise" => '◆',
        "annotate" => '#',
        _ => '⚙',
    }
}

pub fn count_label(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

pub fn elapsed_label(ms: u64) -> String {
    if ms >= 60_000 {
        format!("{}m {}s", ms / 60_000, (ms % 60_000) / 1000)
    } else if ms >= 1000 {
        format!("{}s", ms / 1000)
    } else {
        format!("{ms}ms")
    }
}

pub(crate) fn subject_spans(
    tool: &str,
    subject: &str,
    theme: &Theme,
    style: Style,
) -> Vec<Span<'static>> {
    let plain = style.fg == Some(theme.text);
    let hue = match tool {
        "grep" if plain && theme.call_color => Some(theme.orange),
        _ => None,
    };
    if let Some(hue) = hue {
        return vec![Span::styled(subject.to_owned(), style.fg(hue))];
    }
    if !subject.contains(' ')
        && let Some((dir, base)) = subject.rsplit_once('/')
        && !base.is_empty()
    {
        return vec![
            Span::styled(format!("{dir}/"), theme.dim_style()),
            Span::styled(base.to_owned(), style),
        ];
    }
    vec![Span::styled(subject.to_owned(), style)]
}

pub(crate) fn pictures(content: &[Content]) -> Vec<crate::picture::Picture> {
    content
        .iter()
        .filter_map(|block| match block {
            Content::Image { data, mime_type }
                if yi_types::image::is_page_picture(mime_type, data) =>
            {
                Some(crate::picture::Picture::new(mime_type, data))
            }
            _ => None,
        })
        .collect()
}

/// Read-only calls group under one bullet: a run of eight is one act of looking, and eight rows of it crowds out the answer.
pub fn explore_verb(tool: &str) -> Option<&'static str> {
    (tool == "read")
        .then_some("Read")
        .or_else(|| matches!(tool, "grep" | "web_search").then_some("Search"))
}

impl ToolCell {
    pub fn lines(
        &self,
        width: usize,
        theme: &Theme,
        mode: TranscriptMode,
        spinner_phase: usize,
    ) -> Vec<Line<'static>> {
        let mut cache = CommandCache::default();
        self.lines_cached(width, theme, mode, spinner_phase, &mut cache)
    }

    pub(crate) fn lines_cached(
        &self,
        width: usize,
        theme: &Theme,
        mode: TranscriptMode,
        spinner_phase: usize,
        cache: &mut CommandCache,
    ) -> Vec<Line<'static>> {
        if self.name == "ipython" {
            return crate::pycell::lines(self, width, theme, mode, spinner_phase);
        }
        if let Some(own) = crate::waitcard::lines(self, self.elapsed_ms, width, theme, mode)
            .or_else(|| crate::planrow::lines(self, width, theme, mode))
        {
            return own;
        }
        let expanded = mode == TranscriptMode::Verbose;
        let failed = matches!(self.status, ToolStatus::Failed | ToolStatus::Denied);
        let style = crate::card::call_style(theme, self.status);
        let mut spans = match self.status {
            ToolStatus::Running => vec![Span::styled(
                format!("{} ", spinner_frame(spinner_phase)),
                theme.accent_style(),
            )],
            ToolStatus::Awaiting => vec![Span::styled("△ ", style)],
            ToolStatus::Failed => vec![Span::styled(
                format!("{} ", StatusMark::Failed.glyph()),
                style,
            )],
            ToolStatus::Denied => vec![Span::styled("⊘ ", style)],
            ToolStatus::Done => Vec::new(),
        };
        let (chips, digest) = self.chips(theme);
        let inner = crate::card::body_width(width);
        let budget = crate::budget::card_rows(theme.rows, failed);
        let room = inner.saturating_mul(budget).saturating_sub(1);
        let head = clipped(&self.summary, if expanded { usize::MAX } else { room });
        let name = label(&self.name);
        let opening = format!("{} {name} ", glyph(&self.name));
        let used = spans.iter().map(Span::width).sum::<usize>() + opening.width();
        let measure = inner.saturating_sub(crate::card::chips_width(&chips, theme));
        // A head of two rows or more may give the file name its own, indented two columns.
        let spare = measure.saturating_sub(if budget > 1 { 2 } else { measure });
        // An expanded card wraps the path; only a folded one cuts it.
        let room = match expanded {
            true => (usize::MAX, 0),
            false => (measure.saturating_sub(used), spare),
        };
        match crate::links::subject(self, None, room, theme, style) {
            Some(path) => {
                spans.extend(self.summary_spans(opening.trim_end(), theme, style, cache));
                spans.push(Span::raw(" "));
                spans.extend(path);
            }
            None => spans.extend(self.summary_spans(&head, theme, style, cache)),
        }
        let revealed = if expanded || failed {
            REVEAL_ROWS
        } else {
            ELIDED_ROWS
        };
        let mut body = Vec::new();
        // `normal` folds every body away and `verbose` opens them all; the default view
        // between them shows the first rows of the result and how many follow.
        let (preview, cut) =
            if mode != TranscriptMode::Thinking || self.patch().is_some() || self.name == "todo" {
                (Vec::new(), false)
            } else {
                let body = self.body(false, theme, cache);
                let keep = crate::budget::shown_rows(budget, body.len());
                let cut = keep < body.len();
                let elision = |row: &Line| {
                    let [span] = row.spans.as_slice() else {
                        return false;
                    };
                    crate::transcript::hidden_count(&span.content).is_some()
                };
                let marker = body.iter().position(elision);
                crate::metrics::cut_card();
                match crate::budget::cut_ends(keep, body.len(), marker, failed) {
                    Some((head, tail)) => {
                        let real = head.saturating_add(tail);
                        let hidden = self.lines_total().saturating_sub(real);
                        let mut rows: Vec<Line<'static>> =
                            body.get(..head).unwrap_or_default().to_vec();
                        rows.push(Line::from(Span::styled(
                            crate::transcript::hidden_notice(hidden),
                            theme.dim_style(),
                        )));
                        rows.extend(
                            body.get(body.len().saturating_sub(tail)..)
                                .unwrap_or_default()
                                .iter()
                                .cloned(),
                        );
                        (rows, false)
                    }
                    None => (body.into_iter().take(keep).collect(), cut),
                }
            };
        let opened = if expanded && self.patch().is_none() {
            self.body(true, theme, cache)
        } else {
            Vec::new()
        };
        // Incident: only the folded rows were asked, so an opened card drew its first line twice.
        let repeated = digest.as_deref().and_then(|digest| {
            let rows = if expanded { &opened } else { &preview };
            let at = rows.iter().position(|row| !crate::history::is_blank(row))?;
            let said: String = rows
                .get(at)?
                .spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect();
            (said.trim() == digest.trim()).then_some(at)
        });
        if let Some(digest) = digest
            && repeated.is_none()
        {
            let detail = if failed {
                Style::default().fg(theme.error)
            } else {
                theme.muted_style()
            };
            body.extend(capped(
                &Line::styled(digest, detail),
                inner,
                "  ",
                theme,
                revealed,
            ));
        }
        if let Some(patch) = self.patch() {
            let budget = crate::section::diff_budget(expanded, &self.name, budget);
            body.extend(diffview::render(patch, inner, theme, budget));
            for row in &self.preview {
                let style = if row.contains("syntax: error") {
                    Style::default().fg(theme.error)
                } else {
                    theme.muted_style()
                };
                let row = Line::from(vec![Span::styled(row.clone(), style)]);
                body.extend(capped(&row, inner, "  ", theme, ELIDED_ROWS));
            }
        } else if expanded {
            for line in opened {
                body.extend(capped(&line, inner, "     ", theme, revealed));
            }
        } else {
            // A whole body already carries the runtime's own `… N more lines` row, if it cut.
            let hidden = if cut {
                self.lines_total().saturating_sub(preview.len())
            } else {
                0
            };
            let shown = !preview.is_empty();
            let mut left = budget;
            for (at, line) in preview.into_iter().enumerate() {
                // Invariant: a failed call's reason shows whole, where the preview opens on it too.
                let whole = failed && repeated == Some(at);
                let cap = if whole {
                    revealed
                } else {
                    left.max(ELIDED_ROWS)
                };
                let rows = capped(&line, inner, "     ", theme, cap);
                left = left.saturating_sub(rows.len());
                body.extend(rows);
            }
            if shown && hidden > 0 {
                body.push(Line::from(Span::styled(
                    crate::transcript::hidden_notice(hidden),
                    theme.dim_style(),
                )));
            }
        }
        body.extend(self.action_lines(inner, theme));
        let fold = (self.status, crate::section::head_rows(expanded));
        let mut rows = crate::card::card(Line::from(spans), &chips, body, width, theme, fold);
        for picture in self.pictures.iter().filter(|_| theme.run) {
            rows.extend(markdown::picture_rows(picture, width, theme));
        }
        rows
    }

    /// The counts of the outcome as chips, and the digest that is prose rather than a count,
    /// which goes to the body instead.
    fn chips(&self, theme: &Theme) -> (Vec<crate::card::Chip>, Option<String>) {
        use crate::card::Chip;
        let mut chips = Vec::new();
        if self.calls > 1 {
            chips.push(Chip::new(
                format!("×{}", self.calls),
                "",
                theme.muted_style(),
            ));
        }
        let mut prose = None;
        if let Some(digest) = &self.digest {
            match crate::rows::counted(digest) {
                Some((count, noun)) => {
                    chips.push(Chip::new(count, noun, theme.tool_text()));
                }
                None => prose = Some(digest.clone()),
            }
        }
        let count = |key: &str| self.details.get(key).and_then(Value::as_u64).unwrap_or(0);
        let (added, removed) = (count("added"), count("removed"));
        if added > 0 || removed > 0 {
            chips.push(Chip::new(
                format!("+{added}"),
                "",
                Style::default().fg(theme.success),
            ));
            chips.push(Chip::new(
                format!("−{removed}"),
                "",
                Style::default().fg(theme.error),
            ));
        }
        if self.status != ToolStatus::Running
            && let Some(code) = self.details.get("exitCode").and_then(Value::as_i64)
        {
            chips.extend(Chip::exit(code, theme));
            // Incident: `fgj … | head -20; echo ---` reported the tail's 0 over a `command
            // not found`, and the reader saw a green pass where nothing ran.
            if code == 0
                && crate::transcript::folded_rows(&self.preview, &self.details)
                    .iter()
                    .any(|row| row.contains("command not found"))
            {
                chips.push(Chip::new(
                    "not found",
                    "",
                    Style::default().fg(theme.warning),
                ));
            }
        }
        chips.extend(Chip::elapsed(self.elapsed_ms, theme));
        (chips, prose)
    }

    fn patch(&self) -> Option<&str> {
        self.details.get("patch")?.as_str()
    }

    /// A dim `$`, then the command: highlighted on a coloured card, one tone on a grey one.
    fn summary_spans(
        &self,
        summary: &str,
        theme: &Theme,
        style: Style,
        cache: &mut CommandCache,
    ) -> Vec<Span<'static>> {
        let Some(command) = summary.strip_prefix("$ ") else {
            let name = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
            let label = label(&self.name);
            return match summary.split_once(label.as_str()) {
                Some((glyph, rest)) => {
                    let mark = Span::styled(glyph.to_owned(), theme.muted_style());
                    let mut spans = vec![mark, Span::styled(label.clone(), name)];
                    // Incident: the label's trailing space hid every path from the split.
                    if let Some(subject) = rest.strip_prefix(' ') {
                        spans.push(Span::raw(" "));
                        spans.extend(subject_spans(&self.name, subject, theme, style));
                    } else {
                        spans.push(Span::styled(rest.to_owned(), style));
                    }
                    spans
                }
                None => vec![Span::styled(summary.to_owned(), style)],
            };
        };
        let source = self.details.get("command").and_then(Value::as_str);
        let source = source.unwrap_or(command);
        let palette = theme.palette();
        if let Some((old_source, old_command, old_palette, old_style, spans)) = &cache.summary
            && old_source == source
            && old_command == command
            && *old_palette == palette
            && *old_style == style
        {
            return spans.clone();
        }
        let mut spans = vec![Span::styled("$ ".to_owned(), theme.muted_style())];
        if let Some(mut lang) = crate::highlight::lang_for("bash").filter(|_| theme.call_color) {
            spans.extend(crate::highlight::flat_spans(
                source, command, &mut lang, theme, style,
            ));
        } else {
            spans.push(Span::styled(command.to_owned(), style));
        }
        cache.summary = Some((
            source.to_owned(),
            command.to_owned(),
            palette,
            style,
            spans.clone(),
        ));
        spans
    }

    /// Typed, not a raw dump: a read hangs off a line-number gutter and a search
    /// groups hits under each path rather than repeating it ten times.
    fn body(&self, whole: bool, theme: &Theme, cache: &mut CommandCache) -> Vec<Line<'static>> {
        let running = self.status == ToolStatus::Running;
        let key = (theme.palette(), self.preview.len(), running, whole);
        if !running && let Some(rows) = cache.painted(key) {
            crate::metrics::cache(true);
            return rows;
        }
        crate::metrics::cache(false);
        let subject = subject_of(&self.name, &self.summary);
        let printed = cache.printed(&self.name, subject, theme);
        let folded = (!whole).then(|| crate::transcript::folded_rows(&self.preview, &self.details));
        let kept = folded.as_deref().unwrap_or(&self.preview);
        let rows = crate::result_paint::body(&self.name, subject, kept, running, theme, printed);
        if !running {
            cache.keep_painted(key, rows.clone());
        }
        rows
    }

    pub fn summary_of(name: &str, argument: &str) -> String {
        // A shell call names itself: `$ cargo test` reads, `$ bash cargo test`
        // says the word "bash" where the command should be.
        if name == "bash" && !argument.is_empty() {
            return format!("$ {argument}");
        }
        format!("{} {} {}", glyph(name), label(name), argument)
            .trim_end()
            .to_owned()
    }

    /// The result's line count, read back from the preview and its elision marker.
    fn lines_total(&self) -> usize {
        crate::transcript::rows_total(&self.preview)
    }

    /// Yi showed no result lines, so a finished call left no trace of its
    /// outcome unless the reader had switched to verbose before it ran.
    pub fn digest_of(name: &str, text: &str, details: &Value, failed: bool) -> Option<String> {
        let filled = |line: &&str| !line.trim().is_empty();
        let first = || text.lines().map(str::trim_end).find(filled);
        if failed {
            let picked = details
                .get("card")
                .and_then(|card| card.get("windows"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|window| window.get("lines").and_then(Value::as_array))
                .flatten()
                .filter_map(Value::as_str)
                .find(filled);
            return picked.or_else(first).map(|line| {
                crate::result_paint::strip_escapes(&crate::transcript::show_controls(
                    crate::rows::strip_hashline(line),
                ))
            });
        }
        // Invariant: a typed detail decides the digest wherever the result carries one; the text
        // is read only where none exists, so rewording it moves only those rows.
        let count = |key: &str| {
            let n = details.get(key)?.as_u64()?;
            Some(usize::try_from(n).unwrap_or(usize::MAX))
        };
        let numbered = || {
            text.lines()
                .filter(|line| !line.starts_with('[') && crate::rows::strip_hashline(line) != *line)
                .count()
        };
        let entries = || {
            text.lines()
                .filter(|line| line.ends_with('/') || line.ends_with(" B"))
                .count()
        };
        let digest = match name {
            "read" => match (count("shownLines"), count("dirs"), count("files")) {
                (Some(lines), ..) => count_label(lines, "line"),
                (None, Some(dirs), Some(files)) => count_label(dirs.saturating_add(files), "entry"),
                _ if numbered() == 0 && entries() > 0 => count_label(entries(), "entry"),
                _ => count_label(numbered(), "line"),
            },
            // The tool's own first-change line is no typed detail, and an insert-after
            // reports its anchor, one above the patch's first row: read the verdict row.
            "edit" => text
                .lines()
                .map(str::trim)
                .find(|row| is_verdict(row))
                .or_else(|| text.lines().nth(1))?
                .to_owned(),
            "grep" => match count("hits") {
                Some(hits) => count_label(hits, "hit"),
                None => count_label(
                    text.lines()
                        .filter(|l| crate::rows::grep_row(l).is_some())
                        .count(),
                    "hit",
                ),
            },
            "web_search" => crate::transcript::search_digest(details)?,
            _ => first()?.to_owned(),
        };
        let digest =
            crate::result_paint::strip_escapes(&crate::transcript::show_controls(digest.trim()));
        (!digest.is_empty()).then_some(digest)
    }
}

fn is_verdict(row: &str) -> bool {
    ["updated", "deleted", "unchanged"].iter().any(|verb| {
        row.strip_prefix(verb)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(';'))
    })
}

const ANSWER_CAP: usize = 1024;

impl TaskCell {
    /// A child's prose is retained state it controls; the row reads its first line, so the
    /// head is what is kept, cut on a character.
    pub fn keep_answer(&mut self, text: &str) {
        let ends = text
            .char_indices()
            .map(|(index, c)| index.saturating_add(c.len_utf8()));
        let end = ends
            .take_while(|end| *end <= ANSWER_CAP)
            .last()
            .unwrap_or(0);
        self.answer = Some(text.get(..end).unwrap_or_default().to_owned());
    }
}

/// Invariant: a run closes into the cell it commits as whatever its length, so the live region
/// and the transcript draw one shape and a lone read does not shrink then grow.
pub(crate) fn explored_cell(rows: Vec<ToolCell>) -> Cell {
    match <[ToolCell; 1]>::try_from(rows) {
        Ok([single]) => Cell::Tool(single),
        Err(rows) => Cell::Explored(rows),
    }
}

impl Cell {
    pub fn lines(
        &self,
        width: usize,
        theme: &Theme,
        mode: TranscriptMode,
        spinner_phase: usize,
    ) -> Vec<Line<'static>> {
        let mut span = yi_types::trace::span("tui.cell_render");
        if yi_types::trace::enabled() {
            let (kind, bytes) = match self {
                Cell::User { text } => ("user", text.len()),
                Cell::Assistant { markdown } => ("assistant", markdown.len()),
                Cell::Thought { markdown, .. } => ("thought", markdown.len()),
                Cell::Tool(tool) => ("tool", tool.digest.as_ref().map_or(0, String::len)),
                Cell::Explored(rows) => ("explored", rows.len()),
                Cell::Advisory { text, .. } => ("advisory", text.len()),
                Cell::Notice { text } => ("notice", text.len()),
                Cell::Hosts { state, .. } => ("hosts", state.hosts.len()),
                Cell::SecretOutcome { text, .. } => ("outcome", text.len()),
                Cell::Recap { summary, .. } => ("recap", summary.len()),
                Cell::Footer { text } => ("footer", text.len()),
                Cell::Rule { .. } | Cell::Divider | Cell::Section(_) => ("rule", 0),
            };
            span.set("kind", kind);
            span.set("bytes", bytes);
        }
        match self {
            Cell::User { text } => {
                let mut out = vec![Line::default()];
                let width = width.saturating_sub(1);
                for raw in text.lines() {
                    out.extend(wrap_line(
                        &Line::from(Span::styled(
                            format!("   {raw}"),
                            Style::default().fg(theme.text),
                        )),
                        width,
                        "   ",
                    ));
                }
                out.push(Line::default());
                bar(tint(out, width, theme), theme)
            }
            Cell::Assistant { markdown } => {
                let mut out = vec![Line::default()];
                out.extend(gutter(
                    markdown::render_answer(markdown, width.saturating_sub(gutter_cols()), theme),
                    true,
                    theme,
                ));
                out
            }
            Cell::Thought { markdown, took } => {
                crate::thought::lines(markdown, *took, width, theme, mode, true)
            }
            Cell::Tool(tool) => tool.lines(width, theme, mode, spinner_phase),
            Cell::Explored(rows) => crate::citations::lines(rows, width, theme, mode),
            Cell::Advisory { source, text } => callout(Some(source), text, width, theme),
            Cell::Notice { text } => callout(None, text, width, theme),
            Cell::Hosts { state, note } => {
                crate::hostcard::lines(state, note.as_deref(), width, theme)
            }
            Cell::SecretOutcome { ok, text } => {
                let tone = if *ok { theme.success } else { theme.error };
                let mark = if *ok { "✓" } else { "✕" };
                wrap_line(
                    &Line::from(Span::styled(
                        format!("  {mark} {text}"),
                        Style::default().fg(tone),
                    )),
                    width,
                    "    ",
                )
            }
            Cell::Recap { summary, next } => {
                crate::recap::lines(summary, next.as_deref(), width, theme)
            }
            Cell::Footer { text } => {
                let line = Line::from(Span::styled(format!("  ↳ {text}"), theme.dim_style()));
                wrap_line(&line, width, "    ")
            }
            Cell::Section(mark) => mark.lines(width, theme),
            Cell::Divider => vec![Line::default()],
            Cell::Rule { text, accent_name } => {
                vec![crate::section::named(text, name_accent(accent_name), width)]
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colors::ColorTier;

    #[test]
    fn a_failed_calls_digest_skips_a_blank_pick() {
        let details = serde_json::json!({"card": {"windows": [{"gap": 3, "lines": ["", "FAILED tests::x"]}], "tail": 0}});
        assert_eq!(
            ToolCell::digest_of("bash", "", &details, true).as_deref(),
            Some("FAILED tests::x")
        );
    }

    fn read_cell() -> ToolCell {
        ToolCell {
            name: "read".to_owned(),
            call_id: String::new(),
            status: ToolStatus::Done,
            summary: ToolCell::summary_of("read", "crates/tui/src/lib.rs"),
            digest: None,
            preview: vec!["4:pub fn main() {".to_owned(), "5:}".to_owned()],
            elapsed_ms: 0,
            calls: 1,
            details: serde_json::json!({}),
            pictures: Vec::new(),
        }
    }

    #[test]
    fn streaming_preview_updates_when_its_row_count_stays_fixed() {
        let theme = Theme::new(ColorTier::TrueColor, true);
        let now = std::time::Instant::now();
        let mut pen = crate::pen::Pen::new(0, Some("bash".to_owned()), now);
        let mut cache = CommandCache::default();
        pen.raw = serde_json::json!({"command": "first\nsecond\nthird"}).to_string();
        let first = pen.card(now).body(false, &theme, &mut cache);
        pen.raw = serde_json::json!({"command": "first\nsecond\nthird\nfourth"}).to_string();
        let second = pen.card(now).body(false, &theme, &mut cache);
        let text = |rows: &[Line<'static>]| {
            rows.iter()
                .flat_map(|row| &row.spans)
                .map(|span| span.content.as_ref())
                .collect::<String>()
        };
        assert!(text(&first).contains("first"));
        assert!(text(&second).contains("fourth"), "{}", text(&second));
        assert!(!text(&second).contains("first"), "{}", text(&second));
    }

    /// Dies with a card re-parsing every row on every frame, which is what a redraw cost before
    /// the cache: one syntect parse a row.
    #[test]
    fn a_second_paint_of_one_card_parses_nothing() {
        let theme = Theme::new(ColorTier::TrueColor, true);
        let cell = read_cell();
        let mut cache = crate::result_paint::CommandCache::default();
        let first = cell.body(false, &theme, &mut cache);
        let parsed = crate::metrics::snapshot().parses;
        assert!(parsed > 0, "the first paint reads the rows");
        let second = cell.body(false, &theme, &mut cache);
        assert_eq!(second.len(), first.len());
        assert_eq!(
            crate::metrics::snapshot().parses,
            parsed,
            "the cache paints the same rows"
        );
    }

    /// Dies with a paint nothing measures: a grammar row and a prose row would read the same.
    #[test]
    fn a_colour_report_counts_rows_by_grammar_and_prose() {
        crate::metrics::reset();
        let theme = Theme::new(ColorTier::TrueColor, true);
        let cell = read_cell();
        let mut cache = crate::result_paint::CommandCache::default();
        let first = cell.body(false, &theme, &mut cache).len();
        assert!(first > 0);
        let _ = cell.body(false, &theme, &mut cache);
        let counts = crate::metrics::snapshot();
        assert!(counts.grammar_rows >= 2, "{counts:?}");
        assert_eq!(counts.prose_rows, 0, "{counts:?}");
        assert_eq!(counts.cache_misses, 1, "{counts:?}");
        assert_eq!(counts.cache_hits, 1, "{counts:?}");
    }

    /// Dies with the counts reaching no file, which is what a report has to read.
    #[test]
    fn a_paint_snapshot_is_written_beside_the_frames() -> std::io::Result<()> {
        crate::metrics::reset();
        crate::metrics::grammar_row();
        crate::metrics::prose_row();
        let dir = std::env::temp_dir().join(format!("yi-paint-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        crate::metrics::snapshot().write(&dir.join("paint.json"))?;
        let raw = std::fs::read(dir.join("paint.json"))?;
        let read: serde_json::Value = serde_json::from_slice(&raw)?;
        assert_eq!(read["grammarRows"], 1, "{read}");
        assert_eq!(read["proseRows"], 1, "{read}");
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// Dies with the two quiet losses silent: a line past the cap and a row the card folded.
    #[test]
    fn the_caps_count_themselves() -> Result<(), Box<dyn std::error::Error>> {
        crate::metrics::reset();
        let mut lang = crate::highlight::lang_for("rust").ok_or("no rust grammar")?;
        let long = format!("\"{}\"", "a".repeat(20_000));
        assert!(crate::highlight::tokens(&long, &mut lang).is_empty());
        let theme = Theme::new(ColorTier::TrueColor, true);
        let mut cell = read_cell();
        cell.preview = vec![format!("4:let line = \"{}\";", "word ".repeat(400))];
        let _ = Cell::Tool(cell).lines(30, &theme, TranscriptMode::Verbose, 0);
        let counts = crate::metrics::snapshot();
        assert_eq!(counts.capped_lines, 1, "{counts:?}");
        assert!(counts.folded_rows > 0, "{counts:?}");
        Ok(())
    }
}
