//! §17.3's streaming commit path: prose and reasoning both reach scrollback a stable slice at a
//! time, so the live region holds only the unstable tail and outgrowing it loses nothing.

use std::cmp::Ordering;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use ratatui::text::Line;
use serde_json::Value;
use yi_types::event::{AgentEvent, AssistantMessageEvent, ToolResult, apply};
use yi_types::message::{AgentMessage, Content, StopReason};

use super::{App, TaskState, UiEvent};
use crate::cell::{Cell, ToolCell, ToolStatus, TranscriptMode};
use crate::markdown::StableScan;
use crate::motion::elapsed_ms;
use crate::reveal::{FRAME, Reveal};
use crate::transcript::ANSWER_TOOL;
use crate::transcript::{result_preview, text_of, todo_finished};

/// Both reveal cursors, their speed, the events waiting behind them, and their cut scans.
pub(crate) struct Pacing {
    pub(crate) prose: Reveal,
    pub(crate) thought: Reveal,
    pace: u16,
    pub(crate) arrived: u64,
    pub(crate) turns: u64,
    pub(crate) announced: u64,
    pending: u64,
    pub(crate) held: VecDeque<UiEvent>,
    prose_scan: StableScan,
    thought_scan: StableScan,
}

impl Pacing {
    pub(crate) fn new(pace: u16) -> Self {
        Self {
            prose: Reveal::default(),
            thought: Reveal::default(),
            pace,
            arrived: 0,
            turns: 0,
            announced: 0,
            pending: 0,
            held: VecDeque::new(),
            prose_scan: StableScan::default(),
            thought_scan: StableScan::default(),
        }
    }

    /// Queues what the runtime sent, counting the stream events a drive matches to the provider's.
    pub(crate) fn receive(&mut self, events: &std::sync::mpsc::Receiver<UiEvent>) {
        for event in events.try_iter() {
            if matches!(
                &event,
                UiEvent::Agent(
                    AgentEvent::MessageUpdate { .. }
                        | AgentEvent::MessageEnd {
                            message: AgentMessage::Assistant { .. }
                        }
                )
            ) {
                self.arrived = self.arrived.saturating_add(1);
            }
            if matches!(&event, UiEvent::Agent(AgentEvent::AgentStart)) {
                self.pending = self.pending.saturating_add(1);
            }
            if matches!(&event, UiEvent::Agent(AgentEvent::TurnStart)) {
                self.turns = self.turns.saturating_add(1);
                self.announced = self.announced.saturating_add(1);
                self.pending = self.pending.saturating_sub(1);
            }
            if matches!(&event, UiEvent::Agent(AgentEvent::AgentEnd { .. })) {
                self.turns = self.turns.saturating_add(self.pending);
                self.pending = 0;
            }
            self.held.push_back(event);
        }
    }

    pub(crate) fn reset(&mut self) {
        self.prose.reset();
        self.thought.reset();
        self.prose_scan = StableScan::default();
        self.thought_scan = StableScan::default();
    }

    pub(crate) fn drain(&mut self) {
        self.prose.drain();
        self.thought.drain();
    }
}

#[derive(Default, Clone)]
pub(crate) struct Seam {
    pub(crate) stub: Option<String>,
    pub(crate) mid: bool,
}

impl Seam {
    fn after(cut: &Cut) -> Self {
        Self {
            stub: cut.stub.clone(),
            mid: cut.word && !cut.line,
        }
    }
}

/// Incident: rendering a cut block's whole head cost 1.3 ms a frame at 20 KB, so a slice renders
/// under one line, [`Cut::stub`]: the item before the cut, or the item or quote it falls in.
#[derive(Clone)]
struct Cut {
    at: usize,
    spaced: bool,
    stub: Option<String>,
    word: bool,
    /// At the start of a line, where the text left keeps its own structure.
    line: bool,
}

