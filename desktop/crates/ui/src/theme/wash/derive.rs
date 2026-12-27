//! A scene theme's UI colours, derived from its palette by rule, and the exposure that keeps
//! every tier of text readable over any pixel of its sky.

use std::collections::BTreeMap;

use yd_core::tokens::{Rgba, ThemeFile, ThemeValue, Tokens};

use crate::theme::scale::INK_GROUPS;
use crate::theme::wash::colour::{Lin, lin, luminance, mix, rgba, rung};
use crate::theme::wash::scene::Scene;

/// The theme value that names a theme's sky.
pub const SCENE: &str = "wash.scene";

/// WCAG targets for the three text tiers: AAA body, AA body, AA large and UI.
pub const TARGETS: [f32; 3] = [7.0, 4.5, 3.0];

/// The three text tiers: the ink, then the ink toward the base by R(3) and R(2).
pub fn tiers(scene: &Scene) -> [Lin; 3] {
    let (ink, base) = (lin(scene.palette.ink), lin(scene.palette.base));
    [ink, mix(ink, base, rung(3)), mix(ink, base, rung(2))]
}

/// Incident: what the halo covers 1 to 2 points out from a stroke, measured on the phone's
/// snaps; 0.4 left Green sun's heading at 6.99:1, so the limit is widened by less.
pub const HALO_COVER: f32 = 0.35;

/// The halo every word over a sky carries: base-coloured glyph shadows, (blur points, alpha).
pub const HALO: [(f32, f32); 3] = [(1.0, 1.0), (3.0, 1.0), (8.0, 0.6)];

/// How bright (dark scene) or how dark (light scene) the sky may be, in WCAG luminance, so
/// every tier keeps its target over every pixel once the halo is under it.
pub fn limit(scene: &Scene) -> f32 {
    let pairs = tiers(scene).map(luminance).into_iter().zip(TARGETS);
    let base = luminance(lin(scene.palette.base));
    let widen = |l: f32| ((l - HALO_COVER * base) / (1.0 - HALO_COVER)).clamp(0.0, 1.0);
    if scene.dark {
        widen(
            pairs
                .map(|(l, k)| (l + 0.05) / k - 0.05)
                .fold(1.0, f32::min)
                .max(0.0),
        )
    } else {
        widen(
            pairs
                .map(|(l, k)| k * (l + 0.05) - 0.05)
                .fold(0.0, f32::max)
                .min(1.0),
        )
    }
}

fn with_alpha(c: Rgba, a: f32) -> Rgba {
    Rgba { a, ..c }
}

/// One colour of Yi Dark recoloured for `scene`: white strengths become the ink's, black ones
/// stay for a dark theme, and hues darken toward the ink on a light one.
fn recolour(scene: &Scene, name: &str, c: Rgba) -> Rgba {
    let p = &scene.palette;
    let [_, text2, text3] = tiers(scene).map(rgba);
    let shade = |f: f32| rgba(mix(lin(p.base), [0.0; 3], f));
    match name {
        "window" | "glass.window.tint" => return p.base,
        "glass.pane.tint" => return if scene.dark { shade(rung(1)) } else { p.base },
        "text.1" => return p.ink,
        "text.2" => return text2,
        "text.3" => return text3,
        "accent" => return p.accent,
        "needs_you" => return if scene.dark { p.ink } else { p.accent },
        "text.on_primary" | "text.on_accent" => return p.base,
        _ => {}
    }
    let (white, black) = (
        c.r == 255 && c.g == 255 && c.b == 255,
        c.r == 0 && c.g == 0 && c.b == 0,
    );
    match (white, black, scene.dark) {
        (true, _, _) => with_alpha(p.ink, c.a),
        (_, true, true) => c,
        (_, true, false) if name.starts_with("shadow.") => with_alpha(c, c.a * rung(1)),
        (_, true, false) => with_alpha(p.ink, c.a * rung(1)),
        (false, false, true) => c,
        (false, false, false) => with_alpha(rgba(mix(lin(c), lin(p.ink), rung(1))), c.a),
    }
}

/// Every colour token and named colour, recoloured for `scene`, and the sky it names.
pub fn values(scene: &Scene) -> BTreeMap<String, ThemeValue> {
    let mut values = BTreeMap::new();
    let tokens = Tokens::default().values();
    let named = tokens.iter().filter_map(|(name, value)| match value {
        ThemeValue::Text(text) => Some((*name, Rgba::parse(text)?)),
        ThemeValue::Number(_) | ThemeValue::Flag(_) => None,
    });
    let inks = INK_GROUPS
        .iter()
        .flat_map(|(_, parts)| parts.iter().map(|(ink, _, _)| (ink.0, ink.1)));
    for (name, c) in named.chain(inks) {
        values.insert(
            name.to_owned(),
            ThemeValue::Text(recolour(scene, name, c).text()),
        );
    }
    // Invariant: the sky's exposure already holds every tier's contrast; the glass adds none.
    values.insert("glass.window".to_owned(), ThemeValue::Number(0.0));
    values.insert(SCENE.to_owned(), ThemeValue::Text(scene.id.to_owned()));
    values
}

/// The theme file a built-in scene is listed as.
pub fn file(scene: &Scene) -> ThemeFile {
    ThemeFile {
        id: yd_core::ids::ThemeId::new(scene.id),
        name: scene.name.to_owned(),
        note: scene.note.to_owned(),
        dark: scene.dark,
        values: values(scene),
        extra: BTreeMap::new(),
    }
}
