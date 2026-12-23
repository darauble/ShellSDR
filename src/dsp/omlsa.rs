//! OMLSA-MCRA audio noise reduction (spec 72.9): SDR++Brown's
//! `omlsa_mcra` (GPL-3.0, its `G_calculate`, `LSA_denoise` and
//! `Datablock_Read`), written again in floating point.
//!
//! Brown's code is fixed point with lookup tables (one of 700 000 gains read
//! from a resource file); the steps and constants are kept, the arithmetic
//! is plain `f32`:
//!
//! - 1024-point frames at 48 kHz (256 below 23 kHz), half overlapping,
//!   the square root of a Hann window on both sides;
//! - **MCRA noise estimate** on the magnitudes: a smoothed spectrum `S`
//!   (0.8125 old, 0.1875 new), its minimum over windows of 50 frames (1 for
//!   the first 10), speech present where `S > 2.25 · Smin`, its probability
//!   smoothed (0.25 old), the noise followed (0.9375 old) only where speech
//!   is absent;
//! - decision-directed a-priori SNR (0.875 old; at least 0.03, at most
//!   4096), the a-posteriori SNR at most 4096, `v` between 1e-4 and 15;
//! - the LSA gain `ksi/(1+ksi) · exp(E1(v)/2)` (at most 70);
//! - **speech-absence probability** (Cohen's OMLSA): the a-priori SNR
//!   smoothed in time (0.75 old), then locally (3 bins) and globally (a
//!   17-bin Hann), each mapped to a probability between 0.1 and 0.8 on a
//!   log scale, and a frame term from the mean against its recent peak
//!   (1 to 5); `q = 1 − Plocal · Pglobal · Pframe`, at most 0.95;
//! - the gain `G = Gh1^p · Gmin^(1−p)` with the speech-presence probability
//!   `p` and `Gmin` = 0.003 (−50 dB).

use num_complex::Complex32;

use super::logmmse::lsa_factor;
use super::stft::{Stft, sqrt_hann};

const GMIN: f32 = 0.003;
const W_GLOBAL: usize = 8;
const COSEN_MIN: f32 = 0.1;
const COSEN_MAX: f32 = 0.8;
const PEAK_MIN: f32 = 1.0;
const PEAK_MAX: f32 = 5.0;

/// The per-frame gain computation (Brown's `G_calculate`).
struct Gains {
    k: usize,
    frame: usize,
    s: Vec<f32>,
    smin: Vec<f32>,
    stmp: Vec<f32>,
    p1: Vec<f32>,
    lambda: Vec<f32>,
    pr_snr: Vec<f32>,
    ksi: Vec<f32>,
    v: Vec<f32>,
    gh1: Vec<f32>,
    cosen: Vec<f32>,
    old_cosen: Vec<f32>,
    q: Vec<f32>,
    h_global: [f32; 2 * W_GLOBAL + 1],
    old_frame: f32,
    peak: f32,
}

fn prob(x: f32) -> f32 {
    if x <= COSEN_MIN {
        0.0
    } else if x >= COSEN_MAX {
        1.0
    } else {
        (x / COSEN_MIN).ln() / (COSEN_MAX / COSEN_MIN).ln()
    }
}

impl Gains {
    fn new(k: usize) -> Self {
        let wt = 2 * W_GLOBAL + 1;
        let mut h_global = [0.0; 2 * W_GLOBAL + 1];
        for (i, h) in h_global.iter_mut().enumerate() {
            *h = (0.5 - 0.5 * (std::f64::consts::TAU * (i + 1) as f64 / (wt + 1) as f64).cos())
                as f32;
        }
        Self {
            k,
            frame: 0,
            s: vec![0.0; k],
            smin: vec![0.0; k],
            stmp: vec![0.0; k],
            p1: vec![0.0; k],
            lambda: vec![0.0; k],
            pr_snr: vec![0.98; k],
            ksi: vec![0.0; k],
            v: vec![0.0; k],
            gh1: vec![0.0; k],
            cosen: vec![0.0; k + W_GLOBAL],
            old_cosen: vec![0.0; k],
            q: vec![0.0; k],
            h_global,
            old_frame: 0.0,
            peak: PEAK_MIN,
        }
    }

    /// MCRA (Brown's `NoiseEstimation`), on the frame's magnitudes `y`.
    fn noise(&mut self, y: &[f32]) {
        let l = if self.frame >= 10 { 50 } else { 1 };
        if self.frame == 0 {
            self.s.copy_from_slice(y);
            self.smin.copy_from_slice(y);
            self.stmp.copy_from_slice(y);
            self.lambda.copy_from_slice(y);
            self.p1.fill(0.0);
        }
        if (self.frame + 1).is_multiple_of(l) {
            for k in 0..self.k {
                self.smin[k] = self.stmp[k].min(self.s[k]);
                self.stmp[k] = self.s[k];
            }
        }
        for k in 0..self.k {
            self.s[k] = 0.8125 * self.s[k] + 0.1875 * y[k];
            self.smin[k] = self.smin[k].min(self.s[k]);
            self.stmp[k] = self.stmp[k].min(self.s[k]);
            let p = if self.s[k] > 2.25 * self.smin[k] {
                1.0
            } else {
                0.0
            };
            self.p1[k] = 0.25 * self.p1[k] + 0.75 * p;
            self.lambda[k] = (0.9375 * self.lambda[k] + 0.0625 * y[k]) * (1.0 - self.p1[k])
                + self.lambda[k] * self.p1[k];
        }
    }

