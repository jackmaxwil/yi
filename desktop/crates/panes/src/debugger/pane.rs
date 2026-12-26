//! Debugger pane: source with marks, controls, side lists and a console.

use rune::{Cx, El, Tx, col, row, text};
use yd_core::address::thing::Thing;
use yd_core::address::uri::Address;
use yd_core::command::by_kind::{BREAK_HERE, VARIABLE_WATCH};
use yd_core::command::table::{Command, Route, Target};
use yd_core::command::tools::debug;
use yd_core::ids::{CommandId, PaneId, RowId, TabId, WindowId};
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::path::base_name;
use yd_core::reduce::debug::{Breakpoint, DebugAsk, DebugField, DebugStatus, DebugView, toggled};
use yd_ui::chrome::tabs::{Tab, Tabs};
use yd_ui::list::row as listed;
use yd_ui::list::state::Lists;
use yd_ui::overlay::pick::Finder;
use yd_ui::pane::{PaneCx, PaneDef};
use yd_ui::shown;
use yd_ui::states::status::Status;
use yd_ui::theme::look::{LABEL, colour};
use yd_ui::theme::scale::{touch, zoom};
use yd_ui::win::{Hub, Win, ask, dispatch};

use super::desc::{self, WATCH_VARIABLE, of_row, row_command};
use super::fields::{self, EVAL, MARK, START, WATCH};
use super::rows::{self, FRAME, THREAD, VARIABLE};
use super::states::WORDS;
use super::{console, source};
use session::Control;

mod header;
pub(crate) mod scenes;
pub mod session;
mod side;
#[cfg(test)]
mod tests;

const fn command(id: CommandId, title: &'static str, key: Option<&'static str>) -> Command {
    Command {
        id,
        title,
        key,
        menu: None,
        kinds: &[],
        route: Route::Model,
    }
}

/// Why a line of the project's copy takes no breakpoint while the chat works in a checkout.
pub(crate) const ANOTHER_COPY: &str = "What runs is another copy of this file";

const VARIABLES: &[Kind] = &[Kind::Variable];
const BREAKPOINTS: &[Kind] = &[Kind::Breakpoint];

pub const DEF: PaneDef = PaneDef {
    kind: PaneKind::Debugger,
    view,
    scenes: scenes::SCENES,
    commands: &[
        command(debug::LAUNCH, "Launch in Debugger", None),
        command(debug::ATTACH, "Debug a Running Process", None),
        command(debug::CONTINUE, "Continue", Some("f5")),
        command(debug::PAUSE, "Pause the Program", None),
        command(debug::STEP_OVER, "Step Over", Some("f10")),
        command(debug::STEP_IN, "Step In", Some("f11")),
        command(debug::STEP_OUT, "Step Out", Some("shift+f11")),
        command(debug::RESTART, "Restart Debugging", None),
        command(debug::STOP, "Stop Debugging", Some("shift+f5")),
        command(debug::BREAK, "Toggle Breakpoint", Some("f9")),
        command(debug::WATCH, "Watch Expression", None),
        command(debug::EVAL, "Evaluate in Debugger Console", None),
        row_command(desc::WATCH_VARIABLE, "Watch", VARIABLES),
        row_command(desc::EDIT_WATCH, "Edit Watch", VARIABLES),
        row_command(desc::REMOVE_WATCH, "Remove Watch", VARIABLES),
        row_command(debug::FOLD, "Hide What It Holds", VARIABLES),
        row_command(desc::CONDITION, "Stop Only When", BREAKPOINTS),
        row_command(desc::PRINT, "Print Instead of Stopping", BREAKPOINTS),
        row_command(desc::TURN, "Turn On or Off", BREAKPOINTS),
    ],
    settings: &[],
    tabs: Some(tabs),
    on_tab: None,
    finder: Some(Finder::Keyed(thing_at)),
};