/// Where to cut `tail` (rendered under `context`) so the rest fits `budget` rows; `None` when it
/// fits or nothing can be cut. No boundary is guaranteed: a paragraph can outgrow the screen.
fn overflow_cut(
    context: &str,
    tail: &str,
    budget: usize,
    width: usize,
    rows: impl Fn(&str) -> usize,
) -> Option<Cut> {
    // Two scans before the render, the expensive half, which runs on every delta rather than
    // once a frame: text filling neither the budget's rows nor its columns cannot overrun.
    if tail.lines().count().max(tail.len() / width.max(1)) <= budget {
        return None;
    }
    // An open fence has no word boundary worth cutting on — broken open it
    // renders as an unterminated code block and its tail as prose.
    if crate::markdown::open_fence(tail) {
        return None;
    }
    let source = format!("{context}{tail}");
    let from = context.len();
    let breaks: Vec<Cut> = breaks(&source)
        .into_iter()
        .filter(|cut| cut.at > from)
        .collect();
    if breaks.is_empty() {
        return None;
    }
    let head = |at: usize| rows(source.get(..at).unwrap_or_default());
    let total = rows(&source);
    if total.saturating_sub(head(from)) <= budget {
        return None;
    }
    // Monotone in the cut, so the first break that fits is the least the reader
    // loses from the live region. Never `Equal`, so the search never succeeds.
    let index = breaks
        .binary_search_by(|cut| {
            if total.saturating_sub(head(cut.at)) <= budget {
                Ordering::Greater
            } else {
                Ordering::Less
            }
        })
        .unwrap_or_else(|index| index);
    // Incident: `- top 0` cut after `top` dropped the `0`: the word after a cut must open a
    // row, or the rows before it differ from the whole's (an inline span wraps inside itself).
    let seam = |cut: &Cut| {
        !cut.word || {
            let rest = source.get(cut.at..).unwrap_or_default();
            let word = rest.trim_start().find(char::is_whitespace);
            let next = word.map_or(source.len(), |end| {
                cut.at + (rest.len() - rest.trim_start().len()) + end
            });
            head(cut.at) < head(next)
        }
    };
    let found = match breaks.get(index..).filter(|rest| !rest.is_empty()) {
        None => breaks.iter().rev().find(|cut| !cut.word).cloned(),
        // Cutting on that arbitrary word leaves the head on a half-empty row every screenful.
        // The last word that fits the row the break lands on wraps the seam like any other.
        Some(rest) => {
            let filled = head(rest.first()?.at);
            let fills = rest.partition_point(|cut| head(cut.at) <= filled);
            let (row, later) = rest.split_at(fills);
            row.iter().rev().chain(later).find(|cut| seam(cut)).cloned()
        }
    };
    found.map(|cut| Cut {
        at: cut.at - from,
        ..cut
    })
}