    /// Cohen's speech-absence probability (Brown's `SpeechAbsenceEstm`).
    fn absence(&mut self) {
        let k_n = self.k;
        let n = 2 * (k_n - 1);
        // the a-priori SNR beyond the half spectrum is its mirror
        for k in 0..k_n + W_GLOBAL {
            let (old, ksi) = if k < k_n {
                (self.old_cosen[k], self.ksi[k])
            } else {
                (self.old_cosen[n - k], self.ksi[n - k])
            };
            self.cosen[k] = 0.75 * old + 0.25 * ksi;
        }
        let mut sum = 0.0;
        let c = &self.cosen;
        // `q` holds Plocal · Pglobal until the frame term is known
        for (k, pp) in self.q.iter_mut().enumerate() {
            let local = if k == 0 {
                c[0]
            } else {
                (c[k - 1] + 2.0 * c[k] + c[k + 1]) / 4.0
            };
            let global = if k < W_GLOBAL {
                c[k]
            } else {
                (0..2 * W_GLOBAL + 1)
                    .map(|j| self.h_global[j] * c[k + W_GLOBAL - j])
                    .sum::<f32>()
                    / (W_GLOBAL + 1) as f32
            };
            *pp = prob(local) * prob(global);
            sum += c[k];
        }
        let frame = sum / k_n as f32;
        if frame > self.old_frame {
            self.peak = frame.clamp(PEAK_MIN, PEAK_MAX);
        }
        let mu = if frame <= self.peak * COSEN_MIN {
            0.0
        } else if frame >= self.peak * COSEN_MAX {
            1.0
        } else {
            (frame / self.peak / COSEN_MIN).ln() / (COSEN_MAX / COSEN_MIN).ln()
        };
        let p_frame = if frame > COSEN_MIN {
            if frame > self.old_frame { 1.0 } else { mu }
        } else {
            0.0
        };
        self.old_frame = frame;
        for q in &mut self.q {
            *q = (1.0 - *q * p_frame).min(0.95);
        }
        self.old_cosen.copy_from_slice(&self.cosen[..k_n]);
    }

    /// Clean one frame's half spectrum in place (Brown's
    /// `G_calculate_process`).
    fn frame(&mut self, spec: &mut [Complex32], y: &mut Vec<f32>) {
        y.clear();
        y.extend(spec.iter().map(|z| z.norm()));
        self.noise(y);
        for k in 0..self.k {
            let lam = self.lambda[k].max(1e-12);
            let post = (y[k] / lam).powi(2).min(4096.0);
            let ksi = (0.875 * self.pr_snr[k] + 0.125 * (post - 1.0).max(0.0)).clamp(0.03, 4096.0);
            let v = (ksi * post / (1.0 + ksi)).clamp(1e-4, 15.0);
            self.ksi[k] = ksi;
            self.v[k] = v;
            self.gh1[k] = (ksi / (1.0 + ksi) * lsa_factor(v)).min(70.0);
        }
        self.absence();
        for k in 0..self.k {
            let lam = self.lambda[k].max(1e-12);
            let q = self.q[k];
            let t = 1.0 + (1.0 + self.ksi[k]) * (-self.v[k]).exp() * q / (1.0 - q);
            let p = (1.0 / t).min(1.0);
            let g = self.gh1[k].max(1e-12).powf(p) * GMIN.powf(1.0 - p);
            spec[k] *= g;
            self.pr_snr[k] = (g * y[k] / lam).powi(2).min(4096.0);
        }
        self.frame += 1;
    }
}

/// OMLSA-MCRA on a stream of mono audio.
pub struct Omlsa {
    stft: Stft,
    gains: Gains,
    mags: Vec<f32>,
}

impl Omlsa {
    /// For audio at `rate` Hz (Brown: 256-point frames below 23 kHz, 1024
    /// above).
    pub fn new(rate: f64) -> Self {
        let n = if rate < 23_000.0 { 256 } else { 1024 };
        let w = sqrt_hann(n);
        let stft = Stft::new(n, n / 2, w.clone(), w);
        let bins = stft.bins();
        Self {
            stft,
            gains: Gains::new(bins),
            mags: Vec::with_capacity(bins),
        }
    }

    /// The constant delay from input to output (samples).
    pub fn delay(&self) -> usize {
        self.stft.delay()
    }

    /// Clean `audio` (mono) in place.
    pub fn process(&mut self, audio: &mut [f32]) {
        let (gains, mags) = (&mut self.gains, &mut self.mags);
        self.stft.process(audio, |spec| gains.frame(spec, mags));
    }
}
