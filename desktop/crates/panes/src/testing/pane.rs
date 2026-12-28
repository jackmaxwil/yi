//! Tests pane: the presses that run, how the last run stands and what the picked test said. The
//! list itself is in [`rows`]; what was found and run is the wire's own [`Bench`], one a session.

mod rows;
pub(crate) mod scenes;
#[cfg(test)]
mod tests;

use rune::{Cursor, Cx, El, ScrollSpec, Tx, col, el, row, spacer, text};
use yd_core::address::attach::{AttachMsg, MAX_ATTACHED};
use yd_core::address::thing::Thing;
use yd_core::address::uri::Address;
use yd_core::ids::{PaneId, ThreadId};
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::benches::{Bench, Row, RunState, TestPlace, TestsAct, TestsAsk, TestsOf};
use yd_core::tokens::Tokens;
use yd_ui::chrome::tabs::{Tab, Tabs};
use yd_ui::grid_view::view::{focused, narrow, preview_file, show_pane};
use yd_ui::kit::button::{Button, WORDS, button};
use yd_ui::pane::{PaneCx, PaneDef};
use yd_ui::shown;
use yd_ui::states::status;
use yd_ui::theme::look::{BODY, LABEL, META, colour, white};
use yd_ui::theme::scale::{RADIUS_BUTTON, SOFT, code_line, touch, zoom};
use yd_ui::win::{Hub, Win, ask, dispatch};

use crate::compact;
use crate::copy::empty::{SERVER, down, threadless};

pub const DEF: PaneDef = PaneDef {
    kind: PaneKind::Tests,
    view,
    scenes: scenes::SCENES,
    commands: &[],
    settings: &[],
    tabs: Some(tab),
    on_tab: None,
    finder: None,
};

/// The pane's own state, each with the chat it is of; the tests and which is picked are the wire's.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// What the last press said, until the next one.
    note: Option<(ThreadId, String)>,
    /// How many tests its debugger had taken when a press here asked for one more.
    debugs: Option<(ThreadId, u64)>,
}

pub(super) fn bench_of(hub: &Hub, pane: PaneId) -> Option<&Bench> {
    hub.model.wire.benches.get(&shown::of_pane(hub, pane)?.id)
}

fn note(win: &Win, pane: PaneId, words: Option<String>) {
    if let Ok(mut hub) = win.hub.try_borrow_mut() {
        let of = shown::of_pane(&hub, pane).map(|thread| thread.id.clone());
        if let Some(state) = hub.panes.get_mut::<State>(Some(pane)) {
            state.note = of.zip(words);
        }
    }
}

/// Tells the wire what a person did to the tests of the session `pane` is in.
pub(super) fn act(win: &mut Win, pane: PaneId, act: TestsAct) {
    let hub = win.hub.try_borrow().ok();
    let thread = hub.and_then(|hub| Some(shown::of_pane(&hub, pane)?.id.clone()));
    if let Some(thread) = thread {
        note(win, pane, None);
        dispatch(win, Msg::Tests(thread, act));
    }
}

/// Runs a test under the debugger, whose pane comes to the front once it has the test: a Rust
/// test is built first, and this pane says how that goes.
fn debug(win: &mut Win, pane: PaneId, ask: TestsAsk) {
    let had = win.hub.try_borrow().ok();
    let had = had.and_then(|hub| {
        let thread = shown::of_pane(&hub, pane)?.id.clone();
        Some((thread, bench_of(&hub, pane)?.debugs()))
    });
    act(win, pane, TestsAct::Press(ask));
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(state) = hub.panes.get_mut::<State>(Some(pane))
    {
        state.debugs = had;
    }
}

/// Brings the debugger to the front as it is first laid out: the view itself cannot.
fn debugged(pane: &PaneCx<'_>, key: &str, bench: &Bench) -> Option<El> {
    let (of, had) = pane.state::<State>()?.debugs.as_ref()?;
    let id = pane.pane;
    if pane.thread().is_none_or(|thread| thread.id != *of) {
        return None;
    }
    let shows = el().key(format!("{key}.debugged.{}", bench.debugs()));
    let shows = shows
        .size(0.0, 0.0)
        .on_layout_tx(move |win: &mut Win, _, tx: &mut Tx| {
            let narrow = win.hub.try_borrow_mut().is_ok_and(|mut hub| {
                if let Some(state) = hub.panes.get_mut::<State>(Some(id)) {
                    state.debugs = None;
                }
                narrow::of(&hub, win.window).is_some()
            });
            match narrow {
                true => compact::show(win, tx, PaneKind::Debugger),
                false => _ = show_pane(win, tx, PaneKind::Debugger),
            }
        });
    (bench.debugs() != *had).then_some(shows)
}

