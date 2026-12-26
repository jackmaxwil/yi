//! The last turn as timed steps, read from the entries the session stored: a model call runs from the
//! entry before it to its own, a tool call from there to its result.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};
use yi_types::entry::Entry;
use yi_types::message::{AgentMessage, Content};
use yi_types::subagent::{CHILD_ENTRY, ChildEnded, ChildExit, ChildTrail};

use super::{Row, Tone, clean};

/// The most telling argument of a tool call, and what a list calls it.
const TARGETS: [(&str, &str); 8] = [
    ("path", "file"),
    ("file_path", "file"),
    ("file", "file"),
    ("pattern", "looked for"),
    ("query", "looked for"),
    ("command", "command"),
    ("code", "code"),
    ("url", "url"),
];

pub(super) fn target(arguments: &Map<String, Value>) -> Option<(&'static str, &str)> {
    let mut found = TARGETS.iter();
    found.find_map(|(key, what)| Some((*what, arguments.get(*key)?.as_str()?)))
}

/// A short count: `212`, `3.1K`.
fn short(count: u64) -> String {
    if count < 1_000 {
        return count.to_string();
    }
    format!("{}.{}K", count / 1_000, count % 1_000 / 100)
}

fn length(ms: u64) -> String {
    match ms {
        0..1_000 => format!("{ms} ms"),
        _ => format!("{}.{} s", ms / 1_000, ms % 1_000 / 100),
    }
}

fn starts(ms: u64) -> String {
    match ms {
        0 => "0".to_owned(),
        _ => format!("+{}.{}", ms / 1_000, ms % 1_000 / 100),
    }
}

fn money(dollars: f64) -> String {
    format!("${dollars:.2}")
}

fn tokens(count: i64) -> u64 {
    u64::try_from(count).unwrap_or(0)
}

/// The longest one build reads for; what is left of a long turn is read by the ticks after it.
pub(crate) const SLICE: Duration = Duration::from_millis(5);

/// The last turn as far as it was read. Its rows stay from one build to the next, so a build reads
/// only the entries that came since.
#[derive(Default)]
pub(crate) struct Trace {
    /// The entries read, and the last one's id: a branch without it there is read anew.
    read: usize,
    at: String,
    number: usize,
    title: String,
    origin: u64,
    last: u64,
    children: usize,
    edited: BTreeSet<String>,
    cost: f64,
    spent: u64,
}

/// The words of a prompt a person sent: a turn starts at one.
fn asked(entry: &Entry) -> Option<&AgentMessage> {
    match entry {
        Entry::Message {
            message: message @ AgentMessage::User { attribution, .. },
            timestamp,
            ..
        } if attribution.reads_as_typed(*timestamp) => Some(message),
        _ => None,
    }
}

fn took(row: &mut Row, tail: String) {
    if let Some(fact) = row.more.get_mut(1) {
        *fact = format!("took: {tail}");
    }
    row.tail = tail;
}

impl Trace {
    /// Reads what `entries` holds past the last build into `rows`, for one `slice`; says whether it
    /// read them all.
    pub(crate) fn read(
        &mut self,
        rows: &mut Vec<Row>,
        entries: &[&Entry],
        slice: Duration,
    ) -> bool {
        let began = Instant::now();
        let last = self.read.checked_sub(1).and_then(|at| entries.get(at));
        if last.is_none_or(|entry| entry.id() != self.at) {
            *self = Self::default();
            rows.clear();
            let Some(first) = entries.iter().rposition(|entry| asked(entry).is_some()) else {
                return true;
            };
            let earlier = entries.iter().take(first);
            self.number = earlier.filter(|entry| asked(entry).is_some()).count();
            self.read = first;
        }
        for entry in entries.iter().skip(self.read) {
            self.step(entry, rows);
            self.read = self.read.saturating_add(1);
            entry.id().clone_into(&mut self.at);
            if began.elapsed() >= slice {
                break;
            }
        }
        self.read >= entries.len()
    }

