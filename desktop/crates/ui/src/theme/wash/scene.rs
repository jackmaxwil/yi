//! What a scene is made of: plain values the painter reads. Positions are fractions of the
//! window, sizes are in S (its shorter side), and a body at depth z shifts 1/z of the camera.

use yd_core::tokens::Rgba;

/// A colour stop: position 0..=1 and colour.
pub type Stop = (f32, Rgba);

/// Every UI colour a scene theme does not set is derived from these by rule.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub base: Rgba,
    pub ink: Rgba,
    pub accent: Rgba,
    /// Five colours, light to dark, for the theme card.
    pub swatches: [Rgba; 5],
}

/// Where the light comes from.
#[derive(Debug, Clone, Copy)]
pub enum Light {
    /// Nothing is lit: nebulae, auroras and swirls glow by themselves.
    None,
    /// A star in frame lights every body from behind it.
    Star,
    /// The star is off frame: its direction circles a cone of half-angle `gamma` round the
    /// lit side `psi` (degrees, 0 is right, 90 down) at phase angle `alpha`, once a loop.
    Orbit { psi: f32, alpha: f32, gamma: f32 },
}

/// A star in frame, at infinity: a core and two halos, and the warm Mie ring round it.
#[derive(Debug, Clone, Copy)]
pub struct Sun {
    pub x: f32,
    pub y: f32,
    pub r: f32,
    pub core: Rgba,
    pub core_a: f32,
    pub halo: [f32; 2],
    pub halo_col: [Rgba; 2],
    pub halo_r: [f32; 2],
    pub mie: Option<(Rgba, f32)>,
}

/// A body's atmosphere colour: one colour, or a ramp across its height (a rainbow rim, an
/// orange-under-blue limb).
#[derive(Debug, Clone, Copy)]
pub enum Air {
    Plain(Rgba),
    Ramp(&'static [Stop]),
}

impl Air {
    /// The colour its halo and haze take.
    pub fn mid(self) -> Option<Rgba> {
        match self {
            Air::Plain(c) => Some(c),
            Air::Ramp(stops) => stops.get(stops.len() / 2).map(|s| s.1),
        }
    }
}

/// A flat ring round a planet, tilted by its normal.
#[derive(Debug, Clone, Copy)]
pub struct Ring {
    pub inner: f32,
    pub outer: f32,
    pub normal: [f32; 3],
    pub k: f32,
    pub colours: &'static [Stop],
}

/// A rigid sphere lit from orbit.
#[derive(Debug, Clone, Copy)]
pub struct Body {
    pub x: f32,
    /// The centre's height, or for a limb (`limb`), the height of its top edge.
    pub y: f32,
    /// A body larger than the window whose top edge sits at `y`: hills, planets below.
    pub limb: bool,
    pub r: f32,
    pub z: f32,
    pub day: [Rgba; 2],
    pub twilight: Rgba,
    pub twilight_k: f32,
    pub night: Rgba,
    pub air: Air,
    pub air_h: f32,
    pub air_k: f32,
    pub halo_k: f32,
    /// Atmospheric perspective: how far toward the sky colour a far layer is blended.
    pub aerial: Option<(f32, Rgba)>,
    /// A slow swell along the limb: amplitude and wavelength in S, cycles a loop.
    pub swell: Option<(f32, f32, u32)>,
    pub sparkles: u8,
    pub sparkle_at: f32,
    pub ring: Option<Ring>,
    /// Moons as (cycles a loop, radius in S); radii of their orbits follow Kepler's law.
    pub moons: &'static [(u32, f32)],
    pub moon_a: f32,
    pub moon_normal: [f32; 3],
    pub moon_day: [Rgba; 2],
    pub moon_night: Rgba,
}

/// A soft elliptical glow: nebula, haze or band.
#[derive(Debug, Clone, Copy)]
pub struct Glow {
    pub x: f32,
    pub y: f32,
    pub rx: f32,
    pub ry: f32,
    pub tilt: f32,
    pub cols: &'static [Stop],
    pub a: f32,
    pub z: f32,
    pub over: bool,
    pub k: f32,
}

/// An aurora: a hanging curtain of rays, or an arc.
#[derive(Debug, Clone, Copy)]
pub enum Aurora {
    Curtain {
        x0: f32,
        x1: f32,
        y0: f32,
        amp: f32,
        cyc: f32,
        ph: f32,
        len: f32,
        lean: f32,
    },
    Arc {
        cx: f32,
        cy: f32,
        rad: f32,
        a0: f32,
        a1: f32,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct Ribbon {
    pub shape: Aurora,
    pub n: u8,
    pub width: f32,
    pub a: f32,
    pub z: f32,
    pub ripple: f32,
}

/// How a swirl moves, each after a real flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    /// An ocean eddy: the spiral drifts inward as it turns; the core shears ahead and back.
    Eddy,
    /// A spiral galaxy: rigid density-wave arms; bright knots orbit by Kepler's law.
    Galaxy,
    /// A fluid vortex: the core winds up ahead of the rim, then unwinds.
    Vortex,
}

#[derive(Debug, Clone, Copy)]
pub struct Spiral {
    pub x: f32,
    pub y: f32,
    pub r: f32,
    pub z: f32,
    pub tilt: f32,
    pub squash: f32,
    pub p: f32,
    pub gain: f32,
    pub theta0: f32,
    pub flow: Flow,
    pub ramp: &'static [Stop],
}

/// Ground fog: a periodic chain of soft glows sliding one spacing a loop.
#[derive(Debug, Clone, Copy)]
pub struct Fog {
    pub y: f32,
    pub z: f32,
    pub gap: f32,
    pub rx: f32,
    pub ry: f32,
    pub a: f32,
    pub col: Rgba,
}

/// A whole scene: a theme's sky.
#[derive(Debug, Clone, Copy)]
pub struct Scene {
    pub id: &'static str,
    pub name: &'static str,
    pub note: &'static str,
    /// The real thing it is modelled on, and what was simplified.
    pub phenomenon: &'static str,
    pub dark: bool,
    pub palette: Palette,
    pub ground: &'static [Stop],
    pub light: Light,
    pub stars: u8,
    pub suns: &'static [Sun],
    pub bodies: &'static [Body],
    pub glows: &'static [Glow],
    pub ribbons: &'static [Ribbon],
    pub spirals: &'static [Spiral],
    pub fogs: &'static [Fog],
    /// Sparse colour specks in the grain: the green family's film.
    pub speckle: f32,
}
