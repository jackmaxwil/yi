//! Paints a scene at a time of its loop into linear light, then into sRGB bytes with grain
//! and dither. Every clock turns a whole number of times a loop, so the loop has no seam.

use std::f32::consts::{PI, TAU};

use crate::theme::wash::colour::{
    Lin, PHI, Ramp, encode, gauss, lerp, lin, luminance, mix, rung, smootherstep,
};
use crate::theme::wash::scene::{
    Air, Aurora, Body, Flow, Fog, Glow, Light, Ribbon, Scene, Spiral, Stop, Sun,
};
use crate::theme::wash::scenes::{AMBER_SHIFT, BLUE_SHIFT, GREEN, RED, TINTS, VIOLET};

/// One loop, in seconds: an eight-minute orbit.
pub const LOOP: f32 = 480.0;
/// The camera walks its ellipse twice a loop, an octave above the light's one lap.
const CAMERA_LAPS: f32 = 2.0;
/// The camera's semi-axis, in S at depth 1; the other axis is this over phi.
const CAMERA_A: f32 = 0.055_728;
/// The starfield's depth, phi^8: it shifts 1/47 of the nearest body.
const STAR_Z: f32 = 46.978;
/// Star twinkle cycles a loop: 40, 32 and 24 s, a major triad 4:5:6.
const TRIAD: [f32; 3] = [12.0, 15.0, 20.0];
/// Aurora ray shimmer, again 4:5:6.
const SHIMMER: [f32; 3] = [24.0, 30.0, 40.0];
/// The golden angle, in radians: how successive stars, moons and rays are spread.
const GOLDEN: f32 = 2.399_963;
/// A two-armed spiral turns half a turn a loop, which maps it onto itself.
const SPIN: f32 = 0.5;
/// The terminator's half width: the soft edge of a day side.
const TAU_T: f32 = 0.5;
/// The width the star sizes were drawn for: sizes scale with S over this.
const DRAWN_AT: f32 = 1179.0;

/// A linear-light raster, rows top first.
pub struct Raster {
    pub w: usize,
    pub h: usize,
    pub px: Vec<Lin>,
}

impl Raster {
    fn new(w: usize, h: usize, rows: impl Fn(f32) -> Lin) -> Self {
        let mut px = Vec::with_capacity(w.saturating_mul(h));
        for y in 0..h {
            let colour = rows((y as f32 + 0.5) / h.max(1) as f32);
            px.extend(std::iter::repeat_n(colour, w));
        }
        Self { w, h, px }
    }

    /// Calls `f` with each pixel's centre over the rectangle that holds `[x0, x1) x [y0, y1)`.
    fn each(&mut self, bounds: [f32; 4], mut f: impl FnMut(f32, f32, &mut Lin)) {
        let clip = |v: f32, n: usize| (v.max(0.0) as usize).min(n);
        let (x0, x1) = (
            clip(bounds[0].floor(), self.w),
            clip(bounds[1].ceil(), self.w),
        );
        let (y0, y1) = (
            clip(bounds[2].floor(), self.h),
            clip(bounds[3].ceil(), self.h),
        );
        for y in y0..y1 {
            let start = y * self.w;
            let Some(row) = self.px.get_mut(start + x0..start + x1) else {
                continue;
            };
            for (i, p) in row.iter_mut().enumerate() {
                f((x0 + i) as f32 + 0.5, y as f32 + 0.5, p);
            }
        }
    }
}

/// A radial profile sampled once: premultiplied colour and alpha by distance 0..=1.
struct Profile {
    lut: Vec<[f32; 4]>,
}

impl Profile {
    const STEPS: usize = 48;

    fn new(colour: impl Fn(f32) -> Lin, alpha: impl Fn(f32) -> f32) -> Self {
        let lut = (0..Self::STEPS)
            .map(|i| {
                let p = i as f32 / (Self::STEPS - 1) as f32;
                let (c, a) = (colour(p), alpha(p));
                [c[0] * a, c[1] * a, c[2] * a, a]
            })
            .collect();
        Self { lut }
    }

    fn glow(stops: &[Stop], a: f32, k: f32) -> Self {
        let ramp = Ramp::new(stops);
        Self::new(|p| ramp.at(p), |p| a * gauss(p, k))
    }

    fn at(&self, p: f32) -> [f32; 4] {
        let f = p.clamp(0.0, 1.0) * (Self::STEPS - 1) as f32;
        let i = f as usize;
        match (self.lut.get(i), self.lut.get(i + 1)) {
            (Some(a), Some(b)) => {
                let t = f - i as f32;
                [0, 1, 2, 3].map(|c| lerp(a[c], b[c], t))
            }
            (Some(a), None) => *a,
            _ => [0.0; 4],
        }
    }
}

/// Additive light for a dark scene; paint over for a light one.
#[derive(Clone, Copy, PartialEq)]
enum Blend {
    Plus,
    Over,
}

