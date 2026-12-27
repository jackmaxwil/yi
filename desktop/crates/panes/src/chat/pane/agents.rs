//! The children one step started, as a table under it: a row a child by what needs the reader,
//! the calm rest as dots, a question answered in its row. One child is a plain row.

use rune::{Color, Cursor, El, TextEdit, TextStyle, Tx, col, el, row, spacer, text, text_input};
use yd_core::command::table::{Route, Run, Target};
use yd_core::ids::{AgentId, Millis, PaneId};
use yd_core::msg::Msg;
use yd_core::reduce::agents::{Agent, Standing, dot as dot_of, sentence, split};
use yd_core::reduce::step::commands::{CHILD_ANSWER, child_address};
use yd_core::reduce::threads::Thread;
use yd_core::tokens::{Rgba, Tokens};
use yd_ui::a11y;
use yd_ui::kit::button::{Button, button};
use yd_ui::kit::status::{dot, dot_colour};
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{BODY, CODE, LABEL, META, colour};
use yd_ui::theme::scale::{DETAIL, HOVER_QUIET, LINE_MENU, ON_ACCENT, SEMIBOLD, WELL};
use yd_ui::win::{Win, dispatch, field};

use super::child::{Child, ending, lost, open_spawned, stop};
use crate::chat::messages::{MAX_CHARS, clean, line};
use crate::chat::tools;

/// The pane's one answer field; the asking row that holds it draws it.
pub const ANSWER: &str = "answer";
/// Dots drawn as one group before a wider gap.
const GROUP: usize = 10;
/// Widths of the mark, State and Time columns; Name and Now share the rest three to seven.
const MARK: f32 = 26.0;
const STATE: f32 = 76.0;
const TIME: f32 = 60.0;
const NAME: f32 = 180.0;

const BOLD: TextStyle = TextStyle {
    weight: SEMIBOLD,
    ..BODY
};
const CALL: TextStyle = TextStyle::new(10.5, 400.0).lh(16.1).family(CODE);
const CLOCK: TextStyle = LABEL.lh(16.1).features("'tnum' 1");

/// The asking child whose row holds the pane's answer field, once the reader picked one.
#[derive(Debug, Default)]
pub struct Answering(pub Option<AgentId>);

/// What an asking row draws its answer field from.
#[derive(Clone, Copy, Default)]
pub struct Asked<'a> {
    /// The window's own field: Rune keeps its focus and caret there.
    pub edit: Option<&'a TextEdit>,
    /// The field a TODO step's question is answered in.
    pub step: Option<&'a TextEdit>,
    pub picked: Option<&'a AgentId>,
    /// The child whose Stop was pressed once.
    pub ending: Option<&'a Child>,
}

impl<'a> Asked<'a> {
    pub fn of(pane: &PaneCx<'a>) -> Self {
        let edits = pane.edits;
        Self {
            edit: edits.and_then(|edits| edits.get(&field(pane.pane, ANSWER))),
            step: edits.and_then(|edits| edits.get(&field(pane.pane, crate::chat::plan::ANSWER))),
            picked: pane.state::<Answering>().and_then(|a| a.0.as_ref()),
            ending: ending(pane.hub),
        }
    }
}

/// How many children stand where; starting ones count as working.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tally {
    pub asks: usize,
    pub failed: usize,
    pub stuck: usize,
    pub working: usize,
    pub done: usize,
}

impl Tally {
    pub fn of<'a>(agents: impl IntoIterator<Item = &'a Agent>) -> Self {
        let mut tally = Self::default();
        for agent in agents {
            let slot = match Standing::of(&agent.facts(None)) {
                Standing::Asks => &mut tally.asks,
                Standing::Failed => &mut tally.failed,
                Standing::Stuck => &mut tally.stuck,
                Standing::Working | Standing::Starting => &mut tally.working,
                Standing::Done => &mut tally.done,
            };
            *slot = slot.saturating_add(1);
        }
        tally
    }

    /// Each count that is not zero with its standing, in the order a table lists them.
    pub fn said(self) -> impl Iterator<Item = (Standing, String)> {
        let all = [
            (Standing::Asks, "Asks you", self.asks),
            (Standing::Failed, "Failed", self.failed),
            (Standing::Stuck, "Stuck", self.stuck),
            (Standing::Working, "Working", self.working),
            (Standing::Done, "Done", self.done),
        ];
        let some = all.into_iter().filter(|(_, _, n)| *n > 0);
        some.map(|(standing, word, n)| (standing, format!("{word} {n}")))
    }
}

