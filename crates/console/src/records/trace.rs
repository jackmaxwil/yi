//! The last turn as timed steps, read from the entries the session stored: a model call runs from the
//! entry before it to its own, a tool call from there to its result.

use std::collections::BTreeSet;

use serde_json::{Map, Value};
use yi_types::entry::Entry;
use yi_types::message::{AgentMessage, Content};
use yi_types::subagent::{CHILD_ENTRY, ChildEnded, ChildExit, ChildTrail};

use super::{Row, Tone, clean};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sort {
    Model,
    Tool,
    Child,
}

struct Step {
    id: String,
    /// Invariant: some providers count call ids from zero in every reply, so a result ends the last
    /// open step with its id.
    call: Option<String>,
    name: String,
    sort: Sort,
    from: u64,
    /// None while the step runs.
    to: Option<u64>,
    failed: bool,
    facts: Vec<String>,
}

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

#[derive(Default)]
struct Build {
    steps: Vec<Step>,
    edited: BTreeSet<String>,
    cost: f64,
    spent: u64,
}

/// `live` is what a step with no end is waiting for, or none when the turn is over. `now` is Unix
/// milliseconds: a running step is timed to it.
pub(crate) fn rows(entries: &[&Entry], live: Option<&str>, now: u64) -> Vec<Row> {
    let asked = |entry: &&Entry| match entry {
        Entry::Message {
            message: message @ AgentMessage::User { attribution, .. },
            timestamp,
            ..
        } if attribution.reads_as_typed(*timestamp) => Some(clean(&message.plain_text())),
        _ => None,
    };
    let number = entries.iter().filter_map(asked).count();
    let first = entries.iter().rposition(|entry| asked(entry).is_some());
    let Some((ask, steps)) = first.and_then(|at| entries.get(at..)?.split_first()) else {
        return Vec::new();
    };
    let origin = ask.timestamp();
    let mut build = Build::default();
    let mut last = origin;
    for entry in steps {
        build.step(entry, last);
        if matches!(entry, Entry::Message { .. }) {
            last = entry.timestamp().max(last);
        }
    }
    let end = live.map_or(last, |_| now.max(last));
    let title = asked(ask).unwrap_or_default();
    let children = build.steps.iter().filter(|step| step.sort == Sort::Child);
    let mut facts = vec![
        format!("asked: {title}"),
        format!("steps: {}", build.steps.len()),
        format!("agents: {}", children.count()),
        format!("cost: {}", money(build.cost)),
        format!("tokens: {}", short(build.spent)),
    ];
    if !build.edited.is_empty() {
        let files = yi_tui::cell::count_label(build.edited.len(), "file");
        facts.push(format!("changed: {files}"));
    }
    let took = length(end.saturating_sub(origin));
    let mut rows = vec![Row {
        id: format!("turn/{}", ask.id()),
        lead: "0".to_owned(),
        text: format!("Turn {number} · {title}"),
        tail: live.map_or_else(|| took.clone(), |state| format!("{state} · {took}…")),
        words: Some(facts.join("\n")),
        more: facts,
        ..Row::default()
    }];
    build.steps.sort_by_key(|step| step.from);
    let steps = build.steps.into_iter();
    rows.extend(steps.map(|step| step.row(origin, live.map(|state| (state, now)))));
    rows
}