/// Incident: cuts inside `**…**`, after a bullet or in a table lost the markup. A forced cut
/// lands between words of a top-level paragraph, item or quote, or at a block or item start.
fn breaks(source: &str) -> Vec<Cut> {
    use pulldown_cmark::{Event, Options, Parser, Tag};
    let mut cuts: Vec<Cut> = Vec::new();
    let mut prose: Vec<(std::ops::Range<usize>, Option<usize>, Option<String>)> = Vec::new();
    let mut atomic: Vec<std::ops::Range<usize>> = Vec::new();
    // The open top-level list: (start number, items seen).
    let mut list: (Option<u64>, u64) = (None, 0);
    let mut depth = 0usize;
    // A block's range can start past its indent, and a cut there reads `\t```` as a fence.
    let start = |at: usize, spaced: bool, stub: Option<String>| Cut {
        at: crate::markdown::line_start(source, at),
        spaced,
        stub,
        word: false,
        line: true,
    };
    let parser = Parser::new_ext(
        source,
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES,
    );
    for (event, range) in parser.into_offset_iter() {
        match event {
            Event::Start(tag) => {
                match tag {
                    Tag::Paragraph if depth == 0 => {
                        cuts.push(start(range.start, true, None));
                        prose.push((range, None, None));
                    }
                    Tag::BlockQuote(_) if depth == 0 => {
                        cuts.push(start(range.start, true, None));
                        let stub = format!(
                            "{}> x  \n",
                            crate::markdown::stub_prefix(source, range.start)
                        );
                        prose.push((range.clone(), Some(range.start), Some(stub)));
                    }
                    Tag::List(first) if depth == 0 => {
                        cuts.push(start(range.start, true, None));
                        list = (first, 0);
                    }
                    _ if depth == 0 => cuts.push(start(range.start, true, None)),
                    Tag::Item if depth == 1 => {
                        let number = list.0.map(|first| first.saturating_add(list.1));
                        let before = (list.1 > 0).then(|| item_stub(source, range.start, list));
                        list.1 += 1;
                        if before.is_some() {
                            cuts.push(start(range.start, false, before));
                        }
                        // A word cut inside it renders under its marker line ending in a hard break.
                        let own = crate::markdown::item_line(source, range.start, number, "  \n");
                        prose.push((range.clone(), Some(range.start), Some(own)));
                    }
                    Tag::Paragraph => {}
                    _ => atomic.push(range),
                }
                depth += 1;
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            Event::Code(_) | Event::InlineHtml(_) => atomic.push(range),
            _ => {}
        }
    }
    let inside = |at: usize, range: &std::ops::Range<usize>| range.start < at && at < range.end;
    for (at, ws) in source.match_indices(char::is_whitespace) {
        let at = at + ws.len();
        let Some((_, block, stub)) = prose.iter().find(|(range, _, _)| inside(at, range)) else {
            continue;
        };
        // An item's head must hold a word past its marker, or it renders as the bare marker.
        let worded = block.is_none_or(|from| {
            source
                .get(from..at)
                .is_some_and(|head| head.split_whitespace().nth(1).is_some())
        });
        // After a line's indent the text left would lose the indent a nested block needs.
        let indented = source
            .get(crate::markdown::line_start(source, at)..at)
            .is_some_and(|lead| !lead.is_empty() && lead.trim().is_empty());
        if worded && !indented && !atomic.iter().any(|range| inside(at, range)) {
            let line = source.get(..at).is_some_and(|head| head.ends_with('\n'));
            // After a blank line the text left opens a paragraph, not a hard-broken line.
            let stub =
                stub.clone().map(
                    |stub| match line && crate::markdown::blank_before(source, at) {
                        true => format!("{}\n\n", stub.trim_end()),
                        false => stub,
                    },
                );
            cuts.push(Cut {
                at,
                spaced: false,
                stub,
                word: true,
                line,
            });
        }
    }
    // A row still arriving (`| ` alone) parses outside the table; its lines decide where it ends.
    let table = table_span(source);
    cuts.retain(|cut| {
        cut.at > 0
            && !table.as_ref().is_some_and(|table| inside(cut.at, table))
            && !crate::markdown::undecided(source, cut.at)
    });
    cuts.sort_by_key(|cut| cut.at);
    cuts.dedup_by_key(|cut| cut.at);
    cuts
}

/// The item before the one at `at`, as one line numbered as the list shows it.
fn item_stub(source: &str, at: usize, (first, seen): (Option<u64>, u64)) -> String {
    let indent = crate::markdown::stub_prefix(source, at);
    let marker = crate::markdown::item_marker(source.get(at..).unwrap_or_default()).unwrap_or("-");
    let marker = match first {
        Some(first) => format!(
            "{}{}",
            first.saturating_add(seen).saturating_sub(1),
            marker.chars().last().unwrap_or('.')
        ),
        None => marker.to_owned(),
    };
    let gap = if crate::markdown::blank_before(source, at) {
        "\n"
    } else {
        ""
    };
    format!("{indent}{marker} x\n{gap}")
}

/// The tail's context: the seam's stub, then the escape a mid-paragraph `- ` wears.
fn context(seam: &Seam, tail: &str) -> String {
    // Invariant: the prefix parses the tail as prose and renders no column; an ordered marker's
    // escape sits after its digits, where a prefix `\` would print.
    let escape = match seam.mid.then(|| crate::transcript::escaped(tail, true)) {
        Some(escaped) if escaped != tail && escaped.starts_with('\\') => "\\",
        Some(escaped) if escaped != tail => "\u{200b}",
        _ => "",
    };
    format!("{}{escape}", seam.stub.as_deref().unwrap_or_default())
}

/// Only what can fill the window's newest rows renders each frame, the whole thought being uncut:
/// twice its cells in chars, never bytes, from a line start when the cut there still keeps them.
fn window_source(tail: &str, rows: usize, width: usize) -> std::borrow::Cow<'_, str> {
    let fenced = crate::transcript::fence_tail(tail, rows);
    if matches!(fenced, std::borrow::Cow::Owned(_)) {
        return fenced;
    }
    let room = rows.saturating_mul(width).saturating_mul(2);
    let start = tail.char_indices().rev().nth(room.saturating_sub(1));
    let Some(start) = start.map(|(at, _)| at).filter(|at| *at > 0) else {
        return std::borrow::Cow::Borrowed(tail);
    };
    // A cut mid-line moves a chunk at a time from its line's start, so a growing paragraph keeps
    // its wrap between moves instead of re-wrapping from a new first char every frame.
    let from = tail
        .get(..start)
        .and_then(|head| head.rfind('\n'))
        .map_or(0, |at| at + 1);
    let into = tail.get(from..start).map_or(0, |head| head.chars().count());
    let chunk = (room / 4).max(1);
    let skip = into.div_ceil(chunk).saturating_mul(chunk);
    let start = (tail
        .get(from..)
        .and_then(|line| line.char_indices().nth(skip)))
    .map_or(start, |(at, _)| from.saturating_add(at));
    let kept = tail.get(start..).unwrap_or_default();
    let reach = kept.chars().count().saturating_sub(room / 2);
    let half = kept.char_indices().nth(reach);
    let half = half.map_or(tail.len(), |(at, _)| start.saturating_add(at));
    let line = (tail.get(start..half).and_then(|head| head.find('\n')))
        .map_or(start, |at| start.saturating_add(at).saturating_add(1));
    let (before, kept) = (
        tail.get(..line).unwrap_or_default(),
        tail.get(line..).unwrap_or(tail),
    );
    // A cut inside a fence would read its closer as an opener; the opener rides above the cut.
    let fence = |row: &str| {
        ["```", "~~~"]
            .into_iter()
            .find(|mark| row.trim_start().starts_with(mark))
    };
    let opener = before
        .split_inclusive('\n')
        .rev()
        .find_map(|row| Some((row, fence(row)?)));
    match opener {
        Some((row, mark)) if row.ends_with('\n') && before.matches(mark).count() % 2 == 1 => {
            format!("{row}{kept}").into()
        }
        _ => std::borrow::Cow::Borrowed(kept),
    }
}

