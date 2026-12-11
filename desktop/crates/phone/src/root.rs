//! The one window's root: the narrow view under 720 points, the grid beside the thread list at
//! or over it, inside the safe area and above the keyboard.

use rune::{App, AppSpec, Cx, El, KeyEvent, Tx, col, row};
use yd_core::command::table::Target;
use yd_core::grid::layout::MIN_WINDOW;
use yd_core::grid::saved::BLANK;
use yd_core::grid::step::GridMsg;
use yd_core::ids::{CommandId, PaneId, WindowId};
use yd_core::msg::{Msg, step};
use yd_core::reduce::step::commands::NEW;
use yd_core::tokens::Tokens;
use yd_panes::{compact, thread_list};
use yd_ui::grid_view::view::grid;
use yd_ui::grid_view::view::narrow::{self, Screen};
use yd_ui::menu::command_box;
use yd_ui::overlay::boxes;
use yd_ui::shown;
use yd_ui::theme::look::colour;
use yd_ui::theme::scale;
use yd_ui::win::{Hub, Win, drain};

use crate::start;

#[cfg(test)]
mod tests;

pub const MAIN: WindowId = WindowId(0);
/// The faces the window names: plain text and code, as Desktop's.
const FAMILIES: (&str, &str) = ("System Font", "ui-monospace");
/// The thread list's width beside the grid.
const LIST_W: f32 = 280.0;

pub fn init() -> Win {
    let hub = Hub::new(yd_panes::registry::PANES, Vec::new());
    if let Ok(mut hub) = hub.try_borrow_mut() {
        let declared = yd_panes::registry::settings().cloned();
        hub.model.settings.rows.extend(declared);
        command_box::install(&mut hub, &[], carry);
        let saved = BLANK.slug;
        let window = MAIN;
        step(&mut hub.model, Msg::Grid(GridMsg::Show { window, saved }));
        // The app opens on the thread list: no thread shows until one is picked.
        shown::start_in(&mut hub, MAIN);
    }
    Win::new(hub, MAIN)
}

/// What only the window does: the list's New row comes back to the list, and the chat's own
/// buttons. Starting a session from the phone is not built yet.
fn carry(win: &mut Win, tx: &mut Tx, command: CommandId, target: &Target) -> bool {
    if command == NEW {
        shown::start(win);
        return true;
    }
    yd_panes::chat::pane::child::carry(win, tx, command, target)
        || yd_panes::chat::pane::moves::carry(win, tx, command, target)
        || yd_panes::chat::pane::carry(win, tx, command, target)
}

/// The thread list beside the grid, its rows as tall as a finger.
fn list(win: &Win, hub: &Hub) -> El {
    col().key("phone.list").h_full().child(thread_list::view(
        win,
        hub,
        hub.model.tokens.row,
        |_| None,
    ))
}

/// The theme the window opened with and the shape it was last fitted to. The touch sizes are
/// made from the theme each time: they are not a theme to make sizes from again.
#[derive(Default)]
struct Fit {
    theme: Option<Tokens>,
    narrow: Option<bool>,
    text: u32,
    /// The pane the person had filled on the wide side, while the window is narrow: the narrow
    /// view fills a pane of its own, and widening gives this one back.
    filled: Option<PaneId>,
}

/// Fits the window to its width: phone tokens under the grid's floor, touch sizes at the Mac's
/// type over it. Only the narrow view's fill of one pane comes and goes; nothing else is touched.
fn fit(win: &Win, narrow: bool, text: f32) {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    let Hub { model, panes, .. } = &mut *hub;
    let Some(fit) = panes.get_mut::<Fit>(None) else {
        return;
    };
    let first = fit.narrow.is_none();
    if fit.narrow == Some(narrow) && fit.text == text.to_bits() {
        return;
    }
    let flipped = !first && fit.narrow != Some(narrow);
    let back = if flipped && narrow {
        fit.filled = model.grid.fills(win.window);
        None
    } else {
        fit.filled.take().filter(|_| flipped)
    };
    let theme = fit
        .theme
        .get_or_insert_with(|| model.tokens.clone())
        .clone();
    (fit.narrow, fit.text) = (Some(narrow), text.to_bits());
    model.tokens = match narrow {
        true => scale::phone(theme, text),
        false => scale::wide(theme, text),
    };
    // Drawn again from nothing, a conversation opens on its newest line: the reader goes back.
    if flipped {
        yd_panes::chat::pane::rewind(&hub);
    }
    narrow::set(&mut hub, win.window, narrow);
    if let Some(pane) = back.filter(|pane| hub.model.grid.kind(*pane).is_some()) {
        step(&mut hub.model, Msg::Grid(GridMsg::Fill(pane)));
    }
    // The app opens on the list of threads; a window dragged narrow later keeps what it shows.
    if first && narrow && shown::thread(&hub, win.window).is_none() {
        narrow::edit(&mut hub, win.window, |one| one.screen = Screen::Threads);
    }
}

pub fn view(win: &Win, cx: &mut Cx<Win>) -> El {
    let narrow = cx.window_size().0 < MIN_WINDOW.w;
    fit(win, narrow, cx.system_text_scale());
    let Ok(hub) = win.hub.try_borrow() else {
        return col();
    };
    let [top, right, bottom, left] = cx.safe_area();
    let under = bottom.max(cx.keyboard_inset());
    let (body, pad) = if narrow {
        // The narrow view zooms its own text and keeps clear of the insets itself.
        (compact::view(win, &hub, cx), [0.0; 4])
    } else {
        cx.zoom(1.0);
        let beside = col().grow(1.0).min_w(0.0).h_full();
        let body = row()
            .w_full()
            .h_full()
            .child(list(win, &hub).w(LIST_W))
            .child(beside.child(grid(win, &hub, cx)));
        (body, [top, right, under, left])
    };
    yd_ui::a11y::focus(cx, &hub.model.tokens);
    let body = boxes::over(body, &hub, cx);
    let body = rune_kit::root(body, command_box::layer(win, &hub, cx));
    let [pt, pr, pb, pl] = pad;
    col()
        .key("root")
        .w_full()
        .h_full()
        .fill(colour(hub.model.tokens.window))
        .pt(pt)
        .pr(pr)
        .pb(pb)
        .pl(pl)
        .child(body)
}

/// Keys nothing focused took: the shortcut map's command, so a hardware keyboard's ⌘ chords
/// run what they do on the Mac.
pub fn on_key(win: &mut Win, event: &KeyEvent, tx: &mut Tx) -> bool {
    command_box::keys(win, event, tx)
}

/// Steps what the client sent, opens on the wire the thread the window now shows, and tells
/// the grid what the session has: the Mac root's steps that need no Mac.
pub fn poll(win: &mut Win, _seconds: f64, tx: &mut Tx) -> bool {
    let settled = start::settle(win);
    let drained = drain(win);
    let shown = shown::sync(win);
    let rested = yd_panes::has::tell(win, tx);
    settled || drained || shown || rested
}

fn spec() -> AppSpec<Win> {
    AppSpec {
        min_size: Some((320.0, 480.0)),
        families: FAMILIES,
        setup: Some(start::setup),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new("Yi", (390.0, 844.0), init, view)
    }
}

pub fn app() -> App<Win> {
    App::new(spec())
}
