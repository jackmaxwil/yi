//! The wash every window paints under its glass: Desktop's and the phone's one gradient, or
//! a theme's sky scene.

mod colour;
pub mod derive;
mod paint;
pub mod scene;
pub mod scenes;
pub mod sky;
#[cfg(test)]
mod tests;

use rune::{Cx, El, TextShadow, col, el};
use yd_core::tokens::{ThemeValue, Tokens};

use crate::theme::look::colour;
use crate::theme::scale::{
    Ink, WASH, WASH_BASE, WASH_BLUE, WASH_EDGE, WASH_FROM, WASH_GLOW, WASH_MIDDLE, WASH_TEAL,
    WASH_TO, WASH_VIOLET, WASH_WINE,
};
use crate::win::{Hub, Win};

/// One hue of the wash: an ellipse `radii` of the window across, centred at `at`, that fades
/// out by `end` of the way to its edge.
type Hue = (Ink, [f32; 2], [f32; 2], f32);

/// The mockup's own stops, bottom first, written for its 1200 by 750 window.
const HUES: [Hue; 4] = [
    (WASH_WINE, [0.18, 0.96], [0.44, 0.58], 0.6),
    (WASH_VIOLET, [0.72, 0.92], [0.54, 0.72], 0.62),
    (WASH_TEAL, [0.88, 0.12], [0.46, 0.6], 0.6),
    (WASH_BLUE, [0.12, 0.18], [0.6, 0.8], 0.62),
];

/// The muted desktop the mockup shows through its thin glass, painted under the window's
/// tint as layers of `size`; a theme's `wash` of 0 leaves the real desktop to show instead.
fn wash(tokens: &Tokens, size: [f32; 2]) -> Vec<El> {
    let strength = WASH.of(tokens).clamp(0.0, 1.0);
    if strength <= 0.0 {
        return Vec::new();
    }
    let [w, h] = size;
    let ink = |ink: Ink, share: f32| {
        let value = ink.of(tokens);
        colour(value.alpha(value.a * strength * share))
    };
    let layer = || el().absolute(0.0, 0.0).size(w, h);
    let light = [
        (0.0, ink(WASH_FROM, 1.0)),
        (0.5, ink(WASH_MIDDLE, 1.0)),
        (1.0, ink(WASH_TO, 1.0)),
    ];
    let mut layers = vec![
        layer()
            .fill(ink(WASH_BASE, 1.0))
            .linear_gradient(128f32.to_radians(), light),
    ];
    for (hue, at, radii, end) in HUES {
        let stops = [(0.0, ink(hue, 1.0)), (end, ink(hue, 0.0))];
        layers.push(layer().radial_gradient(at, [radii[0] * w, radii[1] * h], stops));
    }
    let edge = [(0.55, ink(WASH_EDGE, 0.0)), (1.0, ink(WASH_EDGE, 1.0))];
    layers.push(layer().radial_gradient([0.5, 0.42], [1.3 * w, 1.2 * h], edge));
    let glow = [(0.0, ink(WASH_GLOW, 1.0)), (1.0, ink(WASH_GLOW, 0.0))];
    layers.push(layer().radial_gradient([0.75, 0.8], 300.0, glow));
    layers
}

/// The sky `tokens` name, if their theme has one.
pub fn sky_of(tokens: &Tokens) -> Option<&'static scene::Scene> {
    match tokens.extra.get(derive::SCENE)? {
        ThemeValue::Text(id) => scenes::find(id),
        ThemeValue::Number(_) | ThemeValue::Flag(_) => None,
    }
}

/// Every word over a sky gets a halo of the sky's base colour, so each tier keeps its contrast.
fn halo(body: El, scene: &scene::Scene) -> El {
    let base = colour(scene.palette.base);
    let halo = derive::HALO.map(|(blur, a)| TextShadow::new(0.0, 0.0, blur, base.alpha(a)));
    body.inherit_text_shadows(halo)
}

/// What every window draws under `layers`, keyed `key`: the wash, then the glass layer's tint.
pub fn backdrop(
    hub: &Hub,
    cx: &mut Cx<Win>,
    key: &'static str,
    layers: impl IntoIterator<Item = El>,
) -> El {
    let tokens = &hub.model.tokens;
    // Invariant: the root carries the window's one material; this tint is the glass layer's.
    let tint = colour(tokens.window_tint.alpha(tokens.glass_window));
    let still = cx.is_reduced_motion();
    let washed = cx.layout_size(key).map(|size| match sky_of(tokens) {
        Some(scene) => vec![sky::layer(scene, size, still)],
        None => {
            sky::clear();
            wash(tokens, size)
        }
    });
    let body = col().w_full().h_full().fill(tint).children(layers);
    let body = match sky_of(tokens) {
        Some(scene) => halo(body, scene),
        None => body,
    };
    col()
        .key(key)
        .w_full()
        .h_full()
        .children(washed.into_iter().flatten())
        .child(body)
}
