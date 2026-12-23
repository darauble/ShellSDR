//! IF noise reduction on channel IQ (spec 72.2, NR step 2, 0.6.27-b): the
//! log-spectral-amplitude MMSE estimator (Ephraim and Malah), after
//! SDR++Brown's `IFNRLogMMSE` (`misc_modules/noise_reduction_logmmse`,
//! GPL-3.0, itself ported from `rajivpoddar/logmmse`).
//!
//! - Frames of 20 ms, half overlapping, a Hann window, a complex FFT of
//!   twice the frame (zero-padded). Each bin's gain is `A·exp(E1(v)/2)`
//!   with the decision-directed a-priori SNR (`aa` 0.98, floor -25 dB)
//!   and the a-posteriori SNR capped at 40; the frames are added back
//!   (overlap-add), so with every gain 1 the output is the input, delayed.
//! - The noise: at first the mean of the first 12 frames, smoothed across
//!   the bins. Then, as Brown's wideband estimate: the bins' magnitudes over
//!   the last frames (200, or 2000 for a short FFT), each bin's mean and
//!   variance, every 4th frame; the bins whose variance is below the
//!   commonest variance (a histogram of its logarithm, every 12th frame,
//!   followed slowly) are
//!   noise, their mean squared is the noise there, and the other bins are
//!   filled in between. The outer 15 % of the channel (the channelizer's
//!   edges) is never taken as noise.
//! - `amount` scales the noise subtracted (Brown's compensation: 1 all of
//!   it).
//!
//! Different from Brown: the output is the same length as the input and
//! delayed by a constant number of samples (the first 12 frames pass with
//! gain 1 while the noise is first measured), so a stream's sample count
//! stays its time; the output is not multiplied by 4; the variance is
//! exact over the history.

use std::collections::VecDeque;
use std::sync::Arc;

use num_complex::Complex32;
use rustfft::{Fft, FftPlanner};

/// Frames measured before any is reduced.
const NOISE_FRAMES: usize = 12;
/// Frames of history before the noise is followed.
const FOLLOW_AFTER: usize = 100;
const AA: f32 = 0.98;
const GAMMA_MAX: f32 = 40.0;
const HIST_BUCKETS: usize = 1000;
/// The noise follows every this many frames (40 ms; Brown: every frame),
/// its threshold every this many of those.
const FOLLOW_EVERY: usize = 4;
const HIST_EVERY: usize = 3;

pub struct LogMmse {
    slen: usize,
    hop: usize,
    nfft: usize,
    win: Vec<f32>,
    fwd: Arc<dyn Fft<f32>>,
    inv: Arc<dyn Fft<f32>>,
    buf: Vec<Complex32>,
    scratch: Vec<Complex32>,
    /// Input waiting for a whole frame.
    pending: Vec<Complex32>,
    /// The second half of the last frame, to add to the next.
    x_old: Vec<Complex32>,
    out: Vec<Complex32>,
    /// The cleaned power of the last frame (none before the first).
    xk_prev: Option<Vec<f32>>,
    /// The frame's magnitudes.
    sig: Vec<f32>,
    noise_mu2: Vec<f32>,
    /// `amount / noise_mu2` per bin (no division in the bins' loop).
    inv_noise: Vec<f32>,
    /// Frames seen, and the sum of the first ones' magnitudes.
    frames: usize,
    first_sum: Vec<f32>,
    history: VecDeque<Vec<f32>>,
    hist_len: usize,
    sum: Vec<f64>,
    sumsq: Vec<f64>,
    threshold: Option<f64>,
    amount: f32,
}