/// The colour a standing is drawn in: its dot's.
pub fn tone(tokens: &Tokens, standing: Standing) -> Rgba {
    dot_colour(tokens, dot_of(standing))
}

/// `52s`, `1m 04s`, `1h 02m`.
pub fn clock(ms: u64) -> String {
    let secs = ms / 1000;
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m {:02}s", secs / 60, secs % 60),
        _ => format!("{}h {:02}m", secs / 3600, secs % 3600 / 60),
    }
}

/// How long a child has run: the server's figure once it gives one, else since first heard of.
pub fn elapsed(agent: &Agent, now: Millis) -> u64 {
    let end = match agent.ended() {
        Some(_) => agent.last_seen,
        None => now.max(agent.last_seen),
    };
    let seen = end.0.saturating_sub(agent.first_seen.0);
    agent.update.elapsed_ms.unwrap_or(seen)
}

/// Its latest call as one line: the tool and what it was called on.
fn last_call(agent: &Agent) -> Option<String> {
    let calls = agent.transcript.tools.values();
    let call = calls.max_by_key(|call| call.started)?;
    Some(match tools::target(call) {
        Some(target) => format!("{} {target}", call.name),
        None => call.name.clone(),
    })
}

/// What a child ran, which a finger's row names it by: its latest call's aim in code, else
/// its task in words.
fn ran(agent: &Agent) -> Option<(String, TextStyle)> {
    let calls = agent.transcript.tools.values();
    let call = calls.max_by_key(|call| call.started);
    let task = agent.update.task.as_deref();
    let aim = call.and_then(tools::target).map(|aim| (aim, CALL));
    aim.or_else(|| task.map(|task| (line(task, 200), BODY)))
}

fn mark(tokens: &Tokens, standing: Standing) -> El {
    match standing {
        // A child that has not begun is the hollow ring; the kit fills its idle dot.
        Standing::Starting => el()
            .size(7.0, 7.0)
            .radius(3.5)
            .border(1.5, colour(tokens.idle)),
        Standing::Asks
        | Standing::Failed
        | Standing::Stuck
        | Standing::Working
        | Standing::Done => dot(tokens, dot_of(standing)),
    }
}

/// What a table is drawn from: the pane, its thread and the answer field.
pub struct Table<'a> {
    /// The pane's key: a child's row is `<key>.spawned.<agent id>`.
    pub key: &'a str,
    pub pane: PaneId,
    pub tokens: &'a Tokens,
    pub thread: &'a Thread,
    pub now: Millis,
    pub asked: Asked<'a>,
}

