//! Decode the 2G ALE words and calls of an 8 kHz mono audio WAV (USB audio of one
//! channel; spec 60.9-2) and say how fast the receiver ran.
//!
//! `cargo run --release --example ale_wav -- in.wav [offset_hz] [repeat]`
//! `repeat` runs the file that many times for a CPU figure.

use shellsdr::ale::modem::{Modem, RATE, Thresholds};
use shellsdr::dsc::wav::WavReader;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = args.get(1).expect("a WAV file");
    let offset: f64 = args.get(2).and_then(|a| a.parse().ok()).unwrap_or(0.0);
    let repeat: usize = args.get(3).and_then(|a| a.parse().ok()).unwrap_or(1);
    let mut r = WavReader::open(std::path::Path::new(path)).expect("open the WAV");
    assert_eq!(f64::from(r.rate), RATE, "8 kHz audio, please");
    let x: Vec<f32> = r
        .read_all()
        .expect("read the samples")
        .iter()
        .map(|&v| f32::from(v) / 32768.0)
        .collect();
    let start = std::time::Instant::now();
    let mut words = Vec::new();
    for _ in 0..repeat {
        let mut m = Modem::with(offset, Thresholds::default());
        m.process_real(&x);
        m.flush();
        words = m.take();
    }
    let took = start.elapsed().as_secs_f64();
    for w in &words {
        println!(
            "{:8.3} s  {:4} {:?}  unanimous {:2}/48  corrected {}  SNR {:5.1} dB",
            w.end as f64 / RATE,
            w.word.preamble.name(),
            w.word.chars_text(),
            w.unanimous,
            w.corrected,
            w.snr_db
        );
    }
    let mut calls = shellsdr::ale::call::Calls::new();
    calls.push(&words);
    calls.close();
    for c in calls.take() {
        println!(
            "{:8.3} s  {:5} from {}{} to {:?}  AMD {:?}  DTM {:?}  LQA {:?}  words {} lost {} corrected {}  SNR {:.1} dB",
            c.start as f64 / RATE,
            c.kind.name(),
            c.from,
            if c.twas { " (TWAS)" } else { "" },
            c.to,
            c.amd,
            c.dtm,
            c.lqa,
            c.received,
            c.lost,
            c.corrected,
            c.snr_db
        );
    }
    let audio = x.len() as f64 / RATE * repeat as f64;
    println!(
        "{} words; {audio:.0} s of audio in {took:.2} s: {:.2} % of one core",
        words.len(),
        100.0 * took / audio
    );
}
