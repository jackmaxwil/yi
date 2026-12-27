//! The TODO list as a table: finished groups and groups to come are one row each, and the group
//! in hand lists its steps, with a question answered in its row.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use rune::{El, Span, TextEdit, Tx, col, rich, row, text_input};
use yd_core::ids::{Millis, PaneId};
use yd_core::reduce::threads::{Run, Thread};
use yd_core::reduce::todos::{
    BlockedOn, Change, Group, Places, PlanCall, Standing, Todo, TodoLabel, TodoState,
    TodoStateName, done,
};
use yd_core::reduce::turns::{ToolCall, Transcript};
use yd_ui::a11y;
use yd_ui::kit::button::{Button, button};
use yd_ui::theme::look::{BODY, colour};
use yd_ui::theme::scale::{WELL, line_hit};
use yd_ui::win::{Win, field};

use super::rows::{BOLD, options};
use super::table::{Column, Look, Sheet};
use crate::chat::pane::agents::clock;

/// The pane's one field for a step's question.
pub const ANSWER: &str = "todo-answer";
/// Steps a group in hand lists before its finished ones fold to a row.
const STEPS: usize = 12;

fn asks(item: &Todo) -> Option<&str> {
    match &item.state {
        TodoState::Blocked {
            on: BlockedOn::User,
            note,
        } => Some(note.as_str()),
        _ => None,
    }
}

/// The refusal still standing on `item`: the same step, in the state the refusal left it.
fn refused<'a>(item: &Todo, refusal: Option<&'a Change>) -> Option<&'a Change> {
    refusal.filter(|change| {
        change.label.as_str() == item.label.as_str()
            && change.to == TodoStateName::of(&item.state)
            && change.standing() == Standing::Refused
    })
}

/// The last plan call's refusal; a call that refuses nothing forgets it.
fn refusal(transcript: &Transcript) -> Option<Change> {
    let calls = transcript.tools.values().filter(|call| call.name == "plan");
    let calls = calls.filter(|call| call.details.get("plan").is_some());
    let last = calls.max_by_key(|call| (call.started, call.order))?;
    let record = PlanCall::read(&last.details)?;
    let mut changes = record.changes.into_iter();
    changes.find(|change| change.refused.is_some())
}

fn look(item: &Todo, refusal: Option<&Change>) -> Look {
    match &item.state {
        _ if refused(item, refusal).is_some() => Look::Failed,
        TodoState::Done { .. } => Look::Passed,
        TodoState::Running { .. } => Look::Running,
        TodoState::Blocked { .. } if asks(item).is_some() => Look::Asks,
        TodoState::Blocked { .. } => Look::Waits,
        TodoState::Failed { .. } => Look::Failed,
        TodoState::Pending | TodoState::Abandoned | TodoState::Other(_) => Look::Open,
    }
}

/// How much a row wants the reader: a question first, then a fault, then what runs.
fn rank(look: Look) -> usize {
    let order = [Look::Asks, Look::Failed, Look::Running, Look::Waits];
    let at = order.iter().position(|one| *one == look);
    at.unwrap_or(order.len())
}

/// The step to look at first, of any group.
pub fn first(thread: &Thread) -> Option<(Look, String)> {
    let refusal = refusal(&thread.transcript);
    let groups = thread.work.groups();
    let rows = groups.iter().flat_map(|group| group.rows.iter().copied());
    let looks = rows.map(|item| (look(item, refusal.as_ref()), item));
    let (look, item) = looks.min_by_key(|(look, _)| rank(*look))?;
    let said = asks(item).filter(|note| !note.is_empty());
    let said = said.unwrap_or(item.label.as_str()).to_owned();
    (rank(look) < 4).then_some((look, said))
}

/// A bead a step the count counts, finished first, as the engine lists a row a call named first.
pub fn beads(thread: &Thread) -> Vec<Look> {
    let refusal = refusal(&thread.transcript);
    let rows = thread.work.counted();
    let mut looks: Vec<Look> = rows
        .iter()
        .map(|item| look(item, refusal.as_ref()))
        .collect();
    looks.sort_by_key(|look| match look {
        Look::Passed => 0,
        look => rank(*look).saturating_add(1),
    });
    looks
}

/// How long each step ran, read from when the calls that moved it were made.
#[derive(Default)]
struct Times {
    /// Keyed by the step's id, else by its label: a plan's steps carry no id.
    took: HashMap<String, u64>,
    since: HashMap<String, Millis>,
    places: Places,
}

