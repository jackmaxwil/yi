//! What the agent did between two things it said, as one line a press opens to its steps; while
//! it is still going, a line for each of the newest batches of tool calls it made.

use rune::{Cursor, El, Icon, Spring, SpringPair, TextStyle, Transition, Tx, col, row, text};
use yd_core::ids::Millis;
use yd_core::reduce::turns::{CallId, Message, ToolCall, ToolState};
use yd_core::tokens::Tokens;
use yd_ui::kit::icons::{DOWN, glyph};
use yd_ui::theme::look::{BODY, colour, white};
use yd_ui::theme::scale::line_hit;
use yd_ui::win::Win;

use crate::chat::did;
use crate::chat::messages::{FOLD, Frame, MAX_SHOWN, took};
use crate::chat::pane::chat_mut;
use crate::chat::plan::{self, Rows};
use crate::chat::tools::{self, Why};
use crate::chat_doc::view::CHEVRON;

/// `6 steps`.
fn count(steps: usize) -> String {
    match steps {
        1 => "1 step".to_owned(),
        n => format!("{n} steps"),
    }
}

/// `· 1 failed`, in the colour of a fault.
pub(super) fn failed(tokens: &Tokens, failed: usize, font: TextStyle) -> Option<El> {
    let words = format!("· {failed} failed");
    (failed > 0).then(|| text(words).font(font).color(colour(tokens.bad)))
}

/// Batches a run still going draws a line of, its newest: older ones are counted over them.
const TRAIL: usize = 3;

/// One thing in a run.
enum Item<'a> {
    Step(&'a ToolCall, Option<Why<'a>>, Option<El>),
    /// A thought that led to no step, a note, a job's news: read in the opened run.
    Note(Vec<El>),
}

/// What one message of the agent's called, which is one line while the run goes on.
struct Batch<'a> {
    /// The message's index.
    at: usize,
    items: Vec<Item<'a>>,
}

impl<'a> Batch<'a> {
    /// The message is in it, which is how a kept turn knows a press was in it.
    fn id(&self) -> CallId {
        CallId::new(format!("trail.{}", self.at))
    }

    fn calls(&self) -> Vec<&'a ToolCall> {
        let call = |item: &Item<'a>| match item {
            Item::Step(call, ..) => Some(*call),
            Item::Note(_) => None,
        };
        self.items.iter().filter_map(call).collect()
    }

    /// What no fold hides: a child agent, a picture, a file it shows you, an approval lost, a
    /// table of the spec or the TODO list.
    fn kept(self, frame: &Frame) -> Vec<El> {
        let mut kept = Vec::new();
        for item in self.items {
            let Item::Step(call, why, children) = item else {
                continue;
            };
            // Incident: folded with the rest, a lost approval would hide the one button that
            // frees Yi.
            if call.state == ToolState::Lost || tools::shows(call) {
                kept.push(tools::step(frame, call, why));
            } else {
                let key = format!("{}.step.{}", frame.key, call.id.as_str());
                kept.extend(crate::chat::pictures::returned(&key, call));
            }
            kept.extend(plan::table(frame, call));
            kept.extend(children);
        }
        kept
    }
}

/// The run being read: what the agent did since it last said something.
#[derive(Default)]
pub struct Run<'a> {
    at: Option<(CallId, Millis)>,
    until: Millis,
    batches: Vec<Batch<'a>>,
    /// The thought being read now, under the lines.
    thought: Vec<El>,
}

impl<'a> Run<'a> {
    /// Puts `item`, `message`'s block `n` at `at`, in: the first of a run gives the run its id.
    fn join(&mut self, message: &Message, (at, n): (usize, usize), item: Item<'a>) {
        if self.at.is_none() {
            self.at = Some((CallId::new(format!("work.{at}.{n}")), message.at));
        }
        self.until = self.until.max(message.done.unwrap_or(message.at));
        match self.batches.last_mut().filter(|batch| batch.at == at) {
            Some(batch) => batch.items.push(item),
            None => self.batches.push(Batch {
                at,
                items: vec![item],
            }),
        }
    }

