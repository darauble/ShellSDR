//! Filtered channelizer: anti-aliasing decimation of complex IQ, modeled on
//! SDR++'s `PowerDecimator` (cascaded decimate-by-2 FIR stages) + a final
//! polyphase `RationalResampler` for the non-power-of-two remainder.
//!
//! The old naive decimator dropped samples with no filter, so for narrow
//! channels the entire captured band aliased into the channel and the AM
//! envelope detector turned that into a DC offset and a constant beat tone.
//! Here each decimate-by-2 stage low-passes before dropping, so nothing
//! aliases; because each stage runs at half the previous rate the cascade is
//! cheap (Raspberry-Pi friendly), and the polyphase remainder runs at the low
//! intermediate rate.
//!
//! Faithful to SDR++'s structure (predecimate by 2^k, then rational resample),
//! using the same Nuttall windowed-sinc low-pass design.

use num_complex::Complex32;

use crate::dsp::fir::low_pass_taps;

/// A decimate-by-2 complex FIR. Low-passes to a quarter-band cutoff (so the
/// kept half-rate output is alias-free) and keeps every 2nd sample. Computes
/// the convolution only at output positions, so cost is proportional to the
/// output rate.
#[derive(Debug, Clone)]
struct Decim2 {
    taps: Vec<f32>,
    hist: Vec<Complex32>,
    /// Index (0 or 1) within the NEXT input block of the next sample to keep.
    /// Carried across blocks so odd-length blocks don't slip the decimation
    /// phase or emit an extra sample (the output must not depend on how the
    /// stream is split into blocks).
    phase: usize,
}

impl Decim2 {
    /// Build a decimate-by-2 stage for an input rate `in_rate`. Cutoff is set
    /// to 0.45 of the output Nyquist (output rate = in_rate/2) so the passband
    /// is preserved and the upper half (which would alias) is rejected.
    fn new(in_rate: f64) -> Self {
        let out_rate = in_rate / 2.0;
        let cutoff = out_rate * 0.45; // keep most of the retained band
        let trans = out_rate * 0.1; // transition width
        Self::with_taps(low_pass_taps(cutoff, trans, in_rate))
    }

    /// A stage early in a cascade whose final output keeps only
    /// `-keep_hz..keep_hz`: only what would fold onto that band must be
    /// rejected (from `in_rate/2 - keep_hz` up), so the transition spans
    /// `keep_hz..in_rate/2 - keep_hz` and a few taps do (0.4.39; designed
    /// for half that width, which rejects as well as the full-band stage:
    /// at 2.4 MS/s the first stage has 15 taps where that one has 76). What
    /// folds elsewhere is removed by the later stages. Falls back to the
    /// full-band design when that is narrower.
    fn keeping(in_rate: f64, keep_hz: f64) -> Self {
        let out_rate = in_rate / 2.0;
        let trans = (out_rate - 2.0 * keep_hz) / 2.0;
        if trans <= out_rate * 0.1 {
            return Self::new(in_rate);
        }
        // A short windowed sinc's DC gain is off unity, and the stages
        // multiply it: each is scaled to 1.
        let mut taps = low_pass_taps(out_rate / 2.0, trans, in_rate);
        let dc: f32 = taps.iter().sum();
        taps.iter_mut().for_each(|t| *t /= dc);
        Self::with_taps(taps)
    }

    fn with_taps(taps: Vec<f32>) -> Self {
        let n = taps.len().saturating_sub(1);
        Self {
            taps,
            hist: vec![Complex32::new(0.0, 0.0); n],
            phase: 0,
        }
    }

    fn process(&mut self, input: &[Complex32]) -> Vec<Complex32> {
        let n = self.taps.len();
        let mut ext: Vec<Complex32> = Vec::with_capacity(self.hist.len() + input.len());
        ext.extend_from_slice(&self.hist);
        ext.extend_from_slice(input);
        let mut out = Vec::with_capacity(input.len() / 2 + 1);
        // Keep every 2nd input sample, starting at the carried phase; the
        // window for input index i is ext[i ..= i + n - 1] (ends at input[i]).
        let mut i = self.phase;
        while i < input.len() {
            out.push(dot(&ext[i..i + n], &self.taps));
            i += 2;
        }
        self.phase = i - input.len();
        if n > 1 {
            let keep = n - 1;
            let s = ext.len() - keep;
            self.hist.copy_from_slice(&ext[s..]);
        }
        out
    }
}

