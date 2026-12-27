//! Tone curves that are drawn live: the intelligent equaliser, the makeup of the music
//! mode and the 10-band equaliser of the personal profiles.
//!
//! A filter that is changed while it plays clicks, so none is. The sound runs through a
//! bank of fixed resonators side by side, and a curve is how much of each is added to it.
//! Those amounts are plain faders (dolby.rs), found here by least squares.
use crate::fir::{self, C64, FREQS, SR};
use std::f64::consts::PI;

pub const EQ_BANDS: [f64; 10] =
    [32.0, 64.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];
pub const EQ_MAX: f64 = 12.0;

/// The intelligent equaliser: name and target curve (ieq_*), 1/16 dB.
const IEQ: [(&str, [f64; 20]); 3] = [
    ("detailed", [
        150.0, 142.0, 188.0, 216.0, 189.0, 195.0, 202.0, 199.0, 210.0, 225.0,
        230.0, 236.0, 235.0, 235.0, 214.0, 165.0, 112.0, 49.0, -24.0, -217.0,
    ]),
    ("balanced", [
        157.0, 167.0, 218.0, 218.0, 203.0, 188.0, 192.0, 192.0, 205.0, 213.0,
        218.0, 209.0, 193.0, 159.0, 134.0, 97.0, 71.0, 22.0, -90.0, -283.0,
    ]),
    ("warm", [
        114.0, 146.0, 183.0, 169.0, 170.0, 128.0, 103.0, 90.0, 98.0, 126.0,
        127.0, 140.0, 96.0, 85.0, 80.0, 66.0, 38.0, -32.0, -132.0, -275.0,
    ]),
];
pub const TONES: [&str; 4] = ["off", IEQ[0].0, IEQ[1].0, IEQ[2].0];

/// What a mode adds to the speaker calibration.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tone {
    /// dB at the bands of the DAX3 file.
    pub fixed: [f64; 20],
    /// dB at EQ_BANDS.
    pub eq: [f64; 10],
}

impl Tone {
    pub const FLAT: Tone = Tone { fixed: [0.0; 20], eq: [0.0; 10] };

    /// `amount` is ieq-amount: percent of the target curve.
    pub fn ieq(name: &str, amount: f64) -> Tone {
        let mut t = Tone::FLAT;
        if let Some((_, target)) = IEQ.iter().find(|(n, _)| *n == name) {
            t.fixed = target.map(|v| v / 16.0 * amount / 100.0);
        }
        t
    }

    pub fn db(&self, f: f64) -> f64 {
        fir::interp(&FREQS, &self.fixed, f) + fir::interp(&EQ_BANDS, &self.eq, f)
    }
}

/// Two resonators per octave.
const SECTIONS: usize = 20;
pub const Q: f64 = 1.5;
/// Faders of the bank: the sound itself, then band and low pass of each section.
pub const PARTS: usize = 1 + 2 * SECTIONS;

/// The fixed filters: PipeWire's name for the shape, and the frequency.
pub fn sections() -> impl Iterator<Item = (&'static str, f64)> {
    let (lo, hi) = (EQ_BANDS[0], EQ_BANDS[9]);
    (0..SECTIONS).flat_map(move |i| {
        let f = lo * (hi / lo).powf(i as f64 / (SECTIONS - 1) as f64);
        [("bq_bandpass", f), ("bq_lowpass", f)]
    })
}

/// The same filters as PipeWire computes them (RBJ cookbook).
fn biquad((shape, f): (&str, f64)) -> ([f64; 3], [f64; 3]) {
    let (sin, cos) = (2.0 * PI * f / f64::from(SR)).sin_cos();
    let alpha = sin / (2.0 * Q);
    let low = (1.0 - cos) / 2.0;
    let b = if shape == "bq_bandpass" { [alpha, 0.0, -alpha] } else { [low, 2.0 * low, low] };
    (b, [1.0 + alpha, -2.0 * cos, 1.0 - alpha])
}

fn response((b, a): &([f64; 3], [f64; 3]), f: f64) -> C64 {
    let (sin, cos) = (2.0 * PI * f / f64::from(SR)).sin_cos();
    let z = C64(cos, -sin);
    let at = |c: &[f64; 3]| {
        let zz = z.mul(z);
        C64(c[0] + c[1] * z.0 + c[2] * zz.0, c[1] * z.1 + c[2] * zz.1)
    };
    let (n, d) = (at(b), at(a));
    let m = d.0 * d.0 + d.1 * d.1;
    C64((n.0 * d.0 + n.1 * d.1) / m, (n.1 * d.0 - n.0 * d.1) / m)
}

