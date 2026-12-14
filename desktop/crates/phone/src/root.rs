//! The one window's root: the thread list or a conversation under 720 points, the grid beside
//! the list at or over it, inside the safe area and above the keyboard.

use rune::{App, AppSpec, Cursor, Cx, El, Tx, col, row, text};
use yd_core::command::table::Target;
use yd_core::grid::layout::MIN_WINDOW;
use yd_core::grid::saved::BLANK;
use yd_core::grid::step::GridMsg;
use yd_core::ids::{CommandId, WindowId};
use yd_core::kind::Kind;
use yd_core::msg::{Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::step::commands::NEW;
use yd_panes::{new_chat, thread_list};
use yd_ui::grid_view::view::{alone, grid};
use yd_ui::menu::command_box;
use yd_ui::overlay::boxes;
use yd_ui::shown;
use yd_ui::theme::look::{BODY, META, colour};
use yd_ui::win::{Hub, Win, drain};

use crate::{cache, start};

mod lock;
#[cfg(test)]
mod tests;

pub const MAIN: WindowId = WindowId(0);
/// The faces the window names: plain text and code, as Desktop's.
const FAMILIES: (&str, &str) = ("System Font", "ui-monospace");
/// The smallest a finger hits reliably, which the back row is as tall as.
const HIT: f32 = 44.0;
/// The thread list's width beside the grid.
const LIST_W: f32 = 280.0;

pub fn init() -> Win {
    let hub = Hub::new(yd_panes::registry::PANES, Vec::new());
    if let Ok(mut hub) = hub.try_borrow_mut() {
        let declared = yd_panes::registry::settings().cloned();
        hub.model.settings.rows.extend(declared);
        // Incident: undeclared, the saved projects were never kept, so a phone that had started
        // sessions still listed no folder to start the next in.
        yd_core::settings::store::declare_projects(&mut hub.model.settings.rows);
        command_box::install(&mut hub, &[], carry);
        let saved = BLANK.slug;
        let window = MAIN;
        step(&mut hub.model, Msg::Grid(GridMsg::Show { window, saved }));
        // The app opens on the thread list: no thread shows until one is picked.
        shown::start_in(&mut hub, MAIN);
        list_is(&mut hub, true);
    }
    Win::new(hub, MAIN)
}

/// Whether a fresh window draws the list, not New chat. Invariant: the poll clears it whenever
/// a conversation shows, so New chat by any road (New row, `/new`) is New chat.
#[derive(Default)]
struct Listing(bool);

fn list_is(hub: &mut Hub, on: bool) {
    if let Some(listing) = hub.panes.get_mut::<Listing>(None) {
        listing.0 = on;
    }
}

/// Back to the thread list from New chat or a conversation.
fn home(win: &mut Win) {
    if let Ok(mut hub) = win.hub.try_borrow_mut() {
        list_is(&mut hub, true);
    }
    shown::start(win);
}

/// What only the window does: the list's New row opens New chat, in the row's project when it
/// names one, and the chat's own buttons.
fn carry(win: &mut Win, tx: &mut Tx, command: CommandId, target: &Target) -> bool {
    if command == NEW {
        match target {
            Target::Thing(place) if place.kind() == Kind::Place => {
                shown::choose(win, place.id().to_owned());
            }
            _ => shown::start(win),
        }
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            list_is(&mut hub, false);
        }
        tx.focus_when_shown("new-chat.composer.input", false);
        return true;
    }
    yd_panes::chat::pane::child::carry(win, tx, command, target)
        || yd_panes::chat::pane::moves::carry(win, tx, command, target)
        || yd_panes::chat::pane::carry(win, tx, command, target)
}

/// The thread list filling its place; picking a row leaves it for the conversation.
fn list(win: &Win, hub: &Hub) -> El {
    col()
        .key("phone.list")
        .h_full()
        .children(saved(hub))
        .child(thread_list::view(win, hub, hub.model.tokens.row, |_| None))
}