pub(crate) fn table_span(tail: &str) -> Option<std::ops::Range<usize>> {
    let (mut start, mut offset, mut previous) = (None, 0, 0);
    for line in tail.split_inclusive('\n') {
        let row = line.trim();
        let rule = row.contains('|')
            && row.contains('-')
            && row.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '));
        let ends = row.is_empty()
            || ["- ", "* ", "+ ", "#", ">", "```", "~~~"]
                .iter()
                .any(|mark| row.starts_with(mark));
        match start {
            None if rule => start = Some(previous),
            None if row.starts_with('|') => start = Some(offset),
            Some(from) if ends => return Some(from..offset),
            _ => {}
        }
        previous = offset;
        offset += line.len();
    }
    start.map(|from| from..tail.len())
}

impl App {
    pub(super) fn reset_live(&mut self) {
        self.clear_live();
        self.segment = 0;
        self.history.seal();
    }

    pub(crate) fn clear_live(&mut self) {
        self.live_markdown.clear();
        self.live_thought.clear();
        self.live_cut = 0;
        self.live_thought_cut = 0;
        self.live_thought_spaced = false;
        self.live_reopen = None;
        self.live_hold = None;
        self.live_lang = None;
        self.live_seam = Seam::default();
        self.live_drawn = false;
        self.live_thought_seam = Seam::default();
        self.thought_since = None;
        self.thought_rows = 0;
        self.live_spaced = true;
        self.pacing.reset();
    }

    /// Invariant: thought commits whole before any prose commits ([`App::commit_prose`] flushes
    /// it), so reasoning never lands under its answer; only `verbose` also commits stable cuts.
    pub(super) fn commit_stable_thought(&mut self) {
        let shown = self.pacing.thought.shown();
        if self.thought_since.is_none() && shown > self.live_thought_cut {
            self.thought_since = Some(self.clock.now());
        }
        // Outside `verbose` a settled thought is one line; slicing it would print that line
        // once per paragraph, so it streams in its window and commits whole.
        if self.mode != TranscriptMode::Verbose {
            return;
        }
        // A cut inside a fence is prose's business: thought has no reopen to
        // carry, so a fenced block commits whole or not at all.
        let stream =
            (self.pacing.thought_scan).scan(self.live_thought.get(..shown).unwrap_or_default());
        if stream.reopen.is_none() && stream.cut > self.live_thought_cut {
            self.commit_thought_to(stream.cut, true);
            self.live_thought_seam = Seam::default();
        }
        let (width, theme) = (self.content_width(), self.theme);
        let tail = self
            .live_thought
            .get(self.live_thought_cut..shown)
            .unwrap_or_default();
        let context = context(&self.live_thought_seam, tail);
        let cut = overflow_cut(
            &context,
            tail,
            crate::render::live_tail_rows(self.rows),
            width,
            |text| {
                crate::thought::lines(text, None, width, &theme, TranscriptMode::Verbose, false)
                    .len()
            },
        );
        if let Some(cut) = cut {
            self.commit_thought_to(self.live_thought_cut + cut.at, cut.spaced);
            self.live_thought_seam = Seam::after(&cut);
        }
    }

    /// Reads `live_thought_cut` for the label, so the cut moves last.
    fn commit_thought_to(&mut self, cut: usize, spaced: bool) {
        if cut <= self.live_thought_cut {
            return;
        }
        let slice = self
            .live_thought
            .get(self.live_thought_cut..cut)
            .unwrap_or_default()
            .to_owned();
        if !slice.trim().is_empty() {
            // Invariant: a held run of reads commits above the reasoning that follows it.
            self.flush_explored();
            let took = self.thought_elapsed();
            let lines = self.thought_block(&slice, took);
            // A folded thought is one row for the whole; a slice's rows cannot extend it, and a
            // fold after `verbose` slices is that one row again, so scrollback repaints instead.
            let folds = self.live_thought_cut > 0 && self.mode != TranscriptMode::Verbose;
            let extends = self.live_thought_cut > 0 && !folds;
            let rows = extends.then(|| (self.content_width(), lines.clone()));
            self.history.retain_slice(
                Cell::Thought {
                    markdown: slice,
                    took,
                },
                rows.as_ref().map(|(width, rows)| (*width, rows.as_slice())),
            );
            if folds {
                self.pending_repaint = true;
            } else {
                self.note_commit(&lines, self.live_thought_cut > 0);
                self.pending_commit.extend(lines);
            }
            self.scheduler.request();
        } else {
            self.history.retain(Cell::Thought {
                markdown: slice,
                took: self.thought_elapsed(),
            });
        }
        self.live_thought_cut = cut;
        self.live_thought_spaced = spaced;
        if cut >= self.live_thought.len() {
            self.thought_since = None;
            self.thought_rows = 0;
        }
    }

    fn thought_elapsed(&self) -> Option<u64> {
        let since = self.thought_since?;
        Some(elapsed_ms(since, self.clock.now()))
    }

