//! The sky's contracts: a seamless loop, readable text over every pixel, a still sky under
//! reduced motion, and no frames asked while it is still.

use std::error::Error;

use rune::{Cx, El, Env, Runtime};
use yd_core::ids::WindowId;
use yd_core::tokens::Tokens;

use crate::theme::wash::colour::{contrast, lin, luminance, rgba};
use crate::theme::wash::derive::{HALO_COVER, TARGETS, file, limit, tiers};
use crate::theme::wash::paint::{LOOP, expose, finish, paint};
use crate::theme::wash::scenes::ALL;
use crate::theme::wash::{backdrop, sky};
use crate::win::{Hub, Win};

type Check = Result<(), Box<dyn Error>>;

/// A phone held upright and a Mac window, at a size the suite can paint quickly.
const SHAPES: [[usize; 2]; 2] = [[78, 169], [160, 100]];

fn decode(byte: u8) -> f32 {
    lin(yd_core::tokens::rgb(byte, byte, byte))[0]
}

/// Dies when any clock turns a fractional number of times a loop: the sky jumps at the seam,
/// once every eight minutes.
#[test]
fn every_sky_ends_its_loop_where_it_began() -> Check {
    for scene in &ALL {
        let [w, h] = SHAPES[0];
        let (first, last) = (paint(scene, 0.0, w, h), paint(scene, LOOP, w, h));
        let jump = first.px.iter().zip(&last.px).map(|(a, b)| {
            let (a, b) = (rgba(*a), rgba(*b));
            [a.r.abs_diff(b.r), a.g.abs_diff(b.g), a.b.abs_diff(b.b)]
                .into_iter()
                .max()
                .unwrap_or(0)
        });
        let jump = jump.max().unwrap_or(0);
        assert!(
            jump <= 1,
            "{}: the loop's end differs from its start by {jump} of 255",
            scene.id
        );
    }
    Ok(())
}

/// Dies when a bright part of a sky, a star or a lit limb, leaves any tier of text under its
/// WCAG target where it crosses it, halo and all, at any time of the loop, in either shape.
#[test]
fn every_tier_of_text_keeps_its_contrast_over_every_pixel_of_the_sky() -> Check {
    for scene in &ALL {
        let tokens = Tokens::themed(&file(scene)).0;
        let tiers = tiers(scene);
        assert_eq!(
            [tokens.fg, tokens.dim, tokens.faint],
            tiers.map(rgba),
            "{}",
            scene.id
        );
        let lums = tiers.map(luminance);
        let base = luminance(lin(scene.palette.base));
        for [w, h] in SHAPES {
            for k in 0..8 {
                let mut raster = paint(scene, k as f32 * LOOP / 8.0, w, h);
                expose(
                    &mut raster,
                    scene.dark,
                    limit(scene),
                    lin(scene.palette.base),
                );
                let bytes = finish(&raster, 0.025, scene.speckle);
                for px in bytes.as_chunks::<4>().0 {
                    let [r, g, b] = [0, 1, 2].map(|i| decode(px.get(i).copied().unwrap_or(0)));
                    let sky = luminance([r, g, b]);
                    let under = sky * (1.0 - HALO_COVER) + HALO_COVER * base;
                    for ((tier, l), target) in lums.iter().enumerate().zip(TARGETS) {
                        let c = contrast(*l, under);
                        assert!(
                            c >= target,
                            "{} text.{}: {c:.2} under {target} at {k}/8",
                            scene.id,
                            tier + 1
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

fn view(win: &Win, cx: &mut Cx<Win>) -> El {
    match win.hub.try_borrow() {
        Ok(hub) => backdrop(&hub, cx, "sky", []).on_window_focus(sky::front),
        Err(_) => rune::el(),
    }
}

fn poll(_: &mut Win, _: f64, tx: &mut rune::Tx) -> bool {
    sky::tick(tx);
    false
}

fn window(still: bool) -> Result<Runtime<Win>, Box<dyn Error>> {
    let hub = Hub::new(&[], Vec::new());
    hub.try_borrow_mut()?.model.tokens = Tokens::themed(&file(&ALL[1])).0;
    let mut rt = Runtime::new(
        Win::new(hub, WindowId(0)),
        view,
        (390.0, 844.0),
        Env::new(true, 1.0),
    );
    rt.set_system_reduced_motion(still);
    rt.poll = Some(poll);
    for _ in 0..4 {
        rt.frame(0.016);
    }
    Ok(rt)
}

/// Dies when a still sky asks for frames: under reduced motion, or settled, the sky must cost
/// nothing after its one paint.
#[test]
fn a_still_sky_asks_for_no_frames_and_a_moving_one_does() -> Check {
    let still = window(true)?;
    assert_eq!(still.wake_deadline(), None, "a still sky asked for a frame");
    sky::clear();
    let mut moving = window(false)?;
    moving.window_focus(true);
    moving.frame(0.016);
    assert!(
        moving.wake_deadline().is_some(),
        "a moving sky asked for no frame"
    );
    Ok(())
}

/// Dies when reduced motion lets the sky drift: a still sky holds its first pose however long
/// the clock runs.
#[test]
fn reduced_motion_holds_the_skys_first_pose() -> Check {
    let mut rt = window(true)?;
    for _ in 0..40 {
        rt.frame(0.25);
    }
    assert_eq!(sky::shown_at(), Some(0.0), "a still sky moved on");
    Ok(())
}

/// Dies when a sky goes on being painted behind another app's window, or jumps when its own
/// comes back to the front.
#[test]
fn a_sky_rests_while_no_window_is_in_front_and_goes_on_from_there() -> Check {
    let mut rt = window(false)?;
    assert_eq!(rt.wake_deadline(), None, "it moved before any was in front");
    rt.window_focus(true);
    for _ in 0..8 {
        rt.frame(0.25);
    }
    rt.window_focus(false);
    rt.frame(0.25);
    let left = sky::shown_at().ok_or("no sky")?;
    assert!(left > 1.0, "a sky in front stood still");
    for _ in 0..40 {
        rt.frame(0.25);
    }
    assert_eq!(
        sky::shown_at(),
        Some(left),
        "it moved on behind another app"
    );
    assert_eq!(rt.wake_deadline(), None, "a resting sky asked for a frame");
    rt.window_focus(true);
    rt.frame(0.25);
    let back = sky::shown_at().ok_or("no sky")?;
    assert!(
        back > left && back - left < 1.0,
        "it jumped from {left} to {back}"
    );
    let mut pick = |theme: usize| {
        rt.update(move |win, _| {
            if let Ok(mut hub) = win.hub.try_borrow_mut() {
                hub.model.tokens = match theme {
                    0 => Tokens::default(),
                    n => Tokens::themed(&file(&ALL[n])).0,
                };
            }
        });
        for _ in 0..8 {
            rt.frame(0.25);
        }
    };
    pick(0);
    assert_eq!(sky::shown_at(), None, "a theme with no sky kept one");
    pick(1);
    let again = sky::shown_at().ok_or("no sky")?;
    assert!(again > 1.0, "a sky picked again stood still");
    Ok(())
}
