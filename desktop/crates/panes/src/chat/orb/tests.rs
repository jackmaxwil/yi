//! The orb's pacing: what one frame may move, and when it stops asking for frames.

use std::error::Error;
use std::time::{Duration, Instant};

use yd_core::tokens::Tokens;
use yi_orb::OrbState;

use super::{FRAME, Lit, SIDE};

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

/// Dies when a theme change leaves a still orb in the old theme's ink, since nothing steps it.
#[test]
fn a_theme_change_repaints_a_still_orb() {
    let tokens = Tokens::default();
    let mut lit = Lit::new(THINKING, &tokens);
    let before = lit.shape();
    let light = Tokens {
        fg: yd_core::tokens::rgb(0x20, 0x22, 0x28),
        window: yd_core::tokens::rgb(0xf6, 0xf6, 0xf4),
        ..Tokens::default()
    };
    lit.retone(THINKING, &light);
    assert!(lit.shape() != before, "the orb kept the old theme's ink");
}

/// Dies when the resting mark a window and New chat draw keeps the old theme's ink.
#[test]
fn a_theme_change_repaints_the_mark_new_chat_draws() {
    let painted = |tokens: &Tokens| {
        super::mark(tokens, super::REST, super::BOLD);
        super::MARKS.with(|marks| marks.borrow().first().map(|(_, _, shape)| shape.get()))
    };
    let dark = painted(&Tokens::default());
    let light = painted(&Tokens {
        fg: yd_core::tokens::rgb(0x20, 0x22, 0x28),
        window: yd_core::tokens::rgb(0xf6, 0xf6, 0xf4),
        ..Tokens::default()
    });
    assert!(
        dark.is_some() && dark != light,
        "the mark kept the old theme's ink"
    );
}

/// Dies when reduced motion freezes the pose while the state word beside it changes, or
/// repaints a pose whose state has not changed.
#[test]
fn a_still_orb_takes_each_new_state_pose_and_holds_it() {
    let tokens = Tokens::default();
    let mut lit = Lit::new(THINKING, &tokens);
    lit.still = true;
    let thinking = lit.shape();
    assert!(
        !lit.step(THINKING, 0.0, &tokens),
        "a still orb asked for a frame"
    );
    assert!(
        lit.shape() == thinking,
        "a still orb repainted a state it already showed"
    );
    let composing = Some(OrbState::Composing);
    assert!(
        !lit.step(composing, 1.0, &tokens),
        "a still orb asked for a frame"
    );
    assert!(
        lit.shape() != thinking,
        "a still orb kept the old state's pose"
    );
    assert!(
        lit.shape() == Lit::new(composing, &tokens).shape(),
        "a still orb drew no entry pose"
    );
}

/// Dies when the orb scrolls with the transcript, or slips under the card it should ride on.
#[test]
fn the_orb_rides_on_the_card_over_the_composer_outside_the_transcript() -> Result<(), Box<dyn Error>>
{
    let rt = crate::chat::pane::tests::draw(crate::chat::pane::scenes::asked, (390.0, 844.0))?;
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

fn ticked(win: &mut yd_ui::win::Win, _: f64, tx: &mut rune::Tx) -> bool {
    super::tick(win, tx)
}

/// Dies when the window's poll stops asking for the next frame while the orb moves, which
/// froze the orb after its first frame, or keeps asking once it rests.
#[test]
fn the_poll_asks_for_frames_only_while_the_orb_moves() -> Result<(), Box<dyn Error>> {
    use crate::chat::pane::{scenes, tests::draw};
    // One window's orb lives on this thread, so the resting run goes first.
    let mut resting = draw(scenes::tools, (390.0, 844.0))?;
    resting.poll = Some(ticked);
    resting.frame(0.016);
    resting.frame(0.016);
    assert_eq!(
        resting.wake_deadline(),
        None,
        "the resting mark asked for a frame"
    );
    let mut moving = draw(scenes::planning, (390.0, 844.0))?;
    moving.poll = Some(ticked);
    moving.frame(0.016);
    moving.frame(0.016);
    assert!(
        moving.wake_deadline().is_some(),
        "a running orb asked for no frame"
    );
    Ok(())
}

/// Dies with a covered window asking for sixty frames a second for as long as a turn runs.
#[test]
fn the_orb_holds_its_pose_while_no_one_can_see_the_window() -> Result<(), Box<dyn Error>> {
    use crate::chat::pane::{scenes, tests::draw};
    fn polled(win: &mut yd_ui::win::Win, _: f64, tx: &mut rune::Tx) -> bool {
        yd_ui::shown::look(win, tx.window_visible());
        super::tick(win, tx)
    }
    let mut runtime = draw(scenes::planning, (390.0, 844.0))?;
    runtime.poll = Some(polled);
    runtime.frame(0.016);
    runtime.set_live_visible(false);
    runtime.frame(0.016);
    runtime.frame(0.016);
    assert_eq!(
        runtime.wake_deadline(),
        None,
        "a hidden orb asked for a frame"
    );
    runtime.set_live_visible(true);
    runtime.frame(0.016);
    assert!(runtime.wake_deadline().is_some(), "the orb did not go on");
    Ok(())
}

/// Dies when the orb's dots are rounded to whole pixels, which draws them as squares and slabs.
#[test]
fn the_orbs_dots_are_drawn_round() -> Result<(), Box<dyn Error>> {
    use crate::chat::pane::{scenes, tests::draw};
    for (name, scene) in [
        ("moving", scenes::planning as fn(&mut _)),
        ("resting", scenes::tools),
    ] {
        let rt = draw(scene, (390.0, 844.0))?;
        let all = rt.elements();
        let row = all.iter().find(|e| e.key.as_deref() == Some("chat-0.orb"));
        let [x, y, _, h] = row.ok_or("no orb")?.rect;
        let within = |r: &[f32; 4]| r[0] >= x && r[0] < x + SIDE && r[1] >= y && r[1] < y + h;
        let drawn = rt.instances().iter().map(|each| each.rect);
        let dots: Vec<[f32; 4]> = drawn.filter(|r| r[2] < 4.0 && within(r)).collect();
        assert!(dots.len() > 100, "{name}: {} dots drawn", dots.len());
        let odd = dots.iter().filter(|r| (r[2] - r[3]).abs() > 0.01).count();
        assert_eq!(odd, 0, "{name}: {odd} of {} dots are not round", dots.len());
    }
    Ok(())
}
