//! The terminal's keys between a thread and its child agents: Option-Down opens a child's
//! chat, Option-Up goes back to the parent's, Option-Left and Right step through siblings.

use rune::{Key, KeyEvent, Tx};
use yd_core::command::table::{Command, Route, Run, Target};
use yd_core::grid::step::GridMsg;
use yd_core::ids::{CommandId, PaneId};
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::agents::Agent;
use yd_ui::grid_view::view::{focused, show_pane};
use yd_ui::menu::command_box;
use yd_ui::pane::SCENE_PANE;
use yd_ui::win::{Win, dispatch};

use super::child::{Child, bound, open};

pub const TO_CHILD: CommandId = CommandId("agents.to-child");
pub const TO_PARENT: CommandId = CommandId("agents.to-parent");
pub const NEXT: CommandId = CommandId("agents.next-sibling");
pub const PREVIOUS: CommandId = CommandId("agents.previous-sibling");

const fn command(id: CommandId, title: &'static str, key: &'static str) -> Command {
    Command {
        id,
        title,
        key: Some(key),
        menu: None,
        kinds: &[],
        route: Route::Model,
    }
}

pub const COMMANDS: [Command; 4] = [
    command(TO_CHILD, "Open a Child Agent's Chat", "alt+down"),
    command(TO_PARENT, "Back to the Parent Chat", "alt+up"),
    command(NEXT, "Next Child Agent", "alt+right"),
    command(PREVIOUS, "Previous Child Agent", "alt+left"),
];

/// In the composer, which takes these keys first: Up and Down always, as the terminal binds
/// them; Left and Right only with nothing written, where they would move by word.
pub fn key(win: &mut Win, tx: &mut Tx, pane: PaneId, event: &KeyEvent, empty: bool) -> bool {
    let mods = event.mods;
    if !mods.alt || mods.cmd || mods.ctrl || mods.shift {
        return false;
    }
    let id = match event.key {
        Key::Down => TO_CHILD,
        Key::Up => TO_PARENT,
        Key::Right if empty => NEXT,
        Key::Left if empty => PREVIOUS,
        _ => return false,
    };
    command_box::run(win, tx, Run::new(id).on(Target::Pane(pane)));
    true
}

/// Carries out the four moves from the chat pane `target` names, else the focused one; false
/// for any other command.
pub fn carry(win: &mut Win, tx: &mut Tx, command: CommandId, target: &Target) -> bool {
    if ![TO_CHILD, TO_PARENT, NEXT, PREVIOUS].contains(&command) {
        return false;
    }
    let to = win.hub.try_borrow().ok().and_then(|hub| {
        let pane = match target {
            Target::Pane(pane) => *pane,
            _ => focused(&hub, win.window).unwrap_or(SCENE_PANE),
        };
        let child = bound(&hub, pane);
        if child.is_some() && command == TO_PARENT {
            return Some(None);
        }
        let thread = match &child {
            Some(child) => hub.model.wire.threads.get(&child.thread),
            None => yd_ui::shown::thread(&hub, win.window),
        }?;
        let mut kin: Vec<&Agent> = match &child {
            Some(child) => {
                let parent = thread
                    .agents
                    .iter()
                    .find(|a| a.id == child.agent)?
                    .parent
                    .clone();
                thread
                    .agents
                    .iter()
                    .filter(|a| a.parent == parent)
                    .collect()
            }
            None => thread
                .agents
                .iter()
                .filter(|a| a.parent.is_none())
                .collect(),
        };
        kin.sort_by_key(|agent| agent.first_seen);
        let at = child
            .as_ref()
            .and_then(|child| kin.iter().position(|a| a.id == child.agent));
        let last = kin.len().checked_sub(1)?;
        let picked = match (command, at) {
            (TO_CHILD, None) => kin.iter().find(|a| a.ended().is_none()).or(kin.first()),
            (NEXT, Some(at)) => kin.get(if at >= last { 0 } else { at.saturating_add(1) }),
            (PREVIOUS, Some(at)) => kin.get(at.checked_sub(1).unwrap_or(last)),
            (NEXT | PREVIOUS, None) => kin.first(),
            _ => None,
        }?;
        let next = Child {
            thread: thread.id.clone(),
            agent: picked.id.clone(),
        };
        // A step across siblings takes the place of the pane it leaves, as the terminal's one
        // view does, so walking six children leaves one tab, not six.
        let leaves = child.filter(|_| command != TO_CHILD).map(|_| pane);
        Some(Some((next, leaves)))
    });
    match to {
        Some(Some((child, leaves))) => {
            open(win, tx, child);
            let now = win
                .hub
                .try_borrow()
                .ok()
                .and_then(|hub| focused(&hub, win.window));
            if let Some(left) = leaves.filter(|left| Some(*left) != now) {
                dispatch(win, Msg::Grid(GridMsg::Close(left)));
            }
        }
        Some(None) => {
            show_pane(win, tx, PaneKind::Chat);
        }
        None => {}
    }
    true
}
