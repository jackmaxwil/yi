//! What the agent did between two things it said, as one line a press opens to its steps; while
//! it is still going the line is beside the orb instead.

use rune::{Cursor, El, Icon, TextStyle, Tx, col, row, text};
use yd_core::ids::Millis;
use yd_core::reduce::turns::{CallId, Message, ToolCall, ToolState};
use yd_core::tokens::Tokens;
use yd_ui::kit::icons::{DOWN, glyph};
use yd_ui::theme::look::{BODY, colour, white};
use yd_ui::theme::scale::line_hit;
use yd_ui::win::Win;

use crate::chat::messages::{Frame, MAX_SHOWN, took};
use crate::chat::pane::{chat_mut, toggle};
use crate::chat::plan::Rows;
use crate::chat::tools::{self, Why};
use crate::chat_doc::view::CHEVRON;

/// The work still going, which the orb's line says.
#[derive(Debug, Clone, PartialEq)]
pub struct Now {
    /// What a press on it opens among the pane's steps.
    pub id: CallId,
    pub steps: usize,
    pub failed: usize,
    pub since: Millis,
    /// What the call in hand is for; none between two calls.
    pub words: Option<String>,
}

impl Now {
    /// `6 steps · 34 s`.
    pub fn measure(&self, now: Millis) -> String {
        let ran = now.0.saturating_sub(self.since.0);
        let ran = (ran >= 1_000).then(|| format!(" · {}", took(ran)));
        count(self.steps) + &ran.unwrap_or_default()
    }
}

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

/// The run being read. Its rows are built only while they are drawn: open, or a run of one step,
/// which says more as itself than as a count.
#[derive(Default)]
pub struct Run {
    at: Option<(CallId, Millis)>,
    until: Millis,
    steps: usize,
    failed: usize,
    words: Option<String>,
    open: bool,
    rows: Vec<El>,
    /// The first step, whose picture is kept once a second folds its row away.
    first: Option<CallId>,
    plans: Rows,
    /// What no fold hides: a child agent, a picture, a file it shows you, an approval lost.
    kept: Vec<El>,
}

impl Run {
    /// Counts `message`'s block `n` at `at` in, the first of a run giving the run its id.
    fn join(&mut self, frame: &Frame, message: &Message, (at, n): (usize, usize)) {
        if self.at.is_none() {
            // The message leads the id, which is how a kept turn knows a press was in it.
            let id = CallId::new(format!("work.{at}.{n}"));
            self.open = frame.open(&id, false);
            self.at = Some((id, message.at));
        }
        self.until = self.until.max(message.done.unwrap_or(message.at));
    }

    pub fn going(&self) -> bool {
        self.at.is_some()
    }

    fn drawn(&self) -> bool {
        self.open || self.steps < 2
    }

    /// Rows that are no step: a thought that led to none, a note, a job's news.
    pub fn row(
        &mut self,
        frame: &Frame,
        message: &Message,
        at: (usize, usize),
        rows: impl FnOnce() -> Vec<El>,
    ) {
        self.join(frame, message, at);
        if self.drawn() {
            self.plans.flush(frame, &mut self.rows);
            self.rows.extend(rows());
        }
    }

    pub fn call(
        &mut self,
        frame: &Frame,
        message: &Message,
        at: (usize, usize),
        (call, why): (&ToolCall, Option<Why>),
        children: Option<El>,
    ) {
        self.join(frame, message, at);
        self.steps = self.steps.saturating_add(1);
        self.until = self.until.max(call.ended.unwrap_or(self.until));
        if call.state == ToolState::Failed {
            self.failed = self.failed.saturating_add(1);
        }
        if !matches!(call.state, ToolState::Done | ToolState::Failed) {
            let why = why.map(|why| why.line());
            self.words = why.or_else(|| tools::target(call));
        }
        if self.open {
            self.step(frame, call, why);
            self.rows.extend(children);
            return;
        }
        // Incident: folded with the rest, a lost approval would hide the one button that frees Yi.
        if call.state == ToolState::Lost || tools::shows(call) {
            self.kept.push(tools::step(frame, call, why));
        } else if self.drawn() {
            self.step(frame, call, why);
        } else {
            self.rows.clear();
            self.plans = Rows::default();
            let first = self.first.take();
            let first = first.and_then(|id| frame.transcript.tools.get(id.as_str()));
            for call in first.into_iter().chain([call]) {
                let key = format!("{}.step.{}", frame.key, call.id.as_str());
                self.kept
                    .extend(crate::chat::pictures::returned(&key, call));
            }
        }
        if self.steps == 1 {
            self.first = Some(call.id.clone());
        }
        self.kept.extend(children);
    }

    fn step(&mut self, frame: &Frame, call: &ToolCall, why: Option<Why>) {
        if !self.plans.continues(frame, call) {
            self.plans.flush(frame, &mut self.rows);
        }
        if !self.plans.take(frame, call, &mut self.rows) {
            self.rows.push(tools::step(frame, call, why));
        }
    }

    /// Ends the run: its line, its rows while open and what never folds, into `out`. A run still
    /// `live` is told to the orb, and drawn here only when it is open or no orb says it.
    pub fn land(&mut self, frame: &Frame, live: bool, out: &mut Vec<El>) {
        let mut run = std::mem::take(self);
        let Some((id, since)) = run.at.take() else {
            return;
        };
        run.plans.flush(frame, &mut run.rows);
        let told = live && frame.orb;
        if told && run.steps > 0 {
            frame.going.replace(Some(Now {
                id: id.clone(),
                steps: run.steps,
                failed: run.failed,
                since,
                words: run.words.take(),
            }));
        }
        if !run.open && run.steps < 2 {
            if !told {
                out.push(col().w_full().children(run.rows));
            }
        } else if run.open || !told {
            let ran = run.until.0.saturating_sub(since.0);
            let steps = count(run.steps);
            let said = match live {
                true => format!("Working · {steps}"),
                false if ran < 1_000 => format!("Worked · {steps}"),
                false => format!("Worked {} · {steps}", took(ran)),
            };
            out.push(head(frame, id.clone(), (said, run.failed), run.open));
            if run.open {
                let key = format!("{}.{}.rows", frame.key, id.as_str());
                out.push(under(frame, run.rows).key(key));
            }
        }
        out.extend(run.kept);
    }
}

/// The run's one line.
fn head(frame: &Frame, id: CallId, (said, bad): (String, usize), open: bool) -> El {
    let (tokens, pane) = (frame.tokens, frame.pane);
    let key = format!("{}.{}", frame.key, id.as_str());
    let held = key.clone();
    let verb = if open { "Close" } else { "Open" };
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
            toggle(win, pane, &id);
            chat_mut(win, pane, |chat| chat.followed = None);
        })
        .child(
            text(said)
                .font(BODY)
                .color(colour(tokens.dim))
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .children(failed(tokens, bad, BODY))
        .child(chevron(tokens, open))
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
