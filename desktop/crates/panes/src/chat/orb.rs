//! The TUI's thought-orb pinned on the composer: [`yi_orb::Orb`]'s frames painted as discs in
//! Rune's own vector drawing, one orb a window, stepped by the window's poll.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use rune::{Color, Cx, El, LiveShape, Shape, Tx, canvas, canvas_live, col, row, text};
use yd_core::ids::{PaneId, WindowId};
use yd_core::reduce::threads::Thread;
use yd_core::tokens::Tokens;
use yd_ui::grid_view::view::narrow;
use yd_ui::pane::SCENE_PANE;
use yd_ui::theme::look::{BODY, META, colour};
use yd_ui::win::{Hub, Win};
use yi_orb::{Orb, OrbFrame, OrbState};

use crate::chat::messages::took;
use crate::chat::pane::View;

#[cfg(test)]
mod tests;

/// Points on a side of the orb while a turn runs: three body lines, beside one line of words.
pub const SIDE: f32 = 48.0;
/// Incident: at 22 points in the dots' depth shading the resting mark read as a stray grey
/// label, smaller than the reply text; it is the orb's name, so it is drawn larger and heavier.
const REST: f32 = 36.0;
/// How much wider the mark's dots are drawn than the moving orb's; its pose is in full ink.
const BOLD: f32 = 1.6;
/// The engine's canvas, in its own units.
const CANVAS: f32 = 64.0;
/// Incident: a surface that stops repainting hands its next frame an unbounded gap, and one
/// unclamped step consumed a whole animation; a step here is at most one frame.
pub(crate) const FRAME: f64 = 1.0 / 60.0;

/// One window's orb: what it shows, the shape its canvases follow, and when it last stepped.
pub(crate) struct Lit {
    orb: Orb,
    shape: LiveShape,
    at: Option<f64>,
    /// Reduced motion: the state's entry pose, held.
    still: bool,
    /// The chat it was last pinned in: out of sight, its orb holds its pose.
    pane: PaneId,
    /// The ink and the ground the shape was painted in, so a theme change repaints a still orb.
    tone: Tone,
}

type Tone = [Color; 2];

fn tone(tokens: &Tokens) -> Tone {
    [colour(tokens.fg), colour(tokens.window)]
}

thread_local! {
    // ponytail: a closed window's entry stays; its poll no longer runs, so it never wakes.
    static LIT: RefCell<HashMap<WindowId, Lit>> = RefCell::default();
    // The resting mark by side and weight, for the theme on show only.
    static MARKS: RefCell<Vec<([u32; 2], Tone, LiveShape)>> = RefCell::default();
}

impl Lit {
    pub(crate) fn new(want: Option<OrbState>, tokens: &Tokens) -> Self {
        let mut orb = Orb::showing(want);
        let tone = tone(tokens);
        let shape = LiveShape::new(paint(&orb.frame(Duration::ZERO, want), tone, SIDE, 1.0));
        Self {
            orb,
            shape,
            at: None,
            still: false,
            pane: SCENE_PANE,
            tone,
        }
    }

    /// One frame toward `want` at the clock's `now`; true while the orb still moves and owes
    /// the next frame. At rest nothing is painted and nothing wakes.
    pub(crate) fn step(&mut self, want: Option<OrbState>, now: f64, tokens: &Tokens) -> bool {
        if self.still {
            let shown = want.map_or(self.orb.at_rest(None), |state| self.orb.holding(state));
            if shown {
                return false;
            }
            self.orb = Orb::showing(want);
            self.at = None;
            self.shape.set(paint(
                &self.orb.frame(Duration::ZERO, want),
                tone(tokens),
                SIDE,
                1.0,
            ));
            return false;
        }
        if self.orb.at_rest(want) {
            self.at = None;
            return false;
        }
        let gap = self.at.map_or(0.0, |at| (now - at).clamp(0.0, FRAME));
        self.at = Some(now);
        let dt = Duration::try_from_secs_f64(gap).unwrap_or_default();
        self.tone = tone(tokens);
        self.shape
            .set(paint(&self.orb.frame(dt, want), self.tone, SIDE, 1.0));
        true
    }

    /// Paints the frame on show again in a theme's new colours; a still orb steps no frame.
    pub(crate) fn retone(&mut self, want: Option<OrbState>, tokens: &Tokens) {
        if self.tone != tone(tokens) {
            self.tone = tone(tokens);
            let frame = self.orb.frame(Duration::ZERO, want);
            self.shape.set(paint(&frame, self.tone, SIDE, 1.0));
        }
    }

    #[cfg(test)]
    pub(crate) fn shape(&self) -> Shape {
        self.shape.get()
    }
}

/// Discs in z order, each drawn between the ground and the ink by its depth, as the kitty
/// painter does over a terminal's ground.
fn paint(frame: &OrbFrame, [ink, ground]: Tone, side: f32, weight: f32) -> Shape {
    let k = side / CANVAS;
    let dots = frame.dots.iter();
    dots.fold(Shape::with_capacity(frame.dots.len()), |shape, dot| {
        let lit = (1.0 - dot.white.clamp(0.0, 1.0)) as f32;
        let mix = |g: f32, i: f32| g + (i - g) * lit;
        let colour = Color {
            r: mix(ground.r, ink.r),
            g: mix(ground.g, ink.g),
            b: mix(ground.b, ink.b),
            a: dot.a.clamp(0.0, 1.0) as f32,
        };
        let (x, y, r) = (
            dot.x as f32 * k,
            dot.y as f32 * k,
            dot.r as f32 * k * weight,
        );
        shape.rounded_rect([x - r, y - r, 2.0 * r, 2.0 * r], r, colour)
    })
}