    /// A live thought outside `verbose`: its `thinking · 12s · 3.1k chars` head over a window of
    /// its newest rows, which grows to the row budget and never shrinks while the thought lives.
    pub(crate) fn thought_window(&mut self) -> Vec<Line<'static>> {
        let (width, theme) = (self.content_width(), self.theme);
        let shown = self.pacing.thought.shown();
        let text = self.live_thought.get(..shown).unwrap_or_default();
        let budget = match self.mode {
            TranscriptMode::Normal => 0,
            _ => crate::budget::thought_rows(self.rows).max(self.thought_rows),
        };
        let tail = text.get(self.live_thought_cut..).unwrap_or_default();
        let source = window_source(tail, budget, width);
        let whole = self.live_thought_cut == 0
            && matches!(source, std::borrow::Cow::Borrowed(kept) if kept.len() == tail.len());
        let tail = crate::transcript::close_spans(&source);
        let rows =
            crate::thought::lines(&tail, None, width, &theme, TranscriptMode::Verbose, false);
        let whole = whole && rows.len() <= budget;
        let rows = crate::render::keep_last(rows, budget);
        self.thought_rows = self.thought_rows.max(rows.len());
        let hint = crate::thought::fold_hint(self.mode);
        let cut = match rows.len() {
            _ if whole => String::new(),
            0 => hint.to_owned(),
            kept => format!(" · last {kept} rows{hint}"),
        };
        let head = crate::thought::head("thinking", text, self.thought_elapsed(), &cut, &theme);
        std::iter::once(head).chain(rows).collect()
    }

    pub(crate) fn thought_block(&self, slice: &str, took: Option<u64>) -> Vec<Line<'static>> {
        let (width, theme, mode) = (self.content_width(), &self.theme, self.mode);
        if mode != TranscriptMode::Verbose {
            let folded = crate::thought::fold_hint(mode);
            return vec![crate::thought::head("thought", slice, took, folded, theme)];
        }
        let seam = &self.live_thought_seam;
        let slice = crate::transcript::escaped(slice, seam.mid);
        let render = |text: &str| crate::thought::lines(text, None, width, theme, mode, false);
        if let Some(rows) = seam
            .stub
            .as_deref()
            .and_then(|stub| crate::transcript::under(stub, &slice, render))
        {
            return rows;
        }
        let header = self.live_thought_cut == 0 || self.live_thought_spaced;
        crate::thought::lines(&slice, None, width, theme, mode, header)
    }

    /// A message's slices are one history cell, so the separator rule measures their sum.
    fn note_commit(&mut self, lines: &[Line<'static>], continues: bool) {
        let Some(last) = lines.last() else {
            return;
        };
        self.last_commit_rows = if continues {
            self.last_commit_rows.saturating_add(lines.len())
        } else {
            lines.len()
        };
        self.last_commit_blank = crate::history::is_blank(last);
    }

    pub(super) fn flush_thought(&mut self) {
        self.pacing.thought.snap(self.live_thought.len());
        self.commit_thought_to(self.live_thought.len(), true);
    }

    /// Each newly stable slice renders standalone against a byte cursor. Re-rendering
    /// the whole prefix let trailing-blank trimming duplicate list items mid-stream.
    pub(super) fn commit_stable_prefix(&mut self) {
        let shown = self.pacing.prose.shown();
        let end = self
            .visual_hold(shown)
            .map_or(shown, |hold| hold.min(shown));
        let scanning = yi_types::trace::span("tui.stable_stream");
        let stream =
            (self.pacing.prose_scan).scan(self.live_markdown.get(..end).unwrap_or_default());
        drop(scanning);
        if stream.cut > self.live_cut {
            self.commit_prose(stream.cut, true);
            self.live_reopen = stream.reopen;
            self.live_seam = Seam::default();
        }
        if self.live_reopen.is_some() {
            return;
        }
        let (width, theme) = (self.content_width(), self.theme);
        let inner = width.saturating_sub(crate::cell::gutter_cols());
        let tail = self
            .live_markdown
            .get(self.live_cut..end)
            .unwrap_or_default();
        let context = context(&self.live_seam, tail);
        let cutting = yi_types::trace::span("tui.overflow_cut");
        let cut = overflow_cut(
            &context,
            tail,
            crate::render::live_tail_rows(self.rows),
            width,
            |text| crate::markdown::render(text, inner, &theme).len(),
        );
        drop(cutting);
        if let Some(cut) = cut {
            self.commit_prose(self.live_cut + cut.at, cut.spaced);
            self.live_seam = Seam::after(&cut);
        }
    }

    /// Invariant: a picture's rows name the image its whole body is drawn as, so with pictures on
    /// the reply commits nothing from its first html or svg fence on until it ends.
    fn visual_hold(&mut self, shown: usize) -> Option<usize> {
        if !self.theme.visuals {
            return None;
        }
        if self.live_hold.is_none() {
            let tail = self.live_markdown.get(self.live_cut..shown);
            let mut at = self.live_cut;
            for line in tail.unwrap_or_default().split_inclusive('\n') {
                let opener = line.trim_start();
                let info = opener.trim_start_matches(['`', '~']);
                let fence = opener.len().saturating_sub(info.len()) >= 3;
                if line.ends_with('\n') && fence && crate::markdown::visual(info.trim()).is_some() {
                    self.live_hold = Some(at);
                    break;
                }
                at = at.saturating_add(line.len());
            }
        }
        self.live_hold
    }

    /// `spaced` is false for a forced cut: the block after it continues a paragraph, so it
    /// gets no blank line above it; a stable cut ends one, so the next block needs air.
    pub(super) fn commit_prose(&mut self, cut: usize, spaced: bool) {
        if cut <= self.live_cut {
            return;
        }
        self.flush_thought();
        self.flush_explored();
        let slice = self
            .live_markdown
            .get(self.live_cut..cut)
            .unwrap_or_default()
            .to_owned();
        let rendering = yi_types::trace::span("tui.commit_prose");
        let (lines, lang) = self.prose_block(&slice);
        drop(rendering);
        self.live_lang = lang;
        self.note_commit(&lines, self.live_drawn);
        // Incident: a lone closing fence renders no rows; dropped here, it left the
        // rest of the message rendering as code on every replay.
        let before = self.history.len();
        self.retain(Cell::Assistant { markdown: slice });
        self.answer.wrote(before, self.history.len());
        self.live_drawn |= !lines.is_empty();
        self.pending_commit.extend(lines);
        self.live_cut = cut;
        self.live_spaced = spaced;
        self.scheduler.request();
    }

    /// Incident: live and commit each rendered the slice and only the commit put a blank
    /// line above it, so every stable cut pushed text the reader had seen down a row.
    pub(crate) fn prose_block(
        &self,
        slice: &str,
    ) -> (Vec<Line<'static>>, Option<crate::highlight::Lang>) {
        let (rendered, lang) = crate::transcript::paint_slice(self, slice);
        let mut lines = Vec::with_capacity(rendered.len().saturating_add(1));
        // The first slice to draw opens on its history cell's blank, unless the row above is one.
        let opens = !self.live_drawn && !self.last_commit_blank;
        let spaced = self.live_drawn && self.live_spaced && self.live_reopen.is_none();
        if !rendered.is_empty() && (opens || spaced) {
            lines.push(Line::default());
        }
        lines.extend(crate::cell::gutter(rendered, !self.live_drawn, &self.theme));
        (lines, lang)
    }

    /// D145: a whole message (`Start`, `Done`, `Error`) opens or settles the stream;
    /// a delta grows the message `MessageStart` opened.
    pub(super) fn fold_stream(&mut self, event: &AssistantMessageEvent) {
        let _span = yi_types::trace::span("tui.stream_delta");
        match event {
            AssistantMessageEvent::ToolCallStart {
                content_index,
                name,
            } if name.as_deref() != Some(ANSWER_TOOL) => {
                let now = self.clock.now();
                self.pen = Some(crate::pen::Pen::new(*content_index, name.clone(), now));
            }
            AssistantMessageEvent::ToolCallDelta {
                content_index,
                delta,
            } => {
                if let Some(pen) = self.pen.as_mut().filter(|pen| pen.index == *content_index) {
                    pen.raw.push_str(delta);
                    self.scheduler.request();
                }
            }
            AssistantMessageEvent::ToolCallEnd { .. } => self.pen = None,
            _ => {}
        }
        fold(&mut self.streaming, event);
        let streaming = self.streaming.take();
        if let Some(AgentMessage::Assistant { content, .. }) = &streaming {
            self.arrive(content);
        }
        self.streaming = streaming;
    }

    /// A snapshot of the message so far: the arrival feeds the rate, the cursors move on
    /// their own clock, and nothing commits before the reader has seen it.
    fn arrive(&mut self, content: &[Content]) {
        let now = self.clock.now();
        self.close_segments(content);
        let open = content.get(self.segment..).unwrap_or_default();
        crate::transcript::prose_into(open, &mut self.live_markdown);
        crate::transcript::thinking_into(open, &mut self.live_thought);
        self.pacing.prose.on_arrival(self.live_markdown.len(), now);
        self.pacing.thought.on_arrival(self.live_thought.len(), now);
        self.step_reveal(now);
    }

    /// Incident: a thought after prose drew above prose the reader had already seen; what came
    /// before the thought commits whole above it.
    pub(crate) fn close_segments(&mut self, content: &[Content]) {
        loop {
            let open = content.get(self.segment..).unwrap_or_default();
            let mut spoke = false;
            let Some(split) = open.iter().position(|block| {
                let thought = matches!(block, Content::Thinking { .. });
                let beat = spoke && thought;
                spoke |= matches!(block, Content::Text { text, .. } if !text.is_empty());
                beat
            }) else {
                return;
            };
            let head = open.get(..split).unwrap_or_default();
            self.live_thought = crate::transcript::thinking_of(head);
            self.flush_thought();
            self.live_markdown = crate::transcript::prose_of(head);
            self.pacing.prose.snap(self.live_markdown.len());
            self.commit_prose(self.live_markdown.len(), true);
            self.clear_live();
            self.history.seal();
            self.segment += split;
        }
    }

    pub(super) fn reduce_message_end(&mut self, message: &AgentMessage) {
        match message {
            AgentMessage::Assistant {
                content,
                stop_reason,
                error_message,
                usage,
                ..
            } => {
                self.spent.record(usage);
                self.session_tokens.record(usage);
                self.turn_spent.record(usage);
                self.turn_tokens.record(usage);
                self.requests = self.requests.saturating_add(1);
                self.close_segments(content);
                let open = content.get(self.segment..).unwrap_or_default();
                // Incident: an error end carries no content and erased text the reader saw, so the end
                // replaces what streamed only when it extends it.
                let thought = crate::transcript::thinking_of(open);
                if thought.starts_with(self.live_thought.as_str()) {
                    self.live_thought = thought;
                }
                self.flush_thought();
                let prose = crate::transcript::prose_of(open);
                if prose.starts_with(self.live_markdown.as_str()) {
                    self.live_markdown = prose;
                }
                self.commit_prose(self.live_markdown.len(), true);
                self.commit_visuals(&crate::transcript::prose_of(content));
                self.reset_live();
                // A retried stream fails with the same words twice; one line says it.
                let text = error_message
                    .clone()
                    .unwrap_or_else(|| "provider error".to_owned());
                let repeated = matches!(self.history.last(), Some(Cell::Notice { text: last }) if *last == text);
                if *stop_reason == StopReason::Error && !repeated {
                    self.commit_cell(&Cell::Notice { text });
                }
            }
            // `display: false` is the model's alone; the todo prelude leaked as a dozen callouts.
            AgentMessage::Custom {
                custom_type,
                content,
                display: true,
                details,
                ..
            } => self.commit_cell(&super::asks::custom_cell(
                custom_type,
                content,
                details.as_ref(),
            )),
            _ => {}
        }
    }

    /// Incident: the runtime appends an accepted draft as its own message, so the prose it repeats
    /// printed the reply twice; that prose leaves scrollback when the copy starts.
    pub(crate) fn take_back(&mut self, cells: &[usize]) {
        if self.history.blank_prose(cells) {
            self.pending_repaint = true;
        }
    }

    /// A focused child's end commits into the same history, never as the parent's own prose.
    pub(super) fn reduce_child_end(&mut self, message: &AgentMessage) {
        let parent = std::mem::take(&mut self.answer.parent);
        self.reduce_message_end(message);
        self.answer.parent = parent;
    }

    /// Moves both cursors by the time since the last tick; true when a frame is owed.
    pub fn step_reveal(&mut self, now: Instant) -> bool {
        let pace = self.pacing.pace;
        let moved = self.pacing.thought.advance(&self.live_thought, now, pace)
            | self.pacing.prose.advance(&self.live_markdown, now, pace);
        if moved {
            self.commit_stable_thought();
            self.commit_stable_prefix();
            self.scheduler.request();
        }
        moved
    }

    pub(crate) fn reveal_behind(&self) -> bool {
        self.pacing.prose.behind(self.live_markdown.len())
            || self.pacing.thought.behind(self.live_thought.len())
    }

    pub fn reveal_wake(&self) -> Duration {
        let moving = |reveal: &Reveal, len: usize| reveal.behind(len) && !reveal.waiting();
        if moving(&self.pacing.prose, self.live_markdown.len())
            || moving(&self.pacing.thought, self.live_thought.len())
        {
            FRAME
        } else {
            Duration::MAX
        }
    }
}

