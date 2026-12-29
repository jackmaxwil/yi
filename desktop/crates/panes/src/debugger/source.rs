//! The paused source on the code surface: the stop, the breakpoints and the values on its line.

use rune::{El, Tx, col, el};
use yd_core::address::thing::Thing;
use yd_core::ids::PaneId;
use yd_core::msg::Msg;
use yd_core::reduce::debug::{DebugStatus, DebugView, toggled};
use yd_core::reduce::drafts::{Draft, DraftAct, DraftId, DraftMsg};
use yd_core::reduce::threads::Thread;
use yd_ui::code::colour::{Loaded, Wake, load};
use yd_ui::code::doc::{Doc, Lang, LineNo};
use yd_ui::code::marks::{GutterMark, Marks, Tint};
use yd_ui::code::pointer::CodeEvent;
use yd_ui::code::rows::{Lines, line_of, thing};
use yd_ui::code::view::{CodeView, Gutter, centre};
use yd_ui::pane::PaneCx;
use yd_ui::shown;
use yd_ui::win::{Hub, Win, ask, dispatch};

use super::fields;
use super::rows::mark;

pub mod plain;

/// The frame every app shows, when it is on a known line of a file.
pub struct Stand<'a> {
    pub path: &'a str,
    pub line: u64,
    pub function: &'a str,
}

pub fn stand(view: &DebugView) -> Option<Stand<'_>> {
    let state = &view.state;
    let paused = state.status == DebugStatus::Paused;
    let frame = state.frames.get(state.frame).filter(|_| paused)?;
    let (path, line) = frame.place()?;
    Some(Stand {
        path,
        line,
        function: &frame.name,
    })
}

/// The file at `path` as the thread's drafts name it. The debugger reads its text there, words not
/// saved among them: the host counts a stop's line and a breakpoint's in the same words.
fn id_of(hub: &Hub, thread: &Thread, view: &DebugView, path: &str) -> DraftId {
    let path = match view.relative(path) {
        whole if whole.starts_with('/') => whole.to_owned(),
        under => format!("{}/{under}", shown::works_in(hub, thread)),
    };
    DraftId {
        thread: thread.id.clone(),
        path,
    }
}

fn loaded(hub: &Hub, path: &str, draft: &Draft) -> Loaded {
    let wake = hub.wins.first().map(|(_, app)| {
        let app = app.clone();
        Box::new(move || app.update(|_, _| {})) as Wake
    });
    let id = format!("debugger:{path}");
    load(&id, draft.stamp, &draft.text, Lang::for_path(path), wake)
}

fn line_no(line: u64) -> Option<LineNo> {
    LineNo::try_from(u32::try_from(line).ok()?).ok()
}

/// Whether `line` names `path` as a whole word, not as part of a longer name or field.
fn mentions(line: &str, path: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    line.match_indices(path).any(|(at, _)| {
        let before = line.get(..at).and_then(|head| head.chars().next_back());
        let after = line
            .get(at.saturating_add(path.len())..)
            .and_then(|tail| tail.chars().next());
        !before.is_some_and(|c| word(c) || c == '.') && !after.is_some_and(word)
    })
}

/// The values of the variables a line names, as `self.tokens = 0`.
fn values(view: &DebugView, line: &str) -> Option<String> {
    let held = view.state.variables.iter();
    let said: Vec<String> = held
        .filter(|variable| !variable.value.is_empty() && mentions(line, &variable.id))
        .map(|variable| format!("{} = {}", variable.id, variable.value))
        .collect();
    (!said.is_empty()).then(|| said.join("   "))
}

/// The line that opens the function the stop is in: the nearest above that calls its name.
fn opens(doc: &Doc, stop: LineNo, function: &str) -> Option<LineNo> {
    let name = function
        .rsplit("::")
        .next()
        .filter(|name| !name.is_empty())?;
    let call = format!("{name}(");
    (0..stop.index())
        .rev()
        .take(400)
        .map(LineNo::from_index)
        .find(|line| doc.line(*line).is_some_and(|text| text.contains(&call)))
}

/// Whether the file a pane names `path`, from the session's folder or whole, is the one at the
/// whole path `held`.
fn same(view: &DebugView, held: &str, path: &str) -> bool {
    held == path || view.relative(held) == view.relative(path)
}

/// The breakpoints of the file at `path`.
pub fn marked(view: &DebugView, path: &str) -> impl Iterator<Item = (LineNo, GutterMark)> {
    let held = view.state.breakpoints.iter();
    held.filter(|on| same(view, &on.path, path))
        .filter_map(|on| Some((line_no(on.line)?, mark(on))))
}

