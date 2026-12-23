//! A streaming short-time Fourier transform for the audio noise reducers
//! (spec 72.9): real frames of `n` samples every `hop`, an analysis
//! window, the half spectrum (`n / 2 + 1` bins) handed to the caller, a
//! synthesis window and overlap-add.
//!
//! The synthesis window is scaled so that the windows' product overlaps to
//! one: a spectrum left alone gives the input back. As many samples come
//! out as go in, [`Stft::delay`] (`n`) late.

use std::collections::VecDeque;
use std::sync::Arc;

use num_complex::Complex32;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};

pub struct Stft {
    n: usize,
    hop: usize,
    analysis: Vec<f32>,
    synthesis: Vec<f32>,
    fwd: Arc<dyn RealToComplex<f32>>,
    inv: Arc<dyn ComplexToReal<f32>>,
    frame: Vec<f32>,
    spec: Vec<Complex32>,
    scratch: Vec<Complex32>,
    pending: Vec<f32>,
    ola: Vec<f32>,
    out: VecDeque<f32>,
}

impl Stft {
    /// Frames of `n` (even) every `hop` (dividing `n`) with these windows
    /// (each `n` long).
    pub fn new(n: usize, hop: usize, analysis: Vec<f32>, synthesis: Vec<f32>) -> Self {
        assert!(
            n.is_multiple_of(2)
                && n.is_multiple_of(hop)
                && analysis.len() == n
                && synthesis.len() == n
        );
        // the windows' product summed over the overlapping frames, at each
        // place of a hop: its mean scales the synthesis window (with the
        // inverse transform's 1/n)
        let sum: f32 = (0..hop)
            .map(|i| {
                (i..n)
                    .step_by(hop)
                    .map(|j| analysis[j] * synthesis[j])
                    .sum::<f32>()
            })
            .sum::<f32>()
            / hop as f32;
        let k = 1.0 / (sum * n as f32);
        let synthesis = synthesis.iter().map(|w| w * k).collect();
        let mut planner = RealFftPlanner::<f32>::new();
        let fwd = planner.plan_fft_forward(n);
        let inv = planner.plan_fft_inverse(n);
        let scratch = vec![Complex32::default(); fwd.get_scratch_len().max(inv.get_scratch_len())];
        Self {
            n,
            hop,
            analysis,
            synthesis,
            frame: vec![0.0; n],
            spec: vec![Complex32::default(); n / 2 + 1],
            scratch,
            fwd,
            inv,
            // with `n - hop` samples of silence ahead of the input and a hop
            // ahead of the output, a block's worth is always there
            pending: vec![0.0; n - hop],
            ola: vec![0.0; n],
            out: std::iter::repeat_n(0.0, hop).collect(),
        }
    }

    /// The constant delay from input to output (samples).
    pub fn delay(&self) -> usize {
        self.n
    }

    /// The number of bins handed to the caller (`n / 2 + 1`).
    pub fn bins(&self) -> usize {
        self.n / 2 + 1
    }

    /// Run `audio` through in place; `f` changes each frame's half spectrum.
    pub fn process(&mut self, audio: &mut [f32], mut f: impl FnMut(&mut [Complex32])) {
        self.pending.extend_from_slice(audio);
        let mut at = 0;
        while self.pending.len() - at >= self.n {
            for ((x, s), w) in self
                .frame
                .iter_mut()
                .zip(&self.pending[at..])
                .zip(&self.analysis)
            {
                *x = s * w;
            }
            self.fwd
                .process_with_scratch(&mut self.frame, &mut self.spec, &mut self.scratch)
                .expect("forward FFT sizes");
            f(&mut self.spec);
            // the inverse transform needs real DC and Nyquist bins
            let last = self.spec.len() - 1;
            self.spec[0].im = 0.0;
            self.spec[last].im = 0.0;
            self.inv
                .process_with_scratch(&mut self.spec, &mut self.frame, &mut self.scratch)
                .expect("inverse FFT sizes");
            for ((o, x), w) in self.ola.iter_mut().zip(&self.frame).zip(&self.synthesis) {
                *o += x * w;
            }
            self.out.extend(&self.ola[..self.hop]);
            self.ola.copy_within(self.hop.., 0);
            let n = self.n;
            self.ola[n - self.hop..].fill(0.0);
            at += self.hop;
        }
        self.pending.drain(..at);
        for x in audio.iter_mut() {
            *x = self.out.pop_front().unwrap_or(0.0);
        }
    }
}

/// The periodic Hann window's square root (its product overlaps to one at
/// half overlap).
pub fn sqrt_hann(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos()).sqrt() as f32)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spectrum_left_alone_gives_the_input_back_late() {
        for (n, hop, w) in [(1024, 512, sqrt_hann(1024)), (256, 64, sqrt_hann(256))] {
            let mut st = Stft::new(n, hop, w.clone(), w);
            let x: Vec<f32> = (0..20_000)
                .map(|i| ((i * 7919) % 1000) as f32 / 1000.0 - 0.5)
                .collect();
            let mut y = x.clone();
            for b in y.chunks_mut(333) {
                st.process(b, |_| {});
            }
            let d = st.delay();
            assert_eq!(d, n);
            let err = (2 * n..x.len())
                .map(|i| (y[i] - x[i - d]).abs())
                .fold(0.0f32, f32::max);
            assert!(err < 1e-4, "{n}/{hop}: {err}");
        }
    }
}