    /// Times what still runs. `live` is what a step with no end is waiting for, or none when the
    /// turn is over; `now` is Unix milliseconds.
    pub(crate) fn time(&self, rows: &mut [Row], live: Option<&str>, now: u64) {
        let Some((turn, steps)) = rows.split_first_mut() else {
            return;
        };
        for row in steps.iter_mut().filter(|row| row.waits.is_some()) {
            let child = row.id.starts_with("child/");
            let (tail, tone) = match (live, child) {
                (None, _) => ("no result".to_owned(), Tone::Bad),
                (Some(state), _) => (
                    format!("{state} · {}…", length(now.saturating_sub(row.from))),
                    if child { Tone::Good } else { Tone::Plain },
                ),
            };
            took(row, tail);
            row.tone = tone;
        }
        let end = live.map_or(self.last, |_| now.max(self.last));
        let took = length(end.saturating_sub(self.origin));
        turn.tail = live.map_or_else(|| took.clone(), |state| format!("{state} · {took}…"));
        turn.more = vec![
            format!("asked: {}", self.title),
            format!("steps: {}", steps.len()),
            format!("agents: {}", self.children),
            format!("cost: {}", money(self.cost)),
            format!("tokens: {}", short(self.spent)),
        ];
        if !self.edited.is_empty() {
            let files = yi_tui::cell::count_label(self.edited.len(), "file");
            turn.more.push(format!("changed: {files}"));
        }
    }

    /// Puts a step where it started: a child spawned in an earlier turn is told of only at its end.
    fn push(&self, rows: &mut Vec<Row>, mut row: Row, facts: Vec<String>) {
        row.depth = 1;
        row.lead = starts(row.from.saturating_sub(self.origin));
        row.more = vec![
            format!("started: {} s", row.lead),
            format!("took: {}", row.tail),
        ];
        row.more.extend(facts);
        let before = rows.iter().rposition(|step| step.from <= row.from);
        rows.insert(before.map_or(0, |at| at.saturating_add(1)), row);
    }

    fn step(&mut self, entry: &Entry, rows: &mut Vec<Row>) {
        let at = entry.timestamp();
        if let Some(message) = asked(entry) {
            *self = Self {
                read: self.read,
                number: self.number.saturating_add(1),
                title: clean(&message.plain_text()),
                origin: at,
                last: at,
                ..Self::default()
            };
            *rows = vec![Row {
                id: format!("turn/{}", entry.id()),
                lead: "0".to_owned(),
                text: format!("Turn {} · {}", self.number, self.title),
                ..Row::default()
            }];
            return;
        }
        match entry {
            Entry::Custom {
                custom_type,
                data: Some(data),
                ..
            } if custom_type == CHILD_ENTRY => {
                if let Ok(trail) = serde_json::from_value(data.clone()) {
                    self.child(rows, trail, at);
                }
            }
            Entry::Message { id, message, .. } => {
                match message {
                    AgentMessage::Assistant { .. } => self.model(rows, id, message, at),
                    AgentMessage::ToolResult { .. } => result(rows, message, at),
                    _ => {}
                }
                self.last = at.max(self.last);
            }
            _ => {}
        }
    }