/// The line under the header that says the view is the saved one, or what the cache let go.
fn saved(hub: &Hub) -> Option<El> {
    let said = cache::line(hub)?;
    let tokens = &hub.model.tokens;
    let line = text(said).font(META).color(colour(tokens.dim));
    Some(
        row()
            .key("phone.saved")
            .w_full()
            .px(12.0)
            .py(4.0)
            .child(line),
    )
}

/// The row over a conversation that goes back to the thread list.
fn back(hub: &Hub) -> El {
    let tokens = &hub.model.tokens;
    row()
        .key("phone.back")
        .label("Threads")
        .h(HIT)
        .w_full()
        .px(12.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .on_press(home)
        .child(text("‹ Threads").font(BODY).color(colour(tokens.dim)))
}

/// A narrow window: the list, or the conversation under a way back. The narrow view of #2830
/// (a top row, the filled pane, the bottom bar) replaces this one call.
fn compact(win: &Win, hub: &Hub, cx: &mut Cx<Win>) -> El {
    // The pane fills its parent: it gets the room under the back row, not the window's.
    let under = col().w_full().grow(1.0).min_h(0.0);
    col()
        .w_full()
        .h_full()
        .child(back(hub))
        .children(saved(hub))
        .child(under.child(alone(win, hub, cx, PaneKind::Chat)))
}

pub fn view(win: &Win, cx: &mut Cx<Win>) -> El {
    let Ok(hub) = win.hub.try_borrow() else {
        return col();
    };
    let [top, right, bottom, left] = cx.safe_area();
    let under = bottom.max(cx.keyboard_inset());
    let narrow = cx.window_size().0 < MIN_WINDOW.w;
    let open = lock::open(win);
    let listing = hub.panes.get::<Listing>(None).is_some_and(|l| l.0);
    let body = if !open {
        // No box or command layer over the lock: nothing under it can be reached.
        lock::view(win, &hub)
    } else if shown::fresh(&hub, win.window) && !listing {
        let under = col().w_full().grow(1.0).min_h(0.0);
        let page = under.child(new_chat::view::body(win, &hub, cx));
        col().w_full().h_full().child(back(&hub)).child(page)
    } else if shown::fresh(&hub, win.window) {
        list(win, &hub).w_full()
    } else if narrow {
        compact(win, &hub, cx)
    } else {
        let beside = col().grow(1.0).min_w(0.0).h_full();
        row()
            .w_full()
            .h_full()
            .child(list(win, &hub).w(LIST_W))
            .child(beside.child(grid(win, &hub, cx)))
    };
    yd_ui::a11y::focus(cx, &hub.model.tokens);
    let body = if open {
        rune_kit::root(
            boxes::over(body, &hub, cx),
            command_box::layer(win, &hub, cx),
        )
    } else {
        body
    };
    col()
        .key("root")
        .w_full()
        .h_full()
        .fill(colour(hub.model.tokens.window))
        .on_secondary_press_local(yd_ui::menu::context::press)
        .pt(top)
        .pr(right)
        .pb(under)
        .pl(left)
        .child(body)
}

/// Steps what the client sent, opens on the wire the thread the window now shows, and tells
/// the grid what the session has: the Mac root's steps that need no Mac.
pub fn poll(win: &mut Win, _seconds: f64, tx: &mut Tx) -> bool {
    let asked = lock::poll(win, tx);
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && !shown::fresh(&hub, win.window)
    {
        list_is(&mut hub, false);
    }
    let settled = start::settle(win);
    let drained = drain(win);
    let shown = shown::sync(win);
    let rested = yd_panes::has::tell(win, tx);
    asked || settled || drained || shown || rested
}

/// Invariant: only the native app runs [`start::setup`], which reads the user's own files and joins
/// a host by itself; a test brings its own link, and a store that keeps nothing past the run.
pub fn app(native: bool) -> App<Win> {
    App::new(AppSpec {
        min_size: Some((320.0, 480.0)),
        families: FAMILIES,
        setup: native.then_some(start::setup),
        poll: Some(poll),
        ..AppSpec::new("Yi", (390.0, 844.0), init, view)
    })
    .on_visibility(lock::away)
    .on_focus(lock::active)
}
