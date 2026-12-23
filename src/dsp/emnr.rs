//! NR2 audio noise reduction (spec 72.9): WDSP's EMNR (Warren Pratt,
//! NR0V; GPL-2.0-or-later, so usable under ShellSDR's GPL-3.0) written
//! again in Rust, with the defaults Thetis and WDSP's `RXA.c` create it
//! with:
//!
//! - 4096-point frames at 48 kHz, overlap 4 (a hop of 1024), the square
//!   root of a Hamming window scaled to a coherent gain of 1;
//! - noise power by **minimum statistics** (Martin 2001, WDSP's `LambdaD`,
//!   `npe_method` 0): optimally smoothed periodograms, their bias-corrected
//!   minimum over `U` sub-windows of `V` frames (1.536 s in all), the
//!   sub-window minimum taken when the noise rises slowly;
//! - the **gamma gain** (`gain_method` 2): decision-directed a-priori SNR
//!   (time constant as WDSP's), the gain read from WDSP's two tables
//!   (`calculus.c`: `GG`, 241 × 241 over the a-posteriori and a-priori SNR
//!   from −30 to +30 dB in 0.25 dB steps, times `GGS` for the
//!   speech-presence-uncertainty term with `q` = 0.2), here kept as
//!   `emnr_gains.bin` (the same numbers as `f32`);
//! - the **artifact-elimination filter** (`ae_run` 1, `aepf`): when the
//!   frame's output power falls below 0.6 of its input, the gains are
//!   smoothed across up to 41 bins, which removes "musical noise".
//!
//! WDSP's optional post-filter (`post2`, comfort noise) is off by default
//! there and not ported.

use num_complex::Complex32;

use super::stft::Stft;

/// WDSP's `GG` and `GGS`, 241 × 241 each, little-endian `f32`.
static TABLES: &[u8] = include_bytes!("emnr_gains.bin");
const TN: usize = 241;

fn table(i: usize) -> &'static [f32] {
    static T: std::sync::OnceLock<Vec<f32>> = std::sync::OnceLock::new();
    let t = T.get_or_init(|| {
        TABLES
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect()
    });
    &t[i * TN * TN..(i + 1) * TN * TN]
}

/// WDSP's `getKey`: bilinear in dB of the a-posteriori SNR `gamma` and the
/// a-priori SNR `xi`, 0.001 to 1000.
fn key(t: &[f32], gamma: f64, xi: f64) -> f64 {
    let place = |x: f64| -> (usize, usize, f64) {
        if x <= 0.001 {
            (0, 0, 0.0)
        } else if x >= 1000.0 {
            (TN - 1, TN - 1, 60.0)
        } else {
            let d = 10.0 * (x / 0.001).log10();
            let i = (4.0 * d) as usize;
            (i, (i + 1).min(TN - 1), d)
        }
    };
    let (g1, g2, tg) = place(gamma);
    let (x1, x2, tx) = place(xi);
    let dg = (tg - 0.25 * g1 as f64) / 0.25;
    let dx = (tx - 0.25 * x1 as f64) / 0.25;
    let v = |x: usize, g: usize| f64::from(t[TN * x + g]);
    (1.0 - dg) * (1.0 - dx) * v(x1, g1)
        + (1.0 - dg) * dx * v(x2, g1)
        + dg * (1.0 - dx) * v(x1, g2)
        + dg * dx * v(x2, g2)
}

/// WDSP's `interpM`: linear between the points, flat beyond them.
fn interp(x: f64, xs: &[f64], ys: &[f64]) -> f64 {
    if x <= xs[0] {
        return ys[0];
    }
    if x >= xs[xs.len() - 1] {
        return ys[ys.len() - 1];
    }
    let i = xs.iter().position(|&v| v > x).unwrap_or(xs.len() - 1);
    ys[i - 1] + (x - xs[i - 1]) / (xs[i] - xs[i - 1]) * (ys[i] - ys[i - 1])
}

