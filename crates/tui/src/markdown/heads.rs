use std::ops::Range;

use pulldown_cmark::{Event, HeadingLevel, Tag};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::{Builder, line_start};
use crate::colors::{ColorTier, Over, Theme};

/// The first line of a paragraph when it is only bold: a model writes a small heading that way.
fn bold_line(paragraph: &str) -> Option<&str> {
    let line = paragraph.lines().next()?.trim_end();
    let words = line.strip_prefix("**")?.strip_suffix("**")?;
    (!words.trim().is_empty() && !words.contains("**")).then_some(line)
}

/// The smallest heading's tone. A 16-colour terminal has only faint for grey, which drops the bold.
fn small(theme: &Theme) -> Style {
    match theme.tier {
        ColorTier::Ansi16 => Style::default(),
        _ => theme.quiet_style(),
    }
}

/// Where the headings over the next top-level block begin. A block is drawn against its heading,
/// so the two settle, scroll away and are cut as one.
#[derive(Default)]
pub(super) struct Heads(Option<usize>);

impl Heads {
    /// Where the block at `start`, which `event` opens, begins with the headings over it.
    pub(super) fn over(
        &mut self,
        source: &str,
        event: &Event,
        range: &Range<usize>,
        start: usize,
    ) -> usize {
        let from = self.0.unwrap_or(start);
        let heads = match event {
            Event::Start(Tag::Heading { .. }) => true,
            Event::Start(Tag::Paragraph) => source
                .get(range.clone())
                .is_some_and(|body| bold_line(body).is_some()),
            _ => false,
        };
        self.0 = heads.then_some(from);
        from
    }
}

/// The block starts under a heading, fed the top-level events of a reply in order.
#[derive(Default)]
pub(crate) struct Under {
    heads: Heads,
    depth: usize,
    lines: Vec<usize>,
}

impl Under {
    pub(crate) fn see(&mut self, source: &str, event: &Event, range: &Range<usize>) {
        if let Event::End(_) = event {
            self.depth = self.depth.saturating_sub(1);
            return;
        }
        if self.depth == 0 {
            let start = line_start(source, range.start);
            if self.heads.over(source, event, range, start) != start {
                self.lines.push(start);
            }
            if let Event::Start(Tag::Paragraph) = event {
                let body = source.get(range.clone()).unwrap_or_default();
                let mut at = range.start;
                for (i, line) in body.split_inclusive('\n').enumerate() {
                    if i > 0 && (line.starts_with("**") || i == 1 && bold_line(body).is_some()) {
                        self.lines.push(at);
                    }
                    at = at.saturating_add(line.len());
                }
            }
        }
        self.depth += usize::from(matches!(event, Event::Start(_)));
    }

    pub(crate) fn contains(&self, line: &usize) -> bool {
        self.lines.contains(line)
    }
}

impl Builder<'_> {
    pub(super) fn open_heading(&mut self, level: HeadingLevel) {
        self.blank();
        let heading = self.theme.pick(Over::MdHeading, self.theme.accent);
        let second = self.theme.pick(Over::MdHeading, self.theme.cyan);
        let small = small(self.theme);
        // The level has to be legible without the literal `#` marks
        // Yi drops.
        self.push_style(move |s| {
            let s = match level {
                HeadingLevel::H1 => s.fg(heading),
                HeadingLevel::H2 => s.fg(second),
                HeadingLevel::H3 => s,
                _ => s.patch(small),
            };
            s.add_modifier(Modifier::BOLD)
        });
    }

    pub(super) fn close_heading(&mut self, level: HeadingLevel) {
        self.pop_style();
        self.flush_line();
        // A cell cannot grow, so the top level earns a rule beneath it instead.
        if level == HeadingLevel::H1 {
            // Incident: at the full width, `> # Title` drew a rule two columns past it.
            let prefix = self.prefix();
            let length = self.width.saturating_sub(prefix.width()).min(40);
            let rule: String = std::iter::repeat_n('━', length).collect();
            self.out.push(Line::from(Span::styled(
                format!("{prefix}{rule}"),
                Style::default().fg(self.theme.pick(Over::MdHeading, self.theme.accent)),
            )));
        }
        self.headed = Some(self.out.len());
    }

    pub(super) fn open_paragraph(&mut self, body: &str) {
        self.blank();
        let top = self.list_stack.is_empty() && self.rails.is_empty();
        self.bold_line = top && bold_line(body).is_some();
        if self.bold_line {
            let small = small(self.theme);
            self.push_style(move |s| s.patch(small));
        }
    }

    pub(super) fn close_strong(&mut self) {
        self.pop_style();
        if std::mem::take(&mut self.bold_line) {
            self.pop_style();
            self.flush_line();
            self.headed = Some(self.out.len());
        }
    }

    pub(super) fn close_paragraph(&mut self) {
        // An escaped mark (`**a\**`) looks like a bold line and is not one.
        if std::mem::take(&mut self.bold_line) {
            self.pop_style();
        }
        self.flush_line();
    }
}
