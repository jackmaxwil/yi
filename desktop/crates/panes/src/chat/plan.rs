//! A turn's calls under the plan step their results name, a plan call as a row a change, and
//! the spec and the TODO list as two tables that change where they stand.

mod panel;
mod rows;
mod spec;
mod table;
mod todo;

pub(crate) use rows::{Plans, Rows};

pub use panel::{goal, resting, side};
pub use todo::ANSWER;

use rune::{Cursor, El, col, row, text};
use yd_core::ids::Millis;
use yd_core::reduce::todos::{Placed, PlanCall, SpecCall};
use yd_core::reduce::turns::{CallId, ToolCall, ToolState, Transcript};
use yd_core::tokens::Tokens;
use yd_ui::theme::look::{BODY, META, colour};
use yd_ui::win::Win;

use self::table::Sheet;
use crate::chat::messages::{Frame, flush, line, span};
use crate::chat::pane::{View, chat_mut};
use crate::chat::tools;

/// Beads past this many say nothing a count does not.
pub(super) const BEADS_MAX: usize = 16;
const LABEL: usize = 120;
const PROOF: usize = 80;

/// The calls the two tables are drawn at, by id; everything later changes them there.
#[derive(Debug, Default)]
pub(crate) struct Anchors {
    spec: Option<String>,
    todo: Option<String>,
}

impl Anchors {
    fn of(transcript: &Transcript) -> Self {
        let mut calls: Vec<&ToolCall> =
            transcript.tools.values().filter(|c| done_with(c)).collect();
        calls.sort_by_key(|call| (call.started, call.order));
        let last = |made: &dyn Fn(&ToolCall) -> bool| {
            let at = calls.iter().rev().find(|call| made(call));
            at.map(|call| call.id.as_str().to_owned())
        };
        let field = |call: &ToolCall, record: &str, name: &str| {
            let record = call.details.get(record);
            record.is_some_and(|record| record.get(name).is_some())
        };
        Self {
            spec: last(&|call| {
                call.name == "spec" && field(call, "spec", "rows") && field(call, "spec", "listed")
            }),
            todo: last(&|call| match call.name.as_str() {
                "plan" => field(call, "plan", "goal"),
                "todo" => {
                    let op = call.args.get("op").and_then(|op| op.as_str());
                    matches!(op, Some("set" | "init"))
                }
                _ => false,
            }),
        }
    }
}

fn done_with(call: &ToolCall) -> bool {
    matches!(call.state, ToolState::Done | ToolState::Failed)
}

fn anchors<'f>(frame: &'f Frame) -> &'f Anchors {
    let anchors = &frame.plan_calls.anchors;
    anchors.get_or_init(|| Anchors::of(frame.transcript))
}

/// The table `call` is the place of, which no fold hides.
pub(crate) fn table(frame: &Frame, call: &ToolCall) -> Option<El> {
    let (at, id) = (anchors(frame), Some(call.id.as_str()));
    let sheet = |key| Sheet {
        key,
        pane: frame.pane,
        tokens: frame.tokens,
        pressed: frame.plans,
    };
    if at.spec.as_deref() == id {
        let record = frame.transcript.spec()?;
        let key = format!("{}.spec", frame.key);
        let sheet = sheet(&key);
        let title = ("Spec", record.count());
        return Some(sheet.whole(title, None, record.whole(), || spec::table(&sheet, &record)));
    }
    // A child agent's conversation holds a list of its own, which the thread does not carry.
    let own = std::ptr::eq(frame.transcript, &frame.thread.transcript);
    if !own || at.todo.as_deref() != id {
        return None;
    }
    let count = frame.thread.work.count()?;
    let key = format!("{}.todo", frame.key);
    let sheet = sheet(&key);
    let (table, time) = todo::table(sheet, frame.thread, frame.now, frame.asked.step);
    let over = frame.thread.work.open().is_none();
    Some(sheet.whole(("TODO", count), time, over, || table))
}

/// What `call` draws in place of a tool's row: a table, or one line of a later look at the spec.
fn drawn(frame: &Frame, call: &ToolCall) -> Option<El> {
    if !done_with(call) {
        return None;
    }
    if let Some(table) = table(frame, call) {
        return Some(match frame.view {
            View::Verbose => {
                let step = tools::step(frame, call, None);
                col().w_full().gap(4.0).child(step).child(table)
            }
            _ => table,
        });
    }
    let record = SpecCall::read(&call.details).filter(|_| call.name == "spec")?;
    if frame.view == View::Verbose {
        return None;
    }
    let key = format!("{}.spec.{}", frame.key, call.id.as_str());
    let sheet = Sheet {
        key: &key,
        pane: frame.pane,
        tokens: frame.tokens,
        pressed: frame.plans,
    };
    Some(spec::look_again(&sheet, &record))
}