impl Times {
    fn of(transcript: &Transcript) -> Self {
        let mut calls: Vec<&ToolCall> = transcript.tools.values().collect();
        calls.sort_by_key(|call| (call.started, call.order));
        let mut times = Self::default();
        let mut under: Option<String> = None;
        for call in calls {
            let end = call.ended.or(call.started);
            if let Some(mut record) = PlanCall::read(&call.details) {
                times.places.settle(&mut record);
                for change in &record.changes {
                    let label = change.label.as_str();
                    match change.standing() {
                        Standing::Started => times.start(label, end),
                        Standing::Finished => times.stop(label, end),
                        _ => {}
                    }
                }
                continue;
            }
            let moved = call.moved(under.as_deref());
            if let Some(closed) = &moved.closed {
                times.stop(closed, call.started);
            }
            if let Some(ticked) = &moved.ticked {
                times.stop(ticked, end);
            }
            if let Some(open) = moved.open
                && under.as_ref() != Some(&open.id)
            {
                times.start(&open.id, end);
                under = Some(open.id);
            }
        }
        times
    }

    fn start(&mut self, step: &str, at: Option<Millis>) {
        if let Some(at) = at {
            self.since.insert(step.to_owned(), at);
        }
    }

    fn stop(&mut self, step: &str, at: Option<Millis>) {
        if let Some((from, to)) = self.since.remove(step).zip(at) {
            let ran = to.0.saturating_sub(from.0);
            let took = self.took.entry(step.to_owned()).or_default();
            *took = took.saturating_add(ran);
        }
    }

    /// How long `item` ran, up to `until` while it still does; none under a second.
    fn ran(&self, item: &Todo, until: Millis) -> Option<u64> {
        let id = item.id.as_ref().map(|id| id.as_str());
        let read = |key: &str| {
            let took = self.took.get(key).copied();
            let going = self.since.get(key);
            let going = going.filter(|_| matches!(item.state, TodoState::Running { .. }));
            let going = going.map(|from| until.0.saturating_sub(from.0));
            Some(took?.saturating_add(going.unwrap_or(0))).or(going)
        };
        let ran = id.and_then(read).or_else(|| read(item.label.as_str()));
        ran.filter(|ms| *ms >= 1_000)
    }
}

/// When a step still running is timed to: now, or in a thread at rest its last call's end.
fn until(thread: &Thread, now: Millis) -> Millis {
    if matches!(thread.state, Run::Running | Run::NeedsYou) {
        return now;
    }
    let ends = thread
        .transcript
        .tools
        .values()
        .filter_map(|call| call.ended);
    ends.max().unwrap_or(now)
}

/// What the table shows of the list, hashed; none while a row holds the answer field.
pub fn stamp(thread: &Thread, now: Millis) -> Option<u64> {
    let mut hasher = DefaultHasher::new();
    for item in thread.work.todos.iter().flat_map(|list| list.items()) {
        if asks(item).is_some() {
            return None;
        }
        item.label.as_str().hash(&mut hasher);
        match &item.state {
            TodoState::Pending => 0u8.hash(&mut hasher),
            TodoState::Running { by } => (1u8, by).hash(&mut hasher),
            TodoState::Blocked { on, note } => (2u8, format!("{on:?}"), note).hash(&mut hasher),
            TodoState::Done { output, resolution } => (3u8, output, resolution).hash(&mut hasher),
            TodoState::Failed { cause, last } => (4u8, cause, last).hash(&mut hasher),
            TodoState::Abandoned => 5u8.hash(&mut hasher),
            TodoState::Other(tag) => (6u8, tag).hash(&mut hasher),
        }
        if matches!(item.state, TodoState::Running { .. }) {
            (until(thread, now).0 / 1_000).hash(&mut hasher);
        }
    }
    Some(hasher.finish())
}

/// The number each step is known by: its place in the list, a plan's own steps in the order they
/// were first listed, which is what a plan call's row says of them.
fn numbers(thread: &Thread, places: &Places) -> HashMap<*const Todo, u32> {
    let items: Vec<&Todo> = thread
        .work
        .todos
        .iter()
        .flat_map(|list| list.items())
        .collect();
    let known = |item: &&Todo| places.of(&item.label);
    let before = items.iter().position(|item| known(item).is_some());
    let before = before.and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
    (1_u32..)
        .zip(&items)
        .map(|(at, item)| {
            let at = known(item).map_or(at, |place| place.saturating_add(before));
            (std::ptr::from_ref(*item), at)
        })
        .collect()
}

