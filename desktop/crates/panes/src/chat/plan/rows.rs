//! A settled `plan` call as one row a change: mark, word, step, title. Trouble is a filled chip,
//! what it says wraps whole under it, and a run of one refused move on one step is one block.

use std::cell::OnceCell;
use std::collections::HashMap;

use rune::{El, Icon, TextStyle, Tx, col, row, text};
use yd_core::ids::{Millis, PaneId};
use yd_core::reduce::agents::Standing as Child;
use yd_core::reduce::todos::{
    BlockedOn, Change, Places, PlanCall, Standing, Todo, TodoLabel, TodoState, TodoStateName,
};
use yd_core::reduce::turns::{ToolCall, ToolState, Transcript};
use yd_core::tokens::{Rgba, Tokens};
use yd_ui::kit::button::{Button, wrapping};
use yd_ui::kit::icons::glyph;
use yd_ui::line_icon;
use yd_ui::theme::look::{BODY, META, colour};
use yd_ui::theme::scale::{ON_ACCENT, SEMIBOLD};
use yd_ui::win::Win;

use crate::chat::messages::Frame;
use crate::chat::pane::agents::{clock, tone};
use crate::chat::pane::chat_mut;
use crate::chat::tools;

pub(super) static CHECK: Icon = line_icon!("check", r#"<path d="M5 12.5l4.5 4.5L19 7.5"/>"#);
pub(super) static CROSS: Icon = line_icon!("cross", r#"<path d="M7 7l10 10M17 7L7 17"/>"#);
pub(super) static PLAY: Icon = line_icon!(
    "play",
    r#"<path d="M8 5.5v13l10-6.5z" fill="currentColor"/>"#
);
pub(super) static RING: Icon = line_icon!("ring", r#"<circle cx="12" cy="12" r="5.5"/>"#);
static PLUS: Icon = line_icon!("plus", r#"<path d="M12 6v12M6 12h12"/>"#);
static DASH: Icon = line_icon!("dash", r#"<path d="M7 12h10"/>"#);
static DOT: Icon = line_icon!("dot", r#"<circle cx="12" cy="12" r="1.6"/>"#);
static LIST: Icon = line_icon!("list", r#"<path d="M5 7h14M5 12h14M5 17h14"/>"#);
pub(super) static ASK: Icon = line_icon!(
    "ask",
    r#"<path d="M9 9.2a3 3 0 1 1 4.3 2.7c-.8.4-1.3 1-1.3 1.9v.6M12 17.6v.1"/>"#
);

pub(super) const BOLD: TextStyle = TextStyle {
    weight: SEMIBOLD,
    ..BODY
};
/// The mark and word columns together, wide enough for the widest chip, `Not finished`.
const LEAD: f32 = 104.0;
const STEP: f32 = 44.0;
const GAP: f32 = 8.0;
/// Where the lines under a row start: under its step.
const HANG: f32 = LEAD + GAP;
const SHOWN_STEPS: usize = 12;

/// A mark drawn as an icon: the app's font has no ✓ ✕ ▶ ○ of its own.
pub(super) fn mark(icon: &'static Icon, ink: Rgba) -> El {
    row()
        .size(14.0, 16.0)
        .center()
        .child(glyph(icon, 13.0, ink))
}

pub(super) fn state_mark(tokens: &Tokens, state: &TodoStateName) -> El {
    match state {
        TodoStateName::Done => mark(&CHECK, tokens.ok),
        TodoStateName::Running => mark(&PLAY, tokens.accent),
        TodoStateName::Blocked => mark(&ASK, tokens.need),
        TodoStateName::Failed => mark(&CROSS, tokens.bad),
        TodoStateName::Abandoned => mark(&DASH, tokens.faint),
        TodoStateName::Pending | TodoStateName::Other(_) => mark(&RING, tokens.faint),
    }
}

fn change_icon(standing: Standing) -> &'static Icon {
    match standing {
        Standing::Asks => &ASK,
        Standing::Refused | Standing::Failed => &CROSS,
        Standing::Dropped => &DASH,
        Standing::Waits | Standing::Same => &DOT,
        Standing::Started => &PLAY,
        Standing::Finished => &CHECK,
        Standing::Added => &PLUS,
        Standing::Reopened => &RING,
    }
}

/// The agents table's colours: its "asks you" for a question, its failed for the rest.
pub(super) fn loud_tone(tokens: &Tokens, standing: Standing) -> Rgba {
    match standing {
        Standing::Asks => tone(tokens, Child::Asks),
        _ => tone(tokens, Child::Failed),
    }
}

/// A filled chip as the agents table draws one, with the change's mark in it.
pub(super) fn chip(tokens: &Tokens, key: String, standing: Standing, words: &str) -> El {
    let ink = ON_ACCENT.of(tokens);
    row()
        .key(key)
        .h(18.0)
        .pl(3.0)
        .pr(6.0)
        .gap(2.0)
        .center_y()
        .radius(4.0)
        .fill(colour(loud_tone(tokens, standing)))
        .child(mark(change_icon(standing), ink))
        .child(text(words).font(BOLD.lh(14.0)).color(colour(ink)))
}

fn opening(tokens: &Tokens, key: &str, change: &Change) -> El {
    let standing = change.standing();
    if standing.loud() {
        return chip(tokens, format!("{key}.chip"), standing, change.verb());
    }
    let ink = match standing {
        Standing::Started => tokens.accent,
        Standing::Finished => tokens.ok,
        _ => tokens.faint,
    };
    row()
        .gap(6.0)
        .center_y()
        .child(mark(change_icon(standing), ink))
        .child(text(change.verb()).font(BODY).color(colour(tokens.dim)))
}

/// One row of the grid: what leads, the step, the title, and a note at the right.
fn grid(lead: El, step: String, title: El, note: Option<El>, tokens: &Tokens) -> El {
    row()
        .w_full()
        .min_h(20.0)
        .gap(GAP)
        .center_y()
        .child(row().w(LEAD).min_w(LEAD).child(lead))
        .child(
            row()
                .w(STEP)
                .min_w(STEP)
                .child(text(step).font(BODY).color(colour(tokens.dim))),
        )
        .child(title.wrap().grow(1.0).min_w(0.0))
        .children(note)
}

/// Words under a row, from its step's column, wrapped whole.
fn under(key: String, words: String, style: TextStyle, ink: Rgba) -> El {
    let said = text(words).key(key).font(style).color(colour(ink)).wrap();
    row().w_full().pl(HANG).child(said.grow(1.0).min_w(0.0))
}

/// What a call's rows need beyond its own record.
#[derive(Debug, Clone, Default)]
pub struct Said {
    /// How long each step this call finished ran, from the call that started it.
    took: Vec<(String, u64)>,
    tries: Option<Tries>,
}

/// A run of calls refused alike, drawn as its last.
#[derive(Debug, Clone)]
struct Tries {
    count: u32,
    /// The first call's reason.
    first: String,
    ms: Option<u64>,
}

/// Every `plan` call of a transcript, renumbered in call order so a step keeps its place.
#[derive(Debug, Default)]
pub struct Plans {
    calls: OnceCell<HashMap<String, (PlanCall, Said)>>,
    /// The calls the spec and the TODO tables are drawn at.
    pub(super) anchors: OnceCell<super::Anchors>,
}

impl Plans {
    fn read(transcript: &Transcript) -> HashMap<String, (PlanCall, Said)> {
        let mut calls: Vec<&ToolCall> = (transcript.tools.values())
            .filter(|call| call.name == "plan")
            .collect();
        calls.sort_by_key(|call| (call.started, call.id.clone()));
        let mut places = Places::default();
        // Keyed by plan and label: a label another plan reuses starts its own clock.
        let mut since = HashMap::<(String, String), Millis>::new();
        let mut out = HashMap::new();
        for call in calls {
            let Some(mut record) = PlanCall::read(&call.details) else {
                continue;
            };
            places.settle(&mut record);
            let at = call.ended.or(call.started);
            let mut said = Said::default();
            for change in &record.changes {
                let label = change.label.as_str().to_owned();
                let key = (record.plan.as_str().to_owned(), label.clone());
                match (change.standing(), at) {
                    (Standing::Started, Some(at)) => {
                        since.insert(key, at);
                    }
                    (Standing::Finished, Some(at)) => {
                        if let Some(from) = since.remove(&key) {
                            said.took.push((label, at.0.saturating_sub(from.0)));
                        }
                    }
                    _ => {}
                }
            }
            out.insert(call.id.as_str().to_owned(), (record, said));
        }
        out
    }
}

/// A call folds with its neighbours when its one change is the same move refused on one step.
fn fold_key(record: &PlanCall) -> Option<(String, TodoStateName)> {
    let ([change], false) = (record.changes.as_slice(), record.listed()) else {
        return None;
    };
    let wanted = change.refused.as_ref()?.wanted.clone();
    Some((change.label.as_str().to_owned(), wanted))
}

struct Run {
    key: (String, TodoStateName),
    last: ToolCall,
    tries: Tries,
    since: Option<Millis>,
}

/// The plan rows of one stretch of the conversation, and the run of refusals held back.
#[derive(Default)]
pub struct Rows {
    run: Option<Run>,
}

fn settled(call: &ToolCall) -> bool {
    call.name == "plan" && matches!(call.state, ToolState::Done | ToolState::Failed)
}

pub(super) fn plan<'f>(frame: &'f Frame, call: &ToolCall) -> Option<&'f (PlanCall, Said)> {
    let calls = &frame.plan_calls.calls;
    let calls = calls.get_or_init(|| Plans::read(frame.transcript));
    calls.get(call.id.as_str())
}

impl Rows {
    /// Whether `call` extends the run held back, so it must not land before it.
    pub fn continues(&mut self, frame: &Frame, call: &ToolCall) -> bool {
        let Some(run) = &self.run else {
            return false;
        };
        let key = run.key.clone();
        let record = plan(frame, call);
        settled(call) && record.and_then(|(record, _)| fold_key(record)) == Some(key)
    }

    /// Draws `call` into `steps` when it is a settled plan call with a record, or holds it as
    /// part of a run; false leaves it to the generic row.
    pub fn take(&mut self, frame: &Frame, call: &ToolCall, steps: &mut Vec<El>) -> bool {
        if let Some(drawn) = super::drawn(frame, call) {
            self.flush(frame, steps);
            steps.push(drawn);
            return true;
        }
        if super::shown(frame, call) {
            return true;
        }
        if !settled(call) {
            self.flush(frame, steps);
            return false;
        }
        let Some((record, _)) = plan(frame, call) else {
            self.flush(frame, steps);
            return false;
        };
        let sentence = || {
            let change = record.changes.first();
            let refused = change.and_then(|change| change.refused.as_ref());
            refused
                .map(|refused| refused.sentence())
                .unwrap_or_default()
        };
        let Some(key) = fold_key(record) else {
            self.flush(frame, steps);
            steps.push(self.draw(frame, call, None));
            return true;
        };
        if let Some(run) = self.run.as_mut().filter(|run| run.key == key) {
            run.tries.count = run.tries.count.saturating_add(1);
            let end = call.ended.or(call.started);
            run.tries.ms = run
                .since
                .zip(end)
                .map(|(from, to)| to.0.saturating_sub(from.0));
            run.last = call.clone();
            return true;
        }
        self.flush(frame, steps);
        self.run = Some(Run {
            key,
            last: call.clone(),
            tries: Tries {
                count: 1,
                first: sentence(),
                ms: None,
            },
            since: call.started,
        });
        true
    }

    /// Lands the run held back, if any, as one block.
    pub fn flush(&mut self, frame: &Frame, steps: &mut Vec<El>) {
        if let Some(run) = self.run.take() {
            let tries = Some(run.tries).filter(|tries| tries.count > 1);
            steps.push(self.draw(frame, &run.last, tries));
        }
    }

    fn draw(&self, frame: &Frame, call: &ToolCall, tries: Option<Tries>) -> El {
        let Some((record, said)) = plan(frame, call) else {
            return tools::step(frame, call, None);
        };
        let said = Said {
            tries,
            ..said.clone()
        };
        block(frame, call, record, &said)
    }
}

/// Whether the step still waits on the person's reply to this question in the thread the chat
/// shows, so its options can answer it; a step asked again leaves the old buttons words.
pub(super) fn live(frame: &Frame, change: &Change) -> bool {
    let own = std::ptr::eq(frame.transcript, &frame.thread.transcript);
    let list = frame.thread.work.todos.as_deref();
    let asking = |item: &Todo| {
        let TodoState::Blocked {
            on: BlockedOn::User,
            note,
        } = &item.state
        else {
            return false;
        };
        item.label == change.label && change.note.as_ref() == Some(note)
    };
    own && list.is_some_and(|list| list.items().any(asking))
}

/// The options of a question: buttons that send one as the person's reply while the step
/// still asks, else numbered words.
pub(super) fn options(
    tokens: &Tokens,
    key: &str,
    pane: Option<PaneId>,
    options: &[TodoLabel],
    hang: f32,
) -> Option<El> {
    if options.is_empty() {
        return None;
    }
    let Some(pane) = pane else {
        let numbered: Vec<String> = (1_usize..)
            .zip(options)
            .map(|(n, option)| format!("{n} {option}"))
            .collect();
        let words = numbered.join("   ");
        return Some(
            row().w_full().pl(hang).child(
                text(words)
                    .key(format!("{key}.options"))
                    .font(BOLD)
                    .color(colour(tokens.dim))
                    .wrap(),
            ),
        );
    };
    let buttons = (1_usize..).zip(options).map(|(n, option)| {
        let said = option.as_str().to_owned();
        wrapping(tokens, Button::Plain, option.as_str(), None)
            .key(format!("{key}.option.{n}"))
            .label(format!("Reply {option}"))
            .on_press(move |win: &mut Win, _: &mut Tx| {
                crate::chat::composer::reply(win, pane, &said);
            })
    });
    let strip = row().w_full().pl(hang).pt(2.0).gap(6.0).flex_wrap();
    Some(strip.key(format!("{key}.options")).children(buttons))
}

fn count_label(n: u64, one: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {one}s"),
    }
}

fn lower_first(words: &str) -> String {
    let mut chars = words.chars();
    let first = chars.next().map(|c| c.to_lowercase().collect::<String>());
    first.unwrap_or_default() + chars.as_str()
}

fn change_rows(frame: &Frame, key: &str, change: &Change, said: &Said) -> Vec<El> {
    let tokens = frame.tokens;
    let standing = change.standing();
    let key = format!("{key}.change.{}", change.at);
    let note = match (standing, &said.tries) {
        (Standing::Finished, _) => {
            let checks = change
                .checks
                .map(|n| count_label(u64::from(n), "check") + " passed");
            let label = change.label.as_str();
            let took = said.took.iter().find(|(seen, _)| seen == label);
            // A step inside a second says no more than its checks do.
            let took = took
                .filter(|(_, ms)| *ms >= 1_000)
                .map(|(_, ms)| clock(*ms));
            let words: Vec<String> = [checks, took].into_iter().flatten().collect();
            words.join(" · ")
        }
        (Standing::Refused, Some(tries)) => {
            // A run inside a second says no more than its count does.
            let span = tries
                .ms
                .filter(|ms| *ms >= 1_000)
                .map(|ms| format!(" in {}", clock(ms)));
            format!("{} tries{}", tries.count, span.unwrap_or_default())
        }
        _ => String::new(),
    };
    let note = (!note.is_empty()).then(|| {
        text(note)
            .key(format!("{key}.note"))
            .font(BODY)
            .color(colour(tokens.faint))
    });
    let title = text(change.label.as_str().to_owned())
        .key(format!("{key}.title"))
        .font(if standing.loud() { BOLD } else { BODY })
        .color(colour(tokens.fg));
    let place = format!("{} of {}", change.at, change.of);
    let mut out =
        vec![grid(opening(tokens, &key, change), place, title, note, tokens).key(key.clone())];
    let words =
        |part: &str, words: String, ink: Rgba| under(format!("{key}.{part}"), words, BODY, ink);
    match standing {
        Standing::Started => {
            if let Some(picked) = &change.picked {
                out.push(words("chose", format!("You chose: {picked}"), tokens.dim));
            }
        }
        Standing::Asks => {
            out.extend(
                change
                    .note
                    .clone()
                    .map(|note| words("question", note, tokens.fg)),
            );
            let pane = live(frame, change).then_some(frame.pane);
            out.extend(options(tokens, &key, pane, &change.options, HANG));
        }
        Standing::Refused => {
            let latest = change
                .refused
                .as_ref()
                .map(|no| no.sentence())
                .unwrap_or_default();
            let first = said.tries.as_ref().map(|tries| tries.first.clone());
            out.push(words("why", latest.clone(), tokens.fg));
            if let Some(first) = first.filter(|first| *first != latest && !first.is_empty()) {
                let first = format!("First try: {}", lower_first(&first));
                out.push(words("first", first, tokens.dim));
            }
        }
        Standing::Dropped => {
            out.extend(
                change
                    .note
                    .clone()
                    .map(|note| words("why", note, tokens.dim)),
            );
        }
        Standing::Failed => {
            out.extend(
                change
                    .note
                    .clone()
                    .map(|note| words("why", note, tokens.fg)),
            );
        }
        Standing::Waits
        | Standing::Finished
        | Standing::Added
        | Standing::Reopened
        | Standing::Same => {}
    }
    out
}

/// The head of a call that made the plan: its step count and its goal.
fn made(tokens: &Tokens, key: &str, record: &PlanCall) -> El {
    let word = if record.goal.is_some() {
        "Plan made"
    } else {
        "Plan"
    };
    let lead = row()
        .gap(6.0)
        .center_y()
        .child(mark(&LIST, tokens.faint))
        .child(text(word).font(BODY).color(colour(tokens.dim)));
    let goal = text(record.goal.clone().unwrap_or_default())
        .key(format!("{key}.goal"))
        .font(BOLD)
        .color(colour(tokens.fg));
    let steps = count_label(u64::from(record.total), "step");
    let steps = text(steps).font(BODY).color(colour(tokens.dim));
    row()
        .key(format!("{key}.made"))
        .w_full()
        .min_h(20.0)
        .gap(GAP)
        .center_y()
        .child(row().w(LEAD).min_w(LEAD).child(lead))
        .child(row().w(STEP).min_w(STEP).child(steps))
        .child(goal.wrap().grow(1.0).min_w(0.0))
}

/// Every row of a call that listed them: its mark, its steady number, its title, what it waits on.
fn listed(tokens: &Tokens, key: &str, record: &PlanCall) -> Vec<El> {
    let changed = |label: &str| record.changes.iter().any(|c| c.label.as_str() == label);
    let mut out: Vec<El> = (1_u32..)
        .zip(record.steps.iter().take(SHOWN_STEPS))
        .map(|(at, step)| {
            let number = if step.at == 0 { at } else { step.at };
            let ink = if changed(step.label.as_str()) {
                tokens.fg
            } else {
                tokens.dim
            };
            let title = text(step.label.as_str().to_owned())
                .font(BODY)
                .color(colour(ink));
            let after: Vec<String> = step.after.iter().map(u32::to_string).collect();
            let note = (!after.is_empty()).then(|| {
                text(format!("After {}", after.join(", ")))
                    .font(BODY)
                    .color(colour(tokens.faint))
            });
            let lead = state_mark(tokens, &step.state);
            grid(lead, number.to_string(), title, note, tokens)
                .key(format!("{key}.listed.{number}"))
        })
        .collect();
    let more = record.steps.len().saturating_sub(SHOWN_STEPS);
    if more > 0 {
        let said = format!(
            "[…] {SHOWN_STEPS} of {} steps shown; the plan holds the rest",
            record.steps.len()
        );
        out.push(under(format!("{key}.more"), said, META, tokens.faint));
    }
    out
}

/// One plan call's rows; a press on them opens the raw reply, as any step's row does.
fn block(frame: &Frame, call: &ToolCall, record: &PlanCall, said: &Said) -> El {
    let tokens = frame.tokens;
    let key = format!("{}.step.{}", frame.key, call.id.as_str());
    let mut changes: Vec<&Change> = record.changes.iter().collect();
    changes.sort_by_key(|change| (change.standing(), change.at));
    let mut rows = Vec::new();
    if record.listed() {
        rows.push(made(tokens, &key, record));
        changes.retain(|change| change.standing() != Standing::Added);
    } else if changes.is_empty() {
        let lead = row()
            .gap(6.0)
            .center_y()
            .child(mark(&DOT, tokens.faint))
            .child(text("No change").font(BODY).color(colour(tokens.dim)));
        let count = format!("{} of {} done", record.done, record.total);
        let count = text(count).font(BODY).color(colour(tokens.dim));
        rows.push(grid(lead, String::new(), count, None, tokens));
    }
    for change in changes {
        rows.extend(change_rows(frame, &key, change, said));
    }
    if record.listed() {
        rows.extend(listed(tokens, &key, record));
    }
    let shown = frame.open(&call.id, false);
    let (pane, id, held) = (frame.pane, call.id.clone(), key.clone());
    let rows = col()
        .key(key.clone())
        .label(format!(
            "{} the plan call",
            if shown { "Close" } else { "Open" }
        ))
        .w_full()
        .gap(2.0)
        .py(2.0)
        .cursor(rune::Cursor::Pointer)
        .on_background_press(move |win: &mut Win, tx: &mut Tx| {
            tx.keep_on_screen(held.clone());
            chat_mut(win, pane, |chat| {
                match chat.steps.iter().position(|step| *step == id) {
                    Some(at) => {
                        chat.steps.remove(at);
                    }
                    None => chat.steps.push(id.clone()),
                }
            });
        })
        .children(rows);
    col()
        .w_full()
        .child(rows)
        .children(shown.then(|| tools::opened(frame, &key, call)))
}
