//! A noise blanker on a band receiver's wideband input (spec 72.12): ALE
//! soundings on one channel of a 250 kHz band, decoded by the ALE VFO
//! type's processor with its `Noise blanker` off and on (the blanker on
//! the whole band before the receiver, `vfo::front::BandBlanker`), in
//! plain noise and in noise with impulses, alone in the band and next to a
//! strong station (a carrier 30 dB above the sounding, 40 kHz away: the
//! blanker's average is the whole band's).
//!
//! `cargo run --release --example band_nb_bench [soundings_per_point]`
//!
//! The SNR is the sounding's power over the noise in 3 kHz. Printed: the
//! soundings decoded whole (the right address, no word lost) of those sent.

use num_complex::Complex32;
use serde_json::json;
use shellsdr::ale::tx;
use shellsdr::vfo::types::ale::AleType;
use shellsdr::vfo::types::{DataItem, VfoType};

const RATE: f64 = 250_000.0;
const CENTER: f64 = 10_000_000.0;
const CHANNEL_KHZ: f64 = 10_011.0;

struct Rng(u64);
impl Rng {
    fn uniform(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }
    fn gauss(&mut self) -> f64 {
        (-2.0 * self.uniform().ln()).sqrt() * (std::f64::consts::TAU * self.uniform()).cos()
    }
}

/// `n` soundings (power 1) one after another with 3 s between them, on
/// the channel in the band.
fn soundings(n: usize) -> Vec<Complex32> {
    let syms = tx::symbols(&tx::sounding("PLA", true, 4));
    let per_sym = RATE / tx::BAUD;
    let gap = (3.0 * RATE) as usize;
    let off = CHANNEL_KHZ * 1000.0 - CENTER;
    let mut x = Vec::new();
    let mut phase = 0.0f64;
    for _ in 0..n {
        x.extend(std::iter::repeat_n(Complex32::new(0.0, 0.0), gap));
        let len = (syms.len() as f64 * per_sym) as usize;
        for k in 0..len {
            let f = tx::TONE_HZ[syms[((k as f64 / per_sym) as usize).min(syms.len() - 1)] as usize];
            phase += std::f64::consts::TAU * (off + f) / RATE;
            x.push(Complex32::from_polar(1.0, phase as f32));
        }
    }
    x.extend(std::iter::repeat_n(Complex32::new(0.0, 0.0), gap));
    x
}

/// Noise at `snr_db` in 3 kHz; `impulses` a second as `cond_bench`'s
/// (0.2 ms, about 50 dB above the sounding); a strong carrier when asked.
fn noisy(sig: &[Complex32], snr_db: f64, impulses: f64, strong: bool, seed: u64) -> Vec<Complex32> {
    let mut r = Rng(seed | 1);
    let n0 = 1.0 / (10f64.powf(snr_db / 10.0) * 3000.0);
    let sigma = (n0 * RATE / 2.0).sqrt();
    let carrier = 40_000.0;
    let mut out: Vec<Complex32> = sig
        .iter()
        .enumerate()
        .map(|(k, s)| {
            let mut z = s + Complex32::new((sigma * r.gauss()) as f32, (sigma * r.gauss()) as f32);
            if strong {
                let ph = std::f64::consts::TAU * carrier * k as f64 / RATE;
                z += Complex32::from_polar(31.6, ph as f32);
            }
            z
        })
        .collect();
    if impulses > 0.0 {
        let burst = (0.0002 * RATE) as usize;
        let every = (RATE / impulses) as usize;
        let mut at = (r.uniform() * every as f64) as usize;
        while at + burst < out.len() {
            let a = 316.0 * (0.5 + r.uniform());
            for z in &mut out[at..at + burst] {
                let ph = std::f64::consts::TAU * r.uniform();
                *z += Complex32::new((a * ph.cos()) as f32, (a * ph.sin()) as f32);
            }
            at += (every as f64 * (0.5 + r.uniform())) as usize;
        }
    }
    out
}

/// The soundings decoded whole by the ALE VFO type's processor, built as
/// the engine builds it, the blanker on or off.
fn decode(x: &[Complex32], nb: bool) -> usize {
    let mut s = AleType.defaults();
    s.insert("channels".into(), json!(format!("{CHANNEL_KHZ:.1}")));
    s.insert("_center_hz".into(), json!(CENTER));
    s.insert("_vfo_hz".into(), json!(CENTER));
    s.insert("nb".into(), json!(nb));
    AleType.normalize(&mut s, None);
    let mut p = AleType.build_processor(&s, RATE, 0.0);
    let mut calls = Vec::new();
    for b in x.chunks((RATE / 100.0) as usize) {
        p.process(b);
        calls.extend(p.take_data());
    }
    p.finish();
    calls.extend(p.take_data());
    calls
        .iter()
        .filter(|d| matches!(d, DataItem::AleCall(c) if c.call.from == "PLA" && c.call.lost == 0))
        .count()
}

fn main() {
    let n: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(10);
    let sig = soundings(n);
    let snrs = [-12.0, -9.0, -6.0, -3.0, 0.0];
    println!("ALE soundings decoded whole of {n}, 250 kHz band, SNR in 3 kHz");
    for (strong, impulses) in [
        (false, 0.0),
        (false, 20.0),
        (false, 100.0),
        (true, 0.0),
        (true, 20.0),
        (true, 100.0),
    ] {
        println!(
            "\n{}{}",
            if impulses > 0.0 {
                format!("{impulses} impulses a second")
            } else {
                "plain noise".into()
            },
            if strong {
                ", a strong station in the band"
            } else {
                ""
            }
        );
        println!("{:>8} {:>6} {:>6}", "SNR dB", "off", "NB");
        for &snr in &snrs {
            let x = noisy(&sig, snr, impulses, strong, 7 + (snr + 20.0) as u64);
            println!("{snr:>8} {:>6} {:>6}", decode(&x, false), decode(&x, true));
        }
    }
}