impl LogMmse {
    /// For channel IQ at `rate` Hz; `amount` the share of the noise taken
    /// out (1 = all).
    pub fn new(rate: f64, amount: f32) -> Self {
        let mut slen = (0.02 * rate).floor() as usize;
        slen += slen % 2;
        let slen = slen.max(16);
        let hop = slen / 2;
        // twice the frame (Brown), up to a power of two: a fast FFT (20 ms
        // at 31 250 Hz is 1252 = 4 * 313 points, slow with that prime)
        let nfft = (2 * slen).next_power_of_two();
        // Hann, scaled so that its halves add to 1 (Brown: win·len2/Σwin)
        let hann: Vec<f32> = (0..slen)
            .map(|i| 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / slen as f64).cos())
            .map(|w| w as f32)
            .collect();
        let s: f32 = hann.iter().sum();
        let win = hann.iter().map(|w| w * hop as f32 / s).collect();
        let mut planner = FftPlanner::new();
        let fwd = planner.plan_fft_forward(nfft);
        let inv = planner.plan_fft_inverse(nfft);
        let scratch_len = fwd
            .get_inplace_scratch_len()
            .max(inv.get_inplace_scratch_len());
        Self {
            slen,
            hop,
            nfft,
            win,
            fwd,
            inv,
            buf: vec![Complex32::default(); nfft],
            scratch: vec![Complex32::default(); scratch_len],
            pending: Vec::new(),
            x_old: vec![Complex32::default(); hop],
            out: Vec::new(),
            xk_prev: None,
            sig: vec![0.0; nfft],
            noise_mu2: Vec::new(),
            inv_noise: Vec::new(),
            frames: 0,
            first_sum: vec![0.0; nfft],
            history: VecDeque::new(),
            hist_len: if nfft < 1000 { 2000 } else { 200 },
            sum: vec![0.0; nfft],
            sumsq: vec![0.0; nfft],
            threshold: None,
            amount: amount.clamp(0.05, 4.0),
        }
    }

    pub fn set_amount(&mut self, amount: f32) {
        self.amount = amount.clamp(0.05, 4.0);
        self.set_inv_noise();
    }

    fn set_inv_noise(&mut self) {
        let a = self.amount;
        self.inv_noise.clear();
        self.inv_noise
            .extend(self.noise_mu2.iter().map(|n| a / n.max(1e-30)));
    }

    /// The constant delay from input to output (samples).
    pub fn delay(&self) -> usize {
        self.slen
    }

    /// Clean `iq` in place: the same number of samples comes out, delayed.
    pub fn process(&mut self, iq: &mut [Complex32]) {
        if self.pending.is_empty() && self.out.is_empty() {
            // the delay: a frame of silence ahead, so a block's worth of
            // output is always there
            self.out.resize(self.slen, Complex32::default());
        }
        self.pending.extend_from_slice(iq);
        let mut at = 0;
        while self.pending.len() - at >= self.slen {
            self.frame(at);
            at += self.hop;
        }
        self.pending.drain(..at);
        let n = iq.len().min(self.out.len());
        iq[..n].copy_from_slice(&self.out[..n]);
        for z in &mut iq[n..] {
            *z = Complex32::default();
        }
        self.out.drain(..n);
    }

    fn frame(&mut self, at: usize) {
        let nfft = self.nfft;
        for (i, b) in self.buf.iter_mut().enumerate() {
            *b = if i < self.slen {
                self.pending[at + i] * self.win[i]
            } else {
                Complex32::default()
            };
        }
        self.fwd
            .process_with_scratch(&mut self.buf, &mut self.scratch);
        let mut sig = std::mem::take(&mut self.sig);
        for (x, z) in sig.iter_mut().zip(&self.buf) {
            *x = z.norm();
        }
        for z in 1..nfft {
            if sig[z] == 0.0 {
                sig[z] = sig[z - 1];
            }
        }
        self.frames += 1;
        self.remember(&sig);
        if self.frames <= NOISE_FRAMES {
            for (s, x) in self.first_sum.iter_mut().zip(&sig) {
                *s += x;
            }
            if self.frames == NOISE_FRAMES {
                let mean: Vec<f32> = self
                    .first_sum
                    .iter()
                    .map(|s| s / NOISE_FRAMES as f32)
                    .collect();
                let w = 120.min(nfft / 4).max(1);
                self.noise_mu2 = moving_average(&mean, w).iter().map(|m| m * m).collect();
                self.set_inv_noise();
            }
        } else {
            if self.history.len() > FOLLOW_AFTER && self.frames.is_multiple_of(FOLLOW_EVERY) {
                self.follow_noise();
            }
            self.apply_gains(&sig);
        }
        self.sig = sig;
        self.inv
            .process_with_scratch(&mut self.buf, &mut self.scratch);
        let k = 1.0 / nfft as f32;
        for i in 0..self.hop {
            self.out.push(self.x_old[i] + self.buf[i] * k);
        }
        for i in 0..self.hop {
            self.x_old[i] = self.buf[self.hop + i] * k;
        }
    }

    /// Each bin of `buf` times its gain.
    fn apply_gains(&mut self, sig: &[f32]) {
        let ksi_min = 10f32.powf(-2.5);
        let first = self.xk_prev.is_none();
        let mut xk = self.xk_prev.take().unwrap_or_else(|| vec![0.0; self.nfft]);
        for z in 0..self.nfft {
            let inv = self.inv_noise[z];
            let s2 = sig[z] * sig[z];
            let gammak = (s2 * inv).min(GAMMA_MAX);
            let ksi = if first {
                AA + (1.0 - AA) * (gammak - 1.0).max(0.0)
            } else {
                (AA * xk[z] * inv + (1.0 - AA) * (gammak - 1.0).max(0.0)).max(ksi_min)
            };
            let a = ksi / (1.0 + ksi);
            let hw = a * lsa_factor(a * gammak);
            let hw = if hw.is_finite() { hw } else { 1.0 };
            self.buf[z] *= hw;
            xk[z] = (sig[z] * hw) * (sig[z] * hw);
        }
        self.xk_prev = Some(xk);
    }

    /// Keep a frame's magnitudes in the history and its sums.
    fn remember(&mut self, sig: &[f32]) {
        for (z, &x) in sig.iter().enumerate() {
            self.sum[z] += f64::from(x);
            self.sumsq[z] += f64::from(x) * f64::from(x);
        }
        // the oldest frame's place is used again for the newest
        let mut slot = None;
        while self.history.len() >= self.hist_len {
            let old = self.history.pop_front().expect("a frame");
            for (z, &x) in old.iter().enumerate() {
                self.sum[z] -= f64::from(x);
                self.sumsq[z] -= f64::from(x) * f64::from(x);
            }
            slot = Some(old);
        }
        let mut v = slot.unwrap_or_default();
        v.clear();
        v.extend_from_slice(sig);
        self.history.push_back(v);
    }

    /// Brown's wideband noise estimate (see the module's notes).
    fn follow_noise(&mut self) {
        let n = self.history.len() as f64;
        let nfft = self.nfft;
        let edge = nfft * 15 / 100;
        let var: Vec<Option<f64>> = (0..nfft)
            .map(|z| {
                let inner = (z as isize - (nfft / 2) as isize).unsigned_abs() >= edge;
                let m = self.sum[z] / n;
                inner.then(|| (self.sumsq[z] / n - m * m).max(1e-30))
            })
            .collect();
        if self.threshold.is_none() || (self.frames / FOLLOW_EVERY).is_multiple_of(HIST_EVERY) {
            let logs: Vec<f64> = var.iter().flatten().map(|v| v.log10()).collect();
            if let Some(mode) = commonest(&logs) {
                let t = 10f64.powf(mode);
                self.threshold = Some(self.threshold.map_or(t, |p| 0.9 * p + 0.1 * t));
            }
        }
        let Some(thr) = self.threshold else { return };
        let mut noise: Vec<Option<f32>> = (0..nfft)
            .map(|z| {
                let m = self.sum[z] / n;
                var[z].filter(|v| *v < thr).map(|_| (m * m) as f32)
            })
            .collect();
        if fill_holes(&mut noise) {
            self.noise_mu2 = noise.into_iter().map(|x| x.unwrap_or(0.0)).collect();
            self.set_inv_noise();
        }
    }
}