fn put(p: &mut Lin, c: [f32; 4], blend: Blend, opacity: f32) {
    let keep = match blend {
        Blend::Plus => 1.0,
        Blend::Over => 1.0 - c[3] * opacity,
    };
    for i in 0..3 {
        if let (Some(d), Some(s)) = (p.get_mut(i), c.get(i)) {
            *d = *d * keep + s * opacity;
        }
    }
}

/// An ellipse of radii `r` tilted `tilt` degrees, painted with `profile`.
fn ellipse(
    r: &mut Raster,
    at: [f32; 2],
    radii: [f32; 2],
    tilt: f32,
    profile: &Profile,
    blend: Blend,
    opacity: f32,
) {
    let [rx, ry] = radii;
    if rx <= 0.0 || ry <= 0.0 {
        return;
    }
    let (s, c) = tilt.to_radians().sin_cos();
    let ex = (rx * c).hypot(ry * s);
    let ey = (rx * s).hypot(ry * c);
    let [cx, cy] = at;
    r.each([cx - ex, cx + ex, cy - ey, cy + ey], |x, y, p| {
        let (dx, dy) = (x - cx, y - cy);
        let (lx, ly) = ((dx * c + dy * s) / rx, (-dx * s + dy * c) / ry);
        let d2 = lx * lx + ly * ly;
        if d2 < 1.0 {
            put(p, profile.at(d2.sqrt()), blend, opacity);
        }
    });
}

fn circle(
    r: &mut Raster,
    at: [f32; 2],
    radius: f32,
    profile: &Profile,
    blend: Blend,
    opacity: f32,
) {
    ellipse(r, at, [radius, radius], 0.0, profile, blend, opacity);
}

/// Where the camera stands at `t`, in S at depth 1.
pub fn camera(t: f32) -> [f32; 2] {
    let a = TAU * CAMERA_LAPS * t / LOOP;
    [CAMERA_A * (a.cos() - 1.0), CAMERA_A / PHI * a.sin()]
}

fn norm(v: [f32; 3]) -> [f32; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if n > 0.0 {
        v.map(|c| c / n)
    } else {
        [0.0, 0.0, 1.0]
    }
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The star's direction off frame: it circles its cone once a loop.
pub fn light(light: Light, t: f32) -> Option<[f32; 3]> {
    let Light::Orbit { psi, alpha, gamma } = light else {
        return None;
    };
    let (psi, alpha) = (psi.to_radians(), alpha.to_radians());
    let m = [
        alpha.sin() * psi.cos(),
        alpha.sin() * psi.sin(),
        -alpha.cos(),
    ];
    let e1 = norm(cross(m, [0.0, 0.0, 1.0]));
    let e2 = cross(m, e1);
    let lap = TAU * t / LOOP;
    let (g, (ls, lc)) = (gamma, lap.sin_cos());
    Some(norm([0, 1, 2].map(|i| {
        let (mi, ai, bi) = (pick(m, i), pick(e1, i), pick(e2, i));
        g.cos() * mi + g.sin() * (lc * ai + ls * bi)
    })))
}

fn pick(v: [f32; 3], i: usize) -> f32 {
    v.get(i).copied().unwrap_or(0.0)
}

/// Orbit radii from periods by Kepler's third law, T^2 ~ a^3, scaled from the innermost.
pub fn kepler(moons: &[(u32, f32)], inner: f32) -> Vec<f32> {
    let fastest = moons.iter().map(|m| m.0).max().unwrap_or(1).max(1) as f32;
    moons
        .iter()
        .map(|m| inner * (fastest / m.0.max(1) as f32).powf(2.0 / 3.0))
        .collect()
}

fn moon_at(body: &Body, i: usize, t: f32) -> [f32; 3] {
    let n = norm(body.moon_normal);
    let e1 = norm([1.0 - n[0] * n[0], -n[0] * n[1], -n[0] * n[2]]);
    let e2 = cross(n, e1);
    let a = kepler(body.moons, body.moon_a)
        .get(i)
        .copied()
        .unwrap_or(1.0);
    let k = body.moons.get(i).map_or(1.0, |m| m.0 as f32);
    let th = TAU * k * t / LOOP + GOLDEN * i as f32;
    [0, 1, 2].map(|j| a * (th.cos() * pick(e1, j) + th.sin() * pick(e2, j)))
}

fn twinkle(i: usize, t: f32) -> f32 {
    let k = TRIAD.get(i % 3).copied().unwrap_or(12.0);
    1.0 - 0.3 * (0.5 - 0.5 * (TAU * k * t / LOOP + GOLDEN * i as f32).cos())
}

fn scint(i: usize, t: f32) -> f32 {
    let k = TRIAD.get(i % 3).copied().unwrap_or(12.0);
    (TAU * k * t / LOOP + GOLDEN * i as f32 + 1.0).sin()
}

/// Two waves travelling along a ribbon, 3 and 2 cycles a loop: a fifth.
fn ripple(u: f32, t: f32) -> f32 {
    ((TAU * (3.0 * u - 3.0 * t / LOOP)).sin()
        + 0.6 * ((TAU * (2.0 * u - 2.0 * t / LOOP)) + 1.0).sin())
        / 1.6
}

/// One substorm-like brightening a loop: quiet at the start, brightest mid-loop.
fn breakup(t: f32) -> f32 {
    1.0 + 0.45 * (0.5 - 0.5 * (TAU * t / LOOP).cos()).powi(2)
}

/// Radians a vortex core runs ahead of its rim: wound up mid-loop, unwound by its end.
fn wind(t: f32) -> f32 {
    0.5 - 0.5 * (TAU * t / LOOP).cos()
}

struct Frame<'a> {
    scene: &'a Scene,
    t: f32,
    s: f32,
    w: f32,
    h: f32,
    blend: Blend,
    base: Lin,
}

