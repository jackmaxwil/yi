//! The plan in the conversation: a step the agent finished folds to one line, the step in hand
//! stays open over its rows, and one row above the composer says where the list stands.

use rune::{Cursor, El, row, text};
use yd_core::ids::Millis;
use yd_core::reduce::todos::{Pinned, Placed};
use yd_core::reduce::turns::ToolCall;
use yd_core::tokens::Tokens;
use yd_ui::theme::look::{BODY, META, colour};
use yd_ui::win::Win;

use crate::chat::messages::{Frame, flush, line, span};
use crate::chat::pane::chat_mut;
use crate::chat::tools;

/// Beads past this many say nothing a count does not.
const BEADS_MAX: usize = 16;
const LABEL: usize = 120;
const PROOF: usize = 80;

struct Open {
    step: Placed,
    /// Where its rows start in what is drawn; none until its first call.
    start: Option<usize>,
    calls: u32,
    since: Option<Millis>,
    ended: Option<Millis>,
    /// It holds a child agent's row, which the Agents pane leads to, so it starts open.
    held: bool,
}

/// The step the rows being drawn sit under, read from what each call's result says moved.
pub struct Track {
    turn: u32,
    open: Option<Open>,
}

impl Track {
    pub fn new(turn: u32) -> Self {
        Self { turn, open: None }
    }

    /// One call's row, under the step its result says it ran in.
    pub fn call(&mut self, frame: &Frame, call: &ToolCall, steps: &mut Vec<El>, out: &mut Vec<El>) {
        let under = self.open.as_ref().map(|open| open.step.id.as_str());
        let moved = call.moved(under);
        if moved.closed.is_some() {
            self.close(frame, moved.proof.as_deref(), steps, out);
        }
        if moved.ticked.is_none() {
            self.enter(moved.open.as_ref());
        }
        // The call that lists the todos is not work under any of them.
        if let Some(open) = self.open.as_mut().filter(|_| call.name != "todo") {
            // Invariant: a step's line is drawn for its first call, so one with no call draws none.
            if open.start.is_none() {
                flush(steps, out);
                (open.start, open.since) = (Some(out.len()), call.started);
            }
            open.calls = open.calls.saturating_add(1);
            open.ended = call.ended.or(open.ended);
        }
        steps.push(tools::step(frame, call));
        if moved.ticked.is_some() {
            self.close(frame, None, steps, out);
            self.enter(moved.open.as_ref());
        }
    }

    /// The step in hand holds a row something else leads to: finished, it stays open until
    /// the reader folds it.
    pub fn hold(&mut self) {
        if let Some(open) = &mut self.open {
            open.held = true;
        }
    }

    fn enter(&mut self, next: Option<&Placed>) {
        let Some(next) = next else {
            return;
        };
        let same = |open: &Open| open.step.id == next.id && open.step.label == next.label;
        if !self.open.as_ref().is_some_and(same) {
            self.open = Some(Open {
                step: next.clone(),
                start: None,
                calls: 0,
                since: None,
                ended: None,
                held: false,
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
        }
    }

    /// The turn's rows are all drawn: a step still in hand stays open over its own.
    pub fn end(&mut self, frame: &Frame, steps: &mut Vec<El>, out: &mut Vec<El>) {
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

/// The list as one row above the composer: beads, the item in hand, and what is next.
pub fn pinned(tokens: &Tokens, key: &str, plan: &Pinned) -> El {
    let key = format!("{key}.plan-row");
    let count = match plan.at {
        Some(at) => format!("{at} of {}", plan.of),
        None => format!("{} of {} done", plan.done, plan.of),
    };
    let said = |name: &str, words: String, ink| {
        text(words)
            .key(format!("{key}.{name}"))
            .font(BODY)
            .color(colour(ink))
            .truncate()
            .min_w(0.0)
    };
    let done = plan.at.map_or(plan.done, |at| at.saturating_sub(1));
    let mut out = row()
        .key(key.clone())
        .w_full()
        .h(20.0)
        .gap(6.0)
        .center_y()
        .child(text("Plan").font(BODY).color(colour(tokens.dim)))
        .child(said("count", count, tokens.dim))
        .children(beads(tokens, &key, done, plan.of, plan.at.is_some()));
    match (&plan.running, &plan.blocked) {
        (Some(label), _) => {
            out = out
                .child(text("▶").font(META).color(colour(tokens.accent)))
                .child(said("running", line(label, LABEL), tokens.fg).shrink());
            if let Some(next) = &plan.next {
                let next = format!("next  {}", line(next, LABEL));
                out = out.child(said("next", next, tokens.faint).grow(1.0));
            }
        }
        (None, Some(label)) => {
            let blocked = format!("{} · blocked", line(label, LABEL));
            out = out.child(said("blocked", blocked, tokens.warn).grow(1.0));
        }
        (None, None) => {}
    }
    out
}
