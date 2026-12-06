//! Decode RTTY from a baseband WAV (16-bit IQ, the VFO at its centre or
//! `offset` Hz from it).
//!
//! `cargo run --release --example rtty_wav -- file.wav [baud/shift] [offset_hz] [reverse] [squelch_db]`

use num_complex::Complex32;
use shellsdr::rtty::decoder::{Config, Receiver};
use shellsdr::rtty::pairs::{DEFAULT, Pair};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let path = a.first().expect("a WAV file");
    let pair = a.get(1).and_then(|s| Pair::parse(s)).unwrap_or(DEFAULT);
    let offset: f64 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let reverse = a.get(3).is_some_and(|s| s == "reverse" || s == "1");
    let squelch: f32 = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let bytes = std::fs::read(path).expect("read");
    let (mut i, mut rate, mut data) = (12usize, 0f64, &bytes[0..0]);
    while i + 8 <= bytes.len() {
        let id = &bytes[i..i + 4];
        let n = u32::from_le_bytes(bytes[i + 4..i + 8].try_into().unwrap()) as usize;
        if id == b"fmt " {
            rate = f64::from(u32::from_le_bytes(
                bytes[i + 12..i + 16].try_into().unwrap(),
            ));
        } else if id == b"data" {
            data = &bytes[i + 8..(i + 8 + n).min(bytes.len())];
        }
        i += 8 + n + (n & 1);
    }
    let mut ph = 0.0f64;
    let iq: Vec<Complex32> = data
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| {
            let z = Complex32::new(
                f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0,
                f32::from(i16::from_le_bytes([b[2], b[3]])) / 32768.0,
            );
            let r = z * Complex32::new(ph.cos() as f32, ph.sin() as f32);
            ph = (ph - std::f64::consts::TAU * offset / rate).rem_euclid(std::f64::consts::TAU);
            r
        })
        .collect();
    let cfg = Config {
        pair,
        reverse,
        squelch_db: squelch,
        ..Config::default()
    };
    let mut rx = Receiver::new(rate, cfg);
    let t = std::time::Instant::now();
    let mut text = String::new();
    for (k, b) in iq.chunks(rate as usize).enumerate() {
        text.push_str(&rx.process(b));
        if k % 30 == 29 {
            eprintln!(
                "{:>4} s  S/N {:5.1} dB  AFC {:+6.1} Hz  sync {}",
                k + 1,
                rx.snr_db(),
                rx.afc_hz(),
                rx.in_sync()
            );
        }
    }
    println!("{text}");
    eprintln!(
        "{} at {rate} Hz, {:.0} s in {:.2} s, {} characters",
        pair.name(),
        iq.len() as f64 / rate,
        t.elapsed().as_secs_f64(),
        rx.chars()
    );
}