impl Table<'_> {
    fn line(&self) -> Color {
        colour(LINE_MENU.of(self.tokens))
    }

    /// A cell of column `at`: in a frame the columns keep their widths and the lines between.
    fn cell(&self, framed: bool, at: usize, inner: El) -> El {
        let cell = match (framed, at) {
            (true, 0) => row().w(MARK).justify_center(),
            (true, 1) if self.narrow() => row().grow(1.0).px(9.0),
            (true, 1) => row().grow(3.0).max_w(NAME).px(9.0),
            (true, 2) => row().w(STATE).px(9.0),
            (true, 3) => row().grow(7.0).px(9.0),
            (true, _) => row().w(TIME).px(9.0).justify_end(),
            (false, 0) => row().w(13.0).justify_center(),
            (false, 1) => row().shrink().max_w(NAME),
            (false, 3) => row().grow(1.0),
            (false, _) => row().justify_end(),
        };
        let pad = if framed { 4.0 } else { 2.0 };
        let edge = if framed && at < 4 { 1.0 } else { 0.0 };
        cell.min_w(0.0)
            .py(pad)
            .border_sides([0.0, edge, 0.0, 0.0], self.line())
            .child(inner)
    }

    /// Incident: at a phone's width the name was cut to its first letter beside an empty Now.
    /// A finger's window gives Now's room to the name; the child's own chat says what it does.
    fn narrow(&self) -> bool {
        yd_ui::theme::scale::HIT.of(self.tokens) > 0.0
    }

    /// Invariant: words typed for one asking child never move to another's row. The field is on
    /// the row picked, else, while it is empty, on the first child that asks.
    fn answering(&self) -> Option<&AgentId> {
        let asks = |agent: &&Agent| agent.question().is_some() && agent.ended().is_none();
        let mut asking = self.thread.agents.iter().filter(asks);
        let picked = self.asked.picked;
        let held = asking.clone().find(|agent| Some(&agent.id) == picked);
        let typed = self.asked.edit.is_some_and(|edit| !edit.text.is_empty());
        let free = asking.next().filter(|_| !typed);
        held.or(free).map(|agent| &agent.id)
    }

    /// Under a question: the field and Answer, which send to that child without opening it.
    fn answer(&self, key: &str, agent: &Agent) -> Option<El> {
        let tokens = self.tokens;
        let to = child_address(&self.thread.id, &agent.id).ok()?;
        let (pane, id) = (self.pane, agent.id.clone());
        let place = format!("{key}.answer");
        let hint = "Type your answer";
        let held = self.answering() == Some(&agent.id);
        let blank = TextEdit::new("");
        let boxed = |inner: El| {
            row()
                .grow(1.0)
                .min_w(0.0)
                .h(22.0)
                .px(7.0)
                .center_y()
                .radius(5.0)
                .clip_rounded(5.0)
                .fill(colour(WELL.of(tokens)))
                .border(1.0, self.line())
                .child(inner)
        };
        let input = if held {
            let (sent, mine) = (to.clone(), agent.id.clone());
            let typed = text_input(self.asked.edit.unwrap_or(&blank), BODY)
                .single_line()
                .key(place.clone())
                .w_full()
                .color(colour(tokens.fg))
                .placeholder(hint, colour(tokens.faint))
                .label(format!("Answer {}", sentence(&agent.update.name)))
                .caret(colour(tokens.accent), a11y::selection(tokens))
                .on_edit(move |win: &mut Win| {
                    hold(win, pane, &mine);
                    win.edits.entry(field(pane, ANSWER)).or_default()
                })
                .on_submit(move |win: &mut Win, _: &mut Tx| send(win, pane, &sent));
            boxed(typed)
        } else {
            // Another asking row holds the field: a press brings it here, empty.
            let focus = place.clone();
            boxed(text(hint).font(BODY).color(colour(tokens.faint)))
                .key(place.clone())
                .cursor(Cursor::Text)
                .on_press(move |win: &mut Win, tx: &mut Tx| {
                    pick(win, pane, &id);
                    tx.focus_when_shown(focus.clone(), false);
                })
        };
        let (again, id) = (to, agent.id.clone());
        let press = button(tokens, Button::Primary, "Answer", None)
            .key(format!("{place}.send"))
            .label(format!("Answer {}", sentence(&agent.update.name)))
            .on_press(move |win: &mut Win| {
                if held {
                    send(win, pane, &again);
                } else {
                    pick(win, pane, &id);
                }
            });
        Some(row().w_full().gap(6.0).center_y().child(input).child(press))
    }

    /// The Now cell: a question whole with its answer field, else one line.
    fn doing(&self, key: &str, agent: &Agent, standing: Standing) -> El {
        let tokens = self.tokens;
        if let (Standing::Asks, Some((_, question))) = (standing, agent.question()) {
            let (shown, total) = clean(question, MAX_CHARS);
            let cut = (total > MAX_CHARS).then(|| {
                let said = format!(
                    "[…] {MAX_CHARS} of {total} characters drawn (the message cap); open its chat for the rest"
                );
                text(said).font(META).color(colour(tokens.faint)).wrap()
            });
            let asks = text(shown)
                .key(format!("{key}.question"))
                .font(BODY)
                .color(colour(tokens.fg))
                .wrap();
            return col()
                .w_full()
                .gap(6.0)
                .child(asks)
                .children(cut)
                .children(self.answer(key, agent));
        }
        let call = last_call(agent);
        let words = agent.facts(call.as_deref()).now();
        let calling = standing == Standing::Working && call.is_some();
        let ink = match standing {
            Standing::Asks | Standing::Failed => tokens.fg,
            Standing::Stuck | Standing::Working | Standing::Starting | Standing::Done => tokens.dim,
        };
        text(words)
            .key(format!("{key}.now"))
            .font(if calling { CALL } else { BODY })
            .color(colour(ink))
            .truncate()
            .min_w(0.0)
            .grow(1.0)
    }

    /// One child's row: a press opens its chat, and Stop shows over its time while it runs.
    fn child(&self, framed: bool, agent: &Agent, standing: Standing) -> El {
        let tokens = self.tokens;
        let key = format!("{}.spawned.{}", self.key, agent.id.as_str());
        let name = sentence(&agent.update.name);
        // Incident: a phone's row named a child "Bash50 4"; it shows what the child ran.
        let ran = ran(agent).filter(|_| self.narrow());
        let loud = if standing.loud() { BOLD } else { BODY };
        let (words, face) = ran.clone().unwrap_or_else(|| (name.clone(), loud));
        let named = text(words)
            .key(format!("{key}.name"))
            .font(face)
            .color(colour(tokens.fg))
            .truncate()
            .min_w(0.0);
        let state = agent.facts(None).state();
        let ink = match standing.loud() || standing == Standing::Done {
            true => tone(tokens, standing),
            false => tokens.dim,
        };
        let state = text(state)
            .key(format!("{key}.state"))
            .font(if standing.loud() { BOLD } else { BODY })
            .color(colour(ink));
        let running = !matches!(standing, Standing::Done | Standing::Failed);
        let child = running.then(|| Child {
            thread: self.thread.id.clone(),
            agent: agent.id.clone(),
        });
        let asked = child.is_some() && self.asked.ending == child.as_ref();
        // A press on Stop keeps it in sight while it waits for the next one.
        let rest = if asked { 1.0 } else { 0.0 };
        let inset = if framed { 6.0 } else { 0.0 };
        let stop = child.map(|child| {
            button(tokens, Button::Plain, "Stop", None)
                .key(format!("{key}.stop"))
                .label(format!("Stop {name}"))
                .pin(None, Some(2.0), Some(inset), None)
                .group_opacity(rest, 1.0)
                .on_press(move |win: &mut Win| self::stop(win, &child))
        });
        let time = text(clock(elapsed(agent, self.now)))
            .key(format!("{key}.time"))
            .font(CLOCK)
            .color(colour(tokens.dim));
        // The time gives way to Stop under the pointer, so the two never overlap.
        let time = match stop.is_some() {
            true => time.group_opacity(1.0 - rest, 0.0),
            false => time,
        };
        let time = self.cell(framed, 4, time).min_w(44.0).children(stop);
        let (thread, id) = (self.thread.id.clone(), agent.id.clone());
        let lead = row().h(16.1).center_y().child(mark(tokens, standing));
        // Said under what it is doing, where that is drawn; else under the row, below the name.
        let now = !(framed && self.narrow()) && (ran.is_none() || standing == Standing::Asks);
        let said = asked.then(|| lost(tokens, &key));
        let (within, under) = if now { (said, None) } else { (None, said) };
        let open = yd_ui::kit::button::finger(row(), tokens)
            .key(key.clone())
            .label(format!("Open {name}'s chat"))
            .w_full()
            .gap(if framed { 0.0 } else { 6.0 })
            .cursor(Cursor::Pointer)
            .hover(colour(HOVER_QUIET.of(tokens)))
            .hover_group()
            .on_background_press(move |win: &mut Win, tx: &mut Tx| {
                open_spawned(win, tx, &thread, &id)
            })
            .child(self.cell(framed, 0, lead))
            .child(self.cell(framed, 1, named))
            .child(self.cell(framed, 2, state))
            .children(now.then(|| {
                let doing = self.doing(&key, agent, standing);
                let doing = match within {
                    Some(said) => col().w_full().gap(4.0).child(doing).child(said),
                    None => doing,
                };
                self.cell(framed, 3, doing)
            }))
            .child(time);
        match under {
            Some(said) => col()
                .w_full()
                .child(open)
                .child(said.pl(MARK + 8.0).pb(6.0)),
            None => open,
        }
    }

    /// Over a table: how many, what needs the reader as filled chips, the calm counts, the clock.
    fn headline(&self, key: &str, children: &[&Agent]) -> El {
        let tokens = self.tokens;
        let tally = Tally::of(children.iter().copied());
        let (loud, calm): (Vec<_>, Vec<_>) = tally.said().partition(|(s, _)| s.loud());
        let chips = loud.into_iter().map(|(standing, words)| {
            let ink = colour(ON_ACCENT.of(tokens));
            row()
                .key(format!("{key}.chip.{}", slug(standing)))
                .h(16.0)
                .px(6.0)
                .center_y()
                .radius(4.0)
                .fill(colour(tone(tokens, standing)))
                .child(text(words).font(BOLD.lh(14.0)).color(ink))
        });
        let calm: Vec<String> = calm.into_iter().map(|(_, words)| words).collect();
        let longest = children.iter().map(|agent| elapsed(agent, self.now)).max();
        let quiet = |words: String, part: &str| {
            text(words)
                .key(format!("{key}.{part}"))
                .font(CLOCK)
                .color(colour(tokens.dim))
        };
        row()
            .key(format!("{key}.headline"))
            .w_full()
            .h(24.0)
            .gap(6.0)
            .center_y()
            .child(
                text(format!("{} Agents", children.len()))
                    .key(format!("{key}.count"))
                    .font(BOLD)
                    .color(colour(tokens.fg)),
            )
            .child(spacer())
            .children(chips)
            .child(
                quiet(calm.join(" · "), "calm")
                    .truncate()
                    .shrink()
                    .min_w(0.0),
            )
            .child(quiet(clock(longest.unwrap_or(0)), "clock").pl(8.0))
    }

    /// Under the rows: every child without one as a dot, in tens, and how many they are.
    fn dots(&self, key: &str, rest: &[(&Agent, Standing)]) -> El {
        let tokens = self.tokens;
        let groups = rest.chunks(GROUP).map(|group| {
            row().children(group.iter().map(|(agent, standing)| {
                let (thread, id) = (self.thread.id.clone(), agent.id.clone());
                row()
                    .key(format!("{key}.dot.{}", agent.id.as_str()))
                    .label(format!("Open {}'s chat", sentence(&agent.update.name)))
                    .size(10.0, 14.0)
                    .center()
                    .cursor(Cursor::Pointer)
                    .child(mark(tokens, *standing))
                    .on_press(move |win: &mut Win, tx: &mut Tx| open_spawned(win, tx, &thread, &id))
            }))
        });
        let strip = row().w_full().min_w(0.0).flex_wrap().gap(8.0);
        let strip = strip.key(format!("{key}.dots")).children(groups);
        let wide = row().grow(1.0).min_w(0.0).px(9.0).py(5.0);
        let wide = wide.border_sides([0.0, 1.0, 0.0, 0.0], self.line());
        let more = text(format!("{} more", rest.len()))
            .key(format!("{key}.more"))
            .font(CLOCK)
            .color(colour(tokens.dim));
        row()
            .w_full()
            .border_sides([1.0, 0.0, 0.0, 0.0], self.line())
            .child(self.cell(true, 0, el()))
            .child(wide.child(strip))
            .child(self.cell(true, 4, more).py(5.0))
    }

    fn header(&self, key: &str, over: bool) -> El {
        let titles = [
            "",
            "Name",
            "State",
            if over { "Result" } else { "Now" },
            "Time",
        ];
        let shown = |(at, _): &(usize, &str)| *at != 3 || !self.narrow();
        let cells = titles
            .into_iter()
            .enumerate()
            .filter(shown)
            .map(|(at, title)| {
                let words = text(title).font(LABEL).color(colour(self.tokens.dim));
                self.cell(true, at, words)
            });
        row()
            .key(format!("{key}.table-header"))
            .w_full()
            .border_sides([0.0, 0.0, 1.0, 0.0], self.line())
            .children(cells)
    }

    /// `children` (in spawn order) as the block `part` of the pane: one is a plain row, more
    /// are a headline over a framed table.
    pub fn view(&self, part: &str, children: &[&Agent]) -> Option<El> {
        let key = format!("{}.agents.{part}", self.key);
        let standing = |agent: &&Agent| Standing::of(&agent.facts(None));
        let standings: Vec<Standing> = children.iter().map(standing).collect();
        let (rows, marks) = split(&standings);
        let pick = |index: &usize| Some((*children.get(*index)?, *standings.get(*index)?));
        let framed = children.len() > 1;
        let rows = rows.iter().filter_map(pick);
        let rows = rows.map(|(agent, standing)| self.child(framed, agent, standing));
        if !framed {
            return rows.into_iter().next();
        }
        let rest: Vec<(&Agent, Standing)> = marks.iter().filter_map(pick).collect();
        let ended = |s: &Standing| matches!(s, Standing::Done | Standing::Failed);
        let table = col()
            .key(format!("{key}.frame"))
            .w_full()
            .radius(6.0)
            .clip_rounded(6.0)
            .fill(colour(DETAIL.of(self.tokens)))
            .border(1.0, self.line())
            .child(self.header(&key, standings.iter().all(ended)))
            .children(rows)
            .children((!rest.is_empty()).then(|| self.dots(&key, &rest)));
        let block = col().key(key.clone()).w_full().pb(4.0);
        Some(block.child(self.headline(&key, children)).child(table))
    }
}