fn fold(streaming: &mut Option<AgentMessage>, event: &AssistantMessageEvent) {
    match event {
        AssistantMessageEvent::Start { partial: whole }
        | AssistantMessageEvent::Done { message: whole, .. }
        | AssistantMessageEvent::Error { error: whole, .. } => *streaming = Some(whole.clone()),
        delta => {
            if let Some(message) = streaming.as_mut() {
                apply(message, delta);
            }
        }
    }
}

/// A child's stream folds into its cell's answer; true when the cell changed.
pub(super) fn fold_child(
    tasks: &mut std::collections::HashMap<String, TaskState>,
    child_id: &str,
    event: &AgentEvent,
) -> bool {
    let Some(state) = tasks.get_mut(child_id) else {
        return false;
    };
    match event {
        AgentEvent::MessageStart {
            message: message @ AgentMessage::Assistant { .. },
        } => {
            state.streaming = Some(message.clone());
            false
        }
        AgentEvent::MessageUpdate {
            assistant_message_event,
        } => {
            fold(&mut state.streaming, assistant_message_event);
            if let Some(AgentMessage::Assistant { content, .. }) = &state.streaming {
                state.cell.keep_answer(crate::transcript::text_of(content));
                return true;
            }
            false
        }
        _ => false,
    }
}