/// What a command does: something asked of the debugger, or a field to type in, begun with words.
enum Does {
    Ask(DebugAsk),
    Type(&'static str, Option<String>),
    /// The code pane says why its lines take no breakpoint, if anything can be said.
    Said,
    /// The thing it was aimed at has gone, or cannot do it now.
    Nothing,
}

/// The number at the end of a watch's or a frame's row id.
fn number<T: std::str::FromStr>(id: &str, prefix: &str) -> Option<T> {
    id.strip_prefix(prefix)?.parse().ok()
}

/// What `command` does to a row, by the row's id.
fn on_row(win: &Win, pane: PaneId, view: &DebugView, command: CommandId, id: &str) -> Option<Does> {
    let variable = || id.strip_prefix(VARIABLE).map(str::to_owned);
    let ask = match command {
        debug::EXPAND => DebugAsk::Expand { id: variable()? },
        debug::FOLD => DebugAsk::Fold { id: variable()? },
        debug::STAND => match id.strip_prefix(THREAD) {
            Some(id) => DebugAsk::Thread { id: id.to_owned() },
            None => DebugAsk::Frame {
                n: number(id, FRAME)?,
            },
        },
        WATCH_VARIABLE | VARIABLE_WATCH => DebugAsk::Watch {
            expression: variable()?,
            n: None,
        },
        desc::EDIT_WATCH => {
            let n = number(id, rows::WATCH)?;
            let watch = view.state.watches.iter().find(|watch| watch.n == n)?;
            fields::with(win, pane, |typing| typing.watch = Some(n));
            return Some(Does::Type(WATCH, Some(watch.expression.clone())));
        }
        desc::REMOVE_WATCH => DebugAsk::Unwatch {
            n: number(id, rows::WATCH)?,
        },
        desc::CONDITION | desc::PRINT => {
            let on = rows::breakpoint(view, id)?.clone();
            let (words, mark) = match command == desc::PRINT {
                true => (on.log.clone(), DebugField::Print(on)),
                false => (on.condition.clone(), DebugField::Condition(on)),
            };
            fields::with(win, pane, |typing| typing.mark = Some(mark));
            return Some(Does::Type(MARK, Some(words.unwrap_or_default())));
        }
        desc::TURN => {
            let on = rows::breakpoint(view, id)?.clone();
            DebugAsk::Break(Breakpoint { off: !on.off, ..on })
        }
        _ => return None,
    };
    Some(Does::Ask(ask))
}

/// The line a frame of `window`'s program stands on, or the thread whose frames show, when one is
/// known.
pub(crate) fn line_of(hub: &Hub, window: WindowId, frame: &Address) -> Option<Address> {
    let view = &hub
        .model
        .wire
        .debugs
        .get(&shown::thread(hub, window)?.id)?
        .view;
    let state = &view.state;
    let thread = frame.id().strip_prefix(THREAD);
    let at: usize = match thread.filter(|id| state.thread.as_deref() == Some(id)) {
        Some(_) => 0,
        None => number(frame.id(), FRAME)?,
    };
    let (path, line) = state.frames.get(at)?.place()?;
    let file = Address::new(Kind::Lines, path).ok()?;
    Some(file.part(format!("L{line}")))
}

/// Which of the header's controls `command` presses.
fn control_of(command: CommandId) -> Option<Control> {
    Some(match command {
        debug::CONTINUE | debug::PAUSE => Control::Go,
        debug::STEP_OVER => Control::StepOver,
        debug::STEP_IN => Control::StepIn,
        debug::STEP_OUT => Control::StepOut,
        debug::RESTART => Control::Restart,
        debug::STOP => Control::Stop,
        _ => return None,
    })
}

/// What `command`, a press of `control`, asks of a program that stands so.
fn pressed(control: Control, command: CommandId, status: &DebugStatus) -> Option<DebugAsk> {
    let ask = session::asks(control, status);
    ask.filter(|ask| (*ask == DebugAsk::Pause) == (command == debug::PAUSE))
}

/// Why a command of the debugger has nothing to do in `window`. With no chat, or a host with no
/// debugger, a press opens the pane, which says so.
pub(crate) fn why(
    hub: &Hub,
    window: WindowId,
    command: CommandId,
    target: &Target,
) -> Option<&'static str> {
    let thread = shown::thread(hub, window)?;
    let held = hub.model.wire.debugs.get(&thread.id);
    if held.is_some_and(|held| held.older) {
        return None;
    }
    if let (BREAK_HERE, Target::Thing(_)) = (command, target) {
        let code = crate::code_view::edit::panes_in(hub, window);
        let other = code
            .first()
            .is_some_and(|code| fields::beside(hub, *code).is_none());
        return other.then_some(ANOTHER_COPY);
    }
    if command == debug::BREAK {
        return crate::code_view::edit::no_caret(hub, window);
    }
    let control = control_of(command)?;
    let status = held
        .map(|held| held.view.state.status.clone())
        .unwrap_or_default();
    if pressed(control, command, &status).is_some() {
        return None;
    }
    match command {
        debug::CONTINUE if !status.live() => None,
        debug::CONTINUE => Some("It is not paused"),
        debug::PAUSE => Some("Nothing is running"),
        debug::RESTART | debug::STOP => Some("Nothing is being debugged"),
        _ => Some("Nothing is paused"),
    }
}