/// Minimum-statistics noise estimate (WDSP's `np` and `LambdaD`).
struct MinStats {
    alpha_csmooth: f64,
    alpha_max: f64,
    alpha_cmin: f64,
    alpha_min_max: f64,
    snrq: f64,
    betamax: f64,
    av: f64,
    u: usize,
    v: usize,
    d: f64,
    m_of_d: f64,
    m_of_v: f64,
    inv_qbar_points: [f64; 4],
    nsmax: [f64; 4],
    alpha_c: f64,
    subwc: usize,
    amb_idx: usize,
    p: Vec<f64>,
    alpha_opt: Vec<f64>,
    sigma2n: Vec<f64>,
    pbar: Vec<f64>,
    p2bar: Vec<f64>,
    qeq: Vec<f64>,
    bmin: Vec<f64>,
    bmin_sub: Vec<f64>,
    k_mod: Vec<bool>,
    actmin: Vec<f64>,
    actmin_sub: Vec<f64>,
    lmin_flag: Vec<bool>,
    pmin_u: Vec<f64>,
    actminbuff: Vec<Vec<f64>>,
}

impl MinStats {
    fn new(m: usize, incr: f64, rate: f64) -> Self {
        let tc = |x: f64| (-incr / rate / (-128.0 / 8000.0 / x.ln())).exp();
        const DVALS: [f64; 18] = [
            1.0, 2.0, 5.0, 8.0, 10.0, 15.0, 20.0, 30.0, 40.0, 60.0, 80.0, 120.0, 140.0, 160.0,
            180.0, 220.0, 260.0, 300.0,
        ];
        const MVALS: [f64; 18] = [
            0.000, 0.260, 0.480, 0.580, 0.610, 0.668, 0.705, 0.762, 0.800, 0.841, 0.865, 0.890,
            0.900, 0.910, 0.920, 0.930, 0.935, 0.940,
        ];
        let dtime = 8.0 * 12.0 * 128.0 / 8000.0;
        let mut u = 8usize;
        let v = ((0.5 + dtime * rate / (u as f64 * incr)) as usize).max(4);
        u = ((0.5 + dtime * rate / (v as f64 * incr)) as usize).max(1);
        let d = (u * v) as f64;
        let ns = |ratio: f64| {
            let db = 10.0 * ratio.log10() / (12.0 * 128.0 / 8000.0);
            10f64.powf(db / 10.0 * v as f64 * incr / rate)
        };
        Self {
            alpha_csmooth: tc(0.7),
            alpha_max: tc(0.96),
            alpha_cmin: tc(0.7),
            alpha_min_max: tc(0.3),
            snrq: -incr / (0.064 * rate),
            betamax: tc(0.8),
            av: 2.12,
            u,
            v,
            d,
            m_of_d: interp(d, &DVALS, &MVALS),
            m_of_v: interp(v as f64, &DVALS, &MVALS),
            inv_qbar_points: [0.03, 0.05, 0.06, 1.0e300],
            nsmax: [ns(8.0), ns(4.0), ns(2.0), ns(1.2)],
            alpha_c: 1.0,
            subwc: v,
            amb_idx: 0,
            p: vec![0.5; m],
            alpha_opt: vec![0.0; m],
            sigma2n: vec![0.5; m],
            pbar: vec![0.5; m],
            p2bar: vec![0.25; m],
            qeq: vec![0.0; m],
            bmin: vec![0.0; m],
            bmin_sub: vec![0.0; m],
            k_mod: vec![false; m],
            actmin: vec![1.0e300; m],
            actmin_sub: vec![1.0e300; m],
            lmin_flag: vec![false; m],
            pmin_u: vec![0.5; m],
            actminbuff: vec![vec![1.0e300; m]; u],
        }
    }

