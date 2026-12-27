//! Pure-Rust 48 kHz minimum-phase FIR impulse response generator (Cooley-Tukey Radix-2 FFT)
//! for Xiaomi REDMI Book Pro 16 2025 (TM2409 / 1D72:2409) built-in speakers.
use crate::sys;
use std::f64::consts::PI;
use std::fs;
use std::path::Path;

pub const SR: u32 = 48_000;
/// Points of the Fourier transform.
pub const N: usize = 16384;
/// Long enough to follow the curve at 47 Hz.
const TAPS: usize = 2048;

/// Band centres of the DAX3 file.
pub const FREQS: [f64; 20] = [
    47.0, 141.0, 234.0, 328.0, 469.0, 656.0, 844.0, 1031.0, 1313.0, 1688.0,
    2250.0, 3000.0, 3750.0, 4688.0, 5813.0, 7125.0, 9000.0, 11250.0, 13875.0, 19688.0,
];
const MAIN_DB: [f64; 20] = [
    5.0, 8.0, 8.0, 6.0, 1.0, -1.0, 0.0, 0.0, 3.0, 3.0,
    2.0, 0.0, 0.0, 3.0, 3.0, 4.0, 6.0, 9.0, 8.0, 6.0,
];
const VOICE_DB: [f64; 20] = [
    0.0, 0.0, 0.0, 0.0, 6.0, 1.0, 0.0, 0.0, 3.0, 3.0,
    2.0, 0.0, 0.0, 3.0, 3.0, 4.0, 0.0, 0.0, 0.0, 0.0,
];
/// Below the lowest band the speakers only move air: a steep cut that is 0.1 dB at 47 Hz.
const SUBSONIC_HZ: f64 = 30.0;

/// The speaker calibration (audio-optimizer-bands): name, band gains in dB.
pub const CURVES: [(&str, [f64; 20]); 2] = [
    ("main", MAIN_DB),
    ("voice", VOICE_DB),
];
pub const MAIN: usize = 0;
pub const VOICE: usize = 1;

pub fn file_name(curve: &str) -> String {
    format!("cal-{curve}.wav")
}

#[derive(Copy, Clone)]
pub struct C64(pub f64, pub f64);

impl C64 {
    pub fn add(self, o: Self) -> Self { C64(self.0 + o.0, self.1 + o.1) }
    fn sub(self, o: Self) -> Self { C64(self.0 - o.0, self.1 - o.1) }
    pub fn mul(self, o: Self) -> Self { C64(self.0 * o.0 - self.1 * o.1, self.0 * o.1 + self.1 * o.0) }
    fn exp(self) -> Self {
        let r = self.0.exp();
        C64(r * self.1.cos(), r * self.1.sin())
    }
}

fn fft_in_place(buf: &mut [C64], inverse: bool) {
    let n = buf.len();
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            buf.swap(i, j);
        }
    }
    let sign = if inverse { 1.0 } else { -1.0 };
    let mut len = 2;
    while len <= n {
        let half = len / 2;
        let ang = sign * 2.0 * PI / (len as f64);
        let wlen = C64(ang.cos(), ang.sin());
        for start in (0..n).step_by(len) {
            let mut w = C64(1.0, 0.0);
            for k in 0..half {
                let u = buf[start + k];
                let v = buf[start + k + half].mul(w);
                buf[start + k] = u.add(v);
                buf[start + k + half] = u.sub(v);
                w = w.mul(wlen);
            }
        }
        len <<= 1;
    }
    if inverse {
        let inv = 1.0 / (n as f64);
        for x in buf.iter_mut() {
            x.0 *= inv;
            x.1 *= inv;
        }
    }
}

/// Gain in dB at a frequency, on a smooth curve through the points; level outside them.
pub fn interp<const K: usize>(freqs: &[f64; K], gains: &[f64; K], f: f64) -> f64 {
    let Some(i) = freqs.iter().position(|x| f < *x) else { return gains[K - 1] };
    if i == 0 {
        return gains[0];
    }
    let t = (f / freqs[i - 1]).ln() / (freqs[i] / freqs[i - 1]).ln();
    let t = 0.5 * (1.0 - (PI * t).cos());
    gains[i - 1] * (1.0 - t) + gains[i] * t
}

fn calibration_db(freq: f64, gains: &[f64; 20]) -> f64 {
    if freq <= 0.0 {
        return -60.0;
    }
    let cut = -10.0 * (1.0 + (SUBSONIC_HZ / freq).powi(8)).log10();
    let (last, nyquist) = (FREQS[19], f64::from(SR) / 2.0);
    let fade = if freq > last { ((nyquist - freq) / (nyquist - last)).max(0.0) } else { 1.0 };
    (interp(&FREQS, gains, freq) * fade + cut).clamp(-60.0, 12.0)
}

