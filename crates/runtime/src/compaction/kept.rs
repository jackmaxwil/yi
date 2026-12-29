//! What a compaction carries over word for word: the files the session edited, read again from
//! disk, and the results the model pinned. A summary says what a file does, never its lines.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};
use yi_context::{Charge, Tokens};
use yi_loop::interrupt::InterruptSignal;
use yi_types::entry::Entry;
use yi_types::message::{AgentMessage, UserContent, join_text};
use yi_types::same_file;

use super::LoopRequest;
use crate::reclaim::{Cut, brief, calls};

/// The custom type of the one message that holds them; the next compaction drops it and reads anew.
pub const KEPT: &str = "compaction_kept";
/// Every request until the next compaction carries this, so it stays half the kept recent work.
const KEPT_CAP: Tokens = Tokens(10_000);
/// Rows this close are one range: the row that says lines are missing costs as much as they do.
const RANGE_GAP: u64 = 3;
const INTRO: &str = "Carried over word for word by the compaction: the files you edited, as they are on disk now, and the results you pinned. The tags are current, so edit from these lines without reading the files again.";

struct Item {
    head: String,
    rows: Vec<String>,
    near: usize,
    next: String,
}

impl Item {
    /// The item whole, or the rows around `near` that fit `room`, with the cut named.
    fn fit(&self, room: Tokens, cap: Tokens, charge: Charge) -> Option<String> {
        if self.rows.is_empty() {
            return None;
        }
        let whole = format!("{}\n{}", self.head, self.rows.join("\n"));
        if charge.text(&whole) <= room {
            return Some(whole);
        }
        let notice = |kept: usize| {
            let limit = usize::try_from(cap.0).unwrap_or(usize::MAX);
            yi_tools::cut_row(
                kept,
                self.rows.len(),
                "lines",
                "KEPT_CAP",
                limit,
                &self.next,
            )
        };
        let cost = |text: &str| charge.text(text).saturating_add(Tokens(1));
        let mut left = room.0.checked_sub(
            cost(&self.head)
                .saturating_add(cost(&notice(self.rows.len())))
                .0,
        )?;
        let near = self.near.min(self.rows.len());
        let (mut from, mut to) = (near, near);
        loop {
            let mut grew = false;
            for forward in [true, false] {
                let at = match forward {
                    true => Some(to),
                    false => from.checked_sub(1),
                };
                let Some((at, row)) = at.and_then(|at| Some((at, self.rows.get(at)?))) else {
                    continue;
                };
                let Some(rest) = left.checked_sub(cost(row).0) else {
                    continue;
                };
                left = rest;
                grew = true;
                match forward {
                    true => to = at.saturating_add(1),
                    false => from = at,
                }
            }
            if !grew {
                break;
            }
        }
        let rows = self.rows.get(from..to).filter(|rows| !rows.is_empty())?;
        Some(format!(
            "{}\n{}\n{}",
            self.head,
            rows.join("\n"),
            notice(rows.len())
        ))
    }
}

/// A numbered row of a file view, `12:text`.
fn numbered(row: &str) -> Option<u64> {
    row.split_once(':')?.0.parse().ok()
}

fn header_path(row: &str) -> Option<String> {
    let header = yi_tools::hashline::tokenizer::try_parse_header(row)?;
    header.file_hash.map(|_| header.path)
}

/// Every line shown, by file: a read, a search hit, a refused edit's rows, or what the last
/// compaction carried over.
fn shown(messages: &[AgentMessage]) -> BTreeMap<String, BTreeSet<u64>> {
    let mut shown: BTreeMap<String, BTreeSet<u64>> = BTreeMap::new();
    for message in messages {
        let text = match message {
            AgentMessage::ToolResult { content, .. } => join_text(content, "\n"),
            AgentMessage::Custom {
                custom_type,
                content: UserContent::Text(text),
                ..
            } if custom_type == KEPT => text.clone(),
            _ => continue,
        };
        let mut path = None;
        for row in text.lines() {
            if let Some(found) = header_path(row) {
                path = Some(found);
            } else if let (Some(path), Some(number)) = (&path, numbered(row)) {
                shown.entry(path.clone()).or_default().insert(number);
            }
        }
    }
    shown
}