struct Rows<'a> {
    sheet: Sheet<'a>,
    edit: Option<&'a TextEdit>,
    refusal: Option<Change>,
    times: Times,
    numbers: HashMap<*const Todo, u32>,
    until: Millis,
    /// No step ran long enough to be told, so the table has no Time column.
    timed: bool,
}

impl Rows<'_> {
    fn number(&self, item: &Todo) -> u32 {
        let at = self.numbers.get(&std::ptr::from_ref(item));
        at.copied().unwrap_or(0)
    }

    fn row(&self, key: String, look: Look, number: String, words: El, ms: Option<u64>) -> El {
        let sheet = &self.sheet;
        let time = sheet.figures(ms.map(clock).unwrap_or_default());
        let mut cells = vec![(Column::Mark, look.mark(sheet.tokens))];
        if !sheet.narrow() {
            cells.push((Column::Number, sheet.figures(number)));
        }
        cells.push((Column::Words, words));
        if self.timed {
            cells.push((Column::Side, time));
        }
        sheet.row(key, look, cells)
    }

    /// Several steps as one row that a press opens to them.
    fn fold(&self, part: &str, (look, name): (Look, &str), rows: &[&Todo], out: &mut Vec<El>) {
        let sheet = &self.sheet;
        let key = format!("{}.{part}", sheet.key);
        let ran = rows
            .iter()
            .filter_map(|item| self.times.ran(item, self.until));
        let ran = ran.fold(0_u64, u64::saturating_add);
        let words = sheet.words(format!("{name} {}", rows.len()), false, sheet.tokens.dim);
        let ms = (ran > 0).then_some(ran);
        let line = self.row(key.clone(), look, String::new(), words, ms);
        out.push(sheet.pressable(line, key.clone(), name));
        if sheet.pressed.contains(&key) {
            out.extend(rows.iter().map(|item| self.step(item)));
        }
    }

    fn step(&self, item: &Todo) -> El {
        let (sheet, tokens) = (&self.sheet, self.sheet.tokens);
        let look = look(item, self.refusal.as_ref());
        let number = self.number(item);
        let key = format!("{}.row.{number}", sheet.key);
        let ink = match look {
            Look::Open => tokens.dim,
            _ => tokens.fg,
        };
        let question = asks(item).filter(|note| !note.is_empty());
        let title = question.unwrap_or(item.label.as_str());
        let mut words = col().w_full().gap(4.0).child(
            row().w_full().child(
                sheet
                    .words(title, look.bold(), ink)
                    .key(format!("{key}.title")),
            ),
        );
        if asks(item).is_some() {
            let labels: Vec<TodoLabel> = (item.ask.iter())
                .flat_map(|ask| &ask.options)
                .map(|option| option.label.clone())
                .collect();
            words = words
                .children(options(tokens, &key, Some(sheet.pane), &labels, 0.0))
                .child(self.answer(&key));
        }
        let why = match (&item.state, refused(item, self.refusal.as_ref())) {
            (_, Some(change)) => change.refused.as_ref().map(|no| no.sentence()),
            (TodoState::Failed { cause, .. }, None) => Some(cause.clone()),
            _ => None,
        };
        let why = why.filter(|why| !why.is_empty());
        words = words.children(why.map(|why| {
            let why = sheet.words(why, false, tokens.fg);
            row().w_full().child(why.key(format!("{key}.why")))
        }));
        let ms = self.times.ran(item, self.until);
        self.row(key, look, number.to_string(), words, ms)
    }

    /// Under a question: the field and Answer, which send the words as the person's reply.
    fn answer(&self, key: &str) -> El {
        let (tokens, pane) = (self.sheet.tokens, self.sheet.pane);
        let blank = TextEdit::new("");
        let input = text_input(self.edit.unwrap_or(&blank), BODY)
            .single_line()
            .key(format!("{key}.answer"))
            .w_full()
            .color(colour(tokens.fg))
            .label("Answer")
            .caret(colour(tokens.accent), a11y::selection(tokens))
            .on_edit(move |win: &mut Win| win.edits.entry(field(pane, ANSWER)).or_default())
            .on_submit(move |win: &mut Win, _: &mut Tx| send(win, pane));
        let input = row()
            .grow(1.0)
            .min_w(0.0)
            .min_h(line_hit(tokens).max(22.0))
            .px(7.0)
            .center_y()
            .radius(5.0)
            .clip_rounded(5.0)
            .fill(colour(WELL.of(tokens)))
            .child(input);
        let press = button(tokens, Button::Primary, "Answer", None)
            .key(format!("{key}.answer.send"))
            .on_press(move |win: &mut Win| send(win, pane));
        row().w_full().gap(6.0).center_y().child(input).child(press)
    }

    /// A group of `alone` steps or among others: one row, or its own row over its steps.
    fn group(&self, n: usize, group: &Group<'_>, alone: bool, out: &mut Vec<El>) {
        let (sheet, tokens) = (&self.sheet, self.sheet.tokens);
        let part = format!("group.{n}");
        let looks = |item: &&Todo| look(item, self.refusal.as_ref());
        let finished = group.rows.iter().all(|item| done(item));
        let busy = group.rows.iter().any(|item| rank(looks(item)) < 4);
        if !alone && (finished || !busy) {
            let look = if finished { Look::Passed } else { Look::Open };
            return self.fold(&part, (look, &group.name), &group.rows, out);
        }
        if !alone {
            let count = group.rows.iter().filter(|item| done(item)).count();
            let look = group.rows.iter().map(looks).min_by_key(|look| rank(*look));
            // The step under it is filled, so its group's row is not.
            let look = match look {
                Some(Look::Asks | Look::Failed | Look::Running) => Look::Running,
                Some(look) => look,
                None => Look::Open,
            };
            let words = format!("{} {count}/{}", group.name, group.rows.len());
            let name = Span::new(0, group.name.len()).weight(BOLD.weight);
            let words = rich(words, vec![name.color(colour(tokens.fg))]).font(BODY);
            let words = words.color(colour(tokens.dim)).wrap().grow(1.0).min_w(0.0);
            let key = format!("{}.{part}", sheet.key);
            out.push(self.row(key, look, String::new(), words, None));
        }
        let mut rows = group.rows.clone();
        rows.sort_by_key(|item| self.number(item));
        if rows.len() <= STEPS {
            out.extend(rows.iter().map(|item| self.step(item)));
            return;
        }
        let (over, rest): (Vec<&Todo>, Vec<&Todo>) = rows.into_iter().partition(|item| done(item));
        let (now, later): (Vec<&Todo>, Vec<&Todo>) =
            rest.into_iter().partition(|item| rank(looks(item)) < 4);
        if !over.is_empty() {
            self.fold(&format!("{part}.done"), (Look::Passed, "Done"), &over, out);
        }
        out.extend(now.iter().map(|item| self.step(item)));
        let room = STEPS.saturating_sub(now.len());
        out.extend(later.iter().take(room).map(|item| self.step(item)));
        let more = later.get(room..).unwrap_or_default();
        if !more.is_empty() {
            self.fold(&format!("{part}.later"), (Look::Open, "Later"), more, out);
        }
    }
}

