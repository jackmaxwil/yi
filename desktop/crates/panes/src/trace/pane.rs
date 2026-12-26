//! Trace pane: one turn as a waterfall of steps.

mod scenes;
#[cfg(test)]
mod tests;

use std::borrow::Cow;

use rune::{Align, Cx, El, TextCase, TextStyle, Tx, col, el, row, spacer, text};
use yd_core::address::attach::ATTACH as ATTACH_THING;
use yd_core::command::by_kind::SPAN_LOGS;
use yd_core::command::table::{Route, Run, Target};
use yd_core::feed::{FeedEvent, Table};
use yd_core::ids::{AgentId, CommandId, FeedId, Millis, PaneId, RowId, ThreadId, WindowId};
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::step::commands::{ALLOW, DENY as DENY_ASK};
use yd_core::reduce::threads::Thread;
use yd_core::reduce::turns::Turn;
use yd_core::row::{Row, Rows, Tone};
use yd_core::trace::{Header, Trace};
use yd_ui::chrome::tabs::{Tab, Tabs};
use yd_ui::grid_view::view::narrow::From;
use yd_ui::kit::bars::{header, lead};
use yd_ui::list::row::{id_of, thing};
use yd_ui::list::state::Lists;
use yd_ui::list::view::worded;
use yd_ui::overlay::pick::Finder;
use yd_ui::pane::{PaneCx, PaneDef, SCENE_PANE, Scene, Stage};
use yd_ui::theme::look::{LABEL, META, colour, tone};
use yd_ui::win::{Hub, Win, dispatch};

use super::desc::{
    ATTACH, CHANGES, COMMANDS, DENY, DESC, LOGS, OPEN_CHANGE, OPEN_FILE, OPEN_THREAD, RUN,
};
use yd_ui::states::status::Status;

use super::states::WORDS;
use crate::acts::Show;
use crate::copy::empty::threadless;

/// The rows of a turn a scene or a source puts in the model; without any, the pane derives
/// them from the thread its window shows.
pub const FEED: FeedId = FeedId::new("trace");

pub const DEF: PaneDef = PaneDef {
    kind: PaneKind::Trace,
    view,
    scenes: &[
        Scene {
            name: "trace/mockup",
            stage: Stage::Pane(PaneKind::Trace),
            setup: scenes::mockup,
        },
        Scene {
            name: "trace/live",
            stage: Stage::Pane(PaneKind::Trace),
            setup: scenes::live,
        },
    ],
    commands: COMMANDS,
    settings: &[],
    tabs: Some(tabs),
    on_tab: None,
    finder: Some(Finder::Keyed(thing_at)),
};

/// A column title: uppercase and tracked, as every list's are.
const HEADING: TextStyle = TextStyle {
    weight: 500.0,
    tracking: 0.57,
    ..META
};

/// The turn a pane was asked to show, and how many its session had then: the pane follows the
/// newest again once there is another.
#[derive(Default)]
struct Picked(Option<(ThreadId, u32, usize)>);

/// The turn of `thread` that `pane` was asked for, while it still holds.
fn picked(hub: &Hub, pane: PaneId, thread: &Thread) -> Option<u32> {
    let (of, number, turns) = hub.panes.get::<Picked>(Some(pane))?.0.as_ref()?;
    (*of == thread.id && *turns == thread.transcript.turns().len()).then_some(*number)
}

/// Opens this window's Trace on the turn the message at `at` of `thread` is in.
pub(crate) fn of_message(win: &mut Win, tx: &mut Tx, thread: ThreadId, at: usize) {
    crate::compact::open(win, tx, PaneKind::Trace, From::Chat);
    turn(win, &thread, |turn| turn.first <= at, None);
}

/// Puts turn `number` of `thread` in the Trace pane in front.
pub(crate) fn pick(win: &mut Win, thread: &ThreadId, number: u32) {
    turn(win, thread, |turn| turn.number == number, None);
}

/// Puts the turn that started `agent` in the Trace pane in front, open at it: its steps are there.
pub(crate) fn of_child(win: &mut Win, thread: &ThreadId, agent: &AgentId) {
    let born = win.hub.try_borrow().ok().and_then(|hub| {
        let thread = hub.model.wire.threads.get(thread)?;
        let agent = thread.agents.iter().find(|a| a.id == *agent)?;
        Some(agent.first_seen)
    });
    let Some(born) = born else { return };
    let row = RowId::new(format!("child-{}", agent.as_str().replace('/', ":")));
    turn(win, thread, |turn| turn.started <= born, Some(row));
}

/// Puts the last turn of `thread` that `is` it in the Trace pane in front, open at `row`.
fn turn(win: &mut Win, thread: &ThreadId, is: impl Fn(&Turn) -> bool, row: Option<RowId>) {
    let pane = crate::acts::front(win);
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    let turns = hub.model.wire.threads.get(thread);
    let turns = turns.map(|thread| thread.transcript.turns());
    let turns = turns.unwrap_or_default();
    let turn = turns.iter().rfind(|turn| is(turn));
    let turn = turn.map(|turn| (thread.clone(), turn.number, turns.len()));
    if let Some(picked) = hub.panes.get_mut::<Picked>(Some(pane)) {
        picked.0 = turn;
    }
    if let (Some(row), Some(lists)) = (row, hub.panes.get_mut::<Lists>(Some(pane))) {
        lists.list_mut("").set_open(Some(row));
    }
}