/// What `command` does while the debugger stands as `view`; none when it is not the debugger's.
fn does(
    win: &Win,
    pane: PaneId,
    view: &DebugView,
    command: CommandId,
    at: &Target,
) -> Option<Does> {
    let state = &view.state;
    if let Some(control) = control_of(command) {
        return Some(match pressed(control, command, &state.status) {
            Some(ask) => Does::Ask(ask),
            // As in every debugger, the key that lets a program go starts one when none runs.
            None if command == debug::CONTINUE && !state.status.live() => Does::Type(START, None),
            None => Does::Nothing,
        });
    }
    match command {
        debug::LAUNCH => return Some(Does::Type(START, None)),
        debug::ATTACH => return Some(Does::Type(START, Some("attach ".to_owned()))),
        debug::WATCH => return Some(Does::Type(WATCH, None)),
        debug::EVAL => return Some(Does::Type(EVAL, None)),
        BREAK_HERE | debug::BREAK => {
            let Target::Thing(line) = at else {
                let line = crate::code_view::edit::caret(win);
                return Some(line.map_or(Does::Said, |(path, line)| {
                    Does::Ask(turned(view, &path, line))
                }));
            };
            let code = crate::code_view::edit::panes(win);
            let hub = win.hub.try_borrow().ok()?;
            // The menu of a line of the project's copy names it as a line of the checkout's.
            if (code.first()).is_some_and(|code| fields::beside(&hub, *code).is_none()) {
                return Some(Does::Nothing);
            }
            let part = line.part_text().and_then(|part| part.strip_prefix('L'));
            let digits = part.map(|part| part.chars().take_while(char::is_ascii_digit));
            let no = digits.and_then(|digits| digits.collect::<String>().parse().ok());
            let line = no
                .filter(|_| line.kind() == Kind::Lines)
                .map(|no| (line, no));
            return Some(line.map_or(Does::Nothing, |(line, no)| {
                Does::Ask(turned(view, line.id(), no))
            }));
        }
        _ => {}
    }
    let named = match at {
        Target::Thing(row) => row.id().to_owned(),
        // A row whose id is too long for an address is still the open one.
        _ => {
            let hub = win.hub.try_borrow().ok()?;
            let open = hub.panes.get::<Lists>(Some(pane))?;
            open.list(desc::VARIABLES_PART)?.open()?.as_str().to_owned()
        }
    };
    on_row(win, pane, view, command, &named)
}