fn lines_of(shown: &BTreeMap<String, BTreeSet<u64>>, path: &str) -> BTreeSet<u64> {
    (shown.iter())
        .filter(|(name, _)| same_file(name, path))
        .flat_map(|(_, lines)| lines.iter().copied())
        .collect()
}

struct Edited {
    path: String,
    line: Option<u64>,
    added: u64,
    removed: u64,
    /// Written whole, so its text was in the call and no result ever showed it.
    written: bool,
}

/// `updated; +3 -1 at line 12`, the row an edit's reply prints under each header.
fn edit_counts(row: &str) -> (u64, u64, Option<u64>) {
    let sign = |sign: char| {
        (row.split_whitespace())
            .find_map(|word| word.strip_prefix(sign)?.parse::<u64>().ok())
            .unwrap_or(0)
    };
    let line = (row.rsplit_once("at line ")).and_then(|(_, line)| line.trim().parse().ok());
    (sign('+'), sign('-'), line)
}

fn edited(messages: &[AgentMessage]) -> Vec<Edited> {
    let mut found: Vec<Edited> = Vec::new();
    let mut note = |path: String, counts: (u64, u64, Option<u64>), written: bool| {
        let at = found.iter().position(|file| same_file(&file.path, &path));
        let before = at.map(|at| found.remove(at));
        let (added, removed, line) = counts;
        let before = before.as_ref();
        found.push(Edited {
            path,
            line: line.or(before.and_then(|file| file.line)),
            added: added.saturating_add(before.map_or(0, |file| file.added)),
            removed: removed.saturating_add(before.map_or(0, |file| file.removed)),
            written: written || before.is_some_and(|file| file.written),
        });
    };
    for (message, call) in messages.iter().zip(calls(messages)) {
        let AgentMessage::ToolResult {
            content,
            is_error: false,
            ..
        } = message
        else {
            continue;
        };
        match call.map(|(name, _)| name) {
            Some(name @ ("edit" | "write")) => {
                let text = join_text(content, "\n");
                let mut rows = text.lines().peekable();
                while let Some(row) = rows.next() {
                    if let Some(path) = header_path(row) {
                        let counts = rows.peek().map_or((0, 0, None), |row| edit_counts(row));
                        note(path, counts, name == "write");
                    }
                }
            }
            Some("ipython") => {
                let mut ops = yi_context::FileOps::default();
                yi_context::details::extract_file_ops_kept(message, &mut ops, |row| row.ok);
                for path in ops.edited {
                    note(path, (0, 0, None), false);
                }
                for path in ops.written {
                    note(path, (0, 0, None), true);
                }
            }
            _ => {}
        }
    }
    found.reverse();
    found
}

/// The ranges that hold `lines` wherever the edits moved them: a line moves down by at most what
/// was added and up by at most what was removed.
fn ranges(lines: &BTreeSet<u64>, file: &Edited) -> Vec<[u64; 2]> {
    let mut ranges: Vec<[u64; 2]> = Vec::new();
    for line in lines {
        let start = line.saturating_sub(file.removed).max(1);
        let end = line.saturating_add(file.added);
        match ranges.last_mut() {
            Some([_, last]) if start <= last.saturating_add(RANGE_GAP) => *last = end.max(*last),
            _ => ranges.push([start, end]),
        }
    }
    ranges
}

