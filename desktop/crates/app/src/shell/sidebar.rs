//! The sidebar: the thread list under New chat and New project, with an edge to drag. It is
//! open or hidden, never folded.

use rune::{Cursor, Cx, Drag, El, Icon, Phase, Tx, col, el, row, text};
use yd_core::command::table::OPEN_FOLDER;
use yd_core::ids::CommandId;
use yd_core::kind::Kind;
use yd_core::reduce::step::commands::NEW;
use yd_panes::thread_list::{self, PLUS};
use yd_ui::kit::icons::glyph;
use yd_ui::line_icon;
use yd_ui::menu::command_box;
use yd_ui::theme::look::{BODY, colour};
use yd_ui::theme::scale::{HIT, HOVER_QUIET, LINE_BAR, RADIUS_CHIP};
use yd_ui::win::{Hub, Win};

use crate::shell::view::{self, Shell, base, change, current};

/// A row of the heads and the list: fixed, whatever density the theme picks, and no shorter
/// than a finger where the theme has one ([`HIT`]).
const ROW_H: f32 = 20.0;
/// The open tree's width (record 2.4), which a double-click on its edge gives back.
pub const TREE_W: f32 = 196.0;
/// The narrowest a drag leaves it: a row still shows its dot, a short name and its age.
pub const MIN_W: f32 = 160.0;
/// How far in from the sidebar's edge a press takes the edge; the grid owns what is past it.
const REACH: f32 = 5.0;

static FOLDER: Icon = line_icon!(
    "folder",
    r#"<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>"#
);
/// The widest a drag leaves it in a window `across` points wide: a third of the window.
fn widest(across: f32) -> f32 {
    (across / 3.0).max(MIN_W)
}

/// How wide the sidebar draws: the drag under way, else the width kept, within its bounds.
pub fn width(shell: &Shell, across: f32) -> f32 {
    let wanted = shell.held.or(shell.width).unwrap_or(TREE_W);
    wanted.clamp(MIN_W, widest(across))
}

/// The edge's drag: the width follows the pointer, a release keeps it, Escape puts it back,
/// and a double-click gives the default again.
fn resize(win: &mut Win, drag: &mut Drag, from: f32, across: f32) {
    let window = win.window;
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    change(&mut hub, window, |shell| match drag.phase {
        Phase::Down if drag.clicks >= 2 => (shell.width, shell.held) = (None, None),
        Phase::Down => {
            drag.data = from;
            shell.held = Some(from);
        }
        Phase::Move if shell.held.is_some() => {
            let to = (drag.data + drag.dx).clamp(MIN_W, widest(across));
            shell.held = Some(to);
        }
        Phase::Move => {}
        Phase::Up => {
            let held = shell.held.take();
            if !drag.cancelled() {
                shell.width = held.or(shell.width);
            }
        }
    });
}

/// A strip along the inside of the sidebar's right edge that takes a drag.
fn edge(from: f32, across: f32) -> El {
    el().key("shell.sidebar.edge")
        .pin(None, Some(0.0), Some(0.0), Some(0.0))
        .w(REACH)
        .cursor(Cursor::ResizeColumn)
        .on_drag(move |win: &mut Win, drag: &mut Drag, _: &mut Tx| {
            resize(win, drag, from, across);
        })
}

/// A button heading the sidebar: its icon and name, and its key as the map holds it on hover.
fn head(hub: &Hub, part: &str, icon: &'static Icon, said: &str, command: CommandId) -> El {
    let tokens = &hub.model.tokens;
    let key = command_box::keymap(hub).hint(command);
    let help = key.map_or_else(|| said.to_owned(), |key| format!("{said} {key}"));
    row()
        .key(["shell.sidebar.", part].concat())
        .label(said)
        .help(help)
        .h(ROW_H.max(HIT.of(tokens)))
        .w_full()
        .px(5.0)
        .gap(6.0)
        .center_y()
        .radius(RADIUS_CHIP.of(tokens))
        .cursor(Cursor::Pointer)
        .hover(colour(HOVER_QUIET.of(tokens)))
        .on_press_tx(move |win: &mut Win, tx: &mut Tx| {
            let place = win.hub.try_borrow().ok().and_then(|hub| {
                let cwd = current(&hub, win.window)?.cwd.clone();
                view::thing(Kind::Place, &cwd)
            });
            view::run(win, tx, command, place.unwrap_or_default());
        })
        .child(glyph(icon, 11.0, tokens.dim))
        .child(text(said).font(BODY).color(colour(tokens.dim)))
}

/// The New chat and New project heads over the tree of threads.
pub fn view(win: &Win, hub: &Hub, cx: &mut Cx<Win>) -> El {
    let tokens = &hub.model.tokens;
    let across = cx.layout_size("shell").map_or(f32::MAX, |[w, _]| w);
    let wide = width(&view::shell(hub, win.window), across);
    let heads = col()
        .w_full()
        .px(2.0)
        .pt(4.0)
        .pb(3.0)
        .child(head(hub, "new-chat", &PLUS, "New chat", NEW))
        .child(head(
            hub,
            "new-project",
            &FOLDER,
            "New project",
            OPEN_FOLDER,
        ));
    let bases = |project: &str| base(&hub.model, project).map(str::to_owned);
    col()
        .key("shell.sidebar")
        .w(wide)
        .h_full()
        .border_sides([0.0, 1.0, 0.0, 0.0], colour(LINE_BAR.of(tokens)))
        .child(heads)
        .child(thread_list::view(
            win,
            hub,
            ROW_H.max(HIT.of(tokens)),
            bases,
        ))
        .child(edge(wide, across))
}