    /// One frame's periodogram `ly`; the noise power is then `sigma2n`.
    fn update(&mut self, ly: &[f64]) {
        let m = ly.len();
        let sum_p: f64 = self.p.iter().sum();
        let sum_ly: f64 = ly.iter().sum();
        let sum_s: f64 = self.sigma2n.iter().sum();
        for k in 0..m {
            let f0 = self.p[k] / self.sigma2n[k] - 1.0;
            self.alpha_opt[k] = 1.0 / (1.0 + f0 * f0);
        }
        let snr = sum_p / sum_s;
        let alpha_min = self.alpha_min_max.min(snr.powf(self.snrq));
        for a in &mut self.alpha_opt {
            *a = a.max(alpha_min);
        }
        let f1 = sum_p / sum_ly - 1.0;
        let alpha_ctilda = 1.0 / (1.0 + f1 * f1);
        self.alpha_c = self.alpha_csmooth * self.alpha_c
            + (1.0 - self.alpha_csmooth) * alpha_ctilda.max(self.alpha_cmin);
        let f2 = self.alpha_max * self.alpha_c;
        let mut inv_qbar = 0.0;
        for k in 0..m {
            let ah = f2 * self.alpha_opt[k];
            self.p[k] = ah * self.p[k] + (1.0 - ah) * ly[k];
            let beta = self.betamax.min(ah * ah);
            self.pbar[k] = beta * self.pbar[k] + (1.0 - beta) * self.p[k];
            self.p2bar[k] = beta * self.p2bar[k] + (1.0 - beta) * self.p[k] * self.p[k];
            let var = self.p2bar[k] - self.pbar[k] * self.pbar[k];
            let inv_qeq = (var / (2.0 * self.sigma2n[k] * self.sigma2n[k])).min(0.5);
            self.qeq[k] = 1.0 / inv_qeq;
            inv_qbar += inv_qeq;
        }
        inv_qbar /= m as f64;
        let bc = 1.0 + self.av * inv_qbar.sqrt();
        for k in 0..m {
            let qt = (self.qeq[k] - 2.0 * self.m_of_d) / (1.0 - self.m_of_d);
            let qts = (self.qeq[k] - 2.0 * self.m_of_v) / (1.0 - self.m_of_v);
            self.bmin[k] = 1.0 + 2.0 * (self.d - 1.0) / qt;
            self.bmin_sub[k] = 1.0 + 2.0 * (self.v as f64 - 1.0) / qts;
        }
        for k in 0..m {
            self.k_mod[k] = false;
            let f3 = self.p[k] * self.bmin[k] * bc;
            if f3 < self.actmin[k] {
                self.actmin[k] = f3;
                self.actmin_sub[k] = self.p[k] * self.bmin_sub[k] * bc;
                self.k_mod[k] = true;
            }
        }
        if self.subwc == self.v {
            let slope = if inv_qbar < self.inv_qbar_points[0] {
                self.nsmax[0]
            } else if inv_qbar < self.inv_qbar_points[1] {
                self.nsmax[1]
            } else if inv_qbar < self.inv_qbar_points[2] {
                self.nsmax[2]
            } else {
                self.nsmax[3]
            };
            for k in 0..m {
                if self.k_mod[k] {
                    self.lmin_flag[k] = false;
                }
                self.actminbuff[self.amb_idx][k] = self.actmin[k];
                let min = (0..self.u)
                    .map(|u| self.actminbuff[u][k])
                    .fold(1.0e300, f64::min);
                self.pmin_u[k] = min;
                if self.lmin_flag[k]
                    && self.actmin_sub[k] < slope * self.pmin_u[k]
                    && self.actmin_sub[k] > self.pmin_u[k]
                {
                    self.pmin_u[k] = self.actmin_sub[k];
                    for u in 0..self.u {
                        self.actminbuff[u][k] = self.actmin_sub[k];
                    }
                }
                self.lmin_flag[k] = false;
                self.actmin[k] = 1.0e300;
                self.actmin_sub[k] = 1.0e300;
            }
            self.amb_idx = (self.amb_idx + 1) % self.u;
            self.subwc = 1;
        } else {
            if self.subwc > 1 {
                for k in 0..m {
                    if self.k_mod[k] {
                        self.lmin_flag[k] = true;
                        self.sigma2n[k] = self.actmin_sub[k].min(self.pmin_u[k]);
                        self.pmin_u[k] = self.sigma2n[k];
                    }
                }
            }
            self.subwc += 1;
        }
    }
}

/// The gains of one frame (WDSP's `g`, gain method 2, and `aepf`).
struct Gain {
    alpha: f64,
    q: f64,
    prev_gamma: Vec<f64>,
    prev_mask: Vec<f64>,
    ly: Vec<f64>,
    mask: Vec<f64>,
    nmask: Vec<f64>,
    np: MinStats,
}

const GAMMA_MAX: f64 = 40.0;
const EPS_FLOOR: f64 = 1.0e-300;
const AE_ZETA_THRESH: f64 = 0.60;
const AE_PSI: f64 = 20.0;

impl Gain {
    fn new(m: usize, incr: f64, rate: f64) -> Self {
        let tau = -128.0 / 8000.0 / 0.985f64.ln();
        Self {
            alpha: (-incr / rate / tau).exp(),
            q: 0.2,
            prev_gamma: vec![1.0; m],
            prev_mask: vec![1.0; m],
            ly: vec![0.0; m],
            mask: vec![0.0; m],
            nmask: vec![0.0; m],
            np: MinStats::new(m, incr, rate),
        }
    }