/// Whether the orb has its place over the composer. Incident: on a phone the keyboard, an approval
/// card, the orb and the composer took every point of the transcript; the keyboard sends it away.
pub fn up(hub: &Hub, pane: PaneId, cx: &Cx<Win>) -> bool {
    let window = hub.model.grid.window_of(pane).unwrap_or(WindowId(0));
    let posed = narrow::of(hub, window).and_then(|one| one.insets);
    posed.map_or_else(|| cx.keyboard_inset(), |(_, keyboard)| keyboard) <= 0.0
}

/// The orb on the composer's top edge, above any card or line there, with what the agent is at;
/// in the collapsed view, whose lines carry no clock, for how long too.
pub fn pinned(hub: &Hub, key: &str, (pane, thread): (PaneId, &Thread), cx: &Cx<Win>) -> Option<El> {
    let window = hub.model.grid.window_of(pane).unwrap_or(WindowId(0));
    if !up(hub, pane, cx) {
        LIT.with(|windows| windows.try_borrow_mut().map(|mut w| w.remove(&window)).ok());
        return None;
    }
    let still = cx.is_reduced_motion();
    let tokens = &hub.model.tokens;
    let want = thread.orb(&hub.model.wire);
    let (shape, resting) = LIT.with(|windows| {
        let mut windows = windows.try_borrow_mut().ok()?;
        let lit = windows
            .entry(window)
            .or_insert_with(|| Lit::new(want, tokens));
        (lit.still, lit.pane) = (still, pane);
        lit.retone(want, tokens);
        Some((lit.shape.clone(), lit.orb.at_rest(want)))
    })?;
    let row = row()
        .key(format!("{key}.orb"))
        .w_full()
        .gap(10.0)
        .center_y();
    if resting {
        return Some(row.child(mark(tokens, REST, BOLD)));
    }
    let row = row.child(round(canvas_live(&shape), SIDE));
    let ink = colour(tokens.fg);
    let folded = View::of(hub) == View::Collapsed;
    // The chat's lines say which tool; beside them the orb would say it twice.
    let word = want.map(|state| match state {
        OrbState::Reading
        | OrbState::Searching
        | OrbState::Browsing
        | OrbState::Editing
        | OrbState::Executing
        | OrbState::Computing
            if folded =>
        {
            OrbState::Working.label()
        }
        _ => state.label(),
    });
    let word = word.map(|word| text(word).font(BODY).color(ink));
    let began = thread.transcript.messages.iter().rfind(|m| m.opens_turn());
    let began = began.filter(|_| folded);
    let ran = began.map(|asked| hub.model.now.0.saturating_sub(asked.at.0));
    let ran = ran.filter(|ran| *ran >= 1_000);
    let ran = ran.map(|ran| text(took(ran)).font(META).color(colour(tokens.faint)));
    Some(row.child(col().grow(1.0).min_w(0.0).children(word).children(ran)))
}

/// Incident: Rune rounds a shape's edges to whole pixels, so dots a pixel or two wide were drawn
/// as hard squares on the pixel grid and the orb looked like a small picture blown up.
fn round(orb: El, side: f32) -> El {
    orb.size(side, side).pixel_snap(false)
}

/// The `Yi` mark at rest, `side` points square with its dots `weight` times wide, painted
/// once a size, weight and theme.
pub fn mark(tokens: &Tokens, side: f32, weight: f32) -> El {
    let tone = tone(tokens);
    let at = [side.to_bits(), weight.to_bits()];
    let shape = MARKS.with(|marks| {
        let mut marks = marks.try_borrow_mut().ok()?;
        marks.retain(|(_, kept, _)| *kept == tone);
        let kept = marks.iter().find(|(drawn, _, _)| *drawn == at);
        let shape = kept.map(|(_, _, shape)| shape.clone()).unwrap_or_else(|| {
            let frame = Orb::default().frame(Duration::ZERO, None);
            let shape = LiveShape::new(paint(&frame, tone, side, weight));
            marks.push((at, tone, shape.clone()));
            shape
        });
        Some(shape)
    });
    let mark = match shape {
        Some(shape) => canvas_live(&shape),
        None => canvas(paint(
            &Orb::default().frame(Duration::ZERO, None),
            tone,
            side,
            weight,
        )),
    };
    round(mark, side)
}

/// Steps the orb of the window's shown thread one frame and asks for the next while it moves.
/// A live-only change, but for the frame it comes to rest: the view then swaps in the mark.
pub fn tick(win: &mut Win, tx: &mut Tx) -> bool {
    let Ok(hub) = win.hub.try_borrow() else {
        return false;
    };
    let window = win.window;
    let fresh = yd_ui::shown::fresh(&hub, window);
    let thread = yd_ui::shown::thread(&hub, window).filter(|_| !fresh);
    let want = thread.and_then(|thread| thread.orb(&hub.model.wire));
    let (moving, settled) = LIT
        .with(|windows| {
            let mut windows = windows.try_borrow_mut().ok()?;
            let lit = windows.get_mut(&window)?;
            if !yd_ui::shown::seen(&hub, window) || !yd_ui::shown::in_sight(&hub, lit.pane) {
                return None;
            }
            let was = lit.at.is_some();
            let moving = lit.step(want, tx.t(), &hub.model.tokens);
            Some((moving, was && !moving))
        })
        .unwrap_or_default();
    if moving {
        tx.wake_after(Duration::ZERO);
    }
    settled
}