fn grid() -> impl Iterator<Item = f64> {
    const POINTS: usize = 160;
    (0..POINTS).map(|k| 25.0 * 800f64.powf(k as f64 / (POINTS - 1) as f64)) // 25 Hz to 20 kHz
}

/// How much of each part gives this curve. All zero = the sound untouched.
pub fn amounts(tone: &Tone) -> [f64; PARTS] {
    let mut x = [0.0; PARTS];
    if *tone == Tone::FLAT {
        return x;
    }
    let target = fir::minphase(|f| tone.db(f));
    let bank: Vec<_> = sections().map(biquad).collect();
    let mut m = vec![[0.0; PARTS + 1]; PARTS]; // normal equations
    for f in grid() {
        let k = f * fir::N as f64 / f64::from(SR);
        let (i, t) = (k as usize, k.fract());
        let (p, q) = (target[i], target[i + 1]);
        let want = C64(p.0 * (1.0 - t) + q.0 * t - 1.0, p.1 * (1.0 - t) + q.1 * t);
        // Weighted so that an error counts the same in dB everywhere.
        let w = 10f64.powf(-tone.db(f) / 10.0);
        let mut row = [C64(1.0, 0.0); PARTS];
        for (r, s) in row[1..].iter_mut().zip(&bank) {
            *r = response(s, f);
        }
        for i in 0..PARTS {
            for j in 0..PARTS {
                m[i][j] += w * (row[i].0 * row[j].0 + row[i].1 * row[j].1);
            }
            m[i][PARTS] += w * (row[i].0 * want.0 + row[i].1 * want.1);
        }
    }
    // Gauss. The small addition keeps the amounts small where the choice is free.
    for i in 0..PARTS {
        m[i][i] += 1e-4;
    }
    for i in 0..PARTS {
        let pivot = m[i];
        for row in m.iter_mut().skip(i + 1) {
            let f = row[i] / pivot[i];
            for (v, p) in row.iter_mut().zip(&pivot).skip(i) {
                *v -= f * p;
            }
        }
    }
    for i in (0..PARTS).rev() {
        let known: f64 = (i + 1..PARTS).map(|j| m[i][j] * x[j]).sum();
        x[i] = (m[i][PARTS] - known) / m[i][i];
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worst(t: &Tone, at: impl Iterator<Item = f64>) -> f64 {
        let x = amounts(t);
        let bank: Vec<_> = sections().map(biquad).collect();
        at.map(|f| {
            let mut sum = C64(1.0 + x[0], 0.0);
            for (g, s) in x[1..].iter().zip(&bank) {
                let r = response(s, f);
                sum = sum.add(C64(g * r.0, g * r.1));
            }
            (10.0 * (sum.0 * sum.0 + sum.1 * sum.1).log10() - t.db(f)).abs()
        })
        .fold(0.0, f64::max)
    }

    fn eq(eq: [f64; 10]) -> Tone {
        Tone { eq, ..Tone::FLAT }
    }

    #[test]
    fn neutral_leaves_the_sound_alone() {
        assert_eq!(amounts(&Tone::FLAT), [0.0; PARTS]);
        assert_eq!(Tone::ieq("off", 10.0), Tone::FLAT);
    }

    #[test]
    fn the_bank_draws_the_curve_that_was_asked_for() {
        for name in &TONES[1..] {
            for amount in [4.0, 5.0, 10.0] {
                assert!(worst(&Tone::ieq(name, amount), grid()) < 0.1, "{name} {amount}");
            }
        }
        for band in 0..10 {
            for db in [-12.0, -0.5, 0.5, 12.0] {
                let mut g = [0.0; 10];
                g[band] = db;
                assert!(worst(&eq(g), grid()) < 0.5, "band {band} {db} dB: {}", worst(&eq(g), grid()));
            }
        }
        assert!(worst(&eq([12.0; 10]), grid()) < 0.1);
        assert!(worst(&eq([-12.0; 10]), grid()) < 0.1);
        // The hardest curve there is: neighbours 24 dB apart.
        let zigzag = std::array::from_fn(|i| if i % 2 == 0 { 12.0 } else { -12.0 });
        let e = worst(&eq(zigzag), EQ_BANDS.into_iter());
        assert!(e < 1.0, "{e}");
    }

    #[test]
    fn the_amounts_stay_within_reach_of_a_fader() {
        let zigzag = std::array::from_fn(|i| if i % 2 == 0 { 12.0 } else { -12.0 });
        for t in [eq(zigzag), eq([12.0; 10]), eq([-12.0; 10])] {
            assert!(amounts(&t).iter().all(|v| v.abs() < 20.0));
        }
    }
}