impl Build {
    fn step(&mut self, entry: &Entry, last: u64) {
        let at = entry.timestamp();
        match entry {
            Entry::Custom {
                custom_type,
                data: Some(data),
                ..
            } if custom_type == CHILD_ENTRY => {
                if let Ok(trail) = serde_json::from_value(data.clone()) {
                    self.child(trail, at);
                }
            }
            Entry::Message { id, message, .. } => match message {
                AgentMessage::Assistant { .. } => self.model(id, message, last, at),
                AgentMessage::ToolResult {
                    tool_call_id,
                    tool_name,
                    details,
                    is_error,
                    ..
                } => {
                    let open = |step: &&mut Step| {
                        step.to.is_none() && step.call.as_deref() == Some(tool_call_id)
                    };
                    let Some(step) = self.steps.iter_mut().rev().find(open) else {
                        return;
                    };
                    let took = details.as_ref().and_then(|d| d.get("durationMs")?.as_u64());
                    step.to = Some(took.map_or(at, |took| step.from.saturating_add(took)));
                    step.failed = *is_error;
                    let said = message.plain_text();
                    let got = if tool_name == "read" {
                        Some(yi_tui::cell::count_label(said.lines().count(), "line"))
                    } else {
                        said.lines().find(|line| !line.trim().is_empty()).map(clean)
                    };
                    step.facts.extend(got.map(|got| format!("got: {got}")));
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn model(&mut self, id: &str, message: &AgentMessage, from: u64, at: u64) {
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
        let took = at.saturating_sub(from);
        if let Some(speed) = wrote
            .saturating_mul(1_000)
            .checked_div(took)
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
            let mut title = name.clone();
            if let Some((what, said)) = target(arguments) {
                facts.push(format!("{what}: {}", clean(said)));
                let leaf = (said.rsplit('/').next()).filter(|_| what == "file");
                title = format!("{name} {}", leaf.unwrap_or(said));
                let edits = matches!(
                    name.as_str(),
                    "edit" | "write" | "apply_patch" | "multi_edit"
                );
                if edits && what == "file" {
                    self.edited.insert(said.to_owned());
                }
            }
            calls.push(name.as_str());
            self.steps.push(Step {
                id: format!("tool/{id}/{at_block}"),
                call: Some(call.clone()),
                name: clean(&title),
                sort: Sort::Tool,
                from: at,
                to: None,
                failed: false,
                facts,
            });
        }
        if !calls.is_empty() {
            facts.push(format!("decided: {}", clean(&calls.join(", "))));
        }
        self.steps.push(Step {
            id: format!("model/{id}"),
            call: None,
            name: "model".to_owned(),
            sort: Sort::Model,
            from,
            to: Some(at),
            failed: false,
            facts,
        });
    }

    fn child(&mut self, trail: ChildTrail, at: u64) {
        match trail {
            ChildTrail::Spawned(child) => self.steps.push(Step {
                id: format!("child/{}", child.id.as_str()),
                call: None,
                name: format!("child · {}", clean(&child.name)),
                sort: Sort::Child,
                from: at,
                to: None,
                failed: false,
                facts: vec![format!("agent: {}", clean(&child.name))],
            }),
            ChildTrail::Ended(child) => {
                let id = format!("child/{}", child.id.as_str());
                // A child spawned in an earlier turn that ends in this one has no step yet.
                if !self.steps.iter().any(|step| step.id == id) {
                    self.steps.push(Step {
                        id: id.clone(),
                        call: None,
                        name: format!("child · {}", clean(&child.name)),
                        sort: Sort::Child,
                        from: at.saturating_sub(child.elapsed_ms.unwrap_or(0)),
                        to: None,
                        failed: false,
                        facts: vec![format!("agent: {}", clean(&child.name))],
                    });
                }
                if let Some(step) = self.steps.iter_mut().find(|step| step.id == id) {
                    step.to = Some(at);
                    step.failed = child.exit != ChildExit::Completed;
                    step.facts.extend(ended(&child));
                }
            }
            ChildTrail::Other => {}
        }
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

impl Step {
    fn row(mut self, origin: u64, live: Option<(&str, u64)>) -> Row {
        let tail = match (self.to, live) {
            (Some(to), _) => length(to.saturating_sub(self.from)),
            (None, Some((state, now))) => {
                self.facts.push(format!("state: {state}"));
                format!("{state} · {}…", length(now.saturating_sub(self.from)))
            }
            (None, None) => "no result".to_owned(),
        };
        let start = starts(self.from.saturating_sub(origin));
        let mut facts = vec![format!("started: {start} s"), format!("took: {tail}")];
        facts.append(&mut self.facts);
        Row {
            id: self.id,
            depth: 1,
            lead: start,
            text: self.name,
            tone: match (self.failed || tail == "no result", self.sort) {
                (true, _) => Tone::Bad,
                (false, Sort::Model) => Tone::Dim,
                (false, Sort::Tool) => Tone::Plain,
                (false, Sort::Child) => Tone::Good,
            },
            tail,
            words: Some(facts.join("\n")),
            more: facts,
        }
    }
}
