//! The pane's typed lines: what to run, a watch, a breakpoint's condition, and the console.

use rune::{El, TextEdit, Tx, text_input};
use yd_core::command::run::shown_path;
use yd_core::ids::{PaneId, ThreadId};
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::debug::{Breakpoint, Debug, DebugAsk, quoted, started};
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

/// What a breakpoint's field holds: when it stops, or what it prints as the program runs on.
#[derive(Debug, Clone, PartialEq)]
pub struct Marking {
    pub on: Breakpoint,
    pub print: bool,
}

/// What the fields of a pane are for now.
#[derive(Default)]
pub struct Typing {
    /// The watch the field changes; none while it adds one.
    pub watch: Option<u64>,
    pub mark: Option<Marking>,
    /// Why the line to run could not be read.
    pub said: Option<String>,
}

/// Changes what `pane`'s fields are for in place.
pub fn with<R>(win: &Win, pane: PaneId, change: impl FnOnce(&mut Typing) -> R) -> Option<R> {
    let mut hub = win.hub.try_borrow_mut().ok()?;
    hub.panes.get_mut::<Typing>(Some(pane)).map(change)
}

/// The chat `pane` belongs to, and its debugger once it is known.
pub fn debugger(hub: &Hub, pane: PaneId) -> Option<(&ThreadId, Option<&Debug>)> {
    let thread = &shown::of_pane(hub, pane)?.id;
    Some((thread, hub.model.wire.debugs.get(thread)))
}

pub fn ask(win: &mut Win, pane: PaneId, ask: DebugAsk) {
    let thread = win.hub.try_borrow().ok();
    let thread = thread.and_then(|hub| Some(debugger(&hub, pane)?.0.clone()));
    if let Some(thread) = thread {
        dispatch(win, Msg::Debug(thread, ask));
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
    let text = field(win, pane, name).text.trim().to_owned();
    let some = (!text.is_empty()).then(|| text.clone());
    let asked = match name {
        START => {
            let read = started(&text);
            let said = read.as_ref().err().cloned();
            with(win, pane, |typing| typing.said = said);
            read.ok()
        }
        EVAL => some.map(|text| DebugAsk::Eval { text }),
        WATCH => match (
            with(win, pane, |typing| typing.watch.take()).flatten(),
            some,
        ) {
            (Some(n), None) => Some(DebugAsk::Unwatch { n }),
            (n, some) => some.map(|expression| DebugAsk::Watch { expression, n }),
        },
        _ => with(win, pane, |typing| typing.mark.take())
            .flatten()
            .map(|Marking { on, print }| {
                DebugAsk::Break(match print {
                    true => Breakpoint { log: some, ..on },
                    false => Breakpoint {
                        condition: some,
                        ..on
                    },
                })
            }),
    };
    if name != START {
        field(win, pane, name).clear();
    }
    if let Some(asked) = asked {
        ask(win, pane, asked);
    }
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
        .min_h(HIT.of(tokens))
        .color(colour(tokens.fg))
        .caret(colour(tokens.fg), a11y::selection(tokens))
        .on_edit(move |win: &mut Win| field(win, id, name))
        .on_submit(move |win: &mut Win, _: &mut Tx| submit(win, id, name))
}