pub fn slug(standing: Standing) -> &'static str {
    match standing {
        Standing::Asks => "asks",
        Standing::Failed => "failed",
        Standing::Stuck => "stuck",
        Standing::Working | Standing::Starting => "working",
        Standing::Done => "done",
    }
}

/// Gives the answer field to `agent`'s row, empty: words meant for one child reach no other.
fn pick(win: &mut Win, pane: PaneId, agent: &AgentId) {
    win.edits.entry(field(pane, ANSWER)).or_default().clear();
    hold(win, pane, agent);
}

/// Pins the field to `agent`'s row as it stands, so a child that asks later cannot take it.
fn hold(win: &mut Win, pane: PaneId, agent: &AgentId) {
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(answering) = hub.panes.get_mut::<Answering>(Some(pane))
        && answering.0.as_ref() != Some(agent)
    {
        answering.0 = Some(agent.clone());
    }
}

/// Sends what the field holds as the answer to the child at `to`, as its own pane's foot does.
fn send(win: &mut Win, pane: PaneId, to: &yd_core::address::uri::Address) {
    let edit = win.edits.entry(field(pane, ANSWER)).or_default();
    let words = edit.text.trim().to_owned();
    if words.is_empty() {
        return;
    }
    edit.clear();
    let run = Run {
        text: Some(words),
        ..Run::new(CHILD_ANSWER).on(Target::Thing(to.clone()))
    };
    dispatch(win, Msg::Command(Route::Wire, run));
}