/// The middle of the most crowded of 1000 buckets between the least and the
/// greatest value.
fn commonest(v: &[f64]) -> Option<f64> {
    let lo = v.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if !lo.is_finite() || !hi.is_finite() {
        return None;
    }
    let width = (hi - lo).max(1e-12);
    let mut buckets = vec![0usize; HIST_BUCKETS + 1];
    for x in v {
        buckets[((x - lo) / width * HIST_BUCKETS as f64) as usize] += 1;
    }
    let (ix, _) = buckets
        .iter()
        .enumerate()
        .max_by_key(|(i, c)| (**c, usize::MAX - i))?;
    Some(lo + ix as f64 / HIST_BUCKETS as f64 * width)
}

/// Fill the empty places in a line between the values on either side (the
/// ends take the nearest value); false when there is no value at all.
fn fill_holes(v: &mut [Option<f32>]) -> bool {
    let known: Vec<usize> = (0..v.len()).filter(|&i| v[i].is_some()).collect();
    let (Some(&first), Some(&last)) = (known.first(), known.last()) else {
        return false;
    };
    let (a, b) = (v[first], v[last]);
    for x in &mut v[..first] {
        *x = a;
    }
    for x in &mut v[last + 1..] {
        *x = b;
    }
    for w in known.windows(2) {
        let (i, j) = (w[0], w[1]);
        let (x0, x1) = (v[i].unwrap_or(0.0), v[j].unwrap_or(0.0));
        for (k, x) in v.iter_mut().enumerate().take(j).skip(i + 1) {
            let t = (k - i) as f32 / (j - i) as f32;
            *x = Some(x0 + (x1 - x0) * t);
        }
    }
    true
}