/// The response with this gain in dB and the least delay, at every point up to N.
pub fn minphase(db: impl Fn(f64) -> f64) -> Vec<C64> {
    let mut buf = vec![C64(0.0, 0.0); N];
    for k in 0..=N / 2 {
        let val = db(k as f64 * f64::from(SR) / N as f64) * 10f64.ln() / 20.0;
        buf[k] = C64(val, 0.0);
        buf[(N - k) % N] = C64(val, 0.0);
    }
    fft_in_place(&mut buf, true);
    let mut cep = vec![C64(0.0, 0.0); N];
    cep[0] = C64(buf[0].0, 0.0);
    for k in 1..N / 2 {
        cep[k] = C64(2.0 * buf[k].0, 0.0);
    }
    cep[N / 2] = C64(buf[N / 2].0, 0.0);
    fft_in_place(&mut cep, false);
    for x in cep.iter_mut() {
        *x = x.exp();
    }
    cep
}

fn make_minphase_ir(gains: &[f64; 20]) -> Vec<f32> {
    let mut ir = minphase(|f| calibration_db(f, gains));
    fft_in_place(&mut ir, true);

    let mut out = vec![0.0f32; TAPS];
    let fade = 256usize;
    for i in 0..TAPS {
        let mut s = ir[i].0;
        if i >= TAPS - fade {
            let fi = (i - (TAPS - fade)) as f64;
            s *= 0.5 * (1.0 + (PI * fi / fade as f64).cos());
        }
        out[i] = s as f32;
    }
    out
}

fn write_wav_atomic(path: &Path, samples: &[f32]) -> std::io::Result<()> {
    let data_bytes = (samples.len() * 4) as u32;
    let riff_size = 4 + 8 + 16 + 8 + data_bytes;
    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&riff_size.to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
    buf.extend_from_slice(&1u16.to_le_bytes()); // Mono
    buf.extend_from_slice(&SR.to_le_bytes());
    buf.extend_from_slice(&(SR * 4).to_le_bytes());
    buf.extend_from_slice(&4u16.to_le_bytes());
    buf.extend_from_slice(&32u16.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        buf.extend_from_slice(&s.to_le_bytes());
    }
    sys::wr_atomic(path, &buf)
}

/// Write the calibration curves the filter graph loads (dolby.rs).
pub fn generate_all(out_dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(out_dir)?;
    for (name, gains) in &CURVES {
        write_wav_atomic(&out_dir.join(file_name(name)), &make_minphase_ir(gains))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_roundtrip_identity() {
        let mut buf = [C64(0.0, 0.0); 64];
        for (i, slot) in buf.iter_mut().enumerate() {
            slot.0 = (i as f64 * 0.37).sin();
        }
        let orig = buf;
        fft_in_place(&mut buf, false);
        fft_in_place(&mut buf, true);
        for (a, b) in orig.iter().zip(buf.iter()) {
            assert!((a.0 - b.0).abs() < 1e-11);
            assert!((a.1 - b.1).abs() < 1e-11);
        }
    }

    #[test]
    fn minphase_ir_is_finite_causal_and_bounded() {
        let ir = make_minphase_ir(&MAIN_DB);
        assert_eq!(ir.len(), TAPS);
        assert!(ir.iter().all(|s| s.is_finite()));
        let head_e: f64 = ir[..64].iter().map(|&x| (x as f64).powi(2)).sum();
        let tail_e: f64 = ir[TAPS - 64..].iter().map(|&x| (x as f64).powi(2)).sum();
        assert!(head_e > tail_e * 100.0);
        assert!(ir[TAPS - 1].abs() < 1e-4);
    }

    #[test]
    fn filters_follow_the_file_at_every_band() {
        for (name, gains) in &CURVES {
            let ir = make_minphase_ir(gains);
            for (f, want) in FREQS.iter().zip(gains) {
                let (mut re, mut im) = (0.0, 0.0);
                for (n, x) in ir.iter().enumerate() {
                    let a = 2.0 * PI * f * n as f64 / SR as f64;
                    re += f64::from(*x) * a.cos();
                    im -= f64::from(*x) * a.sin();
                }
                let got = 10.0 * (re * re + im * im).log10();
                assert!((got - want).abs() < 0.35, "{name} {f} Hz: {got:.2} dB, file says {want:.2}");
            }
        }
    }

    #[test]
    fn wav_header_matches_ieee_float_48k() {
        let dir = std::env::temp_dir().join(format!("redmi-fir-test-{}", std::process::id()));
        generate_all(&dir).expect("generate wavs");
        let bytes = fs::read(dir.join("cal-main.wav")).expect("read wav");
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(u16::from_le_bytes([bytes[20], bytes[21]]), 3);
        assert_eq!(u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]), 48_000);
        assert_eq!(bytes.len(), 44 + TAPS * 4);
        let _ = fs::remove_dir_all(&dir);
    }
}
