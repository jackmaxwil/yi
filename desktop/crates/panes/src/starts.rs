//! The buttons an empty panel offers to fill itself, on a phone as on a Mac: Code's file
//! picker, a begun ask for an agent, and a turn that starts the chat's Python session.

use rune::Tx;
use yd_core::command::by_kind::aimed;
use yd_core::command::table::Command;
use yd_core::ids::{CommandId, PaneId};
use yd_core::pane::PaneKind;
use yd_ui::win::Win;

pub const PICK_FILE: CommandId = CommandId("code.pick-file");
pub const START_AGENT: CommandId = CommandId("agents.start");
pub const RUN_CODE: CommandId = CommandId("ipython.start");

pub const PICK_FILE_COMMAND: Command = aimed(PICK_FILE, "Pick a file", &[]);
pub const START_AGENT_COMMAND: Command = aimed(START_AGENT, "Start an agent", &[]);
pub const RUN_CODE_COMMAND: Command = aimed(RUN_CODE, "Run code", &[]);

/// The ask an agent's start begins: the task is the person's to name.
const AGENT_ASK: &str = "Start an agent to ";
/// The turn that starts the chat's Python session, by the kernel's first cell.
const FIRST_CELL: &str =
    "Start this chat's Python session: run print(sys.version) in ipython and say what it printed.";

/// Carries out one of these buttons; `show` brings a panel to the front as this window does.
pub fn carry(
    win: &mut Win,
    tx: &mut Tx,
    command: CommandId,
    show: fn(&mut Win, &mut Tx, PaneKind),
) -> bool {
    match command {
        PICK_FILE => crate::compact::over(win, tx, |win, tx| show(win, tx, PaneKind::Files)),
        START_AGENT => {
            show(win, tx, PaneKind::Chat);
            if let Some(chat) = chat(win) {
                let key = format!("{}-{}", PaneKind::Chat.slug(), chat.0);
                crate::chat::composer::add(win, tx, chat, &key, AGENT_ASK);
            }
        }
        RUN_CODE => {
            if let Some(chat) = chat(win) {
                crate::chat::composer::reply(win, chat, FIRST_CELL);
            }
            show(win, tx, PaneKind::Chat);
        }
        _ => return false,
    }
    true
}

/// The chat pane at home in this window.
pub(crate) fn chat(win: &Win) -> Option<PaneId> {
    let hub = win.hub.try_borrow().ok()?;
    let grid = &hub.model.grid;
    let here = |pane: &&yd_core::grid::windows::Pane| {
        pane.kind == PaneKind::Chat && grid.home_of(pane.id) == Some(win.window)
    };
    grid.panes.iter().find(here).map(|pane| pane.id)
}
