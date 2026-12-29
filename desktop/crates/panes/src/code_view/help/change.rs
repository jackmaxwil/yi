//! A change that reaches several files, shown over the file that asked for it: every line it
//! touches, each to keep or leave out, before any of it is made.

use std::borrow::Cow;
use std::rc::Rc;

use rune::{Cursor, El, GrowthSpec, KeyEvent, ScrollSpec, Tx, col, row, spacer, text};
use yd_core::ids::PaneId;
use yd_core::reduce::langs::{LEAVES_OUT, LangAct, rows};
use yd_core::reduce::searches::{Finder, Tick};
use yd_ui::a11y;
use yd_ui::kit::button::{Button, button, finger};
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{LABEL, META, colour, white};
use yd_ui::theme::scale::touch;
use yd_ui::win::Win;

use super::view::list_key;
use super::{Shows, close, help_of, list_keys, tell};
use crate::search::pane::rows::{file_line, hit_line, square};

pub(super) fn listed(pane: &PaneCx<'_>, key: &str, change: &Finder, high: f32) -> El {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let own = list_key(key);
    let name: Rc<str> = own.as_str().into();
    let keyed = name.clone();
    let stack = col()
        .key(format!("{own}.stack"))
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            rows(change).count(),
            tokens.row,
            move |_: &Win, at| Cow::Owned(format!("{keyed}.{at}")),
            move |win: &Win, at| line(win, id, &name, at).unwrap_or_else(col),
        );
    let list = a11y::list(col(), "Lines that change")
        .key(format!("{own}.rows"))
        .w_full()
        .max_h(high)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(stack);
    let does = |name: &str, kind, label, hint, act: LangAct| {
        button(tokens, kind, label, hint)
            .key(format!("{own}.{name}"))
            .on_press(move |win: &mut Win, tx: &mut Tx| tell(win, id, act.clone(), tx))
    };
    let (make, back) = (LangAct::Make { back: false }, LangAct::Make { back: true });
    let make = (change.replaces().is_some())
        .then(|| does("make", Button::Primary, "Change them", Some("↵"), make));
    let back = (change.can_undo()).then(|| does("undo", Button::Plain, "Undo", None, back));
    let (chosen, found) = (change.chosen(), change.found());
    let (said, ink) = match change.said() {
        _ if change.changing() => ("Changing them…".to_owned(), tokens.faint),
        Some(said) if said.failed => (said.text.clone(), tokens.bad),
        Some(said) => (said.text.clone(), tokens.dim),
        None => {
            let s = if chosen.files == 1 { "" } else { "s" };
            let (some, all) = (chosen.matches, found.matches);
            let leaves = match touch(tokens) {
                true => "a tap leaves one out",
                false => LEAVES_OUT,
            };
            (
                format!("{some} of {all} in {} file{s} · {leaves}", chosen.files),
                tokens.faint,
            )
        }
    };
    let titled = row()
        .w_full()
        .px(6.0)
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(text("Changes").font(LABEL).color(colour(tokens.dim)))
        .child(
            text(said)
                .font(META)
                .color(colour(ink))
                .wrap()
                .min_w(0.0)
                .shrink(),
        )
        .child(spacer())
        .children(back)
        .children(make)
        .child(
            button(tokens, Button::Ghost, "Close", None)
                .key(format!("{own}.close"))
                .on_press(move |win: &mut Win, tx: &mut Tx| _ = close(win, id, tx)),
        );
    col()
        .key(own)
        .w_full()
        .px(tokens.gutter)
        .py(3.0)
        .gap(2.0)
        .fill(colour(tokens.raised))
        .border_sides([0.0, 0.0, 1.0, 0.0], colour(white(tokens.inner_lines)))
        .focusable(true)
        .on_key(move |win: &mut Win, event: &KeyEvent, tx: &mut Tx| list_keys(win, id, event, tx))
        .child(titled)
        .child(list)
}

/// Row `at`: a file, or one of its lines with what goes struck and what comes beside it.
fn line(win: &Win, pane: PaneId, own: &str, at: usize) -> Option<El> {
    let hub = win.hub.try_borrow().ok()?;
    let change = help_of(&hub, pane)?.change()?;
    let on = hub
        .panes
        .get::<Shows>(Some(pane))
        .is_some_and(|shows| shows.at == at);
    let tokens = &hub.model.tokens;
    let (file, hit) = rows(change).nth(at)?;
    let tick = match hit {
        Some(hit) if change.keeps(&file.path, hit.line) => Tick::All,
        Some(_) => Tick::None,
        None => change.tick(file),
    };
    let what = match hit {
        Some(hit) => format!("line {} of {}", hit.line, file.path),
        None => file.path.clone(),
    };
    let verb = if tick == Tick::None {
        "Keep"
    } else {
        "Leave out"
    };
    let press = move |win: &mut Win, tx: &mut Tx| {
        if let Ok(mut hub) = win.hub.try_borrow_mut()
            && let Some(shows) = hub.panes.get_mut::<Shows>(Some(pane))
        {
            shows.at = at;
        }
        tell(win, pane, LangAct::Tick(at), tx);
    };
    let square = square(tokens, tick);
    let shown = match hit {
        Some(hit) => hit_line(tokens, hit, tick == Tick::All, on, square),
        None if on => file_line(tokens, change, file, square).fill(colour(tokens.selected)),
        None => file_line(tokens, change, file, square),
    };
    let shown = shown
        .key(format!("{own}.{at}"))
        .role("checkbox")
        .label(format!("{verb} {what}"))
        .cursor(Cursor::Pointer)
        .on_press(press);
    Some(finger(shown, tokens))
}
