//! FM broadcast stereo (0.6.6-b, SPECIFICATION 65): the multiplex signal
//! after the FM demodulator is
//!
//!   m(t) = (L + R) + p·sin(θ) + (L − R)·sin(2θ) + RDS at 3θ,
//!
//! θ the 19 kHz pilot's phase. As in SDR++'s `BroadcastFM`, a PLL locks to
//! the pilot and the difference signal is brought down from 38 kHz with
//! the doubled pilot phase; the sum and the difference are then low-passed
//! to 15 kHz by the chain and matrixed into L and R.
//!
//! Here the PLL works on the composite through a narrow 19 kHz band-pass
//! (a resonator, no phase shift at its centre, so the recovered phase needs
//! no delay compensation). A lock detector (the pilot's in-phase level,
//! with hysteresis) decides stereo; the difference signal is faded in and
//! out over about 50 ms, so losing the pilot on a weak station falls back
//! to mono (L = R) without a click.

use std::f64::consts::TAU;

/// The pilot frequency (Hz).
pub const PILOT_HZ: f64 = 19_000.0;

/// Pilot level (amplitude of the composite, full deviation = 1) above which
/// stereo is taken, and below which it is dropped. A typical pilot is 0.08
/// to 0.1 (6 to 7.5 kHz of 75 kHz deviation).
const LOCK_ON: f32 = 0.03;
const LOCK_OFF: f32 = 0.018;
/// The lock must hold this long before stereo is taken (seconds).
const LOCK_HOLD_S: f64 = 0.15;
/// The difference signal fades in / out over this time (seconds).
const FADE_S: f64 = 0.05;
/// PLL loop natural frequency (Hz) and the most it may pull (Hz).
const LOOP_HZ: f64 = 12.0;
const PULL_HZ: f64 = 40.0;