/// `x · taps` in eight independent sums, so the compiler can keep them in
/// SIMD registers (one running sum must add in order, one tap at a time).
#[inline]
fn dot(x: &[Complex32], taps: &[f32]) -> Complex32 {
    const L: usize = 8;
    let (mut re, mut im) = ([0.0f32; L], [0.0f32; L]);
    let (xc, xr) = x.as_chunks::<L>();
    let (tc, tr) = taps.as_chunks::<L>();
    for (xs, ts) in xc.iter().zip(tc) {
        for k in 0..L {
            re[k] += xs[k].re * ts[k];
            im[k] += xs[k].im * ts[k];
        }
    }
    let mut acc = Complex32::new(re.iter().sum(), im.iter().sum());
    for (&x, &t) in xr.iter().zip(tr) {
        acc += x * t;
    }
    acc
}

/// Anti-aliasing channelizer: cascade of decimate-by-2 stages to bring a
/// `source_rate` stream down near `target_rate`, leaving a residual integer
/// ratio handled by plain (filtered) decimation is avoided — instead we pick
/// the power-of-two that gets closest without going below the target, then the
/// caller's resampler corrects the exact rate.
#[derive(Debug, Clone)]
pub struct Channelizer {
    stages: Vec<Decim2>,
    /// Effective output rate after the decimate-by-2 cascade.
    out_rate: f64,
}

impl Channelizer {
    /// Build a cascade that decimates `source_rate` by the largest power of two
    /// that keeps the output rate >= `target_rate` (so the following rational
    /// resampler only needs a small ratio). Returns a channelizer plus the
    /// achieved intermediate rate.
    pub fn new(source_rate: f64, target_rate: f64) -> Self {
        // Decimate by 2 while the next halving stays at or above the target.
        let mut out_rate = source_rate;
        while out_rate / 2.0 >= target_rate {
            out_rate /= 2.0;
        }
        // Every stage keeps the final band (its Nyquist band) clean; the
        // last one is the full-band design.
        let mut stages = Vec::new();
        let mut rate = source_rate;
        while rate > out_rate * 1.5 {
            stages.push(Decim2::keeping(rate, out_rate / 2.0));
            rate /= 2.0;
        }
        Self { stages, out_rate }
    }

    /// The intermediate rate after the cascade (>= target).
    pub fn out_rate(&self) -> f64 {
        self.out_rate
    }

