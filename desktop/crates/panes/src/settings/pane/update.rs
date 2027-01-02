//! The Update page: which Yi this app is joined to, on which machine, and a button that puts
//! the newest release in its place.

use rune::{El, ScrollSpec, TextStyle, col, row, text};
use yd_core::command::table::{Route, Run};
use yd_core::msg::Msg;
use yd_core::reduce::state::Link;
use yd_core::reduce::step::commands::UPDATE_YI;
use yd_ui::kit::chip::{Chip, chip};
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{BODY, LABEL, colour};
use yd_ui::theme::scale::{HIT, SEMIBOLD};
use yd_ui::win::{Win, dispatch};

use crate::far;

pub(super) fn view(pane: &PaneCx<'_>, key: &str) -> El {
    let (tokens, wire) = (pane.tokens(), &pane.model().wire);
    let key = format!("{key}.update");
    let machine = far::place(pane.model());
    let line = |words: String, ink| text(words).font(LABEL).color(colour(ink)).wrap();
    let version = match &wire.link {
        Link::Up { server, .. } => Some(server),
        Link::Starting | Link::Down { .. } => None,
    };
    let title = match version {
        Some(version) => format!("Yi {version} · {machine}"),
        None => format!("Yi · {machine}"),
    };
    let bold = TextStyle {
        weight: SEMIBOLD,
        ..BODY
    };
    let update = wire.update.as_ref();
    let running = update.is_some_and(|update| !update.over);
    let button = (version.is_some() && !running).then(|| {
        chip(tokens, Chip::Plain, "Update", None, false)
            .key(format!("{key}.go"))
            .h(HIT.of(tokens).max(19.0))
            .on_press(|win: &mut Win| {
                dispatch(win, Msg::Command(Route::Wire, Run::new(UPDATE_YI)));
            })
    });
    let lines = update.into_iter().flat_map(|update| &update.said);
    let lines: Vec<El> = lines.map(|said| line(said.clone(), tokens.fg)).collect();
    col()
        .key(key.clone())
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(12.0)
        .py(10.0)
        .gap(8.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(text(title).font(bold).color(colour(tokens.fg)).wrap())
        .children(running.then(|| line("Updating…".to_owned(), tokens.dim)))
        .children(button.map(|button| row().child(button)))
        .children(lines)
}