/// Asks for the list the first time the tests of `thread` are on screen.
pub(super) fn wanted(key: &str, thread: &ThreadId) -> El {
    let named = format!("{key}.tests.{}.ask", thread.as_str());
    ask(named, Msg::Tests(thread.clone(), TestsAct::Want))
}

/// The run a row's own press starts: its test, or every test of its file.
pub(super) fn run_of(bench: &Bench, row: Row) -> Option<TestsOf> {
    if let Some((file, test)) = bench.test(row) {
        let (path, name) = (file.path.clone(), test.name.clone());
        return Some(TestsOf::One { path, name });
    }
    let path = bench.file(row)?.path.clone();
    Some(TestsOf::File { path })
}

/// Shows a line in the viewer, which the next line shown takes over.
fn look(win: &mut Win, tx: &mut Tx, pane: PaneId, at: &TestPlace) {
    let path = win.hub.try_borrow().ok().and_then(|hub| {
        let thread = shown::of_pane(&hub, pane)?;
        // The tests are of the folder the session works in, whichever the other panes show.
        Some(match shown::in_project(&hub, &thread.id) {
            true => format!("{}/{}", shown::works_in(&hub, thread), at.path),
            false => at.path.clone(),
        })
    });
    let file = path.and_then(|path| Address::new(Kind::File, path).ok());
    let (Some(file), Ok(line)) = (file, u32::try_from(at.line)) else {
        return;
    };
    preview_file(win, tx, file);
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    let viewer = focused(&hub, win.window);
    if let Some(viewer) = viewer.filter(|id| hub.model.grid.kind(*id) == Some(PaneKind::Code)) {
        hub.model.reveal(viewer, line);
    }
}

/// Puts the picked test on the next prompt with what it said, as a file attached to it is.
fn add(win: &mut Win, pane: PaneId) {
    let read = win.hub.try_borrow().ok().and_then(|hub| {
        let bench = bench_of(&hub, pane)?;
        let (_, row) = bench.picked()?;
        let excerpt = bench.for_chat(row)?;
        let (label, own) = match (bench.test(row), bench.problem(row)) {
            (Some((file, test)), _) => (
                format!("test {}", test.name),
                format!("{} {}", file.path, test.name),
            ),
            (None, problem) => {
                let own = problem?.text.chars().take(200).collect();
                ("test problem".to_owned(), own)
            }
        };
        // The line alone is of every test that fails in one helper, so the address says whose.
        let address = match bench.place(row) {
            Some(at) => {
                let lines = Address::new(Kind::Lines, at.path.as_str()).ok()?;
                lines.part(format!("L{} {own}", at.line))
            }
            None => Address::new(Kind::Problem, own).ok()?,
        };
        let attached = &hub.model.attached;
        let there = attached.number(&address).is_some();
        let thing = Thing {
            label,
            address,
            excerpt: Some(excerpt),
            image: None,
        };
        Some((thing, there, attached.is_full()))
    });
    let Some((thing, there, full)) = read else {
        return;
    };
    let said = match (there, full) {
        // Taken off first, so what it says is of the last run.
        (true, _) => {
            dispatch(win, Msg::Attach(AttachMsg::Toggle(thing.clone())));
            "Added to the chat again, as it stands now.".to_owned()
        }
        (false, true) => format!("A message holds {MAX_ATTACHED} things, so this was not added."),
        (false, false) => "Added to the chat.".to_owned(),
    };
    if there || !full {
        dispatch(win, Msg::Attach(AttachMsg::Toggle(thing)));
    }
    note(win, pane, Some(said));
}

/// The tab, with the counts of the last run as its meta.
fn tab(pane: &PaneCx<'_>) -> Tabs {
    let bench = bench_of(pane.hub, pane.pane);
    let meta = bench.map(Bench::tally).unwrap_or_default();
    let tab = Tab {
        meta,
        ..Tab::of(PaneKind::Tests)
    };
    Tabs {
        tabs: vec![tab],
        ..Tabs::default()
    }
}

