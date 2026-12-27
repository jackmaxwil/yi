//! The source area with no stop to show: how the run stands, and the line that starts one.

use rune::{El, TextEdit, Tx, col, el, row, text};
use yd_core::path::base_name;
use yd_core::reduce::debug::{DebugState, DebugStatus, DebugView};
use yd_core::tokens::Tokens;
use yd_ui::kit::button::{Button, button};
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{BODY, CODE_LINE, LABEL, colour, white};
use yd_ui::theme::scale::RADIUS_BUTTON;
use yd_ui::win::Win;

use crate::debugger::fields::{self, START, Typing, input};

/// What the source area says when there is no stop to show: a heading and a line under it.
pub fn words(state: &DebugState) -> (String, String) {
    let program = state.program.as_str();
    let because = |plain: &str| match state.reason.trim() {
        "" => plain.to_owned(),
        why => why.to_owned(),
    };
    match &state.status {
        DebugStatus::Idle => (
            "Nothing is being debugged".to_owned(),
            "Name a program or a source file, and what it takes.".to_owned(),
        ),
        DebugStatus::Missing => ("This needs a debugger".to_owned(), because("")),
        DebugStatus::Building => (format!("Building {program}"), String::new()),
        DebugStatus::Starting => (
            format!("Starting {program}"),
            "It stops at its first breakpoint.".to_owned(),
        ),
        DebugStatus::Running => (
            format!("{program} is running"),
            "Its source shows when it stops at a breakpoint.".to_owned(),
        ),
        DebugStatus::Paused => {
            let frame = state.frames.get(state.frame);
            match frame.and_then(|frame| Some((frame.path.as_deref()?, frame.unbound.clone()?))) {
                Some((path, why)) => (format!("No known line in {}", base_name(path)), why),
                None => (
                    "No source for this frame".to_owned(),
                    "Step out to reach your code.".to_owned(),
                ),
            }
        }
        DebugStatus::Exited => (format!("{program} exited"), because("")),
        DebugStatus::Stopped => (format!("{program} was stopped"), because("")),
        DebugStatus::Failed => (format!("{program} could not go on"), because("")),
        DebugStatus::Other(word) => (word.clone(), because("")),
    }
}

/// The block the source area shows in place of code.
pub fn plain(tokens: &Tokens, key: &str, heading: &str, line: &str) -> El {
    let heading = text(heading.to_owned()).font(BODY).color(colour(tokens.fg));
    // A reason can be an install command: it is there to copy.
    let line = (!line.is_empty()).then(|| {
        let line = text(line.to_owned()).font(LABEL).wrap();
        line.color(colour(tokens.faint)).selectable(true)
    });
    col()
        .key(key.to_owned())
        .w_full()
        .grow(1.0)
        .center()
        .gap(6.0)
        .px(16.0)
        .py(12.0)
        .child(heading)
        .children(line)
}

/// Fills the line to run with what ran last, or the file being read, unless one is typed there.
fn begun(pane: &PaneCx<'_>, key: &str) -> Option<El> {
    let words = fields::suggested(pane.hub, pane.pane)?;
    let key = format!("{key}.begun.{words}");
    let id = pane.pane;
    // Incident: this runs at every move of a scroll, and put the suggestion over a typed line.
    let fill = move |win: &mut Win, _, tx: &mut Tx| {
        let last = fields::with(win, id, |typing| typing.begun.clone()).flatten();
        let edit = fields::field(win, id, START);
        let own = edit.text.is_empty() || last.as_ref() == Some(&edit.text);
        if !own || edit.focused || edit.text == words {
            return tx.live_only();
        }
        *edit = TextEdit::new(&words);
        fields::with(win, id, |typing| typing.begun = Some(words.clone()));
        tx.wake_after(std::time::Duration::ZERO);
    };
    Some(el().key(key).size(0.0, 0.0).on_layout_tx(fill))
}

pub fn view(pane: &PaneCx<'_>, key: &str, view: &DebugView) -> El {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let state = &view.state;
    let (heading, line) = words(state);
    let block = plain(tokens, key, &heading, &line);
    if state.status.live() {
        return block;
    }
    let run = button(tokens, Button::Primary, "Start", None).key(format!("{key}.start"));
    let run = run.on_press(move |win: &mut Win, _: &mut Tx| fields::submit(win, id, START));
    let attach = button(tokens, Button::Plain, "Attach…", None).key(format!("{key}.attach"));
    let attach = attach.on_press(move |win: &mut Win, tx: &mut Tx| {
        fields::open(win, tx, id, START, "attach ");
    });
    let typed = row()
        .w_full()
        .max_w(420.0)
        .gap(6.0)
        .center_y()
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .px(8.0)
                .py(4.0)
                .radius(RADIUS_BUTTON.of(tokens))
                .fill(colour(tokens.raised))
                .border(1.0, colour(white(tokens.inner_lines)))
                .child(input(pane, START, "What to run", "take.py --left 3")),
        )
        .child(run)
        .child(attach);
    let said = pane
        .state::<Typing>()
        .and_then(|typing| typing.said.clone());
    let said = said.map(|said| text(said).font(LABEL).color(colour(tokens.bad)).wrap());
    let how = text("cd DIR && NAME=value program arguments, or attach PID").font(CODE_LINE);
    block
        .child(typed)
        .children(said)
        .child(how.color(colour(tokens.faint)).wrap())
        .children(begun(pane, key))
}