impl Frame<'_> {
    fn shift(&self, z: f32) -> [f32; 2] {
        if !z.is_finite() || z <= 0.0 {
            return [0.0, 0.0];
        }
        let [cx, cy] = camera(self.t);
        [-cx * self.s / z, -cy * self.s / z]
    }

    fn at(&self, x: f32, y: f32, z: f32) -> [f32; 2] {
        let [dx, dy] = self.shift(z);
        [x * self.w + dx, y * self.h + dy]
    }
}

/// Paints `scene` at `t` seconds into a `w` by `h` raster in linear light.
pub fn paint(scene: &Scene, t: f32, w: usize, h: usize) -> Raster {
    let ground = Ramp::new(scene.ground);
    let mut r = Raster::new(w, h, |y| ground.at(y));
    let (wf, hf) = (w as f32, h as f32);
    let f = Frame {
        scene,
        t,
        s: wf.min(hf),
        w: wf,
        h: hf,
        blend: if scene.dark { Blend::Plus } else { Blend::Over },
        base: lin(scene.palette.base),
    };
    stars(&mut r, &f);
    for sun in scene.suns {
        paint_sun(&mut r, &f, sun);
    }
    enum Layer<'a> {
        Glow(&'a Glow),
        Body(&'a Body),
        Ribbon(&'a Ribbon),
        Spiral(&'a Spiral),
        Fog(&'a Fog),
    }
    let mut layers: Vec<(f32, Layer)> = Vec::new();
    layers.extend(scene.glows.iter().map(|g| (g.z, Layer::Glow(g))));
    layers.extend(scene.bodies.iter().map(|b| (b.z, Layer::Body(b))));
    layers.extend(scene.ribbons.iter().map(|b| (b.z, Layer::Ribbon(b))));
    layers.extend(scene.spirals.iter().map(|b| (b.z, Layer::Spiral(b))));
    layers.extend(scene.fogs.iter().map(|b| (b.z, Layer::Fog(b))));
    layers.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (_, layer) in &layers {
        match layer {
            Layer::Glow(g) => paint_glow(&mut r, &f, g),
            Layer::Body(b) => paint_world(&mut r, &f, b),
            Layer::Ribbon(b) => paint_ribbon(&mut r, &f, b),
            Layer::Spiral(s) => paint_spiral(&mut r, &f, s),
            Layer::Fog(g) => paint_fog(&mut r, &f, g),
        }
    }
    r
}

fn paint_glow(r: &mut Raster, f: &Frame, g: &Glow) {
    let blend = if g.over { Blend::Over } else { f.blend };
    let profile = Profile::glow(g.cols, g.a, g.k);
    ellipse(
        r,
        f.at(g.x, g.y, g.z),
        [g.rx * f.s, g.ry * f.s],
        g.tilt,
        &profile,
        blend,
        1.0,
    );
}

fn paint_sun(r: &mut Raster, f: &Frame, sun: &Sun) {
    let at = f.at(sun.x, sun.y, f32::INFINITY);
    let rad = sun.r * f.s;
    let [h0, h1] = sun.halo_col;
    let layers = [
        (
            rad * sun.halo_r[1],
            4.5,
            sun.halo[1],
            [(0.0, h1), (1.0, h1)],
        ),
        (
            rad * sun.halo_r[0],
            4.5,
            sun.halo[0],
            [(0.0, h0), (1.0, h1)],
        ),
        (rad, 2.5, sun.core_a, [(0.0, sun.core), (1.0, h0)]),
    ];
    for (radius, k, a, stops) in layers {
        circle(r, at, radius, &Profile::glow(&stops, a, k), f.blend, 1.0);
    }
    if let Some((mie, a)) = sun.mie {
        // A Mie aureole: a soft ring at R(2) of phi^3 radii round the star.
        let ramp = Ramp::new(&[(0.0, mie), (1.0, h1)]);
        let ring = Profile::new(
            |p| ramp.at(p),
            |p| a * (-((p - rung(2)) / 0.16).powi(2)).exp() * smootherstep(1.0, 0.7, p),
        );
        circle(r, at, rad * PHI.powi(3), &ring, f.blend, 1.0);
    }
    let haze = Ramp::linear(&[(0.0, lin(h0)), (1.0, f.base)]);
    let profile = Profile::new(|p| haze.at(p), |p| 0.05 * gauss(p, 2.5));
    circle(
        r,
        at,
        (rad * PHI.powi(5)).min(1.6 * f.s),
        &profile,
        f.blend,
        1.0,
    );
}

/// A star: a soft core, and on the brighter ones four soft diffraction spikes. `flick` in
/// -1..=1 shifts its colour toward blue or amber, as scintillation does.
fn spark(r: &mut Raster, f: &Frame, at: [f32; 2], br: f32, i: usize, bright: f32, flick: f32) {
    let scale = f.s / DRAWN_AT;
    let tint = TINTS.get(i % 3).copied().unwrap_or(TINTS[0]);
    let tint = if flick != 0.0 {
        Ramp::new(&[(0.0, BLUE_SHIFT), (0.5, tint), (1.0, AMBER_SHIFT)]).at(0.5 + 0.5 * flick)
    } else {
        lin(tint)
    };
    let white = Ramp::linear(&[(0.0, [1.0; 3]), (1.0, tint)]);
    let core = (1.0 + 1.6 * br) * scale + 0.3;
    circle(
        r,
        at,
        core * 3.0,
        &Profile::new(|p| white.at(p), |p| br * gauss(p, 6.0)),
        Blend::Plus,
        1.0,
    );
    if br > bright {
        let len = (12.0 + 34.0 * (br - bright) / (1.0 - bright)) * scale;
        let spike = Profile::new(|p| white.at(p), |p| 0.55 * br * gauss(p, 5.0));
        for tilt in [0.0, 90.0] {
            ellipse(
                r,
                at,
                [len, (0.9 * scale).max(0.6)],
                tilt,
                &spike,
                Blend::Plus,
                1.0,
            );
        }
    }
}

/// The starfield: golden-angle points clear of every body, shifting least of all.
fn stars(r: &mut Raster, f: &Frame) {
    let want = usize::from(f.scene.stars);
    if want == 0 {
        return;
    }
    let clear = |x: f32, y: f32| {
        let bodies = f.scene.bodies.iter().all(|b| {
            let cy = if b.limb {
                b.y * f.h + b.r * f.s
            } else {
                b.y * f.h
            };
            (x - b.x * f.w).hypot(y - cy) > b.r * f.s * 1.5
        });
        let suns = f
            .scene
            .suns
            .iter()
            .all(|s| (x - s.x * f.w).hypot(y - s.y * f.h) > s.r * f.s * PHI.powi(3));
        bodies && suns
    };
    const N: usize = 377;
    let points: Vec<(f32, f32, f32, usize)> = (0..N)
        .filter_map(|i| {
            let x = ((i as f32 * (PHI - 1.0)) % 1.0) * f.w;
            let y = (i as f32 + 0.5) / N as f32 * f.h;
            let br = 0.35 + 0.65 * ((i as f32 * PHI) % 1.0).powi(2);
            clear(x, y).then_some((x, y, br, i))
        })
        .collect();
    let step = (points.len() / want).max(1);
    let [sx, sy] = f.shift(STAR_Z);
    for (n, (x, y, br, i)) in points.iter().step_by(step).take(want).enumerate() {
        let air = 0.2 + 0.8 * (y / f.h).powf(1.5);
        spark(
            r,
            f,
            [x + sx, y + sy],
            br * twinkle(n, f.t),
            *i,
            0.7,
            air * scint(n, f.t),
        );
    }
}

fn paint_world(r: &mut Raster, f: &Frame, b: &Body) {
    let rad = b.r * f.s;
    let [bx, by] = f.at(b.x, b.y, b.z);
    let by = if b.limb { by + rad } else { by };
    let s = light(f.scene.light, f.t).unwrap_or_else(|| {
        let sun = f.scene.suns.first();
        sun.map_or([0.0, 0.0, 1.0], |sun| {
            norm([sun.x * f.w - bx, sun.y * f.h - by, 4.8 * f.s])
        })
    });
    let moons: Vec<(usize, [f32; 3])> = (0..b.moons.len())
        .map(|i| (i, moon_at(b, i, f.t)))
        .collect();
    let moon = Body {
        day: b.moon_day,
        night: b.moon_night,
        air_h: 0.25,
        air_k: 0.4,
        ring: None,
        swell: None,
        aerial: None,
        limb: false,
        ..*b
    };
    let paint_moons = |r: &mut Raster, behind: bool| {
        for (i, p) in &moons {
            if (p[2] >= 0.0) == behind {
                let mr = b.moons.get(*i).map_or(0.0, |m| m.1) * f.s;
                sphere(r, f, &moon, [bx + p[0] * rad, by + p[1] * rad], mr, s);
            }
        }
    };
    paint_moons(r, true);
    sphere(r, f, b, [bx, by], rad, s);
    let aerial = b.aerial.map_or(0.0, |a| a.0);
    let reach = (rad * PHI * PHI).min(1.6 * f.s);
    let p0 = rad / reach;
    let haze = Ramp::linear(&[(0.0, b.air.mid().map_or(f.base, lin)), (1.0, f.base)]);
    let a = 0.035 * (1.0 - aerial);
    let profile = Profile::new(
        |p| haze.at(((p - p0) / (1.0 - p0)).clamp(0.0, 1.0)),
        |p| {
            if p < p0 {
                0.0
            } else {
                a * gauss((p - p0) / (1.0 - p0), 3.0)
            }
        },
    );
    circle(r, [bx, by], reach, &profile, f.blend, 1.0);
    for j in 0..usize::from(b.sparkles) {
        let jf = j as f32;
        let spread = 0.5 * f.s / rad;
        let ang = -PI / 2.0 + b.sparkle_at * f.s / rad + spread * 2.0 * (((jf * PHI) % 1.0) - 0.5);
        let mut rr = 1.0 - (0.004 + 0.05 * ((jf * PHI * PHI) % 1.0)) * f.s / rad * 3.0;
        if let Some((amp, wl, k)) = b.swell {
            let arc = (ang + PI / 2.0) * rad / f.s / wl - k as f32 * f.t / LOOP;
            rr += amp * f.s / rad * (TAU * arc).sin();
        }
        let br = (0.55 + 0.45 * ((jf * 0.754_877_7) % 1.0)) * twinkle(j + 7, f.t);
        let at = [bx + rad * rr * ang.cos(), by + rad * rr * ang.sin()];
        spark(r, f, at, br, j + 1, 0.72, 0.0);
    }
    paint_moons(r, false);
}

/// A rigid sphere of radius `rad` px under the star direction `s` (+z away from us). Only the
/// light changes it, and a hill's slow swell along its limb.
fn sphere(r: &mut Raster, f: &Frame, b: &Body, at: [f32; 2], rad: f32, s: [f32; 3]) {
    if rad <= 0.0 {
        return;
    }
    let tw = mix(lin(b.night), lin(b.twilight), b.twilight_k);
    let mut anchors = [
        (0.0, lin(b.night)),
        (TAU_T / (1.0 + TAU_T), tw),
        (2.2 * TAU_T / (1.0 + TAU_T), lin(b.day[0])),
        (1.0, lin(b.day[1])),
    ];
    let aerial = b.aerial.map_or(0.0, |a| a.0);
    if let Some((amount, sky)) = b.aerial {
        for a in &mut anchors {
            a.1 = mix(a.1, lin(sky), amount);
        }
    }
    let disc = Ramp::linear(&anchors);
    let air = match b.air {
        Air::Plain(c) => Ramp::flat(c),
        Air::Ramp(stops) => Ramp::new(stops),
    };
    let halo = Ramp::linear(&[
        (0.0, b.air.mid().map_or(f.base, lin)),
        (
            1.0,
            lin(f.scene.ground.get(1).map_or(f.scene.palette.base, |g| g.1)),
        ),
    ]);
    let ring = b
        .ring
        .map(|ring| (ring, norm(ring.normal), Ramp::new(ring.colours)));
    let mut reach = (1.0 + 3.0 * b.air_h).max(PHI + 0.05);
    if let Some(ring) = b.ring {
        reach = reach.max(ring.outer * 1.05);
    }
    let ext = rad * reach;
    let sig = (3.0f32).max(0.03 * rad) / rad;
    let back = s[2].max(0.0);
    let sln = s[0].hypot(s[1]) + 1e-6;
    let over = f.blend == Blend::Over;
    let [cx, cy] = at;
    let (t, sz) = (f.t, f.s);
    r.each([cx - ext, cx + ext, cy - ext, cy + ext], |x, y, p| {
        let (dx, dy) = ((x - cx) / rad, (y - cy) / rad);
        let mut rho = dx.hypot(dy);
        if rho > reach {
            return;
        }
        if let Some((amp, wl, k)) = b.swell {
            let arc = dx.atan2(-dy) * rad / sz;
            rho -= amp * sz / rad * (TAU * (arc / wl - k as f32 * t / LOOP)).sin();
        }
        let nz = -(1.0 - rho * rho).max(0.0).sqrt();
        let lam = dx * s[0] + dy * s[1] + nz * s[2];
        let mut col = disc.at((lam + TAU_T) / (1.0 + TAU_T));
        let lit = smootherstep(-TAU_T, TAU_T, lam);
        let dim = (0.25 + 0.75 * (-nz).powf(0.35)).powf(lit);
        col = col.map(|c| c * dim);
        // A lens-soft limb: a logistic edge, 10-90 % over 7.7 % of the radius, at least 3 px.
        let cover = 1.0 / (1.0 + (1.702 * (rho - 1.0) / sig).clamp(-60.0, 60.0).exp());
        let (ux, uy) = (dx / (rho + 1e-6), dy / (rho + 1e-6));
        let facing = ux * s[0] + uy * s[1];
        let forward = ((ux * s[0] + uy * s[1]) / sln).clamp(0.0, 1.0);
        let ang = smootherstep(-TAU_T, 1.0, facing) * (0.35 + 0.65 * (1.0 - back))
            + back.powf(1.5) * forward * forward * 1.4;
        let hgt = (rho - 1.0).abs() / b.air_h;
        let mut glow = gauss((hgt / 3.0).min(1.0), 5.0) * ang * b.air_k * (1.0 - aerial);
        if rho < 1.0 {
            glow *= smootherstep(1.0 - b.air_h * 1.5, 1.0, rho);
        }
        let acol = air.at(0.5 + (rho - 1.0) / (3.0 * b.air_h));
        let ring_at = |front: bool| -> Option<Lin> {
            let (ring, m, colours) = ring.as_ref()?;
            let z = -(m[0] * dx + m[1] * dy) / m[2];
            if (z < 0.0) != front {
                return None;
            }
            let rr = (dx * dx + dy * dy + z * z).sqrt();
            let band = smootherstep(ring.inner, ring.inner + 0.22, rr)
                * smootherstep(ring.outer, ring.outer - 0.38, rr);
            let pd = dx * s[0] + dy * s[1] + z * s[2];
            let perp = (rr * rr - pd * pd).max(0.0).sqrt();
            let shade = if pd < 0.0 {
                smootherstep(0.92, 1.08, perp)
            } else {
                1.0
            };
            let light = 0.25 + 0.75 * dot(*m, s).abs() + 1.2 * back;
            let a = band * shade * light * ring.k;
            let c = colours.at((rr - ring.inner) / (ring.outer - ring.inner));
            Some(c.map(|v| v * a))
        };
        if let Some(c) = ring_at(false) {
            put(p, [c[0], c[1], c[2], 0.0], Blend::Plus, 1.0 - cover);
        }
        put(p, [col[0], col[1], col[2], 1.0], Blend::Over, cover);
        let atmo = if over { Blend::Over } else { Blend::Plus };
        let g = glow.clamp(0.0, 1.0);
        put(p, [acol[0] * g, acol[1] * g, acol[2] * g, g], atmo, 1.0);
        let hp = ((rho - 1.0) / (PHI - 1.0)).clamp(0.0, 1.0);
        let ha = rung(4)
            * b.halo_k
            * (0.35 + 0.65 * smootherstep(-1.0, 1.0, facing))
            * gauss(hp, 3.5)
            * (1.0 - cover);
        let hc = halo.at(hp);
        put(p, [hc[0] * ha, hc[1] * ha, hc[2] * ha, ha], atmo, 1.0);
        if let Some(c) = ring_at(true) {
            put(p, [c[0], c[1], c[2], 0.0], Blend::Plus, 1.0);
        }
    });
}

/// An aurora as a chain of soft ellipses whose folds travel along it and whose rays shimmer.
fn paint_ribbon(r: &mut Raster, f: &Frame, o: &Ribbon) {
    let [dx, dy] = f.shift(o.z);
    let n = usize::from(o.n).max(2);
    let swell = breakup(f.t);
    let aspect = f.h / f.s;
    let profiles = [&GREEN[..], &RED[..], &VIOLET[..]].map(|stops| Profile::glow(stops, 1.0, 4.0));
    let [green, red, violet] = &profiles;
    let mut seg = |x: f32, y: f32, rx: f32, ry: f32, tilt: f32, a: f32, profile: &Profile| {
        ellipse(
            r,
            [x * f.w + dx, y * f.h + dy],
            [rx * f.s, ry * f.s],
            tilt,
            profile,
            f.blend,
            a,
        );
    };
    for i in 0..n {
        let u = i as f32 / (n - 1) as f32;
        let taper = smootherstep(0.0, 0.18, u) * smootherstep(1.0, 0.82, u);
        let vary = 0.6 + 0.4 * ((i as f32 * PHI) % 1.0);
        let k = SHIMMER.get(i % 3).copied().unwrap_or(24.0);
        let shimmer = 1.0 + 0.18 * (TAU * k * f.t / LOOP + GOLDEN * i as f32).sin();
        let a = o.a * taper * swell;
        match o.shape {
            Aurora::Curtain {
                x0,
                x1,
                y0,
                amp,
                cyc,
                ph,
                len,
                lean,
            } => {
                let x = lerp(x0, x1, u);
                let yb = y0 + amp * (TAU * cyc * u + ph).sin() + o.ripple * ripple(u, f.t);
                let tilt = 90.0 + lean;
                let tall = len / aspect;
                seg(
                    x,
                    yb - 0.62 * tall,
                    0.42 * len,
                    o.width * 1.5,
                    tilt,
                    0.13 * a * vary,
                    red,
                );
                seg(
                    x,
                    yb - 0.2 * tall,
                    0.24 * len,
                    o.width,
                    tilt,
                    a * vary * shimmer,
                    green,
                );
                seg(
                    x,
                    yb + 0.01 * tall,
                    0.07 * len,
                    o.width * 1.2,
                    tilt,
                    0.09 * a * shimmer,
                    violet,
                );
            }
            Aurora::Arc {
                cx,
                cy,
                rad,
                a0,
                a1,
            } => {
                let ang = lerp(a0, a1, u).to_radians();
                let along = rad + o.ripple * ripple(u, f.t);
                let step = (a1 - a0).to_radians().abs() * rad / (n - 1) as f32;
                let tilt = ang.to_degrees() + 90.0;
                for (rr, wid, aa, profile) in [
                    (
                        along + o.width * 0.9,
                        o.width * 1.8,
                        0.09 * (0.8 + 0.2 * vary),
                        red,
                    ),
                    (along, o.width, (0.8 + 0.2 * vary) * shimmer, green),
                ] {
                    let (x, y) = (cx + rr * ang.cos(), cy + rr * ang.sin() / aspect);
                    seg(x, y, step * 2.6, wid, tilt, aa * a, profile);
                }
            }
        }
    }
}

/// A two-armed golden spiral, seen tilted. It turns half a turn a loop, its own symmetry; a
/// vortex core runs ahead of its rim by a shear that falls off as r^-3/2, then unwinds.
fn paint_spiral(r: &mut Raster, f: &Frame, sp: &Spiral) {
    let [cx, cy] = f.at(sp.x, sp.y, sp.z);
    let rad = sp.r * f.s;
    let (sn, cs) = sp.tilt.to_radians().sin_cos();
    let pitch = PHI.ln() / (PI / 2.0);
    let theta0 = sp.theta0.to_radians() + TAU * SPIN * f.t / LOOP;
    let windup = match sp.flow {
        Flow::Galaxy => 0.0,
        Flow::Eddy => 0.6,
        Flow::Vortex => 1.0,
    } * wind(f.t);
    let ramp = Ramp::new(sp.ramp);
    let over = Blend::Over;
    r.each([cx - rad, cx + rad, cy - rad, cy + rad], |x, y, p| {
        let (dx, dy) = (x - cx, y - cy);
        let (lx, ly) = (dx * cs + dy * sn, (-dx * sn + dy * cs) / sp.squash);
        let rr = lx.hypot(ly) / rad;
        if rr >= 1.0 {
            return;
        }
        let th = ly.atan2(lx);
        let shear = ((rr + 0.35) / 0.35).powf(-1.5);
        let psi = th - rr.max(0.07).ln() / pitch - theta0 - windup * shear;
        let arm = ((1.0 + (2.0 * psi).cos()) / 2.0).powf(sp.p);
        let arm = 0.5 + (arm - 0.5) * smootherstep(0.04, 0.24, rr);
        let core = (-(rr / 0.16).powi(2)).exp();
        let lum = (gauss(rr, 2.4) * (0.12 + 0.88 * arm) * sp.gain + 0.7 * core).clamp(0.0, 1.0);
        let c = ramp.at(lum);
        let a = smootherstep(1.0, 0.5, rr);
        put(p, [c[0] * a, c[1] * a, c[2] * a, a], over, 1.0);
    });
    if sp.flow == Flow::Galaxy {
        // Star-forming knots on Keplerian orbits: ring n turns n times a loop, lit in an arm.
        let top = sp.ramp.len().saturating_sub(1);
        let stops = [
            (0.0, sp.ramp.get(top).map_or(f.scene.palette.ink, |s| s.1)),
            (
                1.0,
                sp.ramp
                    .get(top.saturating_sub(1))
                    .map_or(f.scene.palette.ink, |s| s.1),
            ),
        ];
        for n in 2..6 {
            let nf = n as f32;
            let rn = 0.78 * nf.powf(-2.0 / 3.0);
            for m in 0..2 {
                let ang =
                    sp.theta0.to_radians() + GOLDEN * nf + m as f32 * PI + TAU * nf * f.t / LOOP;
                let phase = ang - rn.ln() / pitch - theta0;
                let on = ((1.0 + (2.0 * phase).cos()) / 2.0).powi(2);
                let (kx, ky) = (rn * ang.cos() * rad, rn * ang.sin() * rad * sp.squash);
                let at = [cx + kx * cs - ky * sn, cy + kx * sn + ky * cs];
                let knot = Profile::glow(&stops, 0.4 * (0.05 + 0.95 * on), 4.5);
                circle(r, at, rad * 0.022, &knot, Blend::Plus, 1.0);
            }
        }
    }
}

/// Ground fog: a periodic chain of soft glows sliding one spacing a loop.
fn paint_fog(r: &mut Raster, f: &Frame, o: &Fog) {
    let [dx, dy] = f.shift(o.z);
    let off = (f.t / LOOP).rem_euclid(1.0);
    let count = (1.2 / o.gap) as i32 + 2;
    for j in -1..count {
        let jf = j as f32;
        let fx = (jf + off) * o.gap + 0.37 * o.gap * (jf * 2.4).sin();
        let fy = o.y + 0.012 * (jf * 1.7).sin();
        let a = o.a * (0.7 + 0.3 * ((jf * PHI).rem_euclid(1.0)));
        let profile = Profile::glow(&[(0.0, o.col), (1.0, o.col)], a, 3.0);
        ellipse(
            r,
            [fx * f.w + dx, fy * f.h + dy],
            [o.rx * f.s, o.ry * f.s],
            0.0,
            &profile,
            f.blend,
            1.0,
        );
    }
}

/// Where the exposure's shoulder starts, as a share of the limit.
const KNEE: f32 = 0.6;
/// Headroom under the limit for the grain and dither still to come.
const HEADROOM: f32 = 0.94;

/// A film shoulder: `y` below the knee is kept, above it rolls off toward `limit`, smoothly.
fn shoulder(y: f32, limit: f32) -> f32 {
    let knee = KNEE * limit;
    if y <= knee || limit <= 0.0 {
        return y.min(limit.max(0.0));
    }
    knee + (limit - knee) * (1.0 - (-(y - knee) / (limit - knee)).exp())
}

/// Sets the sky's exposure so text stays readable over every pixel: a dark sky's highlights
/// roll off under `limit` keeping their hue, a light sky's shadows lift toward its base.
pub fn expose(r: &mut Raster, dark: bool, limit: f32, base: Lin) {
    if dark {
        let top = limit * HEADROOM;
        for p in &mut r.px {
            let y = luminance(*p);
            if y > KNEE * top {
                let k = shoulder(y, top) / y;
                *p = p.map(|v| v * k);
            }
        }
        return;
    }
    let ground = luminance(base);
    let room = (ground - limit / HEADROOM).max(0.0);
    for p in &mut r.px {
        let depth = ground - luminance(*p);
        if depth > KNEE * room && depth > 0.0 {
            let w = 1.0 - shoulder(depth, room) / depth;
            *p = mix_linear(*p, base, w);
        }
    }
}

fn mix_linear(a: Lin, b: Lin, f: f32) -> Lin {
    [0, 1, 2].map(|i| lerp(pick(a, i), pick(b, i), f))
}

/// The 128 by 128 blue-noise tile (void and cluster), ranks as bytes.
const NOISE: &[u8; 16384] = include_bytes!("bluenoise128.bin");

fn noise(x: usize, y: usize, off: [usize; 2]) -> f32 {
    let i = ((y + off[1]) % 128) * 128 + (x + off[0]) % 128;
    (f32::from(NOISE.get(i).copied().unwrap_or(128)) + 0.5) / 256.0
}

/// How finely [`finish`] steps from black to white.
const STEPS: usize = 4096;

/// Grain at `amp`, luminance only and weighted to the mid-tones, sparse colour specks at
/// `speckle`, then a blue-noise dither below one step of eight bits: straight RGBA bytes.
pub fn finish(r: &Raster, amp: f32, speckle: f32) -> Vec<u8> {
    let mut out = Vec::with_capacity(r.px.len().saturating_mul(4));
    // Half a paint's time went to `powf` here. Stepped by square root, the table is within a
    // tenth of a byte of `encode` from black to white.
    let steps: Vec<f32> = (0..=STEPS)
        .map(|i| encode((i as f32 / STEPS as f32).powi(2)) * 255.0)
        .collect();
    let byte = |v: f32| {
        let i = (v.clamp(0.0, 1.0).sqrt() * STEPS as f32 + 0.5) as usize;
        steps.get(i).copied().unwrap_or(255.0)
    };
    for (i, p) in r.px.iter().enumerate() {
        let (x, y) = (i % r.w.max(1), i / r.w.max(1));
        let l = luminance(*p).clamp(0.0, 1.0).cbrt();
        let weight = 0.2 + 0.8 * 4.0 * l * (1.0 - l);
        let g = 1.0 + amp * weight * (noise(x, y, [0, 0]) * 2.0 - 1.0);
        let mut c = p.map(|v| v * g);
        if speckle > 0.0 && noise(x, y, [23, 89]) > 1.0 - 0.0025 {
            let (hue, was) = (noise(x, y, [97, 11]), luminance(c));
            for (k, v) in c.iter_mut().enumerate() {
                *v *= 1.0 + speckle * (TAU * (hue + k as f32 / 3.0)).cos();
            }
            // Invariant: a speck shifts colour only; its light is put back as it was.
            let now = luminance(c);
            if now > 0.0 {
                c = c.map(|v| v * was / now);
            }
        }
        let d = noise(x, y, [61, 37]);
        out.extend(c.map(|v| (byte(v) + d).floor().clamp(0.0, 255.0) as u8));
        out.push(255);
    }
    out
}