/// The file as the session's own `read` prints it now, so its walls hold and an edit takes the tag.
async fn read_again(
    request: &LoopRequest,
    file: &Edited,
    lines: &BTreeSet<u64>,
    signal: &InterruptSignal,
) -> Option<Item> {
    let read = request.read.as_ref()?;
    let ask = |ranges: Option<Vec<[u64; 2]>>| {
        let mut args = Map::new();
        args.insert("path".to_owned(), json!(file.path));
        if let Some(ranges) = ranges {
            args.insert("ranges".to_owned(), json!(ranges));
        }
        read.execute(KEPT, args, signal)
    };
    let mut outcome = ask((!lines.is_empty()).then(|| ranges(lines, file))).await;
    // The file shrank under the ranges: what is left of it is asked for whole.
    if outcome.is_error && !lines.is_empty() {
        outcome = ask(None).await;
    }
    if outcome.is_error {
        return None;
    }
    let text = join_text(&outcome.result.content, "\n");
    let mut rows = text.lines().skip_while(|row| header_path(row).is_none());
    let head = rows.next()?.to_owned();
    // The adapter's advice to a model that asked is no part of the file.
    let rows: Vec<String> = rows
        .filter(|row| numbered(row).is_some() || row.starts_with('['))
        .map(str::to_owned)
        .collect();
    let at = file.line.unwrap_or(0);
    let near = (rows.iter())
        .position(|row| numbered(row).is_some_and(|number| number >= at))
        .unwrap_or(0);
    Some(Item {
        head,
        rows,
        near,
        next: format!("read({})", Value::from(file.path.as_str())),
    })
}

/// The pinned results the kept tail does not hold, newest first.
fn pinned(entries: &[Entry], tail: &[AgentMessage]) -> Vec<Item> {
    let cut = Cut::fold(entries);
    let stored: Vec<(&str, &AgentMessage)> = (entries.iter())
        .filter_map(|entry| match entry {
            Entry::Message { id, message, .. } => Some((id.as_str(), message)),
            _ => None,
        })
        .collect();
    let messages: Vec<&AgentMessage> = stored.iter().map(|(_, message)| *message).collect();
    (stored.iter().zip(calls(&messages)).rev())
        .filter(|((_, message), _)| cut.pinned(message) && !tail.contains(message))
        .filter_map(|((id, message), call)| {
            let AgentMessage::ToolResult { content, .. } = message else {
                return None;
            };
            let call = call.map_or_else(|| "a tool call".to_owned(), brief);
            Some(Item {
                head: format!("[pinned: {call}]"),
                rows: join_text(content, "\n")
                    .lines()
                    .map(str::to_owned)
                    .collect(),
                near: 0,
                next: format!("read(\"history://self/{id}\")"),
            })
        })
        .collect()
}

/// The message being filled: what it holds, and what is left of its cap.
struct Tray {
    parts: Vec<String>,
    room: u64,
    cap: Tokens,
    charge: Charge,
    kept: usize,
    total: usize,
    left_out: Option<String>,
}

impl Tray {
    /// The row that names what stayed out; it is paid for before anything is kept.
    fn rest(&self, next: &str) -> String {
        yi_tools::cut_row(
            self.kept,
            self.total,
            "edited files and pinned results",
            "KEPT_CAP",
            usize::try_from(self.cap.0).unwrap_or(usize::MAX),
            next,
        )
    }

    fn take(&mut self, item: Item) {
        let row = self.charge.text(&self.rest(&item.next)).0;
        let free = Tokens(self.room.saturating_sub(row));
        match item.fit(free, self.cap, self.charge) {
            Some(text) => {
                let spent = self.charge.text(&text).0.saturating_add(1);
                self.room = self.room.saturating_sub(spent);
                self.parts.push(text);
                self.kept = self.kept.saturating_add(1);
            }
            None => drop(self.left_out.get_or_insert(item.next)),
        }
    }
}