    /// Decimate a block of IQ through the cascade.
    pub fn process(&mut self, input: &[Complex32]) -> Vec<Complex32> {
        let mut buf = input.to_vec();
        for st in &mut self.stages {
            buf = st.process(&buf);
        }
        buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use num_complex::Complex32;

    fn tone(freq: f64, sr: f64, n: usize) -> Vec<Complex32> {
        (0..n)
            .map(|i| {
                let p = (std::f64::consts::TAU * freq * i as f64 / sr) as f32;
                Complex32::new(p.cos(), p.sin())
            })
            .collect()
    }

    fn mean_mag(x: &[Complex32]) -> f32 {
        if x.is_empty() {
            return 0.0;
        }
        x.iter().map(|c| c.norm()).sum::<f32>() / x.len() as f32
    }

    #[test]
    fn picks_power_of_two_above_target() {
        // 2 MHz -> target 15 kHz: 2e6 / 2^k >= 15000 -> k=7 (15625 Hz).
        let ch = Channelizer::new(2_000_000.0, 15_000.0);
        assert!(
            (ch.out_rate() - 15_625.0).abs() < 1.0,
            "out {}",
            ch.out_rate()
        );
    }

    #[test]
    fn passes_in_band_rejects_what_would_alias() {
        // Source 1 MHz down to ~16 kHz. An in-band low tone (2 kHz) passes; a
        // high tone near the source band (300 kHz) that naive decimation would
        // alias into the channel is deeply rejected.
        let sr = 1_024_000.0;
        let mut ch_in = Channelizer::new(sr, 16_000.0);
        let out_in = ch_in.process(&tone(2_000.0, sr, 1_024_000));
        let mut ch_al = Channelizer::new(sr, 16_000.0);
        let out_al = ch_al.process(&tone(300_000.0, sr, 1_024_000));
        let pass = mean_mag(&out_in[2000..]);
        let alias = mean_mag(&out_al[2000..]);
        assert!(pass > 0.8, "in-band passes ({pass})");
        assert!(alias < 0.05, "aliasing tone rejected ({alias})");
    }

    #[test]
    fn a_wide_source_keeps_the_channel_flat_and_rejects_every_fold_cheaply() {
        // 2.4 MS/s to 18 750 Hz (AM): seven stages, the early ones short.
        let sr = 2_400_000.0;
        let mk = || Channelizer::new(sr, 15_000.0);
        let taps: Vec<usize> = mk().stages.iter().map(|s| s.taps.len()).collect();
        assert_eq!(taps.len(), 7);
        assert!(taps[0] <= 16, "first stage {taps:?}");
        assert_eq!(*taps.last().unwrap(), Decim2::new(37_500.0).taps.len());
        let out_rate = mk().out_rate();
        let level = |f: f64| {
            let mut ch = mk();
            let out = ch.process(&tone(f, sr, 240_000));
            mean_mag(&out[out.len() / 2..])
        };
        // flat across the channel's band (the last stage rolls off from
        // 0.4 of its rate, as before)
        for f in [0.0, 1_000.0, -3_000.0, 6_000.0, -6_000.0] {
            let l = level(f);
            assert!((l - 1.0).abs() < 0.03, "{f} Hz passes at {l}");
        }
        // what would fold onto the channel from anywhere in the source band
        for k in 1..64 {
            let f = k as f64 * out_rate + 2_000.0;
            if f < sr / 2.0 {
                assert!(level(f) < 0.01, "{f} Hz folds in at {}", level(f));
                assert!(level(-f) < 0.01, "{} Hz folds in", -f);
            }
        }
    }

    #[test]
    fn no_stages_when_already_low() {
        let ch = Channelizer::new(20_000.0, 15_000.0);
        assert!(ch.stages.is_empty());
        assert_eq!(ch.out_rate(), 20_000.0);
    }

    #[test]
    fn output_is_independent_of_block_boundaries() {
        // Real sources deliver blocks whose length is not a multiple of the
        // total decimation (e.g. SDR++'s 1250-sample blocks at 250 kHz, /8).
        // Splitting the stream must not change the result: same sample count
        // (exactly len/8) and the same samples as one big block.
        let sr = 250_000.0;
        let x = tone(1_000.0, sr, 125_000);
        let mut whole = Channelizer::new(sr, 24_000.0);
        let ref_out = whole.process(&x);
        let mut blocked = Channelizer::new(sr, 24_000.0);
        let mut got = Vec::new();
        for b in x.chunks(1250) {
            got.extend(blocked.process(b));
        }
        assert_eq!(ref_out.len(), 125_000 / 8, "whole-block count is len/8");
        assert_eq!(
            got.len(),
            ref_out.len(),
            "blocked count matches (no extra samples)"
        );
        let max_err = got
            .iter()
            .zip(&ref_out)
            .map(|(a, b)| (a - b).norm())
            .fold(0.0f32, f32::max);
        assert!(
            max_err < 1e-5,
            "blocked output identical (max err {max_err})"
        );
    }

    #[test]
    fn odd_and_uneven_blocks_keep_the_decimation_phase() {
        let sr = 64_000.0;
        let x = tone(500.0, sr, 10_007);
        let mut whole = Channelizer::new(sr, 8_000.0);
        let ref_out = whole.process(&x);
        let mut blocked = Channelizer::new(sr, 8_000.0);
        let mut got = Vec::new();
        let sizes = [1, 3, 7, 2, 999, 13, 1001];
        let mut p = 0;
        let mut i = 0;
        while p < x.len() {
            let n = sizes[i % sizes.len()].min(x.len() - p);
            got.extend(blocked.process(&x[p..p + n]));
            p += n;
            i += 1;
        }
        assert_eq!(got.len(), ref_out.len());
        let max_err = got
            .iter()
            .zip(&ref_out)
            .map(|(a, b)| (a - b).norm())
            .fold(0.0f32, f32::max);
        assert!(max_err < 1e-5, "max err {max_err}");
    }
}
