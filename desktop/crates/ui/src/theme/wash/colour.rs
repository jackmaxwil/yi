//! Colour for the scene painter: linear light, Oklab, ramps blended through Oklab, and the
//! falloffs every soft edge is made of.

use yd_core::tokens::Rgba;

/// Linear-light RGB.
pub type Lin = [f32; 3];

/// The golden ratio: placements, radii, depths and steps of the scenes all come from it.
pub const PHI: f32 = std::f32::consts::GOLDEN_RATIO;

/// `1 / phi^n`, the ladder every size and strength is read from; a negative `n` climbs it.
pub const fn rung(n: i32) -> f32 {
    let (mut at, mut left) = (1.0, n.unsigned_abs());
    while left > 0 {
        at *= PHI;
        left -= 1;
    }
    if n > 0 { 1.0 / at } else { at }
}

fn decode(channel: u8) -> f32 {
    let c = f32::from(channel) / 255.0;
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// A theme colour in linear light; its alpha is the caller's.
pub fn lin(value: Rgba) -> Lin {
    [decode(value.r), decode(value.g), decode(value.b)]
}

/// One linear channel as sRGB in 0..=1.
pub fn encode(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// A linear colour back as a theme colour, for the tokens a palette derives.
pub fn rgba(c: Lin) -> Rgba {
    let byte = |v: f32| (encode(v) * 255.0).round().clamp(0.0, 255.0) as u8;
    yd_core::tokens::rgb(byte(c[0]), byte(c[1]), byte(c[2]))
}

pub fn oklab(c: Lin) -> [f32; 3] {
    let [r, g, b] = c.map(|v| v.max(0.0));
    let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_99 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

pub fn from_oklab([l_, a, b]: [f32; 3]) -> Lin {
    let l = (l_ + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m = (l_ - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s = (l_ - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    [
        (4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s).max(0.0),
        (-1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s).max(0.0),
        (-0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s).max(0.0),
    ]
}

/// `a` toward `b` by `f`, through Oklab: the mid-tones stay clean.
pub fn mix(a: Lin, b: Lin, f: f32) -> Lin {
    let (x, y) = (oklab(a), oklab(b));
    from_oklab([0, 1, 2].map(|i| lerp(x[i], y[i], f)))
}

pub fn lerp(a: f32, b: f32, f: f32) -> f32 {
    a + (b - a) * f
}

/// 0 at `e0`, 1 at `e1`, with zero first and second derivatives at both ends.
pub fn smootherstep(e0: f32, e1: f32, x: f32) -> f32 {
    let span = e1 - e0;
    if span == 0.0 {
        return if x < e0 { 0.0 } else { 1.0 };
    }
    let u = ((x - e0) / span).clamp(0.0, 1.0);
    u * u * u * (u * (u * 6.0 - 15.0) + 10.0)
}

/// A Gaussian over `p` in 0..=1 that reaches exactly 0 at 1: the falloff of every glow.
pub fn gauss(p: f32, k: f32) -> f32 {
    let p = p.clamp(0.0, 1.0);
    let floor = (-k).exp();
    ((-k * p * p).exp() - floor) / (1.0 - floor)
}

/// Samples a colour ramp once: anchors interpolated in Oklab, read back by linear lookup.
#[derive(Clone)]
pub struct Ramp {
    lut: Vec<Lin>,
}

impl Ramp {
    const STEPS: usize = 64;

    pub fn new(anchors: &[(f32, Rgba)]) -> Self {
        let linear: Vec<(f32, Lin)> = anchors.iter().map(|(p, c)| (*p, lin(*c))).collect();
        Self::linear(&linear)
    }

    pub fn linear(anchors: &[(f32, Lin)]) -> Self {
        let labs: Vec<(f32, [f32; 3])> = anchors.iter().map(|(p, c)| (*p, oklab(*c))).collect();
        let lut = (0..Self::STEPS)
            .map(|i| {
                let x = i as f32 / (Self::STEPS - 1) as f32;
                from_oklab(interp(&labs, x))
            })
            .collect();
        Self { lut }
    }

    pub fn flat(colour: Rgba) -> Self {
        Self::new(&[(0.0, colour), (1.0, colour)])
    }

    pub fn at(&self, x: f32) -> Lin {
        let last = self.lut.len().saturating_sub(1);
        let f = x.clamp(0.0, 1.0) * last as f32;
        let i = (f.floor() as usize).min(last);
        let j = (i + 1).min(last);
        match (self.lut.get(i), self.lut.get(j)) {
            (Some(a), Some(b)) => {
                let t = f - i as f32;
                [0, 1, 2].map(|c| lerp(a[c], b[c], t))
            }
            _ => [0.0; 3],
        }
    }
}

fn interp(labs: &[(f32, [f32; 3])], x: f32) -> [f32; 3] {
    let Some(first) = labs.first() else {
        return [0.0; 3];
    };
    if x <= first.0 {
        return first.1;
    }
    for pair in labs.windows(2) {
        if let [(p0, a), (p1, b)] = pair
            && x <= *p1
        {
            let t = if p1 > p0 { (x - p0) / (p1 - p0) } else { 1.0 };
            return [0, 1, 2].map(|i| lerp(a[i], b[i], t));
        }
    }
    labs.last().map_or([0.0; 3], |last| last.1)
}

/// WCAG relative luminance of a linear colour.
pub fn luminance(c: Lin) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// WCAG contrast of two luminances.
#[cfg(test)]
pub fn contrast(a: f32, b: f32) -> f32 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;
    use yd_core::tokens::rgb;

    /// Dies when Oklab round-trips drift, which would tint every soft edge.
    #[test]
    fn oklab_round_trips_a_colour() {
        let c = lin(rgb(0xff, 0x7a, 0x1a));
        let back = from_oklab(oklab(c));
        for i in 0..3 {
            assert!((back[i] - c[i]).abs() < 1e-3, "{back:?} != {c:?}");
        }
    }

    /// Dies when a glow's falloff does not reach nothing at its rim: a visible hard ring.
    #[test]
    fn a_glow_fades_to_nothing_at_its_rim() {
        assert!((gauss(0.0, 4.5) - 1.0).abs() < 1e-6);
        assert!(gauss(1.0, 4.5).abs() < 1e-6);
    }
}