fn view(pane: &PaneCx<'_>, _: &mut Cx<Win>) -> El {
    let tokens = pane.tokens();
    let key = pane.key(PaneKind::Tests);
    let shell = col()
        .key(key.clone())
        .w_full()
        .h_full()
        .fill(colour(tokens.pane_tint.alpha(tokens.glass_pane)));
    if let Some((status, words)) = threadless(pane) {
        return shell.child(status::view(pane, &key, &status, words));
    }
    let blank = Bench::default();
    let bench = bench_of(pane.hub, pane.pane).unwrap_or(&blank);
    let thread = pane.thread().map(|thread| wanted(&key, &thread.id));
    shell
        .child(presses(pane, &key, bench))
        .children(down(pane).map(|down| status::bar(pane, &key, &down, &SERVER)))
        .child(standing(pane, &key, bench))
        .child(rows::list(pane, &key, bench))
        .children(told(pane, &key, bench))
        .children(debugged(pane, &key, bench))
        .children(thread)
}

fn phone(tokens: &Tokens) -> bool {
    touch(tokens) && zoom(tokens) > 1.0
}

/// Run all, Run failed and List; while a run goes, Stop in their place.
fn presses(pane: &PaneCx<'_>, key: &str, bench: &Bench) -> El {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let press = |kind, name: &str, words: &str, does: TestsAct| {
        button(tokens, kind, words, None)
            .key(format!("{key}.{name}"))
            .on_press(move |win: &mut Win| act(win, id, does.clone()))
    };
    let run = |of| TestsAct::Press(TestsAsk::Run(of));
    let strip = row()
        .key(format!("{key}.presses"))
        .w_full()
        .px(8.0)
        .py(6.0)
        .gap(6.0)
        .center_y()
        .flex_wrap();
    // With no server a press would start nothing, so none is offered.
    if down(pane).is_some() {
        return strip.h(0.0).py(0.0);
    }
    if let Some(going) = bench.run().filter(|run| run.going()) {
        let stop = TestsAct::Press(TestsAsk::Stop { run: going.id });
        return strip.child(press(Button::Primary, "stop", "Stop", stop));
    }
    let failed = bench.any_failed().then(|| {
        let failed = run(TestsOf::Failed);
        press(Button::Plain, "run-failed", "Run failed", failed)
    });
    let only = (bench.any_failed() || bench.failed_only()).then(|| {
        let on = bench.failed_only();
        let words = if on { "Show all" } else { "Only failed" };
        press(Button::Ghost, "only", words, TestsAct::OnlyFailed(!on))
    });
    let list = TestsAct::Press(TestsAsk::List);
    strip
        .child(press(
            Button::Primary,
            "run-all",
            "Run all",
            run(TestsOf::All),
        ))
        .children(failed)
        .child(press(Button::Plain, "list", bench.asks(), list))
        .child(spacer())
        .children(only)
}

/// How it stands, what was refused, and what to know before believing it.
fn standing(pane: &PaneCx<'_>, key: &str, bench: &Bench) -> El {
    let tokens = pane.tokens();
    let counts = bench.counts();
    let ink = match bench.run().map(|run| &run.state) {
        Some(RunState::Done) if counts.failed > 0 => tokens.bad,
        _ if bench.passed() => tokens.ok,
        _ => tokens.fg,
    };
    let head = text(bench.headline()).font(WORDS).color(colour(ink));
    let what = bench.run().map(|run| {
        let what = text(run.what.clone()).font(META);
        what.color(colour(tokens.faint)).truncate().min_w(0.0)
    });
    let line = row()
        .key(format!("{key}.headline"))
        .role("status")
        .w_full()
        .gap(8.0)
        .center_y()
        .child(head.truncate().min_w(0.0))
        .children(what);
    let command = bench.command().map(|command| {
        let line = text(command.to_owned()).font(META);
        let line = line.color(colour(tokens.faint)).truncate();
        line.key(format!("{key}.command")).w_full().min_w(0.0)
    });
    let said = |words: String, ink| {
        let words = text(words).font(LABEL).color(colour(ink));
        words.wrap().w_full()
    };
    let missing = bench.runners().iter().filter_map(|runner| {
        let install = runner.missing.as_deref()?;
        let place = match runner.dir.as_str() {
            "" => String::new(),
            dir => format!(" for {dir}"),
        };
        let name = &runner.name;
        Some(said(
            format!("{name} is not installed{place}. To install it: {install}"),
            tokens.dim,
        ))
    });
    col()
        .key(format!("{key}.standing"))
        .w_full()
        .px(tokens.gutter)
        .pb(6.0)
        .gap(3.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], colour(white(tokens.inner_lines)))
        .child(line)
        .children(command)
        .children(bench.said().map(|why| said(why.to_owned(), tokens.warn)))
        .children(bench.unsaved().map(|words| said(words, tokens.warn)))
        .children(missing)
}

