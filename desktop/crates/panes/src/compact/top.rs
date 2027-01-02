//! The top row of a phone's screens: back at the left, the chat's name in the true middle with
//! its state before it, and at the right what the app puts there.

use yd_ui::grid_view::view::narrow::Step;

use super::*;

/// What stands on each side of the name: its dot before it, the small down mark after it. The
/// same on both sides, so the name's own middle is the screen's.
const SIDE: f32 = 16.0;

/// The session's state in a word. Idle says nothing.
fn state(dot: Dot) -> &'static str {
    match dot {
        Dot::Need | Dot::Ask => "Waits on you",
        Dot::Work | Dot::Run => "Working",
        Dot::Fail => "Failed",
        Dot::Done => "Done",
        Dot::Pause | Dot::Stop => "Stopped",
        Dot::Idle => "",
    }
}

/// What the top row calls the screen: the session, the child agent whose chat is drawn, or a
/// panel about the Mac or the app.
fn title(look: &Look<'_>) -> String {
    if let Some(name) = crate::settings::pane::open_name(look.hub, look.window) {
        return name;
    }
    if let Some(kind) = look.drawn().filter(|kind| kind.wide()) {
        return kind.title().to_owned();
    }
    let own = look.thread.map(|thread| look.hub.model.wire.name(thread));
    let child = look
        .pane
        .filter(|_| look.child() && look.kept.screen == Screen::Pane);
    let named = child.and_then(|(pane, kind)| {
        let context = PaneCx {
            hub: look.hub,
            pane,
            focused: false,
            edits: None,
        };
        tabs_of(&context, kind)
            .active()
            .map(|tab| tab.title.clone())
    });
    named.or(own).unwrap_or_else(|| "Yi".to_owned())
}

/// Back to the screen's parent, where it has one ([`parent`]).
fn back(look: &Look<'_>) -> Option<El> {
    let tokens = look.tokens;
    let grid = &look.hub.model.grid;
    let does = match parent(look.hub, look.window)? {
        Up::List => "All sessions".to_owned(),
        Up::All => "Back to All".to_owned(),
        Up::Under(Step { pane, file }) => {
            let name = file.as_deref().and_then(|path| path.rsplit('/').next());
            let kind = match grid.kind(pane) {
                Some(PaneKind::Chat) => "the chat",
                kind => kind.map_or("", PaneKind::title),
            };
            ["Back to ", name.unwrap_or(kind)].concat()
        }
        Up::Chat => "Back to the chat".to_owned(),
        Up::Group => "All settings".to_owned(),
    };
    let back = row()
        .key(format!("{KEY}.back"))
        .role("button")
        .label(does)
        .size(tokens.row, tokens.row)
        .center()
        .cursor(Cursor::Pointer)
        .press(colour(PRESS.of(tokens)))
        .child(glyph(&BACK, 14.0, tokens.dim))
        .on_press(super::back);
    Some(back)
}

/// The name, and where it is the session's, its state and the way to switch to another.
fn name(look: &Look<'_>, title: &str, dot: Dot) -> El {
    let tokens = look.tokens;
    let words = text(title)
        .key(format!("{KEY}.title"))
        .font(TITLE)
        .color(colour(tokens.fg))
        .truncate()
        .shrink()
        .min_w(0.0);
    let held = row().h(tokens.row).min_w(0.0).shrink().center_y();
    if !look.sessioned() {
        return held.child(words);
    }
    let open = look.kept.switching;
    let side = || row().w(SIDE).shrink_by(0.0).center_y();
    let shown = thread_dot(tokens, dot, 6.0, false).key(format!("{KEY}.state"));
    let said = match state(dot) {
        "" => title.to_owned(),
        said => format!("{title}, {said}"),
    };
    held.key(format!("{KEY}.session"))
        .role("button")
        .label(format!("{said}, switch session"))
        .cursor(Cursor::Pointer)
        .child(side().justify_end().pr(5.0).child(shown))
        .child(words)
        .child(side().justify_end().child(glyph(&DOWN, 12.0, tokens.dim)))
        .on_press(move |win: &mut Win| narrow::change(win, |one| one.switching = !open))
}

/// The top row, `host` the app's own item at its right end.
pub(super) fn view(look: &Look<'_>, cx: &mut Cx<Win>, host: Option<El>) -> El {
    let tokens = look.tokens;
    let title = title(look);
    let dot = look.dot();
    let back = back(look);
    let right = format!("{KEY}.top.right");
    // Both sides are as wide as the wider needs: only so is the middle between them the row's.
    let host_wide = match &host {
        Some(_) => cx.layout_size(&right).map_or(tokens.row, |[wide, _]| wide),
        None => 0.0,
    };
    let edge = tokens.gutter + 4.0;
    let side = host_wide.max(if back.is_some() { tokens.row } else { edge });
    // What needs the person says so in words where they fit beside the name as it stands.
    let said = matches!(dot, Dot::Need | Dot::Ask | Dot::Fail).then_some(state(dot));
    let said = said.filter(|said| {
        let wide = cx.window_width();
        let name = rune::text::advance(&title, TITLE) + 2.0 * SIDE;
        let room = (wide - name) / 2.0 - host_wide - edge;
        look.sessioned() && rune::text::advance(said, META) + SIDE <= room
    });
    let ink = if dot == Dot::Fail {
        tokens.dim
    } else {
        tokens.need
    };
    let said = said.map(|said| {
        let said = text(said).key(format!("{KEY}.said")).font(META);
        said.color(colour(ink)).mr(edge)
    });
    let end = |el: El| el.grow(1.0).flex_basis(0.0).min_w(side).center_y();
    let top = row()
        .key(format!("{KEY}.top"))
        .w_full()
        .h(tokens.row)
        .center_y()
        .child(end(row()).children(back))
        .child(name(look, &title, dot))
        .child(
            end(row())
                .justify_end()
                .children(said)
                .child(row().key(right).center_y().children(host)),
        );
    match look.edged() {
        true => top.border_sides([0.0, 0.0, 1.0, 0.0], colour(LINE_BAR.of(tokens))),
        false => top,
    }
}