/// Whether the TODO table and the line over the composer already say all `call` would: a change
/// to the list, or a question the person has yet to answer.
fn shown(frame: &Frame, call: &ToolCall) -> bool {
    let own = std::ptr::eq(frame.transcript, &frame.thread.transcript);
    if !own || frame.view == View::Verbose || anchors(frame).todo.is_none() {
        return false;
    }
    let asks =
        |record: &PlanCall| matches!(record.changes.as_slice(), [one] if rows::live(frame, one));
    match rows::plan(frame, call).map(|(record, _)| record) {
        Some(record) => call.state == ToolState::Done && asks(record),
        None => call.name == "todo" && call.state == ToolState::Done,
    }
}

/// Whether the tables, which no fold hides, say all `call` would: a fold of only these opens
/// to nothing new.
pub(crate) fn told(frame: &Frame, call: &ToolCall) -> bool {
    let (at, id) = (anchors(frame), Some(call.id.as_str()));
    let anchor = at.spec.as_deref() == id || at.todo.as_deref() == id;
    (anchor && frame.view != View::Verbose) || shown(frame, call)
}

/// What an earlier turn's tables show, hashed: none while one of them can change under a field,
/// and nothing for a turn that holds neither.
pub(crate) fn stamp<'c>(
    frame: &Frame,
    calls: impl IntoIterator<Item = &'c str>,
) -> Option<Option<u64>> {
    let at = anchors(frame);
    let held = |id: &str| {
        [&at.spec, &at.todo]
            .iter()
            .any(|at| at.as_deref() == Some(id))
    };
    if !calls.into_iter().any(held) {
        return Some(None);
    }
    todo::stamp(frame.thread, frame.now).map(Some)
}

struct Open {
    step: Placed,
    /// Where its rows start in what is drawn; none until its first call.
    start: Option<usize>,
    calls: u32,
    since: Option<Millis>,
    ended: Option<Millis>,
    /// It holds a child agent's row, which the Agents pane leads to, so it starts open.
    held: bool,
    /// The calls under it that hold a table, which stays when the step folds.
    tables: Vec<CallId>,
}

/// The step the rows being drawn sit under, read from what each call's result says moved.
pub struct Track {
    turn: u32,
    open: Option<Open>,
    rows: rows::Rows,
}

impl Track {
    pub fn new(turn: u32) -> Self {
        Self {
            turn,
            open: None,
            rows: rows::Rows::default(),
        }
    }

    /// Lands the plan calls held as one run: something other than a thought came after them.
    pub fn said(&mut self, frame: &Frame, steps: &mut Vec<El>) {
        self.rows.flush(frame, steps);
    }

    /// One call's row, under the step its result says it ran in.
    pub fn call(
        &mut self,
        frame: &Frame,
        (call, why): (&ToolCall, Option<tools::Why>),
        steps: &mut Vec<El>,
        out: &mut Vec<El>,
    ) {
        if !self.rows.continues(frame, call) {
            self.rows.flush(frame, steps);
        }
        let under = self.open.as_ref().map(|open| open.step.id.as_str());
        let moved = call.moved(under);
        if moved.closed.is_some() {
            self.close(frame, moved.proof.as_deref(), steps, out);
        }
        if moved.ticked.is_none() {
            self.enter(frame, moved.open.clone());
        }
        if let Some(open) = self.open.as_mut() {
            // The call that lists the todos is not work under any of them.
            if call.name != "todo" {
                // Invariant: a step's line is drawn for its first call, so none means no line.
                if open.start.is_none() {
                    flush(steps, out);
                    (open.start, open.since) = (Some(out.len()), call.started);
                }
                open.calls = open.calls.saturating_add(1);
                open.ended = call.ended.or(open.ended);
            }
            let (at, id) = (anchors(frame), Some(call.id.as_str()));
            let anchor = at.spec.as_deref() == id || at.todo.as_deref() == id;
            if anchor && open.start.is_some() {
                open.tables.push(call.id.clone());
            }
        }
        if !self.rows.take(frame, call, steps) {
            steps.push(tools::step(frame, call, why));
        }
        if moved.ticked.is_some() {
            self.close(frame, None, steps, out);
            self.enter(frame, moved.open);
        }
    }

    /// The step in hand holds a row something else leads to: finished, it stays open until
    /// the reader folds it.
    pub fn hold(&mut self) {
        if let Some(open) = &mut self.open {
            open.held = true;
        }
    }

    fn enter(&mut self, frame: &Frame, next: Option<Placed>) {
        let Some(mut next) = next else {
            return;
        };
        // Incident: a call lists only what it moved, so step 7 of 10 was counted the fifth.
        if std::ptr::eq(frame.transcript, &frame.thread.transcript) {
            let place = frame.thread.work.place(&next.id);
            next.at = place.filter(|at| *at <= next.of).unwrap_or(next.at);
        }
        let same = |open: &Open| open.step.id == next.id && open.step.label == next.label;
        if !self.open.as_ref().is_some_and(same) {
            self.open = Some(Open {
                step: next,
                start: None,
                calls: 0,
                since: None,
                ended: None,
                held: false,
                tables: Vec::new(),
            });
        }
    }