/// A centred moving average of `w` points (shorter at the ends).
fn moving_average(v: &[f32], w: usize) -> Vec<f32> {
    let half = w / 2;
    (0..v.len())
        .map(|i| {
            let (a, b) = (i.saturating_sub(half), (i + w - half).min(v.len()));
            v[a..b].iter().sum::<f32>() / (b - a) as f32
        })
        .collect()
}

/// `exp(E1(v) / 2)`, the log-spectral-amplitude gain's factor, from a table
/// over `ln v` (1e-10 to 100; above, E1 is nil and the factor 1).
pub(crate) fn lsa_factor(v: f32) -> f32 {
    const N: usize = 4096;
    const LO: f64 = -23.025_850_929_940_457; // ln 1e-10
    const HI: f64 = 4.605_170_185_988_091; // ln 100
    static TABLE: std::sync::OnceLock<Vec<f32>> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        (0..=N)
            .map(|i| {
                let x = (LO + (HI - LO) * i as f64 / N as f64).exp();
                (0.5 * e1(x)).exp() as f32
            })
            .collect()
    });
    let l = v.max(1e-10).ln();
    if l >= HI as f32 {
        return 1.0;
    }
    let p = ((l - LO as f32) * (N as f64 / (HI - LO)) as f32).max(0.0);
    let i = (p as usize).min(N - 1);
    let f = p - i as f32;
    t[i] + (t[i + 1] - t[i]) * f
}

