//! Notches on the channel IQ (0.4.14): band-stops placed anywhere in the
//! channel, before the demodulator, as SDRuno and SDRconnect do. A notch
//! acts on its frequency only (complex IQ: a tone on one sideband of an AM
//! signal is removed without touching the other sideband).
//!
//! Each notch is a 4th-order Butterworth high-pass (two biquads, cutoff
//! half the notch width) moved to the notch frequency by rotating its
//! coefficients (`z^-1 -> z^-1 e^{j w}`), so its stop band is centred
//! there: a null at the centre, -3 dB at the edges (the width is the -3 dB
//! width), unity gain elsewhere. In f64: at a WFM IF rate (250 kHz) a
//! narrow notch has poles very close to the unit circle.

use num_complex::{Complex32, Complex64};
use std::f64::consts::PI;

/// One notch: its centre in the filtered signal (Hz, signed: the
/// frequency of the complex IQ) and its -3 dB width (Hz).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NotchSpec {
    pub hz: f64,
    pub width_hz: f64,
}

/// One complex second-order section (transposed direct form II).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Section {
    b: [Complex64; 3],
    a: [Complex64; 2],
    s: [Complex64; 2],
}

impl Section {
    #[inline]
    fn run(&mut self, x: Complex64) -> Complex64 {
        let y = self.b[0] * x + self.s[0];
        self.s[0] = self.b[1] * x - self.a[0] * y + self.s[1];
        self.s[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// Butterworth 4th order: the Q of its two sections.
const QS: [f64; 2] = [0.541_196_100_146_197, 1.306_562_964_876_376_7];

/// The sections of a notch at `hz` (width `width_hz`) for IQ at `rate`;
/// empty when it does not fit inside +/-0.45 x rate.
fn sections(hz: f64, width_hz: f64, rate: f64) -> Vec<Section> {
    let fc = width_hz / 2.0;
    if rate <= 0.0 || fc <= 0.0 || hz.abs() + fc > 0.45 * rate {
        return Vec::new();
    }
    let w0 = 2.0 * PI * fc / rate;
    let rot = Complex64::from_polar(1.0, 2.0 * PI * hz / rate);
    QS.iter()
        .map(|q| {
            // RBJ high-pass (bilinear, prewarped): Butterworth with these Qs.
            let alpha = w0.sin() / (2.0 * q);
            let c = w0.cos();
            let a0 = 1.0 + alpha;
            let b0 = (1.0 + c) / 2.0 / a0;
            Section {
                b: [b0.into(), rot * (-2.0 * b0), rot * rot * b0],
                a: [rot * (-2.0 * c / a0), rot * rot * ((1.0 - alpha) / a0)],
                s: [Complex64::default(); 2],
            }
        })
        .collect()
}

/// The notches of one IQ stream.
#[derive(Debug, Clone, Default)]
pub struct NotchBank {
    rate: f64,
    specs: Vec<NotchSpec>,
    sections: Vec<Section>,
}

impl NotchBank {
    /// No notches, for IQ at `rate` Hz.
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            ..Self::default()
        }
    }

    /// Replace the notches. When their number stays, the filter state is
    /// kept (moving or widening a notch does not click).
    pub fn set(&mut self, specs: &[NotchSpec]) {
        if specs == self.specs.as_slice() {
            return;
        }
        let mut fresh: Vec<Section> = specs
            .iter()
            .flat_map(|n| sections(n.hz, n.width_hz, self.rate))
            .collect();
        if fresh.len() == self.sections.len() {
            for (new, old) in fresh.iter_mut().zip(&self.sections) {
                new.s = old.s;
            }
        }
        self.sections = fresh;
        self.specs = specs.to_vec();
    }

    pub fn is_empty(&self) -> bool {
        self.sections.is_empty()
    }

    /// Filter `iq` in place.
    pub fn process(&mut self, iq: &mut [Complex32]) {
        if self.sections.is_empty() {
            return;
        }
        for x in iq.iter_mut() {
            let mut y = Complex64::new(f64::from(x.re), f64::from(x.im));
            for s in &mut self.sections {
                y = s.run(y);
            }
            *x = Complex32::new(y.re as f32, y.im as f32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The steady-state gain (dB) of `bank` for a complex tone at `hz`.
    fn gain_db(bank: &mut NotchBank, hz: f64, rate: f64) -> f64 {
        let n = (rate * 2.0) as usize;
        let mut x: Vec<Complex32> = (0..n)
            .map(|i| {
                let p = 2.0 * PI * hz * i as f64 / rate;
                Complex32::new(p.cos() as f32, p.sin() as f32)
            })
            .collect();
        bank.process(&mut x);
        let tail = &x[n / 2..];
        let p = tail.iter().map(|v| f64::from(v.norm_sqr())).sum::<f64>() / tail.len() as f64;
        10.0 * p.log10()
    }

    fn bank(rate: f64, hz: f64, width_hz: f64) -> NotchBank {
        let mut b = NotchBank::new(rate);
        b.set(&[NotchSpec { hz, width_hz }]);
        b
    }

    #[test]
    fn the_centre_is_deep_the_edges_3_db_and_the_rest_untouched() {
        let rate = 24_000.0;
        let g = |hz| gain_db(&mut bank(rate, 1_000.0, 100.0), hz, rate);
        assert!(g(1_000.0) < -50.0, "{}", g(1_000.0));
        assert!((g(1_050.0) + 3.0).abs() < 0.6, "edge {}", g(1_050.0));
        assert!((g(950.0) + 3.0).abs() < 0.6, "edge {}", g(950.0));
        assert!(g(1_020.0) < -25.0, "inside {}", g(1_020.0));
        for hz in [300.0, 1_400.0, 2_500.0, -3_000.0] {
            assert!(g(hz).abs() < 0.3, "{hz} Hz: {}", g(hz));
        }
    }

    #[test]
    fn a_notch_takes_one_side_only() {
        // The mirror frequency (the other sideband) is untouched.
        let rate = 15_625.0;
        let g = |hz| gain_db(&mut bank(rate, -2_000.0, 200.0), hz, rate);
        assert!(g(-2_000.0) < -50.0);
        assert!(g(2_000.0).abs() < 0.1, "{}", g(2_000.0));
    }

    #[test]
    fn a_narrow_notch_works_at_the_wfm_rate() {
        let rate = 250_000.0;
        assert!(gain_db(&mut bank(rate, 30_000.0, 40.0), 30_000.0, rate) < -40.0);
        assert!(gain_db(&mut bank(rate, 30_000.0, 40.0), 31_000.0, rate).abs() < 0.3);
    }

    #[test]
    fn several_notches_and_notches_outside_the_rate_are_left_out() {
        let rate = 3_000.0;
        let mut b = NotchBank::new(rate);
        b.set(&[
            NotchSpec {
                hz: -500.0,
                width_hz: 60.0,
            },
            NotchSpec {
                hz: 2_000.0,
                width_hz: 60.0,
            },
            NotchSpec {
                hz: 900.0,
                width_hz: 60.0,
            },
        ]);
        assert_eq!(b.sections.len(), 4, "2 kHz is beyond 0.45 x rate");
        assert!(gain_db(&mut b.clone(), -500.0, rate) < -40.0);
        assert!(gain_db(&mut b.clone(), 900.0, rate) < -40.0);
        assert!(gain_db(&mut b, 200.0, rate).abs() < 0.5);
    }
}
