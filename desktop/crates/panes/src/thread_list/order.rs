//! The order of the projects: the one Yi keeps for the terminal and the apps, then the rest by
//! their newest session.

use std::cmp::Reverse;

use yd_core::address::uri::Address;
use yd_core::command::by_kind::{PROJECT_DOWN, PROJECT_UP};
use yd_core::command::table::{Route, Target};
use yd_core::ids::{CommandId, SettingKey, WindowId};
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::settings::store::value::texts;
use yd_core::settings::yi;
use yd_core::wire::frame::Refusal;
use yd_core::wire::request::RequestId;
use yd_ui::shown::{chosen, roots};
use yd_ui::win::{Hub, Win, dispatch};

use super::project;

const ORDER: &str = "console.projectOrder";

/// The last move, by the request that saved it.
#[derive(Default)]
struct Sent(Option<RequestId>);

/// Why the last move was not kept: Yi refuses one made over an order it no longer holds.
pub(super) fn refused(hub: &Hub) -> Option<String> {
    let wire = &hub.model.wire;
    let sent = hub.panes.get::<Sent>(None)?.0.as_ref()?;
    let why = &wire.failed(sent)?.why;
    Some(match why {
        why if why.elsewhere() => {
            "The order was changed elsewhere, so your move was not saved. Move it again.".to_owned()
        }
        why if why.unknown() => "No answer came, so your move may not have been saved.".to_owned(),
        Refusal::Server { message, .. } => format!("The order was not saved: {message}"),
        other => format!("The order was not saved: {other}"),
    })
}

/// Takes the line [`refused`] draws away.
pub(super) fn heard(win: &mut Win) {
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(sent) = hub.panes.get_mut::<Sent>(None)
    {
        sent.0 = None;
    }
}

fn saved(hub: &Hub) -> Option<Vec<&str>> {
    yi::list(&hub.model.wire.settings, ORDER)
}

/// A folder of each project the list has a heading for, in the order they are drawn.
fn folders(hub: &Hub, window: WindowId) -> Vec<&str> {
    let mut roots = roots(&hub.model.wire);
    roots.sort_by_key(|thread| Reverse(thread.last_activity));
    let mut folders: Vec<&str> = Vec::new();
    let all = roots.iter().map(|thread| thread.cwd.as_str());
    for cwd in all.chain(chosen(hub, window)) {
        if !folders.iter().any(|kept| project(kept) == project(cwd)) {
            folders.push(cwd);
        }
    }
    let saved = saved(hub).unwrap_or_default();
    let place = |cwd: &&str| saved.iter().position(|dir| project(dir) == project(cwd));
    folders.sort_by_key(|cwd| place(cwd).unwrap_or(usize::MAX));
    folders
}

/// The projects' names in the order they are drawn.
pub(super) fn painted(hub: &Hub, window: WindowId) -> Vec<&str> {
    let folders = folders(hub, window);
    folders.into_iter().map(project).collect()
}

/// The order to save once the project at `cwd` has changed places with its neighbour, or why it
/// cannot. A saved folder with no session now keeps its place, as it does in the terminal.
fn moved(hub: &Hub, window: WindowId, cwd: &str, up: bool) -> Result<Vec<String>, &'static str> {
    let Some(saved) = saved(hub) else {
        return Err(match hub.model.wire.setting() {
            true => "Yi has not answered yet",
            false => "This host's Yi keeps no order",
        });
    };
    let folders = folders(hub, window);
    let name = project(cwd);
    let at = folders.iter().position(|dir| project(dir) == name);
    let next = at.and_then(|at| match up {
        true => at.checked_sub(1),
        false => at.checked_add(1),
    });
    let next = next.and_then(|at| folders.get(at)).ok_or(match up {
        true => "It is the first",
        false => "It is the last",
    })?;
    let mut order = saved;
    for folder in &folders {
        if !order.iter().any(|dir| project(dir) == project(folder)) {
            order.push(folder);
        }
    }
    let (own, mut rest): (Vec<&str>, Vec<&str>) =
        order.into_iter().partition(|dir| project(dir) == name);
    let beside = rest.iter().position(|dir| project(dir) == project(next));
    let beside = beside.map_or(rest.len(), |at| at.saturating_add(usize::from(!up)));
    let after = rest.split_off(beside.min(rest.len()));
    let order = rest.into_iter().chain(own).chain(after);
    Ok(order.map(str::to_owned).collect())
}

pub(crate) fn why(
    hub: &Hub,
    window: WindowId,
    command: CommandId,
    place: &Address,
) -> Option<&'static str> {
    let up = match command {
        PROJECT_UP => true,
        PROJECT_DOWN => false,
        _ => return None,
    };
    moved(hub, window, place.id(), up).err()
}

/// Moves a project one place and saves the order; true when the row was one of these two.
pub(crate) fn carry(win: &mut Win, command: CommandId, target: &Target) -> bool {
    let Target::Thing(place) = target else {
        return false;
    };
    if place.kind() != Kind::Place || ![PROJECT_UP, PROJECT_DOWN].contains(&command) {
        return false;
    }
    let run = win.hub.try_borrow_mut().ok().and_then(|mut hub| {
        let order = moved(&hub, win.window, place.id(), command == PROJECT_UP).ok()?;
        let run = yi::write(&SettingKey::new(ORDER), Some(&texts(&order)))?;
        let ticket = hub.model.wire.ticket();
        hub.panes.get_mut::<Sent>(None)?.0 = Some(ticket);
        Some(run)
    });
    run.map(|run| dispatch(win, Msg::Command(Route::Wire, run)))
        .is_some()
}