/// The exponential integral E1(x), x > 0 (Numerical Recipes' `expint`).
pub fn e1(x: f64) -> f64 {
    if x <= 0.0 {
        return f64::INFINITY;
    }
    if x <= 1.0 {
        let mut sum = 0.0;
        let mut term = 1.0;
        for k in 1..100 {
            term *= -x / k as f64;
            let add = -term / k as f64;
            sum += add;
            if add.abs() < 1e-16 * sum.abs() {
                break;
            }
        }
        -std::f64::consts::EULER_GAMMA - x.ln() + sum
    } else {
        // continued fraction, modified Lentz
        let tiny = 1e-300;
        let mut b = x + 1.0;
        let mut c = 1.0 / tiny;
        let mut d = 1.0 / b;
        let mut h = d;
        for i in 1..200 {
            let a = -((i * i) as f64);
            b += 2.0;
            d = 1.0 / (a * d + b);
            c = b + a / c;
            let del = c * d;
            h *= del;
            if (del - 1.0).abs() < 1e-15 {
                break;
            }
        }
        h * (-x).exp()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gain_table_follows_the_integral() {
        for v in [1e-9f32, 1e-4, 0.01, 0.3, 1.0, 2.5, 7.0, 40.0, 99.0, 500.0] {
            let exact = (0.5 * e1(f64::from(v))).exp() as f32;
            assert!(
                (lsa_factor(v) - exact).abs() <= 1e-3 * exact,
                "{v}: {} vs {exact}",
                lsa_factor(v)
            );
        }
    }

    #[test]
    fn the_exponential_integral() {
        for (x, want) in [
            (0.1, 1.822_923_958_419_390_7),
            (1.0, 0.219_383_934_395_520_3),
            (5.0, 0.001_148_295_591_275_325_7),
        ] {
            assert!(
                (e1(x) - want).abs() < 1e-12 * want.max(1.0),
                "E1({x}) = {} not {want}",
                e1(x)
            );
        }
    }

    /// Gaussian noise from a small generator (Box-Muller).
    fn noise(n: usize, sigma: f32, seed: &mut u64) -> Vec<Complex32> {
        let mut uni = || {
            *seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((*seed >> 11) as f64 + 0.5) / (1u64 << 53) as f64
        };
        (0..n)
            .map(|_| {
                let (u, v) = (uni(), uni());
                let r = (-2.0 * u.ln()).sqrt() as f32 * sigma;
                let ph = std::f64::consts::TAU * v;
                Complex32::new(r * ph.cos() as f32, r * ph.sin() as f32)
            })
            .collect()
    }

    fn power(x: &[Complex32]) -> f32 {
        x.iter().map(|z| z.norm_sqr()).sum::<f32>() / x.len() as f32
    }

    #[test]
    fn with_every_gain_one_the_output_is_the_input_delayed() {
        let rate = 31_250.0;
        let mut nr = LogMmse::new(rate, 1.0);
        let mut seed = 7;
        let x = noise(2_000, 0.1, &mut seed);
        // the first frames pass untouched while the noise is measured
        let mut y = x.clone();
        for blk in y.chunks_mut(97) {
            nr.process(blk);
        }
        let d = nr.delay();
        assert_eq!(d, 626);
        assert_eq!(nr.nfft, 2048, "a power of two");
        for i in d + 400..x.len() {
            assert!(
                (y[i] - x[i - d]).norm() < 1e-4,
                "{i}: {} vs {}",
                y[i],
                x[i - d]
            );
        }
    }

    #[test]
    fn noise_is_taken_down_and_a_tone_kept() {
        let rate = 31_250.0;
        let n = (rate * 6.0) as usize;
        let mut seed = 11;
        let mut x = noise(n, 0.05, &mut seed);
        let tone = |i: usize| {
            let ph = std::f64::consts::TAU * 1_000.0 * i as f64 / rate;
            Complex32::new(ph.cos() as f32, ph.sin() as f32) * 0.2
        };
        // the tone from second 3 on
        let from = (rate * 3.0) as usize;
        for (i, z) in x.iter_mut().enumerate().skip(from) {
            *z += tone(i);
        }
        let mut nr = LogMmse::new(rate, 1.0);
        let mut y = x.clone();
        for blk in y.chunks_mut(1_000) {
            nr.process(blk);
        }
        let d = nr.delay();
        // noise alone, after the estimate settled (seconds 2 to 3)
        let before = power(&x[(rate * 2.0) as usize..from]);
        let after = power(&y[(rate * 2.0) as usize + d..from + d - 500]);
        let cut_db = 10.0 * (before / after).log10();
        assert!(cut_db > 10.0, "the noise down {cut_db:.1} dB");
        // the tone (its own power is 0.04): within 1.5 dB
        let t = power(&y[from + d + 5_000..n]);
        let t_db = 10.0 * (t / 0.04).log10();
        println!("logMMSE: the noise down {cut_db:.1} dB, the tone {t_db:+.2} dB");
        assert!(t_db.abs() < 1.5, "the tone {t_db:.2} dB");
    }

    #[test]
    fn holes_are_filled_between_and_at_the_ends() {
        let mut v = vec![None, Some(1.0), None, None, Some(4.0), None];
        assert!(fill_holes(&mut v));
        assert_eq!(
            v,
            [
                Some(1.0),
                Some(1.0),
                Some(2.0),
                Some(3.0),
                Some(4.0),
                Some(4.0)
            ]
        );
        assert!(!fill_holes(&mut [None, None]));
        assert_eq!(moving_average(&[0.0, 3.0, 6.0], 3), [1.5, 3.0, 4.5]);
    }
}
