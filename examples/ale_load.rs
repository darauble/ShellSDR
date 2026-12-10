//! The DSP work of an ALE VFO (spec 60.3, step 60.9-5) on noise, as a
//! fraction of real time on one core: the channelizer alone, then the whole
//! band receiver (channelizer, 8 kHz resampling, a modem and calls per
//! channel), for each count of channels given.
//!
//! `cargo run --release --example ale_load -- [sample_rate] [channels,...]`

use num_complex::Complex32;
use shellsdr::ale::rx::{Channel, Receiver};
use shellsdr::dsp::band::Channelizer;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let sr: f64 = a
        .first()
        .and_then(|s| s.parse().ok())
        .unwrap_or(2_000_000.0);
    let counts: Vec<usize> = a
        .get(1)
        .map_or("1,16,64", String::as_str)
        .split(',')
        .filter_map(|s| s.parse().ok())
        .collect();
    let secs = 10.0;
    let block = 65_536usize;
    let mut seed = 1u32;
    let iq: Vec<Complex32> = (0..block)
        .map(|_| {
            let mut u = || {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 8) as f32 / (1 << 24) as f32 - 0.5
            };
            Complex32::new(u() * 0.02, u() * 0.02)
        })
        .collect();
    let blocks = (sr * secs / block as f64) as usize;
    let center = 10_000_000.0;
    println!("{sr:.0} Hz, {secs} s of IQ per run");
    for &n in &counts {
        // channels spread over 80 % of the band
        let ch: Vec<Channel> = (0..n)
            .map(|i| Channel {
                khz: (center - 0.4 * sr + 0.8 * sr * (i as f64 + 0.5) / n as f64) / 1000.0,
                lsb: false,
            })
            .collect();
        let offs: Vec<f64> = ch.iter().map(|c| c.tones_hz() - center).collect();
        let mut chan = Channelizer::new(sr, &offs);
        let mut out = vec![Vec::new(); n];
        let t = std::time::Instant::now();
        for _ in 0..blocks {
            for o in &mut out {
                o.clear();
            }
            chan.process(&iq, &mut out);
        }
        let split = t.elapsed().as_secs_f64() / secs;
        let mut rx = Receiver::new(sr, center, &ch);
        let t = std::time::Instant::now();
        for _ in 0..blocks {
            rx.process(&iq);
        }
        let all = t.elapsed().as_secs_f64() / secs;
        println!(
            "{n:3} channels: channelizer {:5.1} %, receiver {:5.1} % of a core ({:.2} % a channel beyond the channelizer)",
            100.0 * split,
            100.0 * all,
            100.0 * (all - split) / n.max(1) as f64
        );
    }
}