    fn frame(&mut self, spec: &mut [Complex32]) {
        for (l, z) in self.ly.iter_mut().zip(spec.iter()) {
            *l = f64::from(z.norm_sqr());
        }
        self.np.update(&self.ly);
        let (gg, ggs) = (table(0), table(1));
        for k in 0..self.ly.len() {
            let gamma = (self.ly[k] / self.np.sigma2n[k]).min(GAMMA_MAX);
            let eps_hat = self.alpha * self.prev_mask[k] * self.prev_mask[k] * self.prev_gamma[k]
                + (1.0 - self.alpha) * (gamma - 1.0).max(EPS_FLOOR);
            let eps_p = eps_hat / (1.0 - self.q);
            let g = key(gg, gamma, eps_hat) * key(ggs, gamma, eps_p);
            self.mask[k] = if g.is_finite() { g } else { 0.01 };
            self.prev_gamma[k] = gamma;
            self.prev_mask[k] = self.mask[k];
        }
        self.aepf();
        for (z, g) in spec.iter_mut().zip(&self.mask) {
            *z *= *g as f32;
        }
    }

    /// WDSP's artifact-elimination post filter.
    fn aepf(&mut self) {
        let m = self.mask.len();
        let (mut pre, mut post) = (0.0, 0.0);
        for k in 0..m {
            pre += self.ly[k];
            post += self.mask[k] * self.mask[k] * self.ly[k];
        }
        let zeta = if pre > 0.0 { post / pre } else { 1.0 };
        let zeta_t = if zeta >= AE_ZETA_THRESH { 1.0 } else { zeta };
        let n_w = if zeta_t == 1.0 {
            1
        } else {
            1 + 2 * (0.5 + AE_PSI * (1.0 - zeta_t / AE_ZETA_THRESH)) as usize
        };
        if n_w == 1 {
            return;
        }
        let n = n_w / 2;
        for k in 0..n {
            self.nmask[k] = self.mask[..=2 * k].iter().sum::<f64>() / (2 * k + 1) as f64;
        }
        for k in n..m - n {
            self.nmask[k] = self.mask[k - n..=k + n].iter().sum::<f64>() / n_w as f64;
        }
        for k in m - n..m {
            let lo = 2 * k + 1 - m;
            self.nmask[k] = self.mask[lo..m].iter().sum::<f64>() / (2 * (m - k) - 1) as f64;
        }
        self.mask.copy_from_slice(&self.nmask);
    }
}

/// NR2 on a stream of mono audio.
pub struct Emnr {
    stft: Stft,
    gain: Gain,
}

impl Emnr {
    /// For audio at `rate` Hz (WDSP: 4096-point frames, overlap 4).
    pub fn new(rate: f64) -> Self {
        let (n, ovrlp) = (4096usize, 4usize);
        let hop = n / ovrlp;
        let mut w: Vec<f32> = (0..n)
            .map(|i| {
                (0.54 - 0.46 * (std::f64::consts::TAU * i as f64 / n as f64).cos()).sqrt() as f32
            })
            .collect();
        let mean = w.iter().sum::<f32>() / n as f32;
        for x in &mut w {
            *x /= mean;
        }
        let stft = Stft::new(n, hop, w.clone(), w);
        let bins = stft.bins();
        Self {
            stft,
            gain: Gain::new(bins, hop as f64, rate),
        }
    }

    /// The constant delay from input to output (samples).
    pub fn delay(&self) -> usize {
        self.stft.delay()
    }

    /// Clean `audio` (mono) in place.
    pub fn process(&mut self, audio: &mut [f32]) {
        let gain = &mut self.gain;
        self.stft.process(audio, |spec| gain.frame(spec));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tables_and_their_lookup() {
        assert_eq!(TABLES.len(), 2 * TN * TN * 4);
        // the first entries as in WDSP's calculus.c
        assert!((table(0)[0] - 0.726_473_2).abs() < 1e-6);
        assert!(table(1).iter().all(|g| (0.09..=1.0).contains(g)));
        // on a grid point the lookup is the entry; beyond the ends it holds
        assert!((key(table(0), 0.001, 0.001) - f64::from(table(0)[0])).abs() < 1e-9);
        let far = key(table(0), 1e6, 1e6);
        assert!((far - f64::from(table(0)[TN * TN - 1])).abs() < 1e-9);
    }

    #[test]
    fn the_minimum_statistics_window_is_wdsps() {
        let g = Gain::new(2049, 1024.0, 48_000.0);
        assert_eq!((g.np.u, g.np.v), (8, 9));
        assert!((g.np.m_of_d - (0.841 + 12.0 / 20.0 * 0.024)).abs() < 1e-9);
    }
}