/// The Trace panes of `window`, or the scene's one.
fn panes(hub: &Hub, window: WindowId) -> Vec<PaneId> {
    let grid = &hub.model.grid;
    let all = grid.panes.iter();
    let own = all.filter(|p| p.kind == PaneKind::Trace && grid.home_of(p.id) == Some(window));
    own.map(|pane| pane.id).chain([SCENE_PANE]).collect()
}

/// The step `id` as a Trace pane of `window` lists it.
pub(crate) fn step(hub: &Hub, window: WindowId, id: &str) -> Option<Row> {
    let id = RowId::new(id);
    let panes = panes(hub, window).into_iter();
    let mut found = panes.filter_map(|pane| shown(hub, pane)?.0.find(&id).cloned());
    found.next()
}

/// When the step `id` of the thread `window` shows began, by the clock.
fn began(hub: &Hub, window: WindowId, id: &str) -> Option<Millis> {
    let thread = yd_ui::shown::thread(hub, window)?;
    let turns = thread.transcript.turns();
    let mut turns = turns.iter().rev();
    turns.find_map(|turn| {
        let trace = Trace::of(thread, Some(turn.number), hub.model.now)?;
        Some(Millis(turn.started.0.saturating_add(trace.began(id)?.0)))
    })
}

/// The rows the pane draws and the header read from them: the model's own when something fills
/// the feed, else the turn of the shown thread it was asked for, or the last.
fn shown(hub: &Hub, pane: PaneId) -> Option<(Cow<'_, Table>, Header)> {
    let fed = hub.model.tables.get(FEED).filter(|table| table.len() > 0);
    let table = match fed {
        Some(table) => Cow::Borrowed(table),
        None => {
            let thread = yd_ui::shown::of_pane(hub, pane)?;
            let mut table = Table::default();
            let rows = Trace::of(thread, picked(hub, pane, thread), hub.model.now)?.rows();
            table.apply(FeedEvent::Reset(rows));
            Cow::Owned(table)
        }
    };
    let header = Header::of(table.as_ref())?;
    Some((table, header))
}

fn thing_at(hub: &Hub, pane: PaneId, key: &str) -> Option<yd_core::address::thing::Thing> {
    let (table, _) = shown(hub, pane)?;
    thing(&DESC, table.find(&id_of(key)?)?).ok()
}

/// The ask that gates the waiting step `step`: the one whose tool call the step is named for.
fn ask_of(hub: &Hub, step: &str) -> Option<Target> {
    let call = step.strip_prefix("wait-")?;
    let named = |ask: &&yd_core::reduce::approvals::Ask| {
        let tool = ask.tool.as_ref();
        tool.is_some_and(|tool| tool.as_str().replace('/', ":") == call)
    };
    let ask = hub.model.wire.waiting().find(named)?;
    Some(Target::Thing(ask.address().ok()?))
}

/// The child agent of the shown thread the step `id` spawned.
fn child(hub: &Hub, window: WindowId, id: &str) -> Option<(ThreadId, AgentId)> {
    let thread = yd_ui::shown::thread(hub, window)?;
    let id = id.strip_prefix("child-")?;
    let mut agents = thread.agents.iter();
    let agent = agents.find(|agent| agent.id.as_str().replace('/', ":") == id)?;
    Some((thread.id.clone(), agent.id.clone()))
}

/// Why a step's button cannot run: what it needs is not in the session the window shows.
pub fn why(hub: &Hub, window: WindowId, command: CommandId, id: &str) -> Option<&'static str> {
    let row = step(hub, window, id);
    let has = match command {
        OPEN_THREAD => child(hub, window, id).is_some(),
        OPEN_FILE | OPEN_CHANGE => row.is_some_and(|row| row.words("file").is_some()),
        RUN | DENY => ask_of(hub, id).is_some(),
        LOGS | SPAN_LOGS | CHANGES => row.is_some(),
        _ => true,
    };
    (!has).then_some(crate::acts::ELSEWHERE)
}

/// Goes from the step `id` to what it touched: its logs, the file, the change, its agent.
fn follow(win: &mut Win, tx: &mut Tx, command: CommandId, id: &str, show: Show) -> bool {
    let read = win.hub.try_borrow().ok().and_then(|hub| {
        let row = step(&hub, win.window, id)?;
        let file = row.words("file").map(str::to_owned);
        Some((
            file,
            child(&hub, win.window, id),
            began(&hub, win.window, id),
        ))
    });
    let Some((file, child, at)) = read else {
        return false;
    };
    match (command, file, child) {
        (LOGS | SPAN_LOGS, ..) => {
            show(win, tx, PaneKind::Logs);
            crate::logs::pane::around(win, at);
        }
        (CHANGES, ..) => show(win, tx, PaneKind::Changes),
        (OPEN_CHANGE, Some(file), _) => {
            show(win, tx, PaneKind::Changes);
            crate::changes::pane::of_file(win, tx, &file);
        }
        (OPEN_FILE, Some(file), _) => crate::chat::tools::open(win, tx, &file),
        (OPEN_THREAD, _, Some((thread, agent))) => {
            crate::chat::pane::child::open_spawned(win, tx, &thread, &agent);
        }
        _ => return false,
    }
    true
}