impl App {
    pub fn gate_red(&self) -> bool {
        matches!(&self.landing, Some(yi_types::lane::Landing::Open { jobs, .. })
            if jobs.iter().any(|job| job.state == yi_types::lane::JobState::Red))
    }

    pub fn landing_line(&self) -> Option<String> {
        self.landing.as_ref().map(yi_runtime::slash::landing_line)
    }

    /// A finished call leaves the live region for scrollback as its card; a todo step leaves
    /// nothing, since the HUD carries the list, and only the list's close is a row.
    pub(super) fn tool_ended(
        &mut self,
        tool_call_id: String,
        tool_name: String,
        result: &ToolResult,
        is_error: bool,
    ) {
        if tool_name == ANSWER_TOOL {
            self.tool_started.remove(&tool_call_id);
            self.answer.refused(is_error);
            return;
        }
        self.count_kind(&tool_name);
        self.last_tool = Some(tool_name.clone());
        let elapsed = self
            .tool_started
            .remove(&tool_call_id)
            .map(|since| elapsed_ms(since, self.clock.now()))
            .unwrap_or(0);
        let index = self
            .live_tools
            .iter()
            .position(|tool| tool.call_id == tool_call_id)
            .or_else(|| {
                self.live_tools
                    .iter()
                    .position(|tool| tool.status != ToolStatus::Done && tool.name == tool_name)
            });
        let mut cell = match index {
            Some(i) => self.live_tools.remove(i),
            // No start was seen, so nothing is known but the name; the
            // result below fills in the rest.
            None => ToolCell {
                name: tool_name.clone(),
                call_id: tool_call_id.clone(),
                status: ToolStatus::Running,
                summary: ToolCell::summary_of(&tool_name, ""),
                digest: None,
                preview: Vec::new(),
                elapsed_ms: 0,
                calls: 1,
                details: Value::Null,
            },
        };
        cell.elapsed_ms = elapsed;
        let text = text_of(&result.content);
        self.settle_tool(
            cell,
            &text,
            is_error,
            result.details.clone(),
            result.terminate == Some(true),
        );
        self.commit_finished_tasks();
    }

