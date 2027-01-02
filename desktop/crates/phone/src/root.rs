//! The one window's root: New chat or the narrow view under 720 points, the thread list beside
//! New chat or the grid at or over it, on Desktop's wash, inside the safe area and above the keyboard.

use std::cell::Cell;

use rune::{
    Anim, App, AppSpec, Cursor, Cx, Drag, El, KeyEvent, Phase, SwipeEdge, Tx, col, row, text,
};
use yd_core::address::attach::PICK;
use yd_core::command::by_kind::TAB_PULL_OUT;
use yd_core::command::table::{
    ACTUAL_SIZE, CYCLE_WINDOWS, OPEN_FOLDER, TOGGLE_NOTIFICATIONS, TOGGLE_SIDEBAR, Target, ZOOM_IN,
    ZOOM_OUT,
};
use yd_core::grid::layout::MIN_WINDOW;
use yd_core::grid::saved::BLANK;
use yd_core::grid::step::GridMsg;
use yd_core::ids::{CommandId, PaneId, WindowId};
use yd_core::kind::Kind;
use yd_core::msg::{Msg, step};
use yd_core::reduce::step::commands::NEW;
use yd_core::tokens::Tokens;
use yd_panes::chat::pane::View;
use yd_panes::compact::{EDGE, SWIPE};
use yd_panes::{compact, new_chat, thread_list};
use yd_ui::chrome::tabs::POP_OUT;
use yd_ui::grid_view::view::narrow::{self, Screen};
use yd_ui::menu::command_box;
use yd_ui::overlay::boxes;
use yd_ui::shown;
use yd_ui::theme::files;
use yd_ui::theme::look::{BODY, META, colour};
use yd_ui::theme::scale;
use yd_ui::theme::wash::backdrop;
use yd_ui::win::{Hub, Win, drain};

use crate::{cache, hosts, push, scenes, start};

pub(crate) mod lock;
#[cfg(test)]
pub(crate) mod tests;

pub const MAIN: WindowId = WindowId(0);
/// The faces the window names: plain text and code, as Desktop's.
const FAMILIES: (&str, &str) = ("System Font", "ui-monospace");

pub fn init() -> Win {
    let hub = Hub::new(yd_panes::registry::PANES, Vec::new());
    if let Ok(mut hub) = hub.try_borrow_mut() {
        hub.model.local_time = true;
        let declared = yd_panes::registry::settings().cloned();
        hub.model.settings.rows.extend(declared);
        // A run of twelve steps, the median turn's, fills a phone's screen a row a step.
        View::Collapsed.first(&mut hub);
        // Incident: undeclared, the saved projects were never kept, so a phone that had started
        // sessions still listed no folder to start the next in.
        yd_core::settings::store::declare_projects(&mut hub.model.settings.rows);
        hub.model.settings.rows.push(lock::SETTING);
        command_box::install(&mut hub, &[], carry);
        command_box::limit(&mut hub, LACKS, yd_panes::acts::why, yd_panes::acts::over);
        let saved = BLANK.slug;
        let window = MAIN;
        step(&mut hub.model, Msg::Grid(GridMsg::Show { window, saved }));
        // The app opens on New chat, as Desktop does: no thread shows until one is picked.
        shown::start_in(&mut hub, MAIN);
    }
    Win::new(hub, MAIN)
}

/// Back to the thread list from New chat, its parent.
fn home(win: &mut Win) {
    if let Ok(mut hub) = win.hub.try_borrow_mut() {
        narrow::edit(&mut hub, win.window, |one| {
            one.list_at.1.set(true);
            one.screen = Screen::Threads;
        });
    }
    shown::start(win);
}

/// A swipe in from the left edge of New chat does what its back does.
fn swiped(win: &mut Win, drag: &mut Drag, _tx: &mut Tx) {
    if drag.phase == Phase::Up && !drag.cancelled() && drag.dx >= SWIPE {
        home(win);
    }
}

