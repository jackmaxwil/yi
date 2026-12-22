//! The seventeen built-in scenes: each theme's palette, bodies and the real thing each is
//! modelled on. Colours here are theme data, not a view's.

use yd_core::tokens::{Rgba, rgb};

use crate::theme::wash::scene::{
    Air, Aurora, Body, Flow, Fog, Glow, Light, Palette, Ribbon, Ring, Scene, Spiral, Stop, Sun,
};

/// `0xrrggbb` as a theme colour.
const fn c(hex: u32) -> Rgba {
    rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Star tints: white, blue-white and warm.
pub const TINTS: [Rgba; 3] = [c(0xf2f5ff), c(0xcfe0ff), c(0xffe6c8)];
/// Where scintillation pushes a star's colour: toward blue, or toward amber.
pub const BLUE_SHIFT: Rgba = c(0x9cc0ff);
pub const AMBER_SHIFT: Rgba = c(0xffc48a);

/// Oxygen green (557.7 nm), low and brightest at the base of a ray.
pub const GREEN: [Stop; 3] = [(0.0, c(0xb8ff8a)), (0.5, c(0x5cf07a)), (1.0, c(0x1f9a5a))];
/// Oxygen red (630 nm), diffuse and high.
pub const RED: [Stop; 2] = [(0.0, c(0xff5a4a)), (1.0, c(0xa01a3a))];
/// Nitrogen violet (427.8 nm), the lower border.
pub const VIOLET: [Stop; 2] = [(0.0, c(0xd07aff)), (1.0, c(0x6a3ac8))];

/// A sphere with every optional part off: the base the scenes build on.
pub const SPHERE: Body = Body {
    x: 0.5,
    y: 0.5,
    limb: false,
    r: 0.2,
    z: 1.0,
    day: [c(0x808080); 2],
    twilight: c(0x808080),
    twilight_k: 0.0,
    night: c(0x000000),
    air: Air::Plain(c(0x808080)),
    air_h: 0.12,
    air_k: 1.0,
    halo_k: 1.0,
    aerial: None,
    swell: None,
    sparkles: 0,
    sparkle_at: 0.0,
    ring: None,
    moons: &[],
    moon_a: 1.5,
    moon_normal: [0.0, -0.94, -0.34],
    moon_day: [c(0xffffff); 2],
    moon_night: c(0x000000),
};

/// A scene with nothing in it: the base the scenes build on.
pub const EMPTY: Scene = Scene {
    id: "",
    name: "",
    note: "",
    phenomenon: "",
    dark: true,
    palette: Palette {
        base: c(0x000000),
        ink: c(0xffffff),
        accent: c(0x8fb4ff),
        swatches: [c(0x000000); 5],
    },
    ground: &[],
    light: Light::None,
    stars: 0,
    suns: &[],
    bodies: &[],
    glows: &[],
    ribbons: &[],
    spirals: &[],
    fogs: &[],
    speckle: 0.0,
};

use std::f32::consts::GOLDEN_RATIO as PHI;
const PHI2: f32 = 2.618_034;
const PHI3: f32 = 4.236_068;
const PHI4: f32 = 6.854_102;
const R1: f32 = 0.618_034;
const R2: f32 = 0.381_966;
const R3: f32 = 0.236_068;
const R4: f32 = 0.145_898;

const GLOW: Glow = Glow {
    x: 0.5,
    y: 0.5,
    rx: 1.0,
    ry: 1.0,
    tilt: 0.0,
    cols: &[],
    a: 0.5,
    z: PHI,
    over: false,
    k: 4.5,
};

const fn glow(
    [x, y]: [f32; 2],
    [rx, ry]: [f32; 2],
    tilt: f32,
    cols: &'static [Stop],
    a: f32,
    z: f32,
) -> Glow {
    Glow {
        x,
        y,
        rx,
        ry,
        tilt,
        cols,
        a,
        z,
        ..GLOW
    }
}

const fn palette(base: u32, ink: u32, accent: u32, swatches: [u32; 5]) -> Palette {
    Palette {
        base: c(base),
        ink: c(ink),
        accent: c(accent),
        swatches: [
            c(swatches[0]),
            c(swatches[1]),
            c(swatches[2]),
            c(swatches[3]),
            c(swatches[4]),
        ],
    }
}

pub const YI_DARK: Scene = Scene {
    id: "yi-dark",
    name: "Yi Dark",
    note: "Today's four muted hues as nebulae at four depths",
    phenomenon: "Emission nebulae at four distances, seen with parallax as we orbit; their glow is fixed",
    palette: palette(
        0x14161e,
        0xdcdfe6,
        0x8fb4ff,
        [0xdcdfe6, 0x8fb4ff, 0x45303a, 0x22414a, 0x14161e],
    ),
    ground: &[(0.0, c(0x161a26)), (0.5, c(0x14161e)), (1.0, c(0x181820))],
    glows: &[
        glow(
            [0.12, 0.18],
            [0.95, 1.3],
            0.0,
            &[(0.0, c(0x2a3650)), (1.0, c(0x1f2739))],
            0.9,
            PHI,
        ),
        glow(
            [0.88, 0.12],
            [0.75, 1.0],
            0.0,
            &[(0.0, c(0x22414a)), (1.0, c(0x1a2f33))],
            0.8,
            PHI2,
        ),
        glow(
            [0.72, 0.92],
            [0.85, 1.15],
            0.0,
            &[(0.0, c(0x3a2f4d)), (1.0, c(0x2a2337))],
            0.8,
            PHI3,
        ),
        glow(
            [0.18, 0.96],
            [0.7, 0.95],
            0.0,
            &[(0.0, c(0x45303a)), (1.0, c(0x33232b))],
            0.8,
            PHI4,
        ),
    ],
    ..EMPTY
};

pub const EMBER_SUN: Scene = Scene {
    id: "ember-sun",
    name: "Ember sun",
    note: "The star setting behind a planet's ember atmosphere, seen from orbit",
    phenomenon: "An orbital sunset: the limb's air scatters orange low and blue high, a warm Mie ring \
                 round the star; the layers are a fixed colour ramp",
    palette: palette(
        0x0b0504,
        0xf1e6df,
        0xff8a4c,
        [0xfff0e4, 0xff8a4c, 0xff4a10, 0x3a1406, 0x0b0504],
    ),
    ground: &[(0.0, c(0x060404)), (0.55, c(0x0b0504)), (1.0, c(0x120604))],
    light: Light::Star,
    suns: &[Sun {
        x: 0.5,
        y: 0.565,
        r: R4 * 0.9,
        core: c(0xfff0e4),
        core_a: 1.0,
        halo: [0.75, 0.32],
        halo_col: [c(0xffb27a), c(0xff5a14)],
        halo_r: [PHI, PHI3],
        mie: Some((c(0xffcf9a), 0.1)),
    }],
    bodies: &[Body {
        x: 0.42,
        y: 0.62,
        limb: true,
        r: 3.2,
        z: 1.0,
        day: [c(0x2a0d05), c(0x3a1406)],
        twilight: c(0xff6a1f),
        twilight_k: 0.3,
        night: c(0x120503),
        air: Air::Ramp(&[
            (0.0, c(0xff4a10)),
            (0.5, c(0xff8a3a)),
            (0.66, c(0xffc890)),
            (0.8, c(0x4a7ad0)),
            (1.0, c(0x1a2a60)),
        ]),
        air_h: 0.035,
        air_k: 1.5,
        ..SPHERE
    }],
    glows: &[
        glow(
            [0.5, 0.64],
            [1.5, 0.30],
            -4.0,
            &[(0.0, c(0xff4a10)), (1.0, c(0xa8280a))],
            0.55,
            PHI,
        ),
        glow(
            [0.45, 0.88],
            [1.6, 0.75],
            -4.0,
            &[(0.0, c(0xc2300a)), (1.0, c(0x5a1205))],
            0.5,
            PHI2,
        ),
    ],
    ..EMPTY
};

pub const PRISM_ARC: Scene = Scene {
    id: "prism-arc",
    name: "Prism arc",
    note: "A backlit gas giant whose atmosphere splits the star into a rainbow rim",
    phenomenon: "Forward scattering and dispersion in a backlit atmosphere; the rainbow is a fixed \
                 colour ramp across the rim's height",
    palette: palette(
        0x060a1a,
        0xe3e8f5,
        0x8fb4ff,
        [0xffe2c0, 0xb8c8ff, 0xff9a4c, 0x3456c8, 0x060a1a],
    ),
    ground: &[(0.0, c(0x04060d)), (0.5, c(0x060a1a)), (1.0, c(0x04070f))],
    light: Light::Orbit {
        psi: -10.0,
        alpha: 132.0,
        gamma: R2,
    },
    stars: 34,
    bodies: &[Body {
        x: 0.26,
        y: 0.46,
        r: 0.5,
        z: PHI,
        day: [c(0x4a64c0), c(0xb8c8ff)],
        twilight: c(0xff8a4c),
        twilight_k: 0.2,
        night: c(0x070b1e),
        air: Air::Ramp(&[
            (0.0, c(0x5f7cff)),
            (0.3, c(0xc8d4ff)),
            (0.5, c(0xffe2c0)),
            (0.66, c(0xff9a4c)),
            (0.82, c(0xe0402a)),
            (1.0, c(0x5a1a50)),
        ]),
        air_h: 0.12,
        air_k: 1.1,
        ..SPHERE
    }],
    glows: &[
        glow(
            [0.12, 0.40],
            [0.75, 1.0],
            0.0,
            &[(0.0, c(0x3456c8)), (1.0, c(0x1a2a70))],
            0.55,
            PHI3,
        ),
        glow(
            [0.75, 0.70],
            [0.9, 0.35],
            42.5,
            &[(0.0, c(0x2a3f9c)), (1.0, c(0x141f55))],
            0.45,
            PHI4,
        ),
    ],
    ..EMPTY
};

pub const GLASS_ORB: Scene = Scene {
    id: "glass-orb",
    name: "Glass orb",
    note: "A small blue world over a band of blue haze, its terminator burning ember",
    phenomenon: "A planet's phase from orbit, with the reddened twilight band along its terminator",
    palette: palette(
        0x06070c,
        0xe6e9f2,
        0x5b86ff,
        [0xd8e4ff, 0x5b86ff, 0xff5a14, 0x2a5cff, 0x06070c],
    ),
    ground: &[(0.0, c(0x050505)), (0.5, c(0x06070c)), (1.0, c(0x0a1230))],
    light: Light::Orbit {
        psi: -55.0,
        alpha: 98.0,
        gamma: R1,
    },
    bodies: &[Body {
        x: 0.5,
        y: 0.5,
        r: R4 * 1.15,
        z: PHI2,
        day: [c(0x3f6bff), c(0xd8e4ff)],
        twilight: c(0xff5a14),
        twilight_k: 0.4,
        night: c(0x0a0c18),
        air: Air::Plain(c(0x5b86ff)),
        air_h: 0.08,
        air_k: 0.9,
        ..SPHERE
    }],
    glows: &[
        glow(
            [0.47, 0.70],
            [1.4, 0.42],
            0.0,
            &[(0.0, c(0x2a5cff)), (1.0, c(0x14307a))],
            0.7,
            PHI3,
        ),
        glow(
            [0.36, 0.508],
            [0.6, 0.07],
            0.0,
            &[(0.0, c(0x9fb4ff)), (1.0, c(0x4a6cff))],
            0.3,
            PHI2,
        ),
        glow(
            [0.58, 0.53],
            [0.55, 0.06],
            0.0,
            &[(0.0, c(0xff7a3c)), (1.0, c(0xc2300a))],
            0.3,
            PHI2,
        ),
        glow(
            [0.5, 0.95],
            [1.6, 0.5],
            0.0,
            &[(0.0, c(0x1a2f8a)), (1.0, c(0x0a1440))],
            0.5,
            PHI4,
        ),
    ],
    ..EMPTY
};

pub const EMBER_LIMB: Scene = Scene {
    id: "ember-limb",
    name: "Ember limb",
    note: "A planet's lit limb past the corner, and one cold moon beyond it",
    phenomenon: "A backlit planet's crescent and airglow from orbit; a far moon in phase",
    palette: palette(
        0x070404,
        0xf0e4dc,
        0xff7a35,
        [0xe8f2ff, 0xff7a35, 0xff6a1f, 0x2c1006, 0x070404],
    ),
    ground: &[(0.0, c(0x060404)), (0.5, c(0x070404)), (1.0, c(0x0a0504))],
    light: Light::Orbit {
        psi: 215.0,
        alpha: 128.0,
        gamma: R2,
    },
    bodies: &[
        Body {
            x: 0.40,
            y: 0.36,
            r: 0.036,
            z: PHI4,
            day: [c(0x9cc8ff), c(0xe8f2ff)],
            twilight: c(0x7aa2ff),
            night: c(0x0a0d18),
            air: Air::Plain(c(0x9cc8ff)),
            air_h: 0.5,
            air_k: 0.8,
            ..SPHERE
        },
        Body {
            x: 1.2,
            y: 0.86,
            r: 1.05,
            z: 1.0,
            day: [c(0x1c0904), c(0x2c1006)],
            twilight: c(0xff7a2a),
            twilight_k: 0.3,
            night: c(0x080302),
            air: Air::Plain(c(0xff6a1f)),
            air_h: 0.07,
            air_k: 1.3,
            ..SPHERE
        },
    ],
    glows: &[glow(
        [0.15, 0.92],
        [0.55, 0.9],
        -10.0,
        &[(0.0, c(0x8a2a08)), (1.0, c(0x3a1004))],
        0.35,
        PHI2,
    )],
    ..EMPTY
};

pub const BLUE_MOONRISE: Scene = Scene {
    id: "blue-moonrise",
    name: "Blue moonrise",
    note: "A far moon rising and setting over a near blue planet as we orbit",
    phenomenon: "Parallax from orbit: the near limb slides past the far moon, which shows its phase",
    palette: palette(
        0x040817,
        0xe2e8f5,
        0x5c8dff,
        [0xfff6ee, 0x5c8dff, 0x2f6af0, 0x123aa8, 0x040817],
    ),
    ground: &[(0.0, c(0x03050b)), (0.5, c(0x040817)), (1.0, c(0x06102a))],
    light: Light::Orbit {
        psi: -40.0,
        alpha: 118.0,
        gamma: R1,
    },
    stars: 21,
    bodies: &[
        Body {
            x: 0.44,
            y: 0.475,
            r: 0.08,
            z: PHI4,
            day: [c(0xffe8d4), c(0xfff6ee)],
            twilight: c(0xffc8a0),
            night: c(0x0e1630),
            air: Air::Plain(c(0x5c8dff)),
            air_h: 0.4,
            air_k: 0.5,
            ..SPHERE
        },
        Body {
            x: 0.72,
            y: 0.555,
            limb: true,
            r: 1.3,
            z: 1.0,
            day: [c(0x123aa8), c(0x2f6af0)],
            twilight: c(0xffb89a),
            twilight_k: 0.3,
            night: c(0x061235),
            air: Air::Plain(c(0x4f86ff)),
            air_h: 0.04,
            air_k: 1.1,
            ..SPHERE
        },
    ],
    glows: &[glow(
        [0.5, 0.52],
        [1.5, 0.16],
        -10.0,
        &[(0.0, c(0x3a6cff)), (1.0, c(0x1a3290))],
        0.4,
        PHI2,
    )],
    ..EMPTY
};

pub const AURORA_RING: Scene = Scene {
    id: "aurora-ring",
    name: "Aurora ring",
    note: "A dark world in a tilted ring that runs ember to green to blue",
    phenomenon: "A ringed planet lit from orbit, its shadow falling across the ring",
    palette: palette(
        0x050a1a,
        0xe3e8f5,
        0x7aa2ff,
        [0xffd28a, 0x7fd6c0, 0x7aa2ff, 0x2a3a9c, 0x050a1a],
    ),
    ground: &[(0.0, c(0x03050c)), (0.5, c(0x050a1a)), (1.0, c(0x03050c))],
    light: Light::Orbit {
        psi: -35.0,
        alpha: 105.0,
        gamma: R1,
    },
    stars: 21,
    bodies: &[Body {
        x: 0.5,
        y: 0.5,
        r: R3 * 0.85,
        z: PHI2,
        day: [c(0x4a6af0), c(0xc8d6ff)],
        twilight: c(0xff7a3c),
        twilight_k: 0.3,
        night: c(0x05081a),
        air: Air::Plain(c(0x6f8cff)),
        air_h: 0.08,
        air_k: 0.9,
        ring: Some(Ring {
            inner: 1.35,
            outer: 2.45,
            normal: [0.22, -0.95, -0.62],
            k: 0.38,
            colours: &[
                (0.0, c(0xff7a3c)),
                (0.3, c(0xffd28a)),
                (0.55, c(0x7fd6c0)),
                (0.8, c(0x4a6af0)),
                (1.0, c(0x2a3a9c)),
            ],
        }),
        ..SPHERE
    }],
    glows: &[glow(
        [0.5, 0.5],
        [1.3, 1.3],
        0.0,
        &[(0.0, c(0x1a2a80)), (1.0, c(0x0c1440))],
        0.5,
        PHI4,
    )],
    ..EMPTY
};

pub const ECLIPSE: Scene = Scene {
    id: "eclipse",
    name: "Eclipse",
    note: "A near world in front of the star; our orbit slides the corona round it",
    phenomenon: "A total eclipse seen from orbit: parallax slides the occluder across the corona",
    palette: palette(
        0x060609,
        0xdfe3f0,
        0xc8d3f5,
        [0xf4f6ff, 0xc8d3f5, 0x5a64a8, 0x101018, 0x060609],
    ),
    ground: &[(0.0, c(0x050507)), (0.5, c(0x060609)), (1.0, c(0x08080c))],
    light: Light::Star,
    stars: 21,
    suns: &[Sun {
        x: 0.5,
        y: R2,
        r: 0.12,
        core: c(0xf4f6ff),
        core_a: 1.0,
        halo: [0.9, 0.3],
        halo_col: [c(0xdfe5ff), c(0x5a64a8)],
        halo_r: [PHI2, PHI4],
        mie: None,
    }],
    bodies: &[Body {
        x: 0.5,
        y: R2,
        r: 0.25,
        z: 1.0,
        day: [c(0x0a0a10), c(0x101018)],
        twilight: c(0x3a3f60),
        night: c(0x060609),
        air: Air::Plain(c(0xe8ecff)),
        air_h: 0.035,
        air_k: 1.8,
        ..SPHERE
    }],
    ..EMPTY
};

pub const DAWN: Scene = Scene {
    id: "dawn",
    name: "Dawn",
    note: "Light: a peach star low in warm haze; the haze drifts past at its depths",
    phenomenon: "Rayleigh scattering: pale blue overhead to peach at the horizon, a Mie aureole \
                 round the low sun",
    dark: false,
    palette: palette(
        0xf5ece3,
        0x2a211c,
        0xc4501a,
        [0xf5ece3, 0xffd2b5, 0xffb48a, 0xc4501a, 0x2a211c],
    ),
    ground: &[
        (0.0, c(0xe6edf6)),
        (0.45, c(0xf3ede6)),
        (0.62, c(0xf8e6d6)),
        (1.0, c(0xf1e2d6)),
    ],
    light: Light::Star,
    suns: &[Sun {
        x: R1,
        y: R1,
        r: R3 * 0.8,
        core: c(0xff9a66),
        core_a: 0.75,
        halo: [0.45, 0.25],
        halo_col: [c(0xffb48a), c(0xffd2b5)],
        halo_r: [PHI, PHI3],
        mie: Some((c(0xffc8a0), 0.16)),
    }],
    glows: &[
        Glow {
            over: true,
            ..glow(
                [0.5, 0.66],
                [1.6, 0.16],
                -10.0,
                &[(0.0, c(0xffc9a6)), (1.0, c(0xf7dcc8))],
                0.5,
                PHI,
            )
        },
        Glow {
            over: true,
            ..glow(
                [0.35, 0.85],
                [1.7, 0.5],
                -10.0,
                &[(0.0, c(0xf3b6a0)), (1.0, c(0xf5d6c8))],
                0.35,
                PHI2,
            )
        },
    ],
    ..EMPTY
};

pub const MIST: Scene = Scene {
    id: "mist",
    name: "Mist",
    note: "Light: a pale world with three small moons in 1:2:4 resonance",
    phenomenon: "A Laplace resonance: moons whose periods stand 1:2:4, their orbits sized by \
                 Kepler's third law",
    dark: false,
    palette: palette(
        0xeaeff6,
        0x1d2430,
        0x3a64d8,
        [0xffffff, 0xd9c8ef, 0xb9cdf2, 0x3a64d8, 0x1d2430],
    ),
    ground: &[(0.0, c(0xf1f4f8)), (0.5, c(0xeaeff6)), (1.0, c(0xe2e9f3))],
    light: Light::Orbit {
        psi: -45.0,
        alpha: 80.0,
        gamma: R1,
    },
    bodies: &[Body {
        x: 0.5,
        y: R2,
        r: 0.13,
        z: PHI2,
        day: [c(0xf3f0ec), c(0xffffff)],
        twilight: c(0xf6c7b0),
        twilight_k: 0.3,
        night: c(0xb4c2de),
        air: Air::Plain(c(0xc3d2f2)),
        air_h: 0.2,
        air_k: 0.7,
        moons: &[(4, 0.018), (2, 0.022), (1, 0.016)],
        moon_a: 1.272_02,
        moon_day: [c(0xe6e2f0), c(0xffffff)],
        moon_night: c(0xa9b6d4),
        ..SPHERE
    }],
    glows: &[
        Glow {
            over: true,
            ..glow(
                [0.5, 0.62],
                [1.6, 0.4],
                0.0,
                &[(0.0, c(0xb9cdf2)), (1.0, c(0xd8e2f4))],
                0.5,
                PHI3,
            )
        },
        Glow {
            over: true,
            ..glow(
                [0.3, 0.40],
                [0.9, 0.03],
                0.0,
                &[(0.0, c(0xd9c8ef)), (1.0, c(0xe6def4))],
                0.4,
                PHI2,
            )
        },
    ],
    ..EMPTY
};

const HILL: Body = Body {
    limb: true,
    twilight: c(0x5fd060),
    air_k: 0.22,
    ..SPHERE
};

pub const MEADOW_DAWN: Scene = Scene {
    id: "meadow-dawn",
    name: "Meadow dawn",
    note: "Sunrise over swelling hills under green airglow, fog in the folds",
    phenomenon: "Oxygen airglow (557.7 nm) overhead, a Rayleigh band at the horizon, atmospheric \
                 perspective on far hills, laminar ground fog; the swell is a slow travelling wave",
    palette: palette(
        0x06140b,
        0xeef4ea,
        0x8fe07a,
        [0xf4fbe8, 0x8fe07a, 0x3a6a8f, 0x1f5a2a, 0x06140b],
    ),
    ground: &[
        (0.0, c(0x081a0e)),
        (0.3, c(0x16461f)),
        (0.47, c(0x2a5a6a)),
        (0.545, c(0x9fb4c6)),
        (0.56, c(0xd8c8b0)),
        (0.7, c(0x0e2a14)),
        (1.0, c(0x06140b)),
    ],
    light: Light::Star,
    stars: 8,
    suns: &[Sun {
        x: 0.5,
        y: 0.553,
        r: 0.045,
        core: c(0xffffff),
        core_a: 1.0,
        halo: [0.8, 0.35],
        halo_col: [c(0xffb07a), c(0xff6a2a)],
        halo_r: [PHI2, PHI4],
        mie: Some((c(0xffd2a0), 0.14)),
    }],
    bodies: &[
        Body {
            x: 0.62,
            y: 0.575,
            r: 3.0,
            z: PHI2,
            day: [c(0x14401c), c(0x2f7a34)],
            night: c(0x07180c),
            air: Air::Plain(c(0x8ff07a)),
            air_h: 0.012,
            sparkles: 5,
            sparkle_at: -0.05,
            aerial: Some((0.5, c(0x5f86a6))),
            swell: Some((0.012 / PHI2, 0.9 / PHI2, 5)),
            ..HILL
        },
        Body {
            x: 0.3,
            y: 0.66,
            r: 2.6,
            z: PHI,
            day: [c(0x174a20), c(0x3a8f3a)],
            night: c(0x06150a),
            air: Air::Plain(c(0x9ff58a)),
            air_h: 0.014,
            sparkles: 4,
            sparkle_at: 0.06,
            aerial: Some((0.25, c(0x5f86a6))),
            swell: Some((0.012 / PHI, 0.9 / PHI, 3)),
            ..HILL
        },
        Body {
            x: 0.7,
            y: 0.79,
            r: 2.4,
            z: 1.0,
            day: [c(0x1a5222), c(0x46a040)],
            night: c(0x051209),
            air: Air::Plain(c(0xa8f892)),
            air_h: 0.016,
            sparkles: 4,
            sparkle_at: -0.08,
            swell: Some((0.012, 0.9, 2)),
            ..HILL
        },
    ],
    glows: &[glow(
        [0.5, 0.553],
        [1.1, 0.06],
        0.0,
        &[(0.0, c(0xff7a3a)), (1.0, c(0xc2400a))],
        0.6,
        PHI3,
    )],
    fogs: &[
        Fog {
            y: 0.6,
            z: PHI * 1.27,
            gap: 0.42,
            rx: 0.42,
            ry: 0.035,
            a: 0.24,
            col: c(0xcfe0d4),
        },
        Fog {
            y: 0.74,
            z: 0.9,
            gap: 0.55,
            rx: 0.55,
            ry: 0.04,
            a: 0.18,
            col: c(0xd8e6dc),
        },
    ],
    speckle: 0.1,
    ..EMPTY
};

pub const AURORA_CURTAIN: Scene = Scene {
    id: "aurora-curtain",
    name: "Aurora curtain",
    note: "Northern lights: a green curtain, red above, folds drifting along it",
    phenomenon: "An auroral curtain on a field line: oxygen green (557.7 nm) low and brightest at \
                 the base, oxygen red (630 nm) above, nitrogen violet (427.8 nm) at the lower \
                 border; folds travel along it, rays shimmer, one breakup swell a loop",
    palette: palette(
        0x06100c,
        0xeef4f0,
        0x7ce08a,
        [0xf6d0b0, 0xb8f07a, 0x3a6ab8, 0x0d2f2a, 0x06100c],
    ),
    ground: &[
        (0.0, c(0x06100c)),
        (0.45, c(0x081a16)),
        (0.66, c(0x0c2a4a)),
        (0.8, c(0x2a5aa8)),
        (0.9, c(0x8fb0d8)),
        (0.95, c(0xe8c8b0)),
        (1.0, c(0xf08a50)),
    ],
    stars: 21,
    ribbons: &[Ribbon {
        shape: Aurora::Curtain {
            x0: -0.08,
            x1: 1.08,
            y0: 0.62,
            amp: 0.03,
            cyc: 0.8,
            ph: 0.5,
            len: 0.62,
            lean: -8.0,
        },
        n: 55,
        width: 0.05,
        a: 0.3,
        z: PHI3,
        ripple: 0.018,
    }],
    glows: &[glow(
        [0.5, 0.52],
        [1.2, 0.35],
        -8.0,
        &[(0.0, c(0x3fbf6a)), (1.0, c(0x0f4a2a))],
        0.35,
        PHI3,
    )],
    speckle: 0.12,
    ..EMPTY
};

pub const AURORA_ARC: Scene = Scene {
    id: "aurora-arc",
    name: "Aurora arc",
    note: "An auroral arc curling over a lit hill; folds travel along it",
    phenomenon: "A curled auroral arc with travelling folds over twilight; the hill swells slowly",
    palette: palette(
        0x08201e,
        0xeef6ee,
        0x8fe070,
        [0xeaf4ff, 0x9fe070, 0x4fae3a, 0x1e4a5a, 0x08201e],
    ),
    ground: &[
        (0.0, c(0x0a2424)),
        (0.4, c(0x12384a)),
        (0.62, c(0x4a80b0)),
        (0.7, c(0xcfe2f2)),
        (1.0, c(0x3a8a2a)),
    ],
    light: Light::Orbit {
        psi: 200.0,
        alpha: 70.0,
        gamma: R3,
    },
    stars: 3,
    bodies: &[Body {
        x: 0.85,
        y: 0.72,
        limb: true,
        r: 2.2,
        z: 1.0,
        day: [c(0x4f9e34), c(0x9ee060)],
        twilight: c(0x6fc04a),
        night: c(0x1e4a18),
        air: Air::Plain(c(0xc8f0a0)),
        air_h: 0.02,
        air_k: 0.6,
        swell: Some((0.01, 0.9, 2)),
        ..SPHERE
    }],
    ribbons: &[Ribbon {
        shape: Aurora::Arc {
            cx: 0.78,
            cy: 0.42,
            rad: 0.5,
            a0: -70.0,
            a1: -262.0,
        },
        n: 34,
        width: 0.07,
        a: 0.5,
        z: PHI2,
        ripple: 0.012,
    }],
    glows: &[glow(
        [0.0, 0.7],
        [0.9, 0.35],
        0.0,
        &[(0.0, c(0xf4f8ff)), (1.0, c(0x6a9ad0))],
        0.7,
        PHI4,
    )],
    speckle: 0.1,
    ..EMPTY
};

pub const GREEN_SUN: Scene = Scene {
    id: "green-sun",
    name: "Green sun",
    note: "A pale-crowned ember world in an orange halo, on a deep green field",
    phenomenon: "A glowing world's phase from orbit, its night side self-lit ember",
    palette: palette(
        0x0b2a14,
        0xf4f8ee,
        0xff8a3c,
        [0xfff6e6, 0xff9a3c, 0xe0601a, 0x2f8a3a, 0x0b2a14],
    ),
    ground: &[
        (0.0, c(0x0f3a40)),
        (0.3, c(0x1f6a32)),
        (0.5, c(0x2a7a30)),
        (0.75, c(0x1f6a2c)),
        (1.0, c(0x0f3a18)),
    ],
    light: Light::Orbit {
        psi: -135.0,
        alpha: 105.0,
        gamma: R2,
    },
    // Moved off the reading column to the top corner: centred, the disc needed a 0.09 veil.
    bodies: &[Body {
        x: 0.84,
        y: 0.1,
        r: 0.22,
        z: PHI2,
        day: [c(0xffe2b0), c(0xfffaf0)],
        twilight: c(0xffb060),
        night: c(0xff7a20),
        air: Air::Plain(c(0xffb050)),
        air_h: 0.12,
        air_k: 0.8,
        halo_k: 2.0,
        ..SPHERE
    }],
    glows: &[Glow {
        k: 3.0,
        ..glow(
            [0.84, 0.12],
            [0.95, 0.62],
            0.0,
            &[(0.0, c(0xff7a1a)), (0.6, c(0xe8702a)), (1.0, c(0x8a8a2a))],
            0.85,
            PHI3,
        )
    }],
    speckle: 0.1,
    ..EMPTY
};

const SWIRL: Spiral = Spiral {
    x: 0.5,
    y: 0.5,
    r: 1.45,
    z: PHI3,
    tilt: 0.0,
    squash: 0.78,
    p: 1.2,
    gain: 1.0,
    theta0: 0.0,
    flow: Flow::Vortex,
    ramp: &[],
};

pub const OCEAN_SWIRL: Scene = Scene {
    id: "ocean-swirl",
    name: "Ocean swirl",
    note: "An ocean eddy: water spirals inward as it turns; the core shears ahead, then eases back",
    phenomenon: "A mesoscale ocean eddy with Ekman inflow; for a logarithmic spiral inflow reads \
                 as turning, so it turns half a turn a loop while the core shears",
    palette: palette(
        0x01212d,
        0xeaf9f5,
        0x1cbdac,
        [0xeaf9f5, 0xcae5df, 0x1cbdac, 0x03475d, 0x01212d],
    ),
    ground: &[(0.0, c(0x01212d)), (0.5, c(0x022a38)), (1.0, c(0x011a24))],
    // The bright core sits in the top corner, off the reading column the eddy's arms cross.
    spirals: &[Spiral {
        x: 0.86,
        y: 0.12,
        tilt: -15.0,
        gain: 1.1,
        theta0: 30.0,
        flow: Flow::Eddy,
        ramp: &[
            (0.0, c(0x01212d)),
            (0.3, c(0x03475d)),
            (0.6, c(0x1cbdac)),
            (0.84, c(0xcae5df)),
            (1.0, c(0xeaf9f5)),
        ],
        ..SWIRL
    }],
    ..EMPTY
};

pub const NOIR_SWIRL: Scene = Scene {
    id: "noir-swirl",
    name: "Noir swirl",
    note: "A spiral galaxy: rigid density-wave arms; bright knots orbit through them",
    phenomenon: "A grand-design galaxy: the arms are a density wave turning rigidly while knots \
                 orbit by Kepler's law and brighten as they cross an arm",
    palette: palette(
        0x050505,
        0xececef,
        0xafafb5,
        [0xd6d6d9, 0xafafb5, 0x504f56, 0x161619, 0x050505],
    ),
    ground: &[(0.0, c(0x050505)), (0.5, c(0x08080a)), (1.0, c(0x050505))],
    spirals: &[Spiral {
        x: 0.48,
        y: 0.52,
        tilt: 20.0,
        theta0: 120.0,
        flow: Flow::Galaxy,
        ramp: &[
            (0.0, c(0x050505)),
            (0.3, c(0x161619)),
            (0.55, c(0x504f56)),
            (0.82, c(0xafafb5)),
            (1.0, c(0xd6d6d9)),
        ],
        ..SWIRL
    }],
    ..EMPTY
};

pub const CORAL_SWIRL: Scene = Scene {
    id: "coral-swirl",
    name: "Coral swirl",
    note: "Light: a fluid vortex in coral and violet; the core winds up, then unwinds",
    phenomenon: "A fluid vortex: shear falls off as r^-3/2, so the core winds ahead of the rim, \
                 then unwinds, never turning back",
    dark: false,
    palette: palette(
        0xfbefe4,
        0x170b3e,
        0x5f29b5,
        [0xfbefe4, 0xedd9cb, 0xf19c79, 0x5f29b5, 0x170b3e],
    ),
    ground: &[(0.0, c(0xfbefe4)), (0.5, c(0xf8ebdf)), (1.0, c(0xf3e2d4))],
    spirals: &[Spiral {
        tilt: 25.0,
        gain: 0.95,
        theta0: 200.0,
        flow: Flow::Vortex,
        ramp: &[
            (0.0, c(0xfbefe4)),
            (0.25, c(0xedd9cb)),
            (0.5, c(0xf19c79)),
            (0.75, c(0x5f29b5)),
            (1.0, c(0x170b3e)),
        ],
        ..SWIRL
    }],
    ..EMPTY
};

/// Every built-in scene, in the order Settings lists them.
pub const ALL: [Scene; 17] = [
    YI_DARK,
    EMBER_SUN,
    PRISM_ARC,
    GLASS_ORB,
    EMBER_LIMB,
    BLUE_MOONRISE,
    AURORA_RING,
    ECLIPSE,
    DAWN,
    MIST,
    MEADOW_DAWN,
    AURORA_CURTAIN,
    AURORA_ARC,
    GREEN_SUN,
    OCEAN_SWIRL,
    NOIR_SWIRL,
    CORAL_SWIRL,
];

/// The scene a theme names, by its id.
pub fn find(id: &str) -> Option<&'static Scene> {
    ALL.iter().find(|scene| scene.id == id)
}