    /// The thought being reasoned now, inside the run's one element: the height it gives up once
    /// it leads to a batch glides shut, where a row of its own was gone in a frame.
    pub fn think(&mut self, message: &Message, at: (usize, usize), rows: Vec<El>) {
        self.join(message, at, Item::Note(Vec::new()));
        self.thought = rows;
    }

    pub fn going(&self) -> bool {
        self.at.is_some()
    }

    pub fn note(&mut self, message: &Message, at: (usize, usize), rows: Vec<El>) {
        self.join(message, at, Item::Note(rows));
    }

    pub fn call(
        &mut self,
        message: &Message,
        at: (usize, usize),
        (call, why): (&'a ToolCall, Option<Why<'a>>),
        children: Option<El>,
    ) {
        self.join(message, at, Item::Step(call, why, children));
        self.until = self.until.max(call.ended.unwrap_or(self.until));
    }

    /// Ends the run into `out`: its line, or while it is `live` a line a batch, with the rows of
    /// what the reader opened. One element either way, so its height glides from one to the other.
    pub fn land(&mut self, frame: &Frame, live: bool, out: &mut Vec<El>) {
        let run = std::mem::take(self);
        let Some((id, since)) = run.at else {
            return;
        };
        let calls: Vec<&ToolCall> = run.batches.iter().flat_map(Batch::calls).collect();
        let read = run.batches.iter().map(Batch::id);
        let read: Vec<CallId> = read.filter(|id| frame.open(id, false)).collect();
        let key = format!("{}.{}", frame.key, id.as_str());
        // A batch opened while the run went on is still being read once the run is over.
        let open = frame.open(&id, false) || (!live && !read.is_empty());
        let lines = if live && !open {
            trail(frame, (&key, id), run.batches)
        } else if calls.iter().all(|call| plan::told(frame, call)) || (!open && calls.len() < 2) {
            // One step says more as itself than as a count.
            rows(frame, run.batches)
        } else {
            let ran = run.until.0.saturating_sub(since.0);
            let did = did::sum(&calls).unwrap_or_else(|| count(calls.len()));
            let said = match live {
                true => format!("Working · {}", count(calls.len())),
                false if ran < 1_000 => format!("Worked · {did}"),
                false => format!("Worked {} · {did}", took(ran)),
            };
            let ids = std::iter::once(id).chain(read).collect();
            let over = head(frame, &key, ids, (said, failures(&calls)), (open, None));
            let under = match open {
                true => vec![under(frame, rows(frame, run.batches)).key(format!("{key}.rows"))],
                false => run
                    .batches
                    .into_iter()
                    .flat_map(|b| b.kept(frame))
                    .collect(),
            };
            std::iter::once(over).chain(under).collect()
        };
        let gap = if lines.is_empty() { 0.0 } else { 8.0 };
        let thought = (!run.thought.is_empty()).then(|| {
            let thought = col().key(format!("{key}.thought")).w_full().pt(gap);
            fades(thought.children(run.thought))
        });
        let lines: Vec<El> = lines.into_iter().chain(thought).collect();
        if !lines.is_empty() {
            let run = col().key(format!("{key}.run")).w_full().children(lines);
            out.push(run.fold_glide(FOLD));
        }
    }
}

/// The newest [`TRAIL`] batches of a run still going, a line each, under a count of those before.
fn trail(frame: &Frame, (key, id): (&str, CallId), mut batches: Vec<Batch>) -> Vec<El> {
    batches.retain(|batch| !batch.calls().is_empty());
    let newest = batches.last().map(|batch| batch.at);
    let hidden = batches.len().saturating_sub(TRAIL);
    let earlier: usize = batches.iter().take(hidden).map(|b| b.calls().len()).sum();
    let (mut lines, mut kept) = (Vec::new(), Vec::new());
    if earlier > 0 {
        let said = format!(
            "{earlier} earlier {}",
            if earlier == 1 { "step" } else { "steps" }
        );
        lines.push(head(frame, key, vec![id], (said, 0), (false, Some(false))));
    }
    for (n, batch) in batches.into_iter().enumerate() {
        if n < hidden {
            kept.extend(batch.kept(frame));
            continue;
        }
        let (calls, id) = (batch.calls(), batch.id());
        let going = Some(batch.at) == newest && did::unfinished(&calls);
        let (key, open) = (
            format!("{}.{}", frame.key, id.as_str()),
            frame.open(&id, false),
        );
        let said = (did::said(&calls, going), failures(&calls));
        lines.push(fades(head(
            frame,
            &key,
            vec![id],
            said,
            (open, Some(going)),
        )));
        match open {
            true => lines.push(under(frame, rows(frame, vec![batch])).key(format!("{key}.rows"))),
            false => kept.extend(batch.kept(frame)),
        }
    }
    lines.extend(kept);
    lines
}