    fn model(&mut self, rows: &mut Vec<Row>, id: &str, message: &AgentMessage, at: u64) {
        let AgentMessage::Assistant {
            content,
            model,
            usage,
            ..
        } = message
        else {
            return;
        };
        let read = tokens(usage.input).saturating_add(tokens(usage.cache_read));
        let wrote = tokens(usage.output);
        let cost = usage.cost.total.as_f64().unwrap_or(0.0);
        self.cost += cost;
        self.spent = self.spent.saturating_add(read).saturating_add(wrote);
        let mut facts = vec![
            format!("model: {}", clean(model)),
            format!("read: {} tokens", short(read)),
            format!("wrote: {} tokens", short(wrote)),
        ];
        let ran = at.saturating_sub(self.last);
        if let Some(speed) = wrote
            .saturating_mul(1_000)
            .checked_div(ran)
            .filter(|s| *s > 0)
        {
            facts.push(format!("speed: {speed} tokens a second"));
        }
        facts.push(format!("cost: {}", money(cost)));
        let mut calls = Vec::new();
        for (at_block, block) in content.iter().enumerate() {
            let Content::ToolCall {
                id: call,
                name,
                arguments,
                ..
            } = block
            else {
                continue;
            };
            let mut facts = vec![format!("tool: {}", clean(name))];
            let mut title = clean(name);
            if let Some((what, said)) = target(arguments) {
                let shown = clean(said);
                let leaf = (shown.rsplit('/').next()).filter(|_| what == "file");
                title = format!("{title} {}", leaf.unwrap_or(&shown));
                facts.push(format!("{what}: {shown}"));
                let edits = matches!(
                    name.as_str(),
                    "edit" | "write" | "apply_patch" | "multi_edit"
                );
                if edits && what == "file" {
                    self.edited.insert(said.to_owned());
                }
            }
            calls.push(name.as_str());
            let step = Row {
                id: format!("tool/{id}/{at_block}"),
                text: title,
                from: at,
                waits: Some(call.clone()),
                ..Row::default()
            };
            self.push(rows, step, facts);
        }
        if !calls.is_empty() {
            facts.push(format!("decided: {}", clean(&calls.join(", "))));
        }
        let step = Row {
            id: format!("model/{id}"),
            text: "model".to_owned(),
            tail: length(ran),
            from: self.last,
            tone: Tone::Dim,
            ..Row::default()
        };
        self.push(rows, step, facts);
    }

    fn child(&mut self, rows: &mut Vec<Row>, trail: ChildTrail, at: u64) {
        let (id, name, from) = match &trail {
            ChildTrail::Spawned(child) => (&child.id, &child.name, at),
            ChildTrail::Ended(child) => {
                let ran = child.elapsed_ms.unwrap_or(0);
                (&child.id, &child.name, at.saturating_sub(ran))
            }
            ChildTrail::Other => return,
        };
        let id = format!("child/{}", id.as_str());
        let known = |rows: &[Row]| rows.iter().rposition(|row| row.id == id);
        if matches!(trail, ChildTrail::Spawned(_)) || known(rows).is_none() {
            let step = Row {
                id: id.clone(),
                text: format!("child · {}", clean(name)),
                from,
                waits: Some(id.clone()),
                ..Row::default()
            };
            self.children = self.children.saturating_add(1);
            self.push(rows, step, vec![format!("agent: {}", clean(name))]);
        }
        let ChildTrail::Ended(child) = &trail else {
            return;
        };
        if let Some(row) = known(rows).and_then(|at| rows.get_mut(at)) {
            let failed = child.exit != ChildExit::Completed;
            row.end(at, if failed { Tone::Bad } else { Tone::Good });
            row.more.extend(ended(child));
        }
    }
}

/// Invariant: some providers count call ids from zero in every reply, so a result ends the last open
/// step with its id.
fn result(rows: &mut [Row], message: &AgentMessage, at: u64) {
    let AgentMessage::ToolResult {
        tool_call_id,
        tool_name,
        details,
        is_error,
        ..
    } = message
    else {
        return;
    };
    let open = |row: &&mut Row| row.waits.as_ref() == Some(tool_call_id);
    let Some(row) = rows.iter_mut().rev().find(open) else {
        return;
    };
    let ran = details.as_ref().and_then(|d| d.get("durationMs")?.as_u64());
    let end = ran.map_or(at, |ran| row.from.saturating_add(ran));
    row.end(end, if *is_error { Tone::Bad } else { Tone::Plain });
    let said = message.plain_text();
    let got = if tool_name == "read" {
        Some(yi_tui::cell::count_label(said.lines().count(), "line"))
    } else {
        said.lines().find(|line| !line.trim().is_empty()).map(clean)
    };
    row.more.extend(got.map(|got| format!("got: {got}")));
}