/// Carries out a step's buttons: what it touched, "Attach", and the two answers, which go to the
/// ask that gates the step as the approval card sends them. False for any other command or step.
pub fn carry(win: &mut Win, tx: &mut Tx, command: CommandId, target: &Target, show: Show) -> bool {
    let Target::Thing(step) = target else {
        return false;
    };
    if step.kind() != Kind::Span {
        return false;
    }
    if command == ATTACH {
        let attach = Run::new(ATTACH_THING).on(target.clone());
        dispatch(win, Msg::Command(Route::Model, attach));
        return true;
    }
    let answer = match command {
        RUN => ALLOW,
        DENY => DENY_ASK,
        _ => return follow(win, tx, command, step.id(), show),
    };
    let ask = win
        .hub
        .try_borrow()
        .ok()
        .and_then(|hub| ask_of(&hub, step.id()));
    let Some(ask) = ask else { return false };
    dispatch(win, Msg::Command(Route::Wire, Run::new(answer).on(ask)));
    true
}

/// The pane's one tab: how many steps the turn has, and how many ran at once.
fn tabs(pane: &PaneCx<'_>) -> Tabs {
    let shown = shown(pane.hub, pane.pane);
    let (count, meta) = shown.map_or((None, String::new()), |(_, header)| {
        (Some(header.steps), header.meta)
    });
    let tab = Tab {
        count,
        meta,
        ..Tab::of(PaneKind::Trace)
    };
    Tabs {
        tabs: vec![tab],
        ..Tabs::default()
    }
}

/// A 7 px dot in a bar colour, then what it means.
fn legend(pane: &PaneCx<'_>, role: Tone, said: &str) -> El {
    let tokens = pane.tokens();
    let dot = el()
        .size(7.0, 7.0)
        .radius(3.5)
        .fill(colour(tone(tokens, role)));
    row()
        .gap(4.0)
        .center_y()
        .child(dot)
        .child(text(said).font(LABEL).color(colour(tokens.dim)))
}

/// The column titles on the lane's grid, and over the lane the time ruler.
fn ruler(pane: &PaneCx<'_>, key: &str, ticks: &[String; 4]) -> El {
    let tokens = pane.tokens();
    let faint = colour(tokens.faint);
    let title = |said: &str| {
        text(said)
            .font(HEADING)
            .text_case(TextCase::Uppercase)
            .color(faint)
    };
    let mark = |said: &String| text(said.as_str()).font(META.mono()).color(faint);
    let [first, second, third, last] = ticks;
    let lane = row()
        .grow(1.0)
        .min_w(0.0)
        .child(mark(first))
        .child(spacer())
        .child(mark(second))
        .child(spacer())
        .child(mark(third))
        .child(spacer())
        .child(mark(last));
    row()
        .key(format!("{key}.table-header"))
        .w_full()
        .h(tokens.row)
        .px(tokens.gutter)
        .gap(8.0)
        .center_y()
        .child(title("Step").w(150.0))
        .child(title("Start").w(34.0).align(Align::End))
        .child(title("Took").w(44.0).align(Align::End))
        .child(lane)
}

fn view(pane: &PaneCx<'_>, _cx: &mut Cx<Win>) -> El {
    let key = pane.key(PaneKind::Trace);
    let tokens = pane.tokens();
    let tint = if pane.focused {
        tokens.glass_pane_focus
    } else {
        tokens.glass_pane
    };
    let body = match shown(pane.hub, pane.pane) {
        Some((table, head)) => {
            let bar = header(
                tokens,
                vec![
                    lead(tokens, &head.title),
                    text(head.summary.as_str())
                        .font(LABEL)
                        .color(colour(tokens.dim)),
                ],
                vec![
                    legend(pane, Tone::Model, "model"),
                    legend(pane, Tone::Ok, "tool"),
                    legend(pane, Tone::Accent, "child"),
                    legend(pane, Tone::Need, "waiting"),
                ],
            );
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(bar.key(format!("{key}.pane-header")))
                .child(ruler(pane, &key, &head.ticks))
                .child(worded(
                    pane,
                    PaneKind::Trace,
                    "",
                    &DESC,
                    Some(&table),
                    &WORDS,
                    false,
                ))
        }
        None => {
            let (status, words) = threadless(pane).unwrap_or((Status::Empty, &WORDS));
            yd_ui::states::status::view(pane, &key, &status, words)
        }
    };
    col()
        .key(key)
        .w_full()
        .h_full()
        .fill(colour(tokens.pane_tint.alpha(tint)))
        .child(body)
}
