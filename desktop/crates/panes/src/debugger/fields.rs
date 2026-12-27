//! The pane's typed lines: what to run, a watch, a breakpoint's condition, and the console.

use rune::{El, Key, KeyEvent, TextEdit, Tx, text_input};
use yd_core::command::run::shown_path;
use yd_core::ids::{PaneId, ThreadId};
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::debug::{DebugAsk, DebugField, DebugHeld, quoted};
use yd_core::reduce::threads::Thread;
use yd_ui::a11y;
use yd_ui::pane::PaneCx;
use yd_ui::shown;
use yd_ui::theme::look::{CODE_LINE, colour};
use yd_ui::theme::scale::HIT;
use yd_ui::win::{Hub, Win, dispatch, field as field_of};

/// The window's names for the fields.
pub const START: &str = "start";
pub const EVAL: &str = "eval";
pub const WATCH: &str = "watch";
pub const MARK: &str = "mark";

/// What the fields of a pane are for now.
#[derive(Default)]
pub struct Typing {
    /// The watch the field changes; none while it adds one.
    pub watch: Option<u64>,
    /// What the breakpoint's field changes, the breakpoint with it.
    pub mark: Option<DebugField>,
    /// What the line to run was filled with; anything else there was typed.
    pub begun: Option<String>,
    /// Why the line to run could not be read.
    pub said: Option<String>,
    /// Whether a page that scrolls as one shows every frame.
    pub frames: bool,
}

/// Changes what `pane`'s fields are for in place.
pub fn with<R>(win: &Win, pane: PaneId, change: impl FnOnce(&mut Typing) -> R) -> Option<R> {
    let mut hub = win.hub.try_borrow_mut().ok()?;
    hub.panes.get_mut::<Typing>(Some(pane)).map(change)
}

/// The chat `pane` belongs to, and its debugger once it is known.
pub fn debugger(hub: &Hub, pane: PaneId) -> Option<(&ThreadId, Option<&DebugHeld>)> {
    let thread = &shown::of_pane(hub, pane)?.id;
    Some((thread, hub.model.wire.debugs.get(thread)))
}

/// The debugger of what `pane` shows, which is none for the project's copy of a file while the chat
/// works in a checkout of its own: a line there is not that line of what runs.
pub fn beside(hub: &Hub, pane: PaneId) -> Option<(&ThreadId, Option<&DebugHeld>)> {
    let thread = shown::of_pane(hub, pane)?;
    debugger(hub, pane).filter(|_| !another_copy(hub, thread))
}

/// Whether the panes of `thread` show the project's copy of its files, not the one that runs.
pub fn another_copy(hub: &Hub, thread: &Thread) -> bool {
    shown::panes_in(hub, thread) != shown::works_in(hub, thread)
}

pub fn ask(win: &mut Win, pane: PaneId, ask: DebugAsk) {
    let thread = win.hub.try_borrow().ok();
    let thread = thread.and_then(|hub| Some(debugger(&hub, pane)?.0.clone()));
    if let Some(thread) = thread {
        dispatch(win, Msg::Debug(thread, Box::new(ask)));
    }
}

/// The line that ran last, else the file a code pane shows: what the start field begins with.
pub fn suggested(hub: &Hub, pane: PaneId) -> Option<String> {
    let held = debugger(hub, pane).and_then(|(_, held)| held);
    let ran = held.and_then(|held| held.view.state.launch.as_ref());
    ran.map(|launch| launch.line()).or_else(|| {
        let mut panes = hub.model.grid.panes.iter();
        let code = panes.find(|pane| pane.kind == PaneKind::Code)?;
        Some(quoted(shown_path(&hub.model, code.id)?))
    })
}

/// One of the pane's text fields as the window holds it.
pub fn field<'a>(win: &'a mut Win, pane: PaneId, name: &'static str) -> &'a mut TextEdit {
    win.edits.entry(field_of(pane, name)).or_default()
}

/// Puts `words` in field `name` and gives it the keyboard once it is drawn.
pub fn open(win: &mut Win, tx: &mut Tx, pane: PaneId, name: &'static str, words: &str) {
    let edit = field(win, pane, name);
    edit.clear();
    edit.insert(words);
    tx.focus_when_shown(key(pane, name), false);
}

pub fn key(pane: PaneId, name: &str) -> String {
    format!("{}-{}.{name}.input", PaneKind::Debugger.slug(), pane.0)
}

/// Asks for what is typed in field `name`. Every field but the line to run is then empty.
pub fn submit(win: &mut Win, pane: PaneId, name: &'static str) {
    let asked = {
        let of = with(win, pane, |typing| match name {
            START => Some(DebugField::Start),
            EVAL => Some(DebugField::Eval),
            WATCH => Some(DebugField::Watch(typing.watch.take())),
            _ => typing.mark.take(),
        });
        let hub = win.hub.try_borrow().ok();
        let held = hub.and_then(|hub| Some(debugger(&hub, pane)?.1?.view.clone()));
        let of = of
            .flatten()
            .and_then(|of| of.now(&held.unwrap_or_default()));
        let text = field(win, pane, name).text.clone();
        of.map(|of| of.ask(&text))
    };
    if name == START {
        let said = asked.as_ref().and_then(|asked| asked.as_ref().err());
        let said = said.cloned();
        with(win, pane, |typing| typing.said = said);
    } else {
        field(win, pane, name).clear();
    }
    if let Some(Ok(Some(asked))) = asked {
        ask(win, pane, asked);
    }
}

/// Escape takes back what a watch or a breakpoint was to become.
fn leave(win: &mut Win, pane: PaneId, name: &'static str, event: &KeyEvent) -> bool {
    let left = event.key == Key::Escape
        && with(win, pane, |typing| match name {
            WATCH => typing.watch.take().is_some(),
            MARK => typing.mark.take().is_some(),
            _ => false,
        }) == Some(true);
    if left {
        field(win, pane, name).clear();
    }
    left
}

/// A single-line field of the window, drawn from the edit the window holds.
pub fn input(pane: &PaneCx<'_>, name: &'static str, label: &str, hint: &str) -> El {
    let blank = TextEdit::new("");
    let edits = pane.edits;
    let edit = edits.and_then(|edits| edits.get(&field_of(pane.pane, name)));
    let tokens = pane.tokens();
    let id = pane.pane;
    text_input(edit.unwrap_or(&blank), CODE_LINE)
        .key(key(id, name))
        .single_line()
        .label(label)
        .placeholder(hint, colour(tokens.faint))
        .grow(1.0)
        .min_w(0.0)
        .py(((HIT.of(tokens) - CODE_LINE.line_height) / 2.0).max(0.0))
        .color(colour(tokens.fg))
        .caret(colour(tokens.fg), a11y::selection(tokens))
        .on_input_key(move |win: &mut Win, event: &KeyEvent, _: &mut Tx| {
            leave(win, id, name, event)
        })
        .on_edit(move |win: &mut Win| field(win, id, name))
        .on_submit(move |win: &mut Win, _: &mut Tx| submit(win, id, name))
}