fn send(win: &mut Win, pane: PaneId) {
    let edit = win.edits.entry(field(pane, ANSWER)).or_default();
    let words = edit.text.trim().to_owned();
    if !words.is_empty() {
        edit.clear();
        crate::chat::composer::reply(win, pane, &words);
    }
}

/// The table alone, and how long its steps ran in all.
pub fn table(
    sheet: Sheet<'_>,
    thread: &Thread,
    now: Millis,
    edit: Option<&TextEdit>,
) -> (El, Option<String>) {
    let times = Times::of(&thread.transcript);
    let until = until(thread, now);
    let groups = thread.work.groups();
    let steps = groups.iter().flat_map(|group| &group.rows);
    let ran = steps.filter_map(|item| times.ran(item, until));
    let ran = ran.fold(0_u64, u64::saturating_add);
    let rows = Rows {
        sheet,
        edit,
        refusal: refusal(&thread.transcript),
        numbers: numbers(thread, &times.places),
        times,
        until,
        timed: ran > 0,
    };
    let mut out = Vec::new();
    for (n, group) in groups.iter().enumerate() {
        rows.group(n, group, groups.len() == 1, &mut out);
    }
    let titles = [
        (Column::Mark, ""),
        (Column::Number, ""),
        (Column::Words, "Step"),
        (Column::Side, "Time"),
    ];
    let table = sheet.frame(rows.timed.then_some(&titles), out);
    (table, (ran > 0).then(|| clock(ran)))
}