/// What the picked row said, or with none the end of what the run printed, in the lower part.
fn told(pane: &PaneCx<'_>, key: &str, bench: &Bench) -> Option<El> {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let row_picked = bench.picked().map(|(_, row)| row);
    let test = row_picked.and_then(|row| bench.test(row));
    let problem = row_picked.and_then(|row| bench.problem(row));
    let (title, parts, stick) = match (test, problem) {
        (Some((_, test)), _) => {
            let parts = [test.message.as_deref(), test.output.as_deref()];
            (test.name.as_str(), parts, false)
        }
        (None, Some(problem)) => ("Problem", [Some(problem.text.as_str()), None], false),
        (None, None) => {
            let log = bench.run().map(|run| run.log.as_str());
            let log = log.filter(|log| !log.is_empty())?;
            ("What the run printed", [Some(log), None], true)
        }
    };
    let parts = parts.into_iter().flatten().filter(|part| !part.is_empty());
    let body: Vec<El> = parts
        .map(|part| {
            let part = part.trim_end().to_owned();
            let part = text(part).font(code_line(tokens));
            part.color(colour(tokens.fg)).wrap().w_full()
        })
        .collect();
    let at = row_picked.and_then(|row| bench.place(row));
    let place = at.map(|at| {
        let name = at.path.rsplit('/').next().unwrap_or(&at.path);
        button(tokens, Button::Plain, &format!("{name}:{}", at.line), None)
            .key(format!("{key}.place"))
            .on_press(move |win: &mut Win, tx: &mut Tx| look(win, tx, id, &at))
    });
    let again = (row_picked.and_then(|row| run_of(bench, row)))
        .filter(|_| test.is_some() && !bench.going() && down(pane).is_none());
    let again = again.map(|of| {
        let again = TestsAct::Press(TestsAsk::Run(of));
        button(tokens, Button::Plain, "Run", None)
            .key(format!("{key}.again"))
            .on_press(move |win: &mut Win| act(win, id, again.clone()))
    });
    let debugs = (row_picked.and_then(|row| bench.debug(row)))
        .filter(|_| !bench.going() && down(pane).is_none());
    let debugs = debugs.map(|ask| {
        button(tokens, Button::Plain, "Debug test", None)
            .key(format!("{key}.debug"))
            .on_press(move |win: &mut Win| debug(win, id, ask.clone()))
    });
    let chat = (test.is_some() || problem.is_some()).then(|| {
        button(tokens, Button::Plain, "Add to chat", None)
            .key(format!("{key}.add"))
            .on_press(move |win: &mut Win| add(win, id))
    });
    let title = text(title.to_owned()).font(LABEL).color(colour(tokens.dim));
    let bar = row()
        .key(format!("{key}.told.bar"))
        .w_full()
        .px(tokens.gutter)
        .py(5.0)
        .gap(6.0)
        .center_y()
        .flex_wrap()
        .child(title.truncate().min_w(0.0).shrink())
        .child(spacer())
        .children(place)
        .children(again)
        .children(debugs)
        .children(chat);
    let note = pane.state::<State>().and_then(|state| state.note.clone());
    let note = note.filter(|(of, _)| pane.thread().is_some_and(|thread| thread.id == *of));
    let note = note.map(|(_, note)| note);
    let note = note.map(|note| {
        row()
            .key(format!("{key}.note"))
            .role("status")
            .mx(8.0)
            .mb(5.0)
            .px(8.0)
            .py(4.0)
            .radius(RADIUS_BUTTON.of(tokens))
            .fill(colour(SOFT.of(tokens)))
            .child(text(note).font(LABEL).color(colour(tokens.fg)).wrap())
    });
    let scroll = (!body.is_empty()).then(|| {
        col()
            .key(format!(
                "{key}.told.{}",
                bench.picked().map_or(0, |(at, _)| at)
            ))
            .w_full()
            .max_h(if phone(tokens) { 260.0 } else { 220.0 })
            .px(tokens.gutter)
            .pb(8.0)
            .gap(8.0)
            .scroll(ScrollSpec {
                stick_bottom: stick,
            })
            .children(body)
    });
    let told = col()
        .key(format!("{key}.told"))
        .w_full()
        .border_sides([1.0, 0.0, 0.0, 0.0], colour(white(tokens.inner_lines)))
        .child(bar)
        .children(note)
        .children(scroll);
    Some(told)
}

/// Words in place of the list while it has no row.
fn quiet(tokens: &Tokens, words: &str) -> El {
    let words = text(words.to_owned()).font(BODY).color(colour(tokens.dim));
    let words = row().w_full().px(tokens.gutter).py(8.0).child(words.wrap());
    words.cursor(Cursor::Default)
}