/// A two-pole band-pass resonator (RBJ, constant 0 dB peak gain).
#[derive(Debug, Clone)]
struct Resonator {
    b0: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl Resonator {
    fn new(hz: f64, q: f64, rate: f64) -> Self {
        let w = TAU * hz / rate;
        let alpha = w.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: alpha / a0,
            b2: -alpha / a0,
            a1: -2.0 * w.cos() / a0,
            a2: (1.0 - alpha) / a0,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    fn step(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.b2 * self.x2 - self.a1 * self.y1 - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

/// The pilot's state for the view (and RDS later).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PilotState {
    /// Stereo is decoded (the pilot is locked).
    pub locked: bool,
    /// The pilot's level, dB relative to full deviation (about −21 dB for a
    /// 9% pilot).
    pub level_db: f32,
}

/// The stereo decoder at the IF rate.
pub struct StereoDecoder {
    rate: f64,
    bp: Resonator,
    /// The PLL's phase (radians, the pilot is `sin(phase)` when locked) and
    /// its frequency offset from 19 kHz (radians a sample).
    phase: f64,
    freq: f64,
    w0: f64,
    kp: f64,
    ki: f64,
    pull: f64,
    /// Low-passed in-phase and quadrature levels of the pilot.
    i_lp: f64,
    q_lp: f64,
    lp_a: f64,
    locked: bool,
    held: f64,
    /// The difference signal's gain, 0 (mono) .. 1 (stereo).
    fade: f32,
    fade_step: f32,
}

impl StereoDecoder {
    pub fn new(rate: f64) -> Self {
        let wn = TAU * LOOP_HZ / rate;
        let zeta = std::f64::consts::FRAC_1_SQRT_2;
        Self {
            rate,
            bp: Resonator::new(PILOT_HZ, 15.0, rate),
            phase: 0.0,
            freq: 0.0,
            w0: TAU * PILOT_HZ / rate,
            kp: 2.0 * zeta * wn,
            ki: wn * wn,
            pull: TAU * PULL_HZ / rate,
            i_lp: 0.0,
            q_lp: 0.0,
            // about 20 ms
            lp_a: 1.0 - (-1.0 / (0.02 * rate)).exp(),
            locked: false,
            held: 0.0,
            fade: 0.0,
            fade_step: (1.0 / (FADE_S * rate)) as f32,
        }
    }

    /// The pilot's state.
    pub fn pilot(&self) -> PilotState {
        let a = (2.0 * self.i_lp.max(0.0)).max(1e-6);
        PilotState {
            locked: self.locked,
            level_db: (20.0 * a.log10()) as f32,
        }
    }

    /// The PLL's pilot phase now (the pilot is `sin` of it).
    pub fn phase(&self) -> f64 {
        self.phase
    }

    /// The difference signal (L − R) of the composite `x`, before its
    /// 15 kHz low-pass: 0 while not locked, faded in and out.
    pub fn difference(&mut self, x: &[f32]) -> Vec<f32> {
        let mut out = Vec::with_capacity(x.len());
        let hold = LOCK_HOLD_S * self.rate;
        for &s in x {
            let s64 = f64::from(s);
            let p = self.bp.step(s64);
            // this sample's pilot phase (before the loop moves it on)
            let now = self.phase;
            let (sn, cs) = now.sin_cos();
            // in phase: the pilot's amplitude / 2 when locked
            self.i_lp += self.lp_a * (p * sn - self.i_lp);
            self.q_lp += self.lp_a * (p * cs - self.q_lp);
            // phase error, normalized by the pilot's level
            let amp = self.i_lp.abs().max(0.004);
            let err = (p * cs / amp).clamp(-2.0, 2.0);
            self.freq = (self.freq + self.ki * err).clamp(-self.pull, self.pull);
            self.phase += self.w0 + self.freq + self.kp * err;
            if self.phase > TAU {
                self.phase -= TAU;
            }
            // lock with hysteresis: a strong in-phase level and a small
            // quadrature one
            let level = 2.0 * self.i_lp;
            let good = level > f64::from(if self.locked { LOCK_OFF } else { LOCK_ON })
                && self.q_lp.abs() < 0.5 * self.i_lp.abs();
            if good {
                self.held = (self.held + 1.0).min(hold);
            } else {
                self.held = (self.held - 1.0).max(0.0);
            }
            if !self.locked && self.held >= hold {
                self.locked = true;
            } else if self.locked && self.held <= 0.0 {
                self.locked = false;
            }
            let target = if self.locked { 1.0 } else { 0.0 };
            if self.fade < target {
                self.fade = (self.fade + self.fade_step).min(1.0);
            } else if self.fade > target {
                self.fade = (self.fade - self.fade_step).max(0.0);
            }
            // sin(2θ) brings L − R from 38 kHz to the base band (× 2 for
            // the half the product loses)
            let d = if self.fade > 0.0 {
                2.0 * s * (2.0 * now).sin() as f32 * self.fade
            } else {
                0.0
            };
            out.push(d);
        }
        out
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A multiplex signal at `rate`: `l(t)` and `r(t)` (|·| ≤ 1), a 9% pilot
    /// when `pilot`, full deviation = 1, before de-emphasis (none applied).
    pub(crate) fn mpx(
        rate: f64,
        secs: f64,
        pilot: bool,
        l: impl Fn(f64) -> f64,
        r: impl Fn(f64) -> f64,
    ) -> Vec<f32> {
        let n = (rate * secs) as usize;
        (0..n)
            .map(|i| {
                let t = i as f64 / rate;
                let th = TAU * PILOT_HZ * t + 0.7;
                let (lv, rv) = (l(t), r(t));
                let mut m = 0.45 * (lv + rv) / 2.0 + 0.45 * (lv - rv) / 2.0 * (2.0 * th).sin();
                if pilot {
                    m += 0.09 * th.sin();
                }
                m as f32
            })
            .collect()
    }

    #[test]
    fn the_pilot_locks_and_a_noise_floor_does_not() {
        let rate = 250_000.0;
        let x = mpx(rate, 0.6, true, |_| 0.0, |_| 0.0);
        let mut d = StereoDecoder::new(rate);
        d.difference(&x);
        let p = d.pilot();
        assert!(p.locked, "{p:?}");
        assert!((p.level_db + 20.9).abs() < 1.5, "a 9% pilot: {p:?}");
        // a mono station: music, no pilot
        let x = mpx(
            rate,
            0.6,
            false,
            |t| (TAU * 1_000.0 * t).sin(),
            |t| (TAU * 1_000.0 * t).sin(),
        );
        let mut d = StereoDecoder::new(rate);
        let diff = d.difference(&x);
        assert!(!d.pilot().locked);
        assert!(diff.iter().all(|v| *v == 0.0), "mono: no difference");
    }

    #[test]
    fn the_difference_signal_comes_down_from_38_khz() {
        let rate = 250_000.0;
        // left only: L − R = the tone
        let x = mpx(rate, 0.8, true, |t| (TAU * 1_000.0 * t).sin(), |_| 0.0);
        let mut d = StereoDecoder::new(rate);
        let diff = d.difference(&x);
        let tail = &diff[diff.len() / 2..];
        // correlate with the tone (L − R)/2 · 0.45 = 0.225 amplitude
        let (mut re, mut im) = (0.0f64, 0.0f64);
        for (i, v) in tail.iter().enumerate() {
            let t = (diff.len() / 2 + i) as f64 / rate;
            re += f64::from(*v) * (TAU * 1_000.0 * t).sin();
            im += f64::from(*v) * (TAU * 1_000.0 * t).cos();
        }
        let a = 2.0 * re / tail.len() as f64;
        assert!(
            (a - 0.225).abs() < 0.02,
            "in phase, the right size: {a} ({im})"
        );
    }
}
