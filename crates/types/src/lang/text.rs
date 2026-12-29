//! Places in a text: bytes, lines and columns, the words in it, and where they are after a change.

use std::ops::Range;
use std::sync::Arc;

use crate::acp_method::{LspItem, LspSpan};
use crate::draft::Splice;
use crate::steps::follow;

/// Where `at` is after `splice`; none when the change went through it.
pub(super) fn shifted(at: &Range<usize>, splice: &Splice) -> Option<Range<usize>> {
    let end = splice.at.saturating_add(splice.cut);
    if at.end <= splice.at {
        return Some(at.clone());
    }
    let moved = |byte: usize| {
        let after = byte.checked_sub(splice.cut)?;
        after.checked_add(splice.put.len())
    };
    (at.start >= end).then(|| Some(moved(at.start)?..moved(at.end)?))?
}

/// `text` with every edit made, all of them on the text as it was; none when two overlap. The
/// caret stands at the same word after them, or is already `placed` where the first edit puts it.
pub(super) fn put(
    text: &str,
    edits: &[(Range<usize>, String)],
    caret: usize,
    placed: bool,
) -> Option<(String, usize)> {
    let first = edits.first().map(|(at, _)| at.start);
    let mut caret = caret;
    let mut sorted: Vec<&(Range<usize>, String)> = edits.iter().collect();
    sorted.sort_by_key(|(at, _)| (at.start, at.end));
    let (mut made, mut from) = (String::with_capacity(text.len()), 0_usize);
    let was = caret;
    for (at, new) in sorted {
        made.push_str(text.get(from..at.start)?);
        made.push_str(new);
        from = at.end;
        let before = if placed {
            Some(at.end) <= first && Some(at.start) != first
        } else {
            at.end <= was
        };
        if before {
            caret = caret.saturating_add(new.len()).saturating_sub(at.len());
        }
    }
    made.push_str(text.get(from..)?);
    let caret = caret.min(made.len());
    let caret = (0..=caret).rev().find(|at| made.is_char_boundary(*at))?;
    Some((made, caret))
}

#[cfg(test)]
thread_local!(pub(super) static COUNTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

/// Where each line of a text starts, for places counted in lines and characters.
pub(super) struct Lines<'a> {
    pub(super) text: &'a str,
    pub(super) starts: Arc<[usize]>,
}

impl<'a> Lines<'a> {
    pub(super) fn of(text: &'a str) -> Self {
        #[cfg(test)]
        COUNTED.set(COUNTED.get().saturating_add(1));
        let starts = text.match_indices('\n').map(|(at, _)| at.saturating_add(1));
        let starts = std::iter::once(0).chain(starts).collect();
        Self { text, starts }
    }

    pub(super) fn place(&self, at: usize) -> (u32, u32) {
        let line = self.starts.partition_point(|start| *start <= at);
        let start = self.starts.get(line.saturating_sub(1)).copied();
        let head = self.text.get(start.unwrap_or_default()..at);
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        let col = head.map_or(0, |head| head.chars().count());
        (count(line), count(col).saturating_add(1))
    }

    pub(super) fn byte(&self, line: u32, col: u32) -> usize {
        let nth = |n: u32| usize::try_from(n).unwrap_or(usize::MAX).saturating_sub(1);
        let Some(start) = self.starts.get(nth(line)) else {
            return self.text.len();
        };
        let rest = self.text.get(*start..).unwrap_or_default();
        let rest = rest.split('\n').next().unwrap_or_default();
        let into = rest.char_indices().nth(nth(col));
        start.saturating_add(into.map_or(rest.len(), |(at, _)| at))
    }

    pub(super) fn bytes(&self, span: LspSpan) -> Range<usize> {
        let start = self.byte(span.line, span.col);
        start..self.byte(span.end_line, span.end_col).max(start)
    }

    /// `items` with their places in the file at `path` as they are in `now`, without those whose
    /// words were changed. Incident: a definition led to the line above, for another app added one.
    pub(super) fn moved(&self, items: Vec<LspItem>, path: &str, now: &Lines<'_>) -> Vec<LspItem> {
        let all = Splice::all_between(self.text, now.text);
        let moves = |mut item: LspItem| {
            if let Some(at) = item.at.filter(|_| item.path == path) {
                let was = self.bytes(at);
                let (start, end) = follow(&all, was.start, was.end);
                now.text
                    .get(start..end)
                    .filter(|words| self.text.get(was) == Some(*words))?;
                let ((line, col), (end_line, end_col)) = (now.place(start), now.place(end));
                item.at = Some(LspSpan {
                    line,
                    col,
                    end_line,
                    end_col,
                });
            }
            Some(item)
        };
        items.into_iter().filter_map(moves).collect()
    }
}

/// The bytes of `text` a span names.
#[must_use]
pub fn bytes(text: &str, span: LspSpan) -> Range<usize> {
    Lines::of(text).bytes(span)
}

/// The line and column of a byte, both from 1, the column in characters.
#[must_use]
pub fn place(text: &str, at: usize) -> (u32, u32) {
    Lines::of(text).place(at.min(text.len()))
}

/// The byte the call `head` ends in opens at, or its line where it opened further up.
pub(super) fn call_at(head: &str) -> usize {
    let line = head.rfind('\n').map_or(0, |at| at.saturating_add(1));
    let mut shut = 0_usize;
    for (at, c) in head.char_indices().rev().take_while(|(at, _)| *at >= line) {
        match c {
            ')' => shut = shut.saturating_add(1),
            '(' if shut == 0 => return at,
            '(' => shut = shut.saturating_sub(1),
            _ => {}
        }
    }
    line
}

pub(super) fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where the word that ends `head` starts.
#[must_use]
pub fn word_start(head: &str) -> usize {
    let word = head.chars().rev().take_while(|c| in_word(*c));
    head.len().saturating_sub(word.map(char::len_utf8).sum())
}

/// The word `text` has at the byte `at`, or that ends there; empty when there is none.
#[must_use]
pub fn word(text: &str, at: usize) -> Range<usize> {
    let (head, tail) = text.split_at_checked(at).unwrap_or((text, ""));
    let rest = tail.chars().take_while(|c| in_word(*c));
    let end = head.len().saturating_add(rest.map(char::len_utf8).sum());
    word_start(head)..end
}

/// Whether the word at a line and column, both from 1, is `name`.
#[must_use]
pub fn named(text: &str, line: u32, col: u32, name: &str) -> bool {
    text.get(word(text, Lines::of(text).byte(line, col))) == Some(name)
}

/// How well a completion fits what is typed, the best first: its start, its start in any case,
/// then its letters in order.
#[must_use]
pub fn rank(by: &str, typed: &str) -> Option<u8> {
    if by.starts_with(typed) {
        return Some(0);
    }
    let (by, typed) = (by.to_lowercase(), typed.to_lowercase());
    if by.starts_with(&typed) {
        return Some(1);
    }
    let mut letters = by.chars();
    (typed.chars())
        .all(|wanted| letters.any(|letter| letter == wanted))
        .then_some(2)
}