/// The breakpoint on `line` of the file at `path` goes, or one is set there.
fn turned(view: &DebugView, path: &str, line: u64) -> DebugAsk {
    let id = format!("{}{}:{line}", rows::BREAKPOINT, view.relative(path));
    let on = rows::breakpoint(view, &id);
    toggled(on, on.map_or(path, |on| &on.path), line)
}

/// Carries out the debugger's commands. `show` brings a panel to the front as this window does,
/// for one that is typed into.
pub fn carry(
    win: &mut Win,
    tx: &mut Tx,
    command: CommandId,
    target: &Target,
    show: fn(&mut Win, &mut Tx, PaneKind),
) -> bool {
    let here = |win: &Win| {
        let hub = win.hub.try_borrow().ok()?;
        let grid = &hub.model.grid;
        let mut panes = grid.panes.iter();
        let own = |pane: &&yd_core::grid::windows::Pane| {
            pane.kind == PaneKind::Debugger && grid.home_of(pane.id) == Some(win.window)
        };
        panes.find(own).map(|pane| pane.id)
    };
    let pane = match target {
        Target::Pane(pane) => Some(*pane),
        _ => here(win),
    };
    let held = win.hub.try_borrow().ok().and_then(|hub| {
        let thread = shown::thread(&hub, win.window)?.id.clone();
        let held = hub.model.wire.debugs.get(&thread);
        let view = held.map(|held| held.view.clone()).unwrap_or_default();
        Some((thread, view, held.is_some_and(|held| held.older)))
    });
    let blank = yd_ui::pane::SCENE_PANE;
    let (thread, view) = match held {
        Some((thread, view, older)) => ((!older).then_some(thread), view),
        None => (None, DebugView::default()),
    };
    match (
        does(win, pane.unwrap_or(blank), &view, command, target),
        thread,
    ) {
        (None, _) | (Some(Does::Nothing), Some(_)) => return false,
        (Some(Does::Ask(ask)), Some(thread)) => dispatch(win, Msg::Debug(thread, ask)),
        (Some(Does::Type(field, words)), Some(_)) => {
            show(win, tx, PaneKind::Debugger);
            let pane = here(win).or(pane).unwrap_or(blank);
            // The keyboard comes before the line is drawn, and a line typed in is never filled.
            let blank = field == START && fields::field(win, pane, field).text.is_empty();
            let begun = || fields::suggested(&*win.hub.try_borrow().ok()?, pane);
            match words.or_else(|| begun().filter(|_| blank)) {
                Some(words) => fields::open(win, tx, pane, field, &words),
                None => tx.focus_when_shown(fields::key(pane, field), false),
            }
        }
        // The pane says why there is no debugger here.
        (Some(_), None) => show(win, tx, PaneKind::Debugger),
        (Some(Does::Said), Some(_)) => {}
    }
    true
}

/// The debugger and, beside it, the file the source area shows.
fn tabs(pane: &PaneCx<'_>) -> Tabs {
    let held = fields::debugger(pane.hub, pane.pane).and_then(|(_, held)| held);
    let state = held.map(|held| &held.view.state);
    let debugger = Tab {
        meta: state.map(session::meta).unwrap_or_default(),
        fixed: true,
        ..Tab::of(PaneKind::Debugger)
    };
    let file = held.and_then(|held| source::stand(&held.view));
    let file = file.map(|at| Tab {
        id: TabId(1),
        title: base_name(at.path).to_owned(),
        fixed: true,
        ..Tab::of(PaneKind::Code)
    });
    Tabs {
        tabs: std::iter::once(debugger).chain(file).collect(),
        active: Some(TabId(0)),
        adds: false,
        tool: None,
    }
}

/// What a keyed row or source line of this pane stands for.
fn thing_at(hub: &Hub, pane: PaneId, key: &str) -> Option<Thing> {
    let Some(id) = listed::id_of(key) else {
        return source::thing_at(hub, pane, key);
    };
    let held = fields::debugger(hub, pane)?.1?;
    let found = rows::find(&held.view, &RowId::new(id.as_str()))?;
    listed::thing(of_row(id.as_str())?, &found).ok()
}