    pub(crate) fn settle_tool(
        &mut self,
        mut cell: ToolCell,
        text: &str,
        is_error: bool,
        details: Value,
        terminate: bool,
    ) {
        let is_error = yi_types::event::shown_failed(is_error, &details);
        self.projection.settled_calls.insert(cell.call_id.clone());
        cell.status = if is_error {
            ToolStatus::Failed
        } else {
            ToolStatus::Done
        };
        cell.digest = ToolCell::digest_of(&cell.name, text, &details, is_error);
        cell.preview = result_preview(text, &details);
        if cell.name == "ask_user" && !is_error && terminate {
            cell.digest = None;
            cell.preview = Vec::new();
        }
        cell.details = details;
        // The HUD carries the list; a card per step was six cards a turn.
        if cell.name == "todo" && !is_error {
            if let Some(done) = todo_finished(text) {
                self.commit_cell(&Cell::Footer { text: done });
            }
        } else {
            self.commit_cell(&Cell::Tool(cell));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_that_never_announces_counts_as_served_once_it_ends() -> Result<(), String> {
        let (sender, receiver) = std::sync::mpsc::channel();
        sender
            .send(UiEvent::Agent(AgentEvent::AgentStart))
            .map_err(|error| error.to_string())?;
        sender
            .send(UiEvent::Agent(AgentEvent::AgentEnd {
                messages: Vec::new(),
                reason: None,
            }))
            .map_err(|error| error.to_string())?;
        let mut pacing = Pacing::new(0);
        pacing.receive(&receiver);
        assert_eq!(pacing.turns, 1);
        assert_eq!(pacing.announced, 0);
        assert_eq!(pacing.pending, 0);
        Ok(())
    }

    #[test]
    fn a_turn_start_marks_the_turn_announced_and_closes_the_agent_start() -> Result<(), String> {
        let (sender, receiver) = std::sync::mpsc::channel();
        sender
            .send(UiEvent::Agent(AgentEvent::AgentStart))
            .map_err(|error| error.to_string())?;
        sender
            .send(UiEvent::Agent(AgentEvent::TurnStart))
            .map_err(|error| error.to_string())?;
        sender
            .send(UiEvent::Agent(AgentEvent::AgentEnd {
                messages: Vec::new(),
                reason: None,
            }))
            .map_err(|error| error.to_string())?;
        let mut pacing = Pacing::new(0);
        pacing.receive(&receiver);
        assert_eq!(pacing.turns, 1);
        assert_eq!(pacing.announced, 1);
        assert_eq!(pacing.pending, 0);
        Ok(())
    }
}
