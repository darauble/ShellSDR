//! A band split into narrow channels (HFDL 0.4.5, shared with 2G ALE in
//! 0.6.0, spec 60.3): FFT overlap-save, one forward FFT for the whole band
//! and a small inverse FFT per channel, so the cost grows with the sample
//! rate, not with the channel count. Each channel comes out at `out_rate`
//! (by default at least 9 kHz), low-passed to +/- 1.35 kHz around its offset
//! (WSJT, spec 71.12: +/- 1.6 kHz at 15 kHz or more, `Channelizer::with`).

use std::sync::Arc;

use num_complex::Complex32;
use rustfft::{Fft, FftPlanner};

struct ChanOut {
    k0: isize,
    resid_hz: f64,
    resid_phase: f64,
    ifft: Arc<dyn Fft<f32>>,
}

/// Splits the band into channels at an intermediate rate.
pub struct Channelizer {
    n: usize,
    m: usize,
    hop: usize,
    fwd: Arc<dyn Fft<f32>>,
    h: Vec<Complex32>,
    buf: Vec<Complex32>,
    chans: Vec<ChanOut>,
    block: u64,
    pub out_rate: f64,
}

impl Channelizer {
    /// `offsets`: each channel's signal center relative to the band center (Hz).
    pub fn new(fs: f64, offsets: &[f64]) -> Self {
        Self::with(fs, offsets, 1350.0, 9000.0)
    }

    /// As [`Channelizer::new`], with the channel's cut-off (Hz each side of
    /// its center, -6 dB) and the least output rate: WSJT's channels
    /// (spec 71.12) are +/- 1600 Hz at 15 kHz or more.
    pub fn with(fs: f64, offsets: &[f64], cutoff_hz: f64, min_rate: f64) -> Self {
        // FFT size: about 30 ms of input, a power of two
        let n = ((fs * 0.03) as usize).next_power_of_two().max(1024);
        // output rate at least `min_rate`: M bins
        let mut m = 16usize;
        while (m as f64) * fs / (n as f64) < min_rate {
            m *= 2;
        }
        let m = m.min(n);
        let taps = n / 4 + 1;
        let hop = n - (taps - 1);
        let mut planner = FftPlanner::new();
        let fwd = planner.plan_fft_forward(n);
        // low-pass of the channel: Kaiser-windowed sinc
        let fc = cutoff_hz / fs;
        let mut h: Vec<Complex32> = (0..n)
            .map(|i| {
                if i >= taps {
                    return Complex32::new(0.0, 0.0);
                }
                let x = i as f64 - (taps - 1) as f64 / 2.0;
                let sinc = if x == 0.0 {
                    2.0 * fc
                } else {
                    (2.0 * std::f64::consts::PI * fc * x).sin() / (std::f64::consts::PI * x)
                };
                let w = kaiser(i, taps, 8.0);
                Complex32::new((sinc * w) as f32, 0.0)
            })
            .collect();
        fwd.process(&mut h);
        let scale = 1.0 / n as f32;
        for v in h.iter_mut() {
            *v *= scale;
        }
        let chans = offsets
            .iter()
            .map(|&off| {
                let k0 = (off * n as f64 / fs).round() as isize;
                ChanOut {
                    k0,
                    resid_hz: off - k0 as f64 * fs / n as f64,
                    resid_phase: 0.0,
                    ifft: planner.plan_fft_inverse(m),
                }
            })
            .collect();
        Self {
            n,
            m,
            hop,
            fwd,
            h,
            buf: vec![Complex32::new(0.0, 0.0); n - hop],
            chans,
            block: 0,
            out_rate: fs * m as f64 / n as f64,
        }
    }

    /// The forward FFT's length (its delay is about an eighth of it).
    pub fn fft_len(&self) -> usize {
        self.n
    }