/// The message that leads the kept tail: `None` when nothing the session edited or pinned left
/// the view with the history.
pub(super) async fn kept(
    (messages, entries): (&[AgentMessage], &[Entry]),
    tail: &[AgentMessage],
    request: &LoopRequest,
    (recent, charge): (Tokens, Charge),
    signal: &InterruptSignal,
) -> Option<AgentMessage> {
    let cap = KEPT_CAP.min(recent);
    let pins = pinned(entries, tail);
    let (before, still, in_tail) = (shown(messages), shown(tail), edited(tail));
    let mut files = Vec::new();
    for file in edited(messages) {
        let lines = lines_of(&before, &file.path);
        let gone: BTreeSet<u64> = (lines.difference(&lines_of(&still, &file.path)))
            .copied()
            .collect();
        let authored =
            (in_tail.iter()).any(|kept| kept.written && same_file(&kept.path, &file.path));
        if !gone.is_empty() || (lines.is_empty() && file.written && !authored) {
            files.push((file, gone));
        }
    }
    let mut tray = Tray {
        parts: vec![INTRO.to_owned()],
        room: cap.0.checked_sub(charge.text(INTRO).0)?,
        cap,
        charge,
        kept: 0,
        total: pins.len().saturating_add(files.len()),
        left_out: None,
    };
    pins.into_iter().for_each(|pin| tray.take(pin));
    for (file, lines) in &files {
        match read_again(request, file, lines, signal).await {
            Some(item) => tray.take(item),
            // Deleted since, or refused to this session: there is nothing to point at.
            None => tray.total = tray.total.saturating_sub(1),
        }
    }
    if let Some(next) = tray.left_out.take() {
        let row = tray.rest(&next);
        tray.parts.push(row);
    }
    (tray.kept > 0).then(|| AgentMessage::Custom {
        custom_type: KEPT.to_owned(),
        content: UserContent::Text(tray.parts.join("\n\n")),
        display: false,
        details: None,
        timestamp: yi_session::now_ms(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ten rows of 30 bytes each, 11 tokens a row with its newline, edited at the sixth.
    fn item() -> Item {
        Item {
            head: "[a.rs#0A1B]".to_owned(),
            rows: (1..=10)
                .map(|row| format!("{row}:{}", "\u{ef}".repeat(14)))
                .collect(),
            near: 5,
            next: "read(\"a.rs\")".to_owned(),
        }
    }

    /// Dies with a cut nobody is told of, at the limit and one token under it.
    #[test]
    fn an_item_over_the_room_keeps_the_rows_around_the_edit_and_says_so() -> Result<(), String> {
        let (item, charge) = (item(), Charge::default());
        let whole = format!("{}\n{}", item.head, item.rows.join("\n"));
        let size = charge.text(&whole);
        assert_eq!(item.fit(size, KEPT_CAP, charge), Some(whole));
        let room = Tokens(size.0.saturating_sub(1));
        let cut = item.fit(room, KEPT_CAP, charge).ok_or("nothing kept")?;
        assert!(charge.text(&cut) <= room, "{cut}");
        let rows: Vec<&str> = cut.lines().collect();
        let shown: Vec<u64> = rows.iter().filter_map(|row| numbered(row)).collect();
        assert!(shown.contains(&6) && shown.len() < 10, "{cut}");
        let (first, last) = (shown.first().copied(), shown.last().copied());
        assert_eq!(
            shown,
            (first.unwrap_or(0)..=last.unwrap_or(0)).collect::<Vec<_>>()
        );
        let notice = format!(
            "[\u{2026} {} of 10 lines (KEPT_CAP 10000); the rest: read(\"a.rs\")]",
            shown.len()
        );
        assert_eq!(rows.last(), Some(&notice.as_str()));
        assert_eq!(item.fit(Tokens(20), KEPT_CAP, charge), None);
        Ok(())
    }

    /// Dies with the lines an edit pushed down falling out of the range read again.
    #[test]
    fn the_ranges_hold_the_shown_lines_wherever_the_edits_moved_them() {
        let mut file = Edited {
            path: "a.rs".to_owned(),
            line: None,
            added: 0,
            removed: 0,
            written: false,
        };
        let lines = BTreeSet::from([10, 11, 12, 80]);
        assert_eq!(ranges(&lines, &file), [[10, 12], [80, 80]]);
        (file.added, file.removed) = (20, 10);
        assert_eq!(ranges(&lines, &file), [[1, 32], [70, 100]]);
        assert_eq!(edit_counts("updated; +20 -10 at line 7"), (20, 10, Some(7)));
    }
}
