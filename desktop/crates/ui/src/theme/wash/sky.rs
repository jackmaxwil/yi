//! A scene theme's sky as one picture every window shows: painted off the UI thread a few
//! times a second while it moves, once and held under reduced motion.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::time::Duration;

use rune::{El, Pixels, SurfaceFit, Tx, el};

use crate::theme::wash::colour::lin;
use crate::theme::wash::derive::limit;
use crate::theme::wash::paint::{LOOP, expose, finish, paint};
use crate::theme::wash::scene::Scene;
use crate::win::Win;
use yd_core::ids::WindowId;

/// How often a moving sky is painted: about four times a second, gentle on a battery. Its
/// fastest part, a lit limb, moves under 3 points a second, so a step is under a point.
pub const STEP: f64 = 0.25;
/// The most pixels a sky is painted at; the picture is drawn larger, soft as it is.
const PIXELS: f32 = 340_000.0;
/// Grain, as a share of each pixel's light.
const GRAIN: f32 = 0.025;

/// What a paint is asked for.
#[derive(Clone, Copy)]
struct Shot {
    scene: &'static Scene,
    size: [usize; 2],
    t: f32,
}

#[derive(Default)]
struct Sky {
    pixels: Pixels,
    shown: Option<Shot>,
    /// Reduced motion as the last view saw it: the sky holds its first pose.
    still: bool,
    /// The windows in front, each by its own word: with none, the sky rests where it is.
    front: BTreeSet<WindowId>,
    /// The clock when the last moving paint was asked.
    asked: Option<f64>,
    worker: Option<SyncSender<Shot>>,
}

thread_local! {
    // ponytail: one sky for every window; a second window of another size crops the same one.
    static SKY: RefCell<Sky> = RefCell::default();
}

/// Painted bytes for `shot`: the scene, its exposure, then grain and dither.
fn develop(shot: Shot) -> (u32, u32, Vec<u8>) {
    let [w, h] = shot.size;
    let scene = shot.scene;
    let mut raster = paint(scene, shot.t, w, h);
    expose(
        &mut raster,
        scene.dark,
        limit(scene),
        lin(scene.palette.base),
    );
    let bytes = finish(&raster, GRAIN, scene.speckle);
    (w as u32, h as u32, bytes)
}

/// The raster for a window of `size` points: its shape, at most [`PIXELS`].
fn raster(size: [f32; 2]) -> [usize; 2] {
    let [w, h] = size.map(|v| v.max(1.0));
    let k = (PIXELS / (w * h)).sqrt().min(1.0);
    [
        (w * k).round().max(1.0) as usize,
        (h * k).round().max(1.0) as usize,
    ]
}

/// The sky of `scene` for a window of `size` points. A new scene is painted here at once; a
/// new size waits for the next paint and stretches the one on show till then.
pub fn layer(scene: &'static Scene, size: [f32; 2], still: bool) -> El {
    let pixels = SKY.with(|sky| {
        let mut sky = sky.try_borrow_mut().ok()?;
        sky.still = still;
        let fresh = sky.shown.is_none_or(|shown| shown.scene.id != scene.id);
        let size = raster(size);
        if fresh {
            let shot = Shot {
                scene,
                size,
                t: 0.0,
            };
            let (w, h, bytes) = develop(shot);
            sky.pixels.set(w, h, bytes);
            sky.shown = Some(shot);
            sky.asked = None;
        } else if let Some(shown) = sky.shown.as_mut() {
            shown.size = size;
        }
        Some(sky.pixels.clone())
    });
    let layer = el().absolute(0.0, 0.0).size(size[0], size[1]);
    match pixels {
        Some(pixels) => layer.pixels_fit(&pixels, SurfaceFit::Fill),
        None => layer,
    }
}

/// Hears a window come to the front or leave it, from its root: a sky behind another app rests.
pub fn front(win: &mut Win, on: bool, tx: &mut Tx) {
    let window = win.window;
    SKY.with(|sky| {
        let Ok(mut sky) = sky.try_borrow_mut() else {
            return;
        };
        let front = &mut sky.front;
        if on {
            front.insert(window);
        } else {
            front.remove(&window);
        }
    });
    if on {
        tick(tx);
    }
}

/// Paints `shot` on the worker, started the first time; a worker still busy skips this one.
fn ask(sky: &mut Sky, shot: Shot) {
    if sky.worker.is_none() {
        let (send, take) = sync_channel::<Shot>(1);
        let pixels = sky.pixels.clone();
        let started = std::thread::Builder::new()
            .name("yd-sky".to_owned())
            .spawn(move || {
                for shot in take {
                    let (w, h, bytes) = develop(shot);
                    pixels.set(w, h, bytes);
                }
            });
        sky.worker = started.ok().map(|_| send);
    }
    let sent = match &sky.worker {
        Some(worker) => match worker.try_send(shot) {
            Ok(()) | Err(TrySendError::Full(_)) => true,
            Err(TrySendError::Disconnected(_)) => false,
        },
        None => false,
    };
    if !sent {
        sky.worker = None;
        let (w, h, bytes) = develop(shot);
        sky.pixels.set(w, h, bytes);
    }
}

/// Moves the sky on: asks the next paint when one is due and wakes for the one after. A still
/// sky, or none, asks nothing and never wakes.
pub fn tick(tx: &mut Tx) {
    let now = tx.t();
    let wait = SKY.with(|sky| {
        let mut sky = sky.try_borrow_mut().ok()?;
        let shown = sky.shown?;
        if sky.still {
            if shown.t != 0.0 {
                let shot = Shot { t: 0.0, ..shown };
                sky.shown = Some(shot);
                ask(&mut sky, shot);
            }
            sky.asked = None;
            return None;
        }
        if sky.front.is_empty() {
            return None;
        }
        let since = sky.asked.map_or(STEP, |asked| now - asked);
        if since < STEP {
            return Some(STEP - since);
        }
        let shot = Shot {
            // On from the last pose, so a sky that rested does not jump to where it would be.
            t: (shown.t + since.min(2.0 * STEP) as f32) % LOOP,
            ..shown
        };
        sky.shown = Some(shot);
        sky.asked = Some(now);
        ask(&mut sky, shot);
        Some(STEP)
    });
    if let Some(wait) = wait.and_then(|wait| Duration::try_from_secs_f64(wait.max(0.0)).ok()) {
        tx.wake_after(wait);
    }
}

/// Forgets the sky once no window shows one, so its worker and picture go.
pub fn clear() {
    SKY.with(|sky| {
        if let Ok(mut sky) = sky.try_borrow_mut()
            && sky.shown.is_some()
        {
            // The windows in front stay so: one says it only when that changes.
            let front = std::mem::take(&mut sky.front);
            *sky = Sky {
                front,
                ..Sky::default()
            };
        }
    });
}

/// The loop time of the sky last asked for, if one is shown.
#[cfg(test)]
pub fn shown_at() -> Option<f32> {
    SKY.with(|sky| sky.try_borrow().ok()?.shown.map(|shown| shown.t))
}
