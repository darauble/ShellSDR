//! nr-bench: the cost of ShellSDR's noise blanker and IF logMMSE (spec
//! 72.7) at each Voice mode's channel rate, as a share of one core in real
//! time. Run with `taskset -c 0` on a Pi.

#![allow(dead_code)]

use std::time::Instant;

use num_complex::Complex32;

#[path = "../../../src/dsp/blanker.rs"]
mod blanker;
#[path = "../../../src/dsp/logmmse.rs"]
mod logmmse;
#[path = "../../../src/dsp/audio_nr.rs"]
mod audio_nr;
#[path = "../../../src/dsp/emnr.rs"]
mod emnr;
#[path = "../../../src/dsp/omlsa.rs"]
mod omlsa;
#[path = "../../../src/dsp/stft.rs"]
mod stft;

fn noise(n: usize, seed: &mut u64) -> Vec<Complex32> {
    let mut uni = || {
        *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        ((*seed >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    };
    (0..n)
        .map(|_| {
            let (u, v) = (uni(), uni());
            let r = (-2.0 * u.ln()).sqrt() as f32 * 0.05;
            let ph = std::f64::consts::TAU * v;
            Complex32::new(r * ph.cos() as f32, r * ph.sin() as f32)
        })
        .collect()
}

/// Only the FFTs NR does: a forward and an inverse of the padded frame per
/// half frame (10 ms).
fn fft_only(secs: f64) {
    use rustfft::FftPlanner;
    for (mode, rate) in [("USB", 31_250.0f64), ("NFM", 62_500.0), ("WFM", 250_000.0)] {
        let slen = (0.02 * rate) as usize;
        let n = (2 * slen).next_power_of_two();
        let mut p = FftPlanner::<f32>::new();
        let (f, i) = (p.plan_fft_forward(n), p.plan_fft_inverse(n));
        let mut buf = vec![Complex32::new(0.1, 0.2); n];
        let mut scratch = vec![Complex32::default(); f.get_inplace_scratch_len().max(i.get_inplace_scratch_len())];
        let frames = (secs * 100.0) as usize;
        let t = Instant::now();
        for _ in 0..frames {
            f.process_with_scratch(&mut buf, &mut scratch);
            i.process_with_scratch(&mut buf, &mut scratch);
            for z in &mut buf {
                *z *= 1.0 / n as f32;
            }
        }
        println!("{mode:<6} FFT {n:>6}: {:>6.2} %", t.elapsed().as_secs_f64() / secs * 100.0);
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("fft") {
        fft_only(10.0);
        return;
    }
    let secs = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(10.0f64);
    println!("{secs} s of noise each, blocks of 10 ms; % of one core in real time");
    println!("{:<6} {:>10} {:>8} {:>8}", "mode", "rate Hz", "NB %", "NR %");
    for (mode, rate) in [("CW", 3_906.25), ("AM", 15_625.0), ("USB", 31_250.0), ("NFM", 62_500.0), ("WFM", 250_000.0)] {
        let mut seed = 5;
        let x = noise((rate * secs) as usize, &mut seed);
        let blk = (rate / 100.0) as usize;
        let mut y = x.clone();
        let mut nb = blanker::NoiseBlanker::new(rate, 12.0);
        let t = Instant::now();
        for b in y.chunks_mut(blk) {
            nb.process(b);
        }
        let nb_pct = t.elapsed().as_secs_f64() / secs * 100.0;
        let mut y = x.clone();
        let mut nr = logmmse::LogMmse::new(rate, 1.0);
        let t = Instant::now();
        for b in y.chunks_mut(blk) {
            nr.process(b);
        }
        let nr_pct = t.elapsed().as_secs_f64() / secs * 100.0;
        println!("{mode:<6} {rate:>10} {nb_pct:>8.2} {nr_pct:>8.2}");
    }
    // a band receiver's blanker (WSJT, HFDL, ALE): on the whole band, each
    // 10 ms block copied first (the processor must not change the engine's)
    for rate in [250_000.0, 1_000_000.0, 2_000_000.0] {
        let blk = (rate / 100.0) as usize;
        let x = noise(blk * 10, &mut 7);
        let mut nb = blanker::NoiseBlanker::new(rate, 12.0);
        let t = Instant::now();
        for _ in 0..(secs * 10.0) as usize {
            for b in x.chunks(blk) {
                let mut y = b.to_vec();
                nb.process(&mut y);
                std::hint::black_box(&y);
            }
        }
        println!("band NB {rate:>10}: {:>6.2} %", t.elapsed().as_secs_f64() / secs * 100.0);
    }
    // audio NR: 48 kHz mono audio, the same for every mode
    let n = (48_000.0 * secs) as usize;
    let a: Vec<f32> = noise(n, &mut 9).iter().map(|z| z.re * 0.5).collect();
    for kind in audio_nr::Kind::ALL {
        let Some(mut anr) = audio_nr::AudioNr::new(kind) else { continue };
        let mut a = a.clone();
        let t = Instant::now();
        for b in a.chunks_mut(480) {
            anr.process(b);
        }
        println!("audio NR {:<8} (48 kHz audio): {:>6.2} %", kind.name(), t.elapsed().as_secs_f64() / secs * 100.0);
    }
}

/// glibc 2.43 gave `log10f` a new symbol version, which the Pi's glibc 2.41
/// lacks (as in `tools/wsjt-bench`).
#[unsafe(no_mangle)]
pub extern "C" fn log10f(x: f32) -> f32 {
    x.ln() * std::f32::consts::LOG10_E
}

/// tract (the `dfn3` build) wants these from glibc 2.43 too; through f64.
macro_rules! shim {
    ($($name:ident),*) => {$(
        #[unsafe(no_mangle)]
        pub extern "C" fn $name(x: f32) -> f32 {
            f64::from(x).$name() as f32
        }
    )*};
}
mod shims {
    trait F64Names {
        fn asinf(self) -> f64;
        fn acosf(self) -> f64;
        fn sinhf(self) -> f64;
        fn coshf(self) -> f64;
        fn acoshf(self) -> f64;
    }
    impl F64Names for f64 {
        fn asinf(self) -> f64 {
            self.asin()
        }
        fn acosf(self) -> f64 {
            self.acos()
        }
        fn sinhf(self) -> f64 {
            self.sinh()
        }
        fn coshf(self) -> f64 {
            self.cosh()
        }
        fn acoshf(self) -> f64 {
            self.acosh()
        }
    }
    shim!(asinf, acosf, sinhf, coshf, acoshf);
}