    /// Feed samples; `out[c]` gets channel c's new samples.
    pub fn process(&mut self, x: &[Complex32], out: &mut [Vec<Complex32>]) {
        self.buf.extend_from_slice(x);
        let (n, m, hop) = (self.n, self.m, self.hop);
        let d = n / m;
        let keep = hop / d;
        let skip = (n - hop) / d;
        let mut spec = vec![Complex32::new(0.0, 0.0); n];
        let mut small = vec![Complex32::new(0.0, 0.0); m];
        while self.buf.len() >= n {
            spec.copy_from_slice(&self.buf[..n]);
            self.fwd.process(&mut spec);
            for (ci, ch) in self.chans.iter_mut().enumerate() {
                for (j, s) in small.iter_mut().enumerate() {
                    // bins k0 - m/2 .. k0 + m/2, filter centred on 0
                    let rel = j as isize - (m / 2) as isize;
                    let k = (ch.k0 + rel).rem_euclid(n as isize) as usize;
                    let hk = rel.rem_euclid(n as isize) as usize;
                    s.re = 0.0;
                    s.im = 0.0;
                    *s = spec[k] * self.h[hk];
                }
                // put bin 0 of the channel at index 0
                small.rotate_left(m / 2);
                ch.ifft.process(&mut small);
                // the shift by k0 bins turns per block by 2 pi k0 hop / n:
                // reduced exactly (an angle of hours of samples has no
                // precision left in a float)
                let turns =
                    (ch.k0 as i128 * self.block as i128 * hop as i128).rem_euclid(n as i128) as f64;
                let ph = -2.0 * std::f64::consts::PI * turns / n as f64;
                let rot = Complex32::from_polar(1.0, ph as f32);
                let w = 2.0 * std::f64::consts::PI * ch.resid_hz / self.out_rate;
                for s in &small[skip..skip + keep] {
                    let r = Complex32::from_polar(1.0, -ch.resid_phase as f32);
                    out[ci].push(s * rot * r);
                    ch.resid_phase = (ch.resid_phase + w) % (2.0 * std::f64::consts::PI);
                }
            }
            self.block += 1;
            self.buf.drain(..hop);
        }
    }
}

fn kaiser(i: usize, n: usize, beta: f64) -> f64 {
    fn i0(x: f64) -> f64 {
        let (mut s, mut t) = (1.0, 1.0);
        for k in 1..30 {
            t *= (x / 2.0 / k as f64).powi(2);
            s += t;
        }
        s
    }
    let r = 2.0 * i as f64 / (n - 1) as f64 - 1.0;
    i0(beta * (1.0 - r * r).max(0.0).sqrt()) / i0(beta)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_channel_stays_coherent_after_hours() {
        let fs = 250_000.0;
        let off = 75_940.0;
        let mut c = Channelizer::new(fs, &[off]);
        for start_block in [0u64, 40_000_000] {
            c.block = start_block;
            c.buf.clear();
            c.buf.resize(c.n - c.hop, Complex32::new(0.0, 0.0));
            // the tone 100 Hz above the channel center, phase continuous
            // with the block count
            let t0 = start_block as f64 * c.hop as f64;
            let x: Vec<Complex32> = (0..c.n * 8)
                .map(|i| {
                    let t = (t0 + i as f64) / fs;
                    let a = (2.0 * std::f64::consts::PI * (off + 100.0) * t)
                        .rem_euclid(2.0 * std::f64::consts::PI);
                    Complex32::from_polar(1.0, a as f32)
                })
                .collect();
            let mut out = vec![Vec::new()];
            c.process(&x, &mut out);
            let y = &out[0][out[0].len() / 2..];
            // the step between samples is 2 pi 100 / out_rate everywhere
            let want = 2.0 * std::f64::consts::PI * 100.0 / c.out_rate;
            for w in y.windows(2) {
                let d = (w[1] * w[0].conj()).arg() as f64;
                assert!(
                    (d - want).abs() < 0.05,
                    "block {start_block}: step {d}, want {want}"
                );
            }
        }
    }
}
