//! RDS demodulation (0.6.7-b, SPECIFICATION 65): the FM multiplex signal
//! (at the WFM IF rate) to RDS bits.
//!
//! RDS is a DSB-SC subcarrier at 57 kHz (3 × the pilot), ±2.4 kHz wide: a
//! differentially coded bit stream at 1187.5 bit/s, each bit sent as a
//! biphase symbol (a half symbol one way, then the other). Here:
//!
//! 1. 57 kHz to 0 Hz, a box-car sum down to about 50 kHz (its nulls fall on
//!    the multiples of that rate, where the aliases would come from), then
//!    the rational resampler down to 19 kHz: 16 samples a bit.
//! 2. A 2.4 kHz low-pass (the L − R sideband ends 4 kHz away).
//! 3. A Costas loop recovers the carrier (BPSK: its 180° ambiguity is taken
//!    out by the differential code).
//! 4. A biphase matched filter (the sum of a bit's first half minus its
//!    second); the sampling phase is the one of 16 with the most energy,
//!    averaged over about a second.
//! 5. The difference of successive symbols is the data bit.

use std::f64::consts::TAU;

use crate::dsp::fir::{FirReal, low_pass_taps};
use crate::dsp::resampler::Resampler;

/// The RDS subcarrier (Hz) and bit rate (bit/s).
pub const SUBCARRIER_HZ: f64 = 57_000.0;
pub const BIT_RATE: f64 = 1_187.5;
/// The working rate: 16 samples a bit.
pub const WORK_RATE: f64 = 16.0 * BIT_RATE;
const SPB: usize = 16;

/// Costas loop natural frequency (Hz) and pull range (Hz).
const LOOP_HZ: f64 = 15.0;
const PULL_HZ: f64 = 60.0;

pub struct RdsDemod {
    // 57 kHz mixer: a rotating phasor
    nco: (f32, f32),
    nco_step: (f32, f32),
    nco_n: u32,
    // box-car decimation
    boxcar: usize,
    acc: (f32, f32),
    fill: usize,
    rs_i: Resampler,
    rs_q: Resampler,
    lp_i: FirReal,
    lp_q: FirReal,
    // Costas
    phase: f64,
    freq: f64,
    kp: f64,
    ki: f64,
    pull: f64,
    // level for the loop's error normalization
    level: f64,
    // matched filter over the last 16 samples and timing
    hist: [f32; SPB],
    at: usize,
    energy: [f32; SPB],
    count: usize,
    /// The sampling phase in use (changed only for a clearly better one).
    pick: usize,
    last_symbol: f32,
}

impl RdsDemod {
    pub fn new(if_rate: f64) -> Self {
        let boxcar = ((if_rate / 48_000.0).floor() as usize).max(1);
        let mid = if_rate / boxcar as f64;
        let wn = TAU * LOOP_HZ / WORK_RATE;
        let lp = || FirReal::new(low_pass_taps(2_400.0, 1_400.0, WORK_RATE));
        Self {
            nco: (1.0, 0.0),
            nco_step: {
                let w = TAU * SUBCARRIER_HZ / if_rate;
                (w.cos() as f32, w.sin() as f32)
            },
            nco_n: 0,
            boxcar,
            acc: (0.0, 0.0),
            fill: 0,
            rs_i: Resampler::new(mid, WORK_RATE),
            rs_q: Resampler::new(mid, WORK_RATE),
            lp_i: lp(),
            lp_q: lp(),
            phase: 0.0,
            freq: 0.0,
            kp: 2.0 * std::f64::consts::FRAC_1_SQRT_2 * wn,
            ki: wn * wn,
            pull: TAU * PULL_HZ / WORK_RATE,
            level: 1e-3,
            hist: [0.0; SPB],
            at: 0,
            energy: [0.0; SPB],
            count: 0,
            pick: 0,
            last_symbol: 0.0,
        }
    }

    /// Feed the multiplex signal; the data bits decoded from it.
    pub fn process(&mut self, mpx: &[f32]) -> Vec<bool> {
        // 1. mix and box-car
        let mut bi = Vec::with_capacity(mpx.len() / self.boxcar + 1);
        let mut bq = Vec::with_capacity(mpx.len() / self.boxcar + 1);
        for &x in mpx {
            let (c, s) = self.nco;
            self.acc.0 += x * c;
            self.acc.1 -= x * s;
            let (a, b) = self.nco_step;
            self.nco = (c * a - s * b, c * b + s * a);
            self.nco_n += 1;
            if self.nco_n == 1024 {
                self.nco_n = 0;
                let m = (self.nco.0 * self.nco.0 + self.nco.1 * self.nco.1).sqrt();
                self.nco = (self.nco.0 / m, self.nco.1 / m);
            }
            self.fill += 1;
            if self.fill == self.boxcar {
                bi.push(self.acc.0);
                bq.push(self.acc.1);
                self.acc = (0.0, 0.0);
                self.fill = 0;
            }
        }
        // 2. to 19 kHz and the RDS band
        let mut i = self.rs_i.process(&bi);
        let mut q = self.rs_q.process(&bq);
        let n = i.len().min(q.len());
        i.truncate(n);
        q.truncate(n);
        self.lp_i.process(&mut i);
        self.lp_q.process(&mut q);
        let mut bits = Vec::new();
        for k in 0..n {
            // 3. Costas
            let (s, c) = self.phase.sin_cos();
            let (x, y) = (f64::from(i[k]), f64::from(q[k]));
            let re = x * c + y * s;
            let im = y * c - x * s;
            self.level += 0.001 * (re.abs() + im.abs() - self.level);
            let err = (re * im / (self.level * self.level).max(1e-18)).clamp(-1.0, 1.0);
            self.freq = (self.freq + self.ki * err).clamp(-self.pull, self.pull);
            self.phase += self.freq + self.kp * err;
            if self.phase > TAU {
                self.phase -= TAU;
            } else if self.phase < 0.0 {
                self.phase += TAU;
            }
            // 4. biphase matched filter and timing
            self.hist[self.at] = re as f32;
            self.at = (self.at + 1) % SPB;
            let mut first = 0.0f32;
            let mut second = 0.0f32;
            for j in 0..SPB / 2 {
                first += self.hist[(self.at + j) % SPB];
                second += self.hist[(self.at + SPB / 2 + j) % SPB];
            }
            let m = first - second;
            let ph = self.count % SPB;
            self.energy[ph] += 0.002 * (m.abs() - self.energy[ph]);
            self.count = self.count.wrapping_add(1);
            if ph == SPB - 1 {
                let best = (0..SPB)
                    .max_by(|a, b| self.energy[*a].total_cmp(&self.energy[*b]))
                    .unwrap_or(0);
                if self.energy[best] > 1.15 * self.energy[self.pick] {
                    self.pick = best;
                }
            }
            if ph == self.pick {
                // 5. differential decoding
                let bit = (m > 0.0) != (self.last_symbol > 0.0);
                self.last_symbol = m;
                bits.push(bit);
            }
        }
        bits
    }
}
