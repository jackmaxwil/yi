//! The orb's pacing: what one frame may move, and when it stops asking for frames.

use std::error::Error;
use std::time::{Duration, Instant};

use rune::{Env, Runtime};
use yd_core::ids::WindowId;
use yd_core::tokens::Tokens;
use yd_ui::pane::{PaneCx, PaneDef, SCENE_PANE};
use yd_ui::win::{Hub, Win};
use yi_orb::OrbState;

use super::{FRAME, Lit};

const THINKING: Option<OrbState> = Some(OrbState::Thinking);

/// Dies when a frame after a five-second repaint gap jumps the loop by the gap, not one frame.
#[test]
fn a_frame_after_a_long_gap_moves_one_frame() {
    let tokens = Tokens::default();
    let (mut late, mut paced) = (Lit::new(THINKING, &tokens), Lit::new(THINKING, &tokens));
    late.step(THINKING, 10.0, &tokens);
    late.step(THINKING, 15.0, &tokens);
    paced.step(THINKING, 10.0, &tokens);
    paced.step(THINKING, 10.0 + FRAME, &tokens);
    assert!(
        late.shape() == paced.shape(),
        "the gap moved the orb more than a frame"
    );
}

/// Dies when the still mark keeps the display redrawing, or a turn's end leaves it looping.
#[test]
fn the_orb_stops_asking_for_frames_once_it_rests() -> Result<(), Box<dyn Error>> {
    let tokens = Tokens::default();
    let mut idle = Lit::new(None, &tokens);
    assert!(
        !idle.step(None, 0.0, &tokens),
        "the resting mark asked for a frame"
    );
    let mut lit = Lit::new(THINKING, &tokens);
    assert!(
        lit.step(THINKING, 0.0, &tokens),
        "a looping state asked for no frame"
    );
    // The morph waits on its pairing, solved on a thread of its own: the deadline is wall time.
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut now = 0.0;
    while lit.step(None, now, &tokens) {
        now += FRAME;
        if Instant::now() > deadline {
            return Err(format!("the orb still moved {now:.1} s of frames after its turn").into());
        }
    }
    assert!(
        lit.shape() == idle.shape(),
        "the orb came to rest on something but the mark"
    );
    Ok(())
}

/// Dies when a theme change leaves the resting mark in the old theme's ink, since nothing steps it.
#[test]
fn a_theme_change_repaints_the_resting_mark() {
    let tokens = Tokens::default();
    let mut lit = Lit::new(None, &tokens);
    let before = lit.shape();
    let light = Tokens {
        fg: yd_core::tokens::rgb(0x20, 0x22, 0x28),
        window: yd_core::tokens::rgb(0xf6, 0xf6, 0xf4),
        ..Tokens::default()
    };
    lit.retone(None, &light);
    assert!(lit.shape() != before, "the mark kept the old theme's ink");
}

fn root(win: &Win, cx: &mut rune::Cx<Win>) -> rune::El {
    let Ok(hub) = win.hub.try_borrow() else {
        return rune::col();
    };
    let pane = PaneCx {
        hub: &hub,
        pane: SCENE_PANE,
        focused: true,
        edits: Some(&win.edits),
    };
    (crate::chat::DEF.view)(&pane, cx)
}

/// Dies when the orb scrolls with the transcript, or slips under the card it should ride on.
#[test]
fn the_orb_rides_on_the_card_over_the_composer_outside_the_transcript() -> Result<(), Box<dyn Error>>
{
    static DEFS: [&PaneDef; 1] = [&crate::chat::DEF];
    let hub = Hub::new(&DEFS, Vec::new());
    crate::chat::pane::scenes::asked(&mut *hub.try_borrow_mut()?);
    let win = Win::new(hub, WindowId(0));
    let mut rt = Runtime::new(win, root, (390.0, 844.0), Env::new(true, 1.0));
    for _ in 0..4 {
        rt.frame(0.016);
    }
    let all = rt.elements();
    let rect = |key: &str| {
        let live = all.iter().filter(|e| !e.exiting);
        let hit = live.into_iter().find(|e| e.key.as_deref() == Some(key));
        hit.map(|e| e.rect)
            .ok_or_else(|| format!("no element keyed {key}"))
    };
    let (orb, card) = (rect("chat-0.orb")?, rect("chat-0.question")?);
    let talk = rect("chat-0.conversation")?;
    assert!(
        orb[1] >= talk[1] + talk[3],
        "the orb is inside the scrolling transcript"
    );
    assert!(
        orb[1] + orb[3] <= card[1],
        "the orb is not above the question card"
    );
    Ok(())
}