/// Comes in as its height opens, and is gone before the line that takes its place is read.
fn fades(el: El) -> El {
    let springs = SpringPair::new(FOLD, Spring::new(0.12, 0.0));
    el.transition(Transition::opacity().springs(springs))
}

fn failures(calls: &[&ToolCall]) -> usize {
    let failed = calls.iter().filter(|call| call.state == ToolState::Failed);
    failed.count()
}

/// Every step and note of `batches`, a row or more each.
fn rows(frame: &Frame, batches: Vec<Batch>) -> Vec<El> {
    let (mut rows, mut plans) = (Vec::new(), Rows::default());
    for item in batches.into_iter().flat_map(|batch| batch.items) {
        match item {
            Item::Note(note) => {
                plans.flush(frame, &mut rows);
                rows.extend(note);
            }
            Item::Step(call, why, children) => {
                if !plans.continues(frame, call) {
                    plans.flush(frame, &mut rows);
                }
                if !plans.take(frame, call, &mut rows) {
                    rows.push(tools::step(frame, call, why));
                }
                rows.extend(children);
            }
        }
    }
    plans.flush(frame, &mut rows);
    rows
}

/// A line a press opens to its rows and folds again, which closes whatever of `ids` is open:
/// a run's, or in its `trail` a batch's, lit while the batch is going.
fn head(
    frame: &Frame,
    key: &str,
    ids: Vec<CallId>,
    (said, bad): (String, usize),
    (open, trail): (bool, Option<bool>),
) -> El {
    let (tokens, pane, held) = (frame.tokens, frame.pane, key.to_owned());
    let verb = if open { "Close" } else { "Open" };
    let ink = match trail {
        Some(true) => tokens.fg,
        _ => tokens.dim,
    };
    let mark = || chevron(tokens, open);
    row()
        .key(key)
        .w_full()
        .h(line_hit(tokens).max(20.0))
        .gap(4.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .label(match bad {
            0 => format!("{verb} {said}"),
            n => format!("{verb} {said} · {n} failed"),
        })
        .on_press(move |win: &mut Win, tx: &mut Tx| {
            tx.keep_on_screen(held.clone());
            chat_mut(win, pane, |chat| {
                let was = chat.steps.len();
                chat.steps.retain(|step| !ids.contains(step));
                if chat.steps.len() == was {
                    chat.steps.extend(ids.first().cloned());
                }
            });
        })
        .children(trail.map(|_| mark()))
        .child(
            text(said)
                .font(BODY)
                .color(colour(ink))
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .children(failed(tokens, bad, BODY))
        .children(trail.is_none().then(mark))
}

pub(super) fn chevron(tokens: &Tokens, open: bool) -> El {
    glyph(chevron_icon(open), 11.0, tokens.faint)
}

pub(super) fn chevron_icon(open: bool) -> &'static Icon {
    if open { &DOWN } else { &CHEVRON }
}

/// The open run's rows, the newest [`MAX_SHOWN`], beside a rule.
fn under(frame: &Frame, mut rows: Vec<El>) -> El {
    let cut = rows.len().saturating_sub(MAX_SHOWN);
    let notice = (cut > 0).then(|| {
        frame.notice(&format!(
            "[…] {MAX_SHOWN} of {} rows shown (newest)",
            rows.len()
        ))
    });
    rows.drain(..cut);
    col()
        .w_full()
        .pl(8.0)
        .border_sides([0.0, 0.0, 0.0, 1.0], colour(white(frame.tokens.lines)))
        .children(notice)
        .children(rows)
}