/// The line the program stands on, when it stands in the file at `path`.
pub fn stopped(view: &DebugView, path: &str) -> Option<LineNo> {
    let stop = stand(view).filter(|at| same(view, at.path, path))?;
    line_no(stop.line)
}

/// The breakpoints of the file at `path` and where the program stands in it, over `marks`.
pub fn onto(marks: Marks, view: &DebugView, path: &str) -> Marks {
    let marks = marked(view, path).fold(marks, |marks, (line, mark)| marks.gutter(line, mark));
    match stopped(view, path) {
        Some(stop) => marks.tint(stop, Tint::Current),
        None => marks,
    }
}

fn marks(view: &DebugView, doc: &Doc, at: &Stand<'_>) -> Marks {
    let mut marks = onto(Marks::new(), view, at.path);
    let Some(stop) = line_no(at.line) else {
        return marks;
    };
    let lines = [Some(stop), opens(doc, stop, at.function)];
    for line in lines.into_iter().flatten() {
        if let Some(said) = doc.line(line).and_then(|text| values(view, text)) {
            marks = marks.value(line, said);
        }
    }
    marks
}

/// A press beside a line number sets a breakpoint there, or takes the one there away.
pub fn toggle(win: &mut Win, pane: PaneId, path: &str, line: LineNo) {
    let line = u64::from(line.get());
    let Ok(hub) = win.hub.try_borrow() else {
        return;
    };
    let Some((thread, held)) = fields::debugger(&hub, pane) else {
        return;
    };
    let thread = thread.clone();
    let view = held.map(|held| &held.view);
    let on = view.and_then(|view| {
        let mut held = view.state.breakpoints.iter();
        held.find(|on| on.line == line && same(view, &on.path, path))
    });
    let path = on.map_or(path, |on| &on.path);
    let ask = toggled(on, path, line);
    drop(hub);
    dispatch(win, Msg::Debug(thread, Box::new(ask)));
}

/// The source area: the file on the code surface, or the plain words of why there is none.
pub fn view(pane: &PaneCx<'_>, key: &str, thread: &Thread, view: &DebugView) -> El {
    let tokens = pane.tokens();
    let key = format!("{key}.source");
    let state = format!("{key}.state");
    let Some(at) = stand(view) else {
        return plain::view(pane, &state, view);
    };
    let shown = view.relative(at.path);
    let id = id_of(pane.hub, thread, view, at.path);
    let draft = pane.model().wire.drafts.get(&id);
    let Some(draft) = draft.filter(|draft| draft.ready()) else {
        let (heading, why) = match draft.and_then(|draft| draft.refused.as_deref()) {
            Some(why) => (format!("Cannot show {shown}"), why),
            None => (format!("Reading {shown}"), ""),
        };
        let note = plain::plain(tokens, &state, &heading, why);
        let open = format!("{key}.read.{}", at.path);
        return note.child(ask(open, Msg::Draft(DraftMsg::Act(id, DraftAct::Open))));
    };
    let file = loaded(pane.hub, at.path, draft);
    let marks = marks(view, &file.doc, &at);
    let (id, path) = (pane.pane, at.path.to_owned());
    // The view cannot scroll: each new place the program stands at brings its own line into sight.
    let follow = line_no(at.line).map(|line| {
        let code = key.clone();
        el().key(format!("{key}.stand.{}.{}", at.path, at.line))
            .size(0.0, 0.0)
            .on_layout_tx(move |_: &mut Win, _, tx: &mut Tx| centre(tx, &code, line))
    });
    let code = CodeView::new(&key, tokens, file.doc, file.colours)
        .marks(std::rc::Rc::new(marks))
        .gutter(Gutter {
            problems: false,
            marks: true,
            tests: false,
            signs: false,
        })
        .on_event(move |win, event, _: &mut Tx| {
            if let CodeEvent::GutterPress(line) = event {
                toggle(win, id, &path, line);
            }
        })
        .build();
    let area = col().w_full().grow(1.0).min_h(0.0);
    area.child(code).children(follow)
}

/// What a keyed line of the source stands for, for pick mode and the right-click menu.
pub fn thing_at(hub: &Hub, pane: PaneId, key: &str) -> Option<Thing> {
    let line = line_of(key)?;
    let thread = shown::of_pane(hub, pane)?;
    let view = &fields::debugger(hub, pane)?.1?.view;
    let at = stand(view)?;
    let draft = hub
        .model
        .wire
        .drafts
        .get(&id_of(hub, thread, view, at.path));
    let file = loaded(hub, at.path, draft.filter(|draft| draft.ready())?);
    thing(view.relative(at.path), &file.doc, Lines::new(line, line))
}