/// Asks how the debugger of `pane`'s chat stands, once: the host tells of every change after.
pub fn look(hub: &Hub, pane: PaneId, key: &str) -> Option<El> {
    let (thread, _) = fields::debugger(hub, pane)?;
    let unknown = hub.model.wire.debugs.unknown(thread);
    let look = Msg::Debug(thread.clone(), DebugAsk::Look);
    unknown.then(|| ask(format!("{key}.look.{}.ask", thread.as_str()), look))
}

/// Why the last thing asked was refused, over the pane it was asked in. An app too old for the
/// debugger is told of in the debugger's own pane, not over every file.
pub fn refusal(pane: &PaneCx<'_>, key: &str) -> Option<El> {
    let tokens = pane.tokens();
    let held = fields::debugger(pane.hub, pane.pane)?.1?;
    let why = held.refused.clone().filter(|_| !held.older)?;
    let said = text(why).font(LABEL).color(colour(tokens.bad)).wrap();
    let line = row().key(format!("{key}.refused")).w_full();
    let line = line.px(tokens.gutter).py(4.0).center_y();
    Some(line.child(said.selectable(true).grow(1.0).min_w(0.0)))
}

/// The least width that holds the source beside the lists.
const WIDE: f32 = 480.0;
/// The source's height, in lines, in a pane that scrolls as one.
const SHORT: f32 = 14.0;

fn view(pane: &PaneCx<'_>, cx: &mut Cx<Win>) -> El {
    let key = pane.key(PaneKind::Debugger);
    let tokens = pane.tokens();
    let frame = col()
        .key(key.clone())
        .w_full()
        .h_full()
        .fill(colour(tokens.pane_tint.alpha(tokens.glass_pane)));
    let look = look(pane.hub, pane.pane, &key);
    let state = |status: Status| yd_ui::states::status::view(pane, &key, &status, &WORDS);
    if let Some(down) = Status::of_link(&pane.model().wire.link) {
        return frame.child(state(down));
    }
    let Some(thread) = shown::of_pane(pane.hub, pane.pane) else {
        return frame.child(state(Status::Empty));
    };
    let held = pane.model().wire.debugs.get(&thread.id);
    let told = held.filter(|held| held.view.state.began > 0 || held.refused.is_some());
    let Some(held) = told else {
        return frame.child(state(Status::Loading)).children(look);
    };
    if held.older {
        let heading = "This Yi has no debugger";
        let why = held.refused.as_deref().unwrap_or_default();
        return frame.child(source::plain::plain(
            tokens,
            &format!("{key}.state"),
            heading,
            why,
        ));
    }
    let view = &held.view;
    let narrow = touch(tokens) && zoom(tokens) > 1.0;
    let wide = cx
        .layout_size(&key)
        .map_or(!narrow, |[wide, _]| wide >= WIDE);
    let source = source::view(pane, &key, thread, view);
    let bars = header::view(pane, &key, &view.state, wide);
    let frame = frame
        .children(bars)
        .children(refusal(pane, &key))
        .children(look);
    if wide {
        let left = col()
            .key(format!("{key}.left"))
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .child(source)
            .child(console::view(pane, &key, view, Some(console::HEIGHT)));
        let body = row().w_full().grow(1.0).min_h(0.0);
        return frame.child(body.child(left).child(side::view(pane, &key, view, false)));
    }
    let paused = view.state.status == DebugStatus::Paused;
    let source = match paused {
        true => source_box(source, tokens),
        false => source,
    };
    let body = col()
        .key(format!("{key}.body"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .child(source)
        .child(side::view(pane, &key, view, true))
        .child(console::view(pane, &key, view, None));
    frame.child(body)
}

fn source_box(source: El, tokens: &yd_core::tokens::Tokens) -> El {
    let line = yd_ui::theme::scale::code_line(tokens).line_px();
    col().w_full().h(line * SHORT).child(source)
}
