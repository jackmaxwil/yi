//! The Update Yi tab: which Yi this app is joined to, on which machine, and a button that puts
//! the newest release in its place. The first press says what will happen, the second does it.

use rune::{El, ScrollSpec, TextStyle, col, row, text};
use yd_core::command::table::{Route, Run};
use yd_core::ids::PaneId;
use yd_core::msg::Msg;
use yd_core::reduce::state::Link;
use yd_core::reduce::step::commands::UPDATE_YI;
use yd_ui::kit::chip::{Chip, chip};
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{BODY, LABEL, colour};
use yd_ui::theme::scale::{HIT, SEMIBOLD};
use yd_ui::win::{Win, dispatch};

use super::act;
use crate::far;

pub(super) const ASKED: &str = "update";

fn press(win: &mut Win, pane: PaneId, sure: bool) {
    act::with_state(win, pane, |state| {
        state.confirm = (!sure).then(|| ASKED.to_owned());
    });
    if sure {
        dispatch(win, Msg::Command(Route::Wire, Run::new(UPDATE_YI)));
    }
}

pub(super) fn view(pane: &PaneCx<'_>, key: &str, confirm: Option<&str>) -> El {
    let (tokens, wire, id) = (pane.tokens(), &pane.model().wire, pane.pane);
    let key = format!("{key}.update");
    let machine = far::host(pane.model()).unwrap_or("this Mac");
    let line = |words: String, ink| text(words).font(LABEL).color(colour(ink)).wrap();
    let version = match &wire.link {
        Link::Up { server, .. } => Some(server),
        Link::Starting | Link::Down { .. } => None,
    };
    let title = match version {
        Some(version) => format!("Yi {version} on {machine}"),
        None => format!("Yi on {machine}"),
    };
    let bold = TextStyle {
        weight: SEMIBOLD,
        ..BODY
    };
    let update = wire.update.as_ref();
    let running = update.is_some_and(|update| !update.over);
    let sure = confirm == Some(ASKED);
    let says = match (running, sure) {
        _ if version.is_none() => format!("Not joined to Yi on {machine} now."),
        (true, _) => format!("Updating Yi on {machine}…"),
        (false, true) => format!(
            "This gets the newest release, checks it, and puts it in place of Yi on {machine}, with Yi Desktop if it is there. Yi moves onto it once no turn is in the way, and this app joins it again. Press Confirm to start."
        ),
        (false, false) => format!("Puts the newest release in place of Yi on {machine}."),
    };
    let words = if sure { "Confirm" } else { "Update" };
    let look = if sure { Chip::Pill } else { Chip::Plain };
    let button = (version.is_some() && !running).then(|| {
        chip(tokens, look, words, None, false)
            .key(format!("{key}.go"))
            .h(HIT.of(tokens).max(19.0))
            .on_press(move |win: &mut Win| press(win, id, sure))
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
        .child(line(says, if sure { tokens.need } else { tokens.dim }))
        .child(row().children(button))
        .children(lines)
}
