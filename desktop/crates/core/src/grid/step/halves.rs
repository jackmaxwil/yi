//! The chat keeps half its window as panes open beside it, until the person drags it smaller.

use crate::grid::layout::{Axis, ChatSide, Line, Size};
use crate::grid::place::probe::{Check, find};
use crate::grid::windows::{Frame, Windows};
use crate::ids::ThreadId;
use crate::model::Model;
use crate::pane::PaneKind::{self, Agents, Changes, Chat, Code, Files, Terminal, Web};

use super::GridMsg;
use super::tests::{MAIN, change, pane, record};

const WIDE: Size = Size {
    w: 1786.0,
    h: 1100.0,
};

/// The grid a Mac kept after weeks of use: a resting Report above a drawn Changes and Web, all
/// a layout's, and the chat's column left a quarter of the window.
const LOPSIDED: &str = r#"{"chat":"left","panes":[
    {"id":4,"kind":"web","seated":true},{"id":6,"kind":"report","seated":true},
    {"id":8,"kind":"chat","seated":true},{"id":9,"kind":"changes","seated":true}],
    "windows":[{"id":0,"layout":{"cols":[{"px":327.57562},{"px":106.05734}],
    "rows":[{"px":139.65172},{"px":117.40641},{"fr":0.61792755}],
    "areas":[[9,[1,1,3,2]],[6,[3,1,4,2]],[8,[1,2,4,3]]],
    "away":[{"pane":6,"beside":[[8,"left"]],"resting":true}],"stacks":[[4,9]]}}],"have":[[0,"a",["chat","changes"]]]}"#;

fn tell(model: &mut Model, thread: &str) {
    let (window, kinds) = (MAIN, PaneKind::ALL.to_vec());
    let thread = Some(ThreadId::new(thread));
    let told = GridMsg::Have {
        window,
        kinds,
        thread,
    };
    change(model, told);
}

fn open(model: &mut Model, kind: PaneKind) {
    change(model, GridMsg::Open { window: MAIN, kind });
}

/// The share of the window the chat is drawn at, across and down.
fn share(model: &Model) -> Result<(f32, f32), String> {
    let at = find(&model.grid.place(MAIN, WIDE), pane(model, Chat)?)?;
    Ok((at.w / WIDE.w, at.h / WIDE.h))
}

fn blank(side: ChatSide) -> Model {
    let mut model = record();
    model.grid.side = side;
    let (window, saved) = (MAIN, "chat");
    change(&mut model, GridMsg::Show { window, saved });
    let frame = Frame {
        x: 0.0,
        y: 0.0,
        w: WIDE.w,
        h: WIDE.h,
    };
    change(&mut model, GridMsg::Moved { window, frame });
    tell(&mut model, "a");
    model
}

/// Dies with a chat a third of its window: each place that opens cut the largest pane, or an
/// edge of the grid, and the chat paid. Dies with it pushed to the other side too.
#[test]
fn the_chat_keeps_half_the_window_whatever_opens_beside_it() -> Check {
    for side in [ChatSide::Left, ChatSide::Right] {
        for kinds in [
            [Code, Files, Terminal, Agents],
            [Terminal, Files, Changes, Web],
            [Files, Agents, Terminal, Code],
        ] {
            let mut model = blank(side);
            for kind in kinds {
                open(&mut model, kind);
                let (across, down) = share(&model)?;
                let roomy = across >= 0.499 && down >= 0.499;
                assert!(roomy, "{kind:?} of {kinds:?}: {across} by {down}");
                let at = find(&model.grid.place(MAIN, WIDE), pane(&model, Chat)?)?;
                let edge = match side {
                    ChatSide::Left => at.x,
                    ChatSide::Right => WIDE.w - at.x - at.w,
                };
                assert!(
                    edge.abs() < 0.5,
                    "{kind:?} moved the chat {edge} off its side"
                );
            }
        }
    }
    Ok(())
}

/// Dies with the chat at a quarter of the window: a pane back in its slot took the room it had.
#[test]
fn a_pane_opened_in_a_lopsided_grid_leaves_the_chat_half() -> Check {
    let mut model = record();
    model.grid = serde_json::from_str::<Windows>(LOPSIDED)?;
    tell(&mut model, "a");
    assert_eq!(share(&model)?, (1.0, 1.0), "the chat alone");
    open(&mut model, Changes);
    let (across, down) = share(&model)?;
    assert!((across - 0.5).abs() < 0.002, "{across}");
    assert!((down - 1.0).abs() < 0.002, "{down}");
    Ok(())
}

/// A chat dragged smaller is as the person left it: a tab opened beside it, another session and
/// the way back move no line.
#[test]
fn a_chat_dragged_smaller_stays_as_it_was_left() -> Check {
    let mut model = blank(ChatSide::Left);
    open(&mut model, Code);
    let line = Line {
        axis: Axis::Cols,
        after: 0,
    };
    let drag = GridMsg::Resize {
        window: MAIN,
        line,
        to: 500.0,
        size: WIDE,
    };
    change(&mut model, drag);
    let was = share(&model)?;
    assert!(was.0 < 0.3, "{was:?}");
    open(&mut model, Changes);
    assert_eq!(share(&model)?, was, "a tab takes no room");
    tell(&mut model, "b");
    assert_eq!(share(&model)?, (1.0, 1.0));
    tell(&mut model, "a");
    assert_eq!(share(&model)?, was);
    Ok(())
}
