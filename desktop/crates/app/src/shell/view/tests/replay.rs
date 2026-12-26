//! No session opens a panel: each recorded one, replayed through the reducer into a window
//! that starts with the chat alone, ends with the chat alone, child agents, pictures and all.

use yd_core::pane::PaneKind;

use super::ipython::window;
use super::*;

macro_rules! recorded {
    ($name:literal) => {
        include_str!(concat!("../../../../../../fixtures/wire/", $name, ".jsonl"))
    };
}

const RECORDED: [(&str, &str); 6] = [
    ("turn", recorded!("turn")),
    ("approval-allow", recorded!("approval-allow")),
    ("tools-turn", recorded!("tools-turn")),
    ("child-turn", recorded!("child-turn")),
    ("child-ask", recorded!("child-ask")),
    ("kernel-cells", recorded!("kernel-cells")),
];

#[test]
fn a_recorded_session_opens_no_panel() -> Check {
    for (name, recording) in RECORDED {
        let runtime = window(recording, usize::MAX)?;
        let hub = runtime.state.hub.try_borrow()?;
        let grid = &hub.model.grid;
        let layout = &grid.window(root::MAIN).ok_or("no window")?.layout;
        let held = grid.panes.iter().filter(|pane| layout.holds(pane.id));
        let held: Vec<PaneKind> = held.map(|pane| pane.kind).collect();
        assert_eq!(held, [PaneKind::Chat], "{name}");
    }
    Ok(())
}
