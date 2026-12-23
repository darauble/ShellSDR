//! The noise blanker on channel IQ (spec 72.2, NR step 2, 0.6.27-b), as
//! SDR++'s `dsp::noise_reduction::NoiseBlanker`: a running average of the
//! amplitude (time constant 2 ms) and every sample louder than `level`
//! times it scaled down to it. An impulse (ignition, a switching supply,
//! lightning) is cut to the average; the signal around it is untouched.

use num_complex::Complex32;

/// The average follows at this many hertz (SDR++: `500 / rate`).
const FOLLOW_HZ: f64 = 500.0;

pub struct NoiseBlanker {
    rate: f32,
    level: f32,
    amp: f32,
}

impl NoiseBlanker {
    /// At the channel's sample rate, blanking samples `level_db` above the
    /// average amplitude.
    pub fn new(sample_rate: f64, level_db: f64) -> Self {
        Self {
            rate: (FOLLOW_HZ / sample_rate).min(1.0) as f32,
            level: level_ratio(level_db),
            amp: 1.0,
        }
    }

    pub fn set_level(&mut self, level_db: f64) {
        self.level = level_ratio(level_db);
    }

    pub fn process(&mut self, iq: &mut [Complex32]) {
        for z in iq {
            let a = z.norm();
            if a == 0.0 {
                continue;
            }
            self.amp = self.amp * (1.0 - self.rate) + a * self.rate;
            let excess = a / self.amp;
            if excess > self.level {
                *z /= excess;
            }
        }
    }
}

fn level_ratio(db: f64) -> f32 {
    10f64.powf(db / 20.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn impulses_are_cut_and_the_signal_kept() {
        let rate = 31_250.0;
        let tone = |n: usize| {
            let ph = std::f64::consts::TAU * 1000.0 * n as f64 / rate;
            Complex32::new(ph.cos() as f32, ph.sin() as f32) * 0.01
        };
        let mut x: Vec<Complex32> = (0..31_250).map(tone).collect();
        // a 100x impulse every 10 ms
        for i in (5_000..31_250).step_by(312) {
            x[i] *= 100.0;
        }
        let mut nb = NoiseBlanker::new(rate, 12.0);
        nb.process(&mut x);
        let after = &x[5_000..];
        let peak = after.iter().map(|z| z.norm()).fold(0.0f32, f32::max);
        assert!(peak < 0.01 * 4.5, "the impulses cut to the level: {peak}");
        // the tone between the impulses is untouched
        let i = 5_100;
        assert!((x[i] - tone(i)).norm() < 1e-6);
    }
}
