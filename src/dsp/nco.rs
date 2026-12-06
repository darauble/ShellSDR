//! Numerically-controlled oscillator and frequency translation (behavioral).
//!
//! Step 3 seam 4. Mixing a complex input by a complex exponential shifts it in
//! frequency. Translating a tone at `+f` by `-f` lands it at DC (baseband).

use num_complex::Complex32;

/// A complex NCO that advances phase by a fixed increment each sample.
///
/// The phase is kept in f64; the oscillator is a phasor turned by one step
/// per sample and set from the exact phase every `RESYNC` samples, so a
/// sin/cos pair is computed per `RESYNC` samples instead of per sample
/// (0.4.39: the mixer runs at the full source rate in every VFO).
#[derive(Debug, Clone)]
pub struct Nco {
    phase: f64,
    phase_inc: f64,
}

/// Samples between two exact oscillator values (the phasor's rounding
/// drifts well under 1e-4 rad in that many steps).
const RESYNC: usize = 256;

impl Nco {
    /// Create an NCO that mixes by `freq_hz` at `sample_rate_hz`. Positive
    /// `freq_hz` shifts the spectrum up; use a negative value to bring a
    /// positive-offset channel down to baseband.
    pub fn new(freq_hz: f64, sample_rate_hz: f64) -> Self {
        Self {
            phase: 0.0,
            phase_inc: std::f64::consts::TAU * freq_hz / sample_rate_hz,
        }
    }

    /// Set the mixing frequency (e.g. when the VFO offset changes).
    pub fn set_freq(&mut self, freq_hz: f64, sample_rate_hz: f64) {
        self.phase_inc = std::f64::consts::TAU * freq_hz / sample_rate_hz;
    }

    /// Mix `input` in place: `out[n] = in[n] * e^{j*phase}`.
    pub fn mix(&mut self, input: &mut [Complex32]) {
        let step = Complex32::new(self.phase_inc.cos() as f32, self.phase_inc.sin() as f32);
        for chunk in input.chunks_mut(RESYNC) {
            let mut osc = Complex32::new(self.phase.cos() as f32, self.phase.sin() as f32);
            for s in chunk.iter_mut() {
                *s *= osc;
                osc *= step;
            }
            // Bounded, so the f64 keeps its precision over long runs.
            self.phase = (self.phase + self.phase_inc * chunk.len() as f64)
                .rem_euclid(std::f64::consts::TAU);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use num_complex::Complex32;
    /// Generate a complex tone of `freq_hz` at `sr` for `n` samples.
    fn tone(freq_hz: f64, sr: f64, n: usize) -> Vec<Complex32> {
        (0..n)
            .map(|i| {
                let p = (std::f64::consts::TAU * freq_hz * i as f64 / sr) as f32;
                Complex32::new(p.cos(), p.sin())
            })
            .collect()
    }

    /// Mean magnitude of the DC component (average of the complex samples).
    fn dc_magnitude(x: &[Complex32]) -> f32 {
        let sum: Complex32 = x.iter().sum();
        (sum / x.len() as f32).norm()
    }

    #[test]
    fn mixing_a_tone_to_baseband_concentrates_energy_at_dc() {
        let sr = 1_000_000.0;
        let f = 100_000.0;
        let mut x = tone(f, sr, 4096);

        // Before mixing, the DC average of a pure off-DC tone is ~0.
        assert!(dc_magnitude(&x) < 0.05, "tone is not at DC initially");

        // Mix by -f to bring it to baseband.
        let mut nco = Nco::new(-f, sr);
        nco.mix(&mut x);

        // Now nearly all energy is at DC: average magnitude ~1.
        assert!(dc_magnitude(&x) > 0.95, "tone translated to DC");
    }

    #[test]
    fn the_phasor_stays_on_the_exact_oscillator_over_a_long_run() {
        // 10 s at 2.4 MS/s in uneven blocks against e^{j 2 pi f n / sr}.
        let (sr, f) = (2_400_000.0, -123_456.7);
        let mut nco = Nco::new(f, sr);
        let mut n = 0u64;
        let mut worst = 0.0f32;
        for k in 0..2_000 {
            let len = 12_000 + (k % 7) * 3;
            let mut x = vec![Complex32::new(1.0, 0.0); len];
            nco.mix(&mut x);
            for (i, s) in x.iter().enumerate() {
                if i % 97 == 0 {
                    let p = (std::f64::consts::TAU * f * (n + i as u64) as f64 / sr)
                        .rem_euclid(std::f64::consts::TAU);
                    let want = Complex32::new(p.cos() as f32, p.sin() as f32);
                    worst = worst.max((s - want).norm());
                }
            }
            n += len as u64;
        }
        assert!(worst < 1e-3, "worst error {worst}");
    }
}
