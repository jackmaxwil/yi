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
use yd_core::wire::request::RequestId;
use yd_ui::shown::{chosen, roots};
use yd_ui::win::{Hub, Win, dispatch};

use super::project;

const ORDER: &str = "console.projectOrder";

/// The order last sent, drawn until Yi answers: a second move before that goes on from it.
#[derive(Default)]
struct Sent(Option<(RequestId, Vec<String>)>);

fn saved(hub: &Hub) -> Option<Vec<&str>> {
    let wire = &hub.model.wire;
    let sent = hub.panes.get::<Sent>(None).and_then(|sent| sent.0.as_ref());
    if let Some((_, order)) = sent.filter(|(ticket, _)| wire.waits(ticket)) {
        return Some(order.iter().map(String::as_str).collect());
    }
    yi::list(&wire.settings, ORDER)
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
        hub.panes.get_mut::<Sent>(None)?.0 = Some((ticket, order));
        Some(run)
    });
    run.map(|run| dispatch(win, Msg::Command(Route::Wire, run)))
        .is_some()
}