/// What only the window does: the list's New row opens New chat, in the row's project when it
/// names one; then what a Mac does too, [`yd_panes::acts::carry`].
fn carry(win: &mut Win, tx: &mut Tx, command: CommandId, target: &Target) -> bool {
    if command == NEW {
        match target {
            Target::Thing(place) if place.kind() == Kind::Place => {
                shown::choose(win, place.id().to_owned());
            }
            _ => shown::start(win),
        }
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            // Leaving New chat (Esc) lands on the conversation, under the narrow view's way back.
            narrow::edit(&mut hub, win.window, |one| one.screen = Screen::Pane);
        }
        tx.focus_when_shown("new-chat.composer.input", false);
        return true;
    }
    yd_panes::acts::carry(win, tx, command, target, compact::show)
}

/// What a phone has no second window, menu bar, folder chooser or pointer for: listed nowhere.
const LACKS: &[CommandId] = &[
    CYCLE_WINDOWS,
    OPEN_FOLDER,
    TOGGLE_SIDEBAR,
    ZOOM_IN,
    ZOOM_OUT,
    ACTUAL_SIZE,
    TOGGLE_NOTIFICATIONS,
    PICK,
    POP_OUT,
    TAB_PULL_OUT,
];

/// The theme the window was last fitted from and the shape it was fitted to. The touch sizes are
/// made from the library's theme each time: they are not a theme to make sizes from again.
#[derive(Default)]
struct Fit {
    theme: Option<Tokens>,
    narrow: Option<bool>,
    text: u32,
    /// The zoom the last run drew at; 0 before the first.
    zoom: Cell<f32>,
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
    // Incident: the theme was kept from the first fit, so a theme picked in Settings drew one
    // frame and the next fit put the first theme back.
    let theme = files::library(&mut hub)
        .map(|library| library.tokens())
        .unwrap_or_default();
    let Hub { model, panes, .. } = &mut *hub;
    let Some(fit) = panes.get_mut::<Fit>(None) else {
        return;
    };
    let first = fit.narrow.is_none();
    let same = fit.theme.as_ref() == Some(&theme);
    if fit.narrow == Some(narrow) && fit.text == text.to_bits() && same {
        return;
    }
    let flipped = !first && fit.narrow != Some(narrow);
    let back = if flipped && narrow {
        fit.filled = model.grid.fills(win.window);
        None
    } else {
        fit.filled.take().filter(|_| flipped)
    };
    fit.theme = Some(theme.clone());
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

/// One word of New chat's top row, a finger tall.
fn word(tokens: &Tokens, key: &str, said: &str) -> El {
    row()
        .key(key)
        .role("button")
        .h(scale::HIT.of(tokens))
        .px(12.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .child(text(said.to_owned()).font(BODY).color(colour(tokens.dim)))
}

/// The row over a narrow New chat: back to the thread list, and the host's chip while its link
/// is down. Themes are Settings'.
fn back(win: &Win, hub: &Hub) -> El {
    let tokens = &hub.model.tokens;
    let list = word(tokens, "phone.back", "‹ Sessions").label("All sessions");
    row()
        .w_full()
        .justify_between()
        .center_y()
        .pr(4.0)
        .child(list.on_press(home))
        .children(hosts::wanted(win, hub).then(|| hosts::chip(win, hub)))
}

/// Whether a narrow window draws New chat: fresh, and on its pane, not the list or All.
/// Incident: with no chat on the host yet, Settings pressed in All opened New chat.
fn on_new_chat(hub: &Hub, window: yd_core::ids::WindowId) -> bool {
    let pane = narrow::of(hub, window).is_none_or(|one| one.screen == Screen::Pane);
    let grid = &hub.model.grid;
    let front = grid.fills(window).and_then(|pane| grid.kind(pane));
    let own = front.is_some_and(yd_core::pane::PaneKind::wide) && !shown::asked(hub, window);
    shown::fresh(hub, window) && pane && !own
}

pub fn view(win: &Win, cx: &mut Cx<Win>) -> El {
    // Incident: the size is in the last run's zoomed points; read as it is, a narrow window had
    // to grow past the floor times the narrow view's zoom (about 1,000 points) to get the grid.
    let kept = win.hub.try_borrow().ok();
    let zoomed = kept.and_then(|hub| hub.panes.get::<Fit>(None).map(|fit| fit.zoom.get()));
    let narrow = cx.window_size().0 * zoomed.unwrap_or(1.0).max(1.0) < MIN_WINDOW.w;
    fit(win, narrow, cx.system_text_scale());
    let Ok(hub) = win.hub.try_borrow() else {
        return col();
    };
    // A scene poses its own insets for a picture, as the narrow view reads them.
    let posed = narrow::of(&hub, win.window).and_then(|one| one.insets);
    let ([top, right, bottom, left], keyboard) =
        posed.unwrap_or((cx.safe_area(), cx.keyboard_inset()));
    let under = bottom.max(keyboard);
    let open = lock::open(win);
    let (body, pad, zoom) = if !open {
        // No box or command layer over the lock: nothing under it can be reached.
        cx.zoom(1.0);
        (lock::view(win, &hub), [top, right, under, left], 1.0)
    } else if hosts::showing(win) {
        cx.zoom(1.0);
        (hosts::view(win, &hub), [top, right, under, left], 1.0)
    } else if narrow && on_new_chat(&hub, win.window) {
        // Drawn at the narrow view's zoom, so its words are a phone's size, not the Mac's.
        let k = scale::zoom(&hub.model.tokens);
        cx.zoom(k);
        let page = col().w_full().grow(1.0).min_h(0.0);
        let page = page.child(new_chat::view::body(win, &hub, cx));
        let head = col().w_full().child(back(win, &hub));
        let head = head.children(saved(&hub));
        let page = col().w_full().h_full().child(head).child(page);
        // The bar's shell keeps the page clear of the insets, as the narrow view's panes are.
        let page = page.on_edge_drag(SwipeEdge::Left, EDGE, swiped);
        let body = compact::shell(win, &hub, cx, None, None, Some(page));
        (body, [0.0; 4], k)
    } else if narrow {
        // The narrow view zooms its own text and keeps clear of the insets itself.
        let list = narrow::of(&hub, win.window).is_some_and(|one| one.screen == Screen::Threads);
        let host = (list || hosts::wanted(win, &hub)).then(|| hosts::chip(win, &hub));
        let body = compact::noted(win, &hub, cx, saved(&hub), host);
        (body, [0.0; 4], scale::zoom(&hub.model.tokens))
    } else {
        cx.zoom(1.0);
        let beside = thread_list::beside(win, &hub, cx, "phone.list");
        let body = col().w_full().h_full().child(hosts::bar(win, &hub));
        let body = body.children(saved(&hub)).child(beside);
        (body, [top, right, under, left], 1.0)
    };
    if let Some(fit) = hub.panes.get::<Fit>(None) {
        fit.zoom.set(zoom);
    }
    yd_ui::a11y::focus(cx, &hub.model.tokens);
    let body = if open {
        let body = yd_ui::menu::under(boxes::over(body, &hub, cx));
        let mut layer = command_box::layer(win, &hub, cx);
        new_chat::view::folders(win, &hub, &mut layer);
        rune_kit::root(body, layer)
    } else {
        body
    };
    let [pt, pr, pb, pl] = pad;
    // Incident: the lock faded out under the opened page's zoom, its words drifting down and
    // right across New chat; a body that leaves goes at once.
    let inside = col().w_full().h_full().pt(pt).pr(pr).pb(pb).pl(pl);
    let inside = inside.child_exit_motion(Anim::INSTANT);
    col()
        .key("root")
        .w_full()
        .h_full()
        .fill(colour(hub.model.tokens.window))
        .on_secondary_press_local(yd_ui::menu::context::press)
        .on_paste(yd_panes::code_view::begin::pasted)
        .on_window_focus(yd_ui::theme::wash::sky::front)
        .child(backdrop(&hub, cx, "phone.backdrop", [inside.child(body)]))
        .children(lock::covered(win).then(|| {
            // Over the app, not in its place: the app under it keeps its focus.
            let cover = col().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
            cover
                .fill(colour(hub.model.tokens.window))
                .child(lock::view(win, &hub))
        }))
}

/// Keys nothing focused took: the shortcut map's command, so a hardware keyboard's ⌘ chords
/// run what they do on the Mac.
pub fn on_key(win: &mut Win, event: &KeyEvent, tx: &mut Tx) -> bool {
    use yd_panes::code_view::begin::{follows, types};
    lock::open(win)
        && (follows(win, event, tx) || command_box::keys(win, event, tx) || types(win, event, tx))
}

/// Steps what the client sent, opens on the wire the thread the window now shows, and tells
/// the grid what the session has: the Mac root's steps that need no Mac.
pub fn poll(win: &mut Win, seconds: f64, tx: &mut Tx) -> bool {
    shown::look(win, tx.window_visible());
    let asked = lock::poll(win, tx);
    let paired = hosts::poll(win);
    let settled = start::settle(win);
    let drained = drain(win);
    let shown = shown::sync(win);
    let rested = yd_panes::has::tell(win, tx);
    yd_panes::chat::pane::put_away(win, tx);
    let orbed = yd_panes::chat::orb::tick(win, tx);
    let written = yd_panes::chat::pace::tick(win, tx) | yd_panes::chat::pane::tick(win, tx);
    yd_ui::theme::wash::sky::tick(tx);
    // The theme a press in the gallery picked is kept in the settings file, as Desktop keeps it.
    let bound = yd_panes::settings::pane::bind::follow(win);
    yd_panes::settings::pane::bind::read(win);
    let now = yd_sources::server::clock()();
    let typed = yd_panes::code_view::edit::follow(win, tx, now);
    let typed = yd_panes::search::pane::follow(win, tx, now) || typed;
    let typed = yd_panes::code_view::refs::follow(win, tx) || typed;
    let typed = yd_panes::changes::pane::foot::follow(win, tx, now) || typed;
    let pushed = push::poll(win, tx);
    let scripted = yd_panes::script_pane::pane::tick(win, seconds, tx);
    let heard = asked || paired || settled || drained || shown || rested || orbed || bound;
    heard || pushed || scripted || written || typed
}

fn spec(native: bool) -> AppSpec<Win> {
    AppSpec {
        min_size: Some((320.0, 480.0)),
        families: FAMILIES,
        setup: native.then_some(start::setup),
        scenes: scenes::SCENES,
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new("Yi", (390.0, 844.0), init, view)
    }
}

/// Invariant: only the native app runs [`start::setup`], which reads the user's own files and joins
/// a host by itself; a test brings its own link, and a store that keeps nothing past the run.
pub fn app(native: bool) -> App<Win> {
    let app = App::new(spec(native))
        .on_visibility(lock::away)
        .on_focus(lock::active)
        .on_memory_warning(start::lean)
        .on_open_url(|win, url, _| hosts::open_link(win, url));
    let handle = app.handle();
    // A tapped alert's user info is the gateway's payload, its link, or this app's own notice.
    rune_notify::on_click(move |click| {
        if let Some(link) = click.get(push::LINK_KEY).map(str::to_owned) {
            handle.update(move |win, _| push::open(win, &link));
        } else if let Some(thread) = click.get(push::THREAD_KEY).map(str::to_owned) {
            handle.update(move |win, _| push::opened(win, &thread));
        }
    });
    let app = app.on_remote_notification_token(|win, result, _| push::token(win, result));
    yd_ui::menu::popup::install(app)
}