    fn key(&self, frame: &Frame, step: &Placed) -> String {
        format!("{}.plan.{}.{}", frame.key, self.turn, step.id)
    }

    fn close(
        &mut self,
        frame: &Frame,
        proof: Option<&str>,
        steps: &mut Vec<El>,
        out: &mut Vec<El>,
    ) {
        let Some(open) = self.open.take() else {
            return;
        };
        let Some(start) = open.start else {
            return;
        };
        flush(steps, out);
        let body = out.split_off(start.min(out.len()));
        let key = self.key(frame, &open.step);
        let shown = frame.plans.contains(&key) != open.held;
        out.push(done(frame, key, &open, proof, shown));
        if shown {
            out.extend(body);
        } else {
            let tools = &frame.transcript.tools;
            let calls = open.tables.iter().filter_map(|id| tools.get(id.as_str()));
            out.extend(calls.filter_map(|call| table(frame, call)));
        }
    }

    /// The turn's rows are all drawn: a step still in hand stays open over its own.
    pub fn end(&mut self, frame: &Frame, steps: &mut Vec<El>, out: &mut Vec<El>) {
        self.rows.flush(frame, steps);
        let Some(open) = self.open.take() else {
            return;
        };
        let Some(start) = open.start else {
            return;
        };
        flush(steps, out);
        let body = out.split_off(start.min(out.len()));
        out.push(in_hand(
            frame.tokens,
            &self.key(frame, &open.step),
            &open.step,
        ));
        out.extend(body);
    }
}

/// One bead a step, in the colour of its state: done, in hand, to come.
fn beads(tokens: &Tokens, key: &str, done: usize, of: usize, running: bool) -> Vec<El> {
    if of > BEADS_MAX {
        return Vec::new();
    }
    let done = done.min(of);
    let now = usize::from(running && done < of);
    let part = |name: &str, bead: &str, count: usize, ink| {
        (count > 0).then(|| {
            text(bead.repeat(count))
                .key(format!("{key}.{name}"))
                .font(META)
                .color(colour(ink))
        })
    };
    let rest = of.saturating_sub(done).saturating_sub(now);
    [
        part("beads-done", "●", done, tokens.ok),
        part("beads-now", "●", now, tokens.accent),
        part("beads-rest", "●", rest, tokens.faint),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The step in hand: where it sits, its name, and beads for the steps around it.
fn in_hand(tokens: &Tokens, key: &str, step: &Placed) -> El {
    let place = format!("{} of {}", step.at, step.of);
    row()
        .key(key.to_owned())
        .w_full()
        .h(20.0)
        .gap(6.0)
        .center_y()
        .label(format!("Step {place}, in hand: {}", step.label))
        .child(text("▶").font(META).color(colour(tokens.accent)))
        .child(text(place).font(BODY).color(colour(tokens.dim)))
        .child(
            text(line(&step.label, LABEL))
                .key(format!("{key}.label"))
                .font(BODY)
                .color(colour(tokens.fg))
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .children(beads(tokens, key, step.at.saturating_sub(1), step.of, true))
}

/// A finished step as one line: its place and name, how many calls it took and how long, and
/// the line a later call closed it on. A press opens its rows under it.
fn done(frame: &Frame, key: String, open: &Open, proof: Option<&str>, shown: bool) -> El {
    let tokens = frame.tokens;
    let step = &open.step;
    let mut words = format!("{} of {} · {}", step.at, step.of, line(&step.label, LABEL));
    match open.calls {
        1 => words.push_str(" · 1 step"),
        n => words.push_str(&format!(" · {n} steps")),
    }
    if let (Some(since), Some(ended)) = (open.since, open.ended) {
        words.push_str(&format!(" · {}", span(ended.0.saturating_sub(since.0))));
    }
    if let Some(proof) = proof.map(str::trim).filter(|proof| !proof.is_empty()) {
        words.push_str(&format!(" · {}", line(proof, PROOF)));
    }
    let (pane, held) = (frame.pane, key.clone());
    row()
        .key(key.clone())
        .w_full()
        .h(18.0)
        .gap(5.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .label(format!(
            "{} step {words}",
            if shown { "Close" } else { "Open" }
        ))
        .on_press(move |win: &mut Win| {
            chat_mut(win, pane, |chat| {
                match chat.plans.iter().position(|open| *open == held) {
                    Some(at) => {
                        chat.plans.remove(at);
                    }
                    None => chat.plans.push(held.clone()),
                }
            });
        })
        .child(
            text(if shown { "▾" } else { "▸" })
                .font(META)
                .color(colour(tokens.faint)),
        )
        .child(text("✓").font(META).color(colour(tokens.ok)))
        .child(
            text(words)
                .key(format!("{key}.words"))
                .font(BODY)
                .color(colour(tokens.faint))
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
}