impl Row {
    fn end(&mut self, at: u64, tone: Tone) {
        self.waits = None;
        self.tone = tone;
        took(self, length(at.saturating_sub(self.from)));
    }
}

fn ended(child: &ChildEnded) -> Vec<String> {
    let state = match &child.exit {
        ChildExit::Completed => "completed",
        ChildExit::Failed { .. } => "failed",
        ChildExit::Interrupted => "interrupted",
        ChildExit::Reaped => "reaped",
        ChildExit::Repossessed => "taken back",
        ChildExit::Other => "ended",
    };
    let mut facts = vec![format!("tokens: {}", short(child.tokens))];
    let cost = child.cost.as_ref().and_then(serde_json::Number::as_f64);
    facts.extend(cost.map(|cost| format!("cost: {}", money(cost))));
    facts.push(format!("state: {state}"));
    facts.extend((child.error.as_ref()).map(|error| format!("error: {}", clean(error))));
    let said = child.answer_preview.as_ref();
    facts.extend(said.map(|said| format!("said: {}", clean(said))));
    facts
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECORDED: [&str; 2] = [
        include_str!("../../../tui/tests/fixtures/sessions/01a0d6e4.jsonl"),
        include_str!("../../../tui/tests/fixtures/sessions/01a13357.jsonl"),
    ];

    /// Reads `entries` on top of what was read, `slice` by `slice`, and times it at `now`.
    fn on(trace: &mut Trace, rows: &mut Vec<Row>, entries: &[&Entry], slice: Duration) {
        while !trace.read(rows, entries, slice) {}
        let now = entries.last().map_or(0, |entry| entry.timestamp());
        trace.time(rows, Some("running"), now);
    }

    /// Dies with a step lost, doubled or out of place when a turn is read as it runs, a new prompt
    /// adding to the last turn, or a rewound chat keeping the steps it left.
    #[test]
    fn a_turn_read_piece_by_piece_is_the_turn_read_at_once() {
        let lines = RECORDED.iter().flat_map(|session| session.lines());
        // The recordings hold one masked id for every entry; each has its own in a chat.
        let named = |(at, line): (usize, &str)| {
            let mut entry = serde_json::from_str::<Value>(line).ok()?;
            *entry.get_mut("id")? = Value::from(format!("entry-{at}"));
            serde_json::from_value(entry).ok()
        };
        let entries: Vec<Entry> = lines.enumerate().filter_map(named).collect();
        let entries: Vec<&Entry> = entries.iter().collect();
        let prompts = entries.iter().filter(|entry| asked(entry).is_some());
        assert!(prompts.count() > 1 && entries.len() > 40);

        let (mut trace, mut rows) = (Trace::default(), Vec::new());
        let mut same = |branch: &[&Entry]| {
            on(&mut trace, &mut rows, branch, Duration::ZERO);
            let (mut fresh, mut whole) = (Trace::default(), Vec::new());
            on(&mut fresh, &mut whole, branch, Duration::MAX);
            assert_eq!(rows, whole, "{} entries", branch.len());
            assert!(rows.is_sorted_by_key(|row| row.from), "{rows:?}");
        };
        let count = entries.len();
        for upto in (0..=count).chain([count / 2, count - 1]) {
            same(entries.get(..upto).unwrap_or(&[]));
        }
        // As long as the branch that was read, without the reply that one ended on.
        let reply = |entry: &&Entry| {
            matches!(
                entry,
                Entry::Message {
                    message: AgentMessage::Assistant { .. },
                    ..
                }
            )
        };
        let last = entries.iter().rposition(reply).unwrap_or(0);
        same(entries.get(..=last).unwrap_or(&[]));
        let mut other = entries.clone();
        other.remove(last);
        same(other.get(..=last).unwrap_or(&[]));
        same(&entries);
        assert!(rows.iter().any(|row| row.id.starts_with("child/")));
        assert!(rows.len() > 5, "{rows:?}");
    }
}
