//! Offline WFM stereo of a baseband (I/Q) WAV through the real `VfoChain`
//! (0.6.6-b): writes a 48 kHz stereo WAV and reports, every few seconds,
//! whether the pilot is locked, its level, and how different L and R are
//! (the side / mid power ratio: about −∞ dB for mono, −20..−5 dB for
//! typical stereo music).
//!
//! Run:
//!   cargo run --release --example wfm_stereo_wav -- IN.wav OUT.wav \
//!       [offset_hz=0] [stereo=1] [deemph=50|75|0]

use std::path::Path;

use num_complex::Complex32;
use shellsdr::dsp::chain::{AUDIO_RATE, VfoChain};
use shellsdr::record::wav::WavWriter;
use shellsdr::source::file::IqReader;
use shellsdr::vfo::model::{AmAgcMode, DeemphMode, Mode};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 3 {
        eprintln!("usage: wfm_stereo_wav IN.wav OUT.wav [offset_hz=0] [stereo=1] [deemph=50]");
        std::process::exit(2);
    }
    let offset: f64 = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let stereo = a.get(4).is_none_or(|s| s != "0");
    let deemph = match a.get(5).map(String::as_str) {
        Some("75") => DeemphMode::Us75,
        Some("0") => DeemphMode::Off,
        _ => DeemphMode::Us50,
    };
    let mut r = IqReader::open(Path::new(&a[1])).expect("open");
    let rate = f64::from(r.meta().sample_rate);
    let mut chain = VfoChain::new(rate, offset, Mode::Wfm, 150_000.0, AmAgcMode::Audio)
        .with_wfm(stereo, deemph);
    let out = std::fs::File::create(&a[2]).expect("create");
    let ch = if chain.stereo() { 2 } else { 1 };
    let mut w = WavWriter::new(std::io::BufWriter::new(out), ch, AUDIO_RATE as u32).unwrap();
    let block = (rate / 200.0) as usize;
    let mut buf = vec![Complex32::new(0.0, 0.0); block];
    let (mut t, mut next) = (0.0f64, 0.0f64);
    let (mut mid, mut side, mut locked_s) = (0.0f64, 0.0f64, 0.0f64);
    let mut total = 0.0f64;
    loop {
        let n = r.read(&mut buf).expect("read");
        if n == 0 {
            break;
        }
        let audio = chain.process(&buf[..n]);
        w.write_f32(&audio).unwrap();
        if ch == 2 {
            for c in audio.chunks(2) {
                let (m, s) = (f64::from(c[0] + c[1]) / 2.0, f64::from(c[0] - c[1]) / 2.0);
                mid += m * m;
                side += s * s;
            }
        }
        let dt = n as f64 / rate;
        t += dt;
        total += dt;
        let p = chain.pilot();
        if p.is_some_and(|p| p.locked) {
            locked_s += dt;
        }
        if t >= next {
            next += 5.0;
            let ratio = 10.0 * (side / mid.max(1e-12)).log10();
            match p {
                Some(p) => println!(
                    "{t:6.1} s  pilot {} {:6.1} dB  side/mid {ratio:6.1} dB",
                    if p.locked { "LOCK" } else { "----" },
                    p.level_db
                ),
                None => println!("{t:6.1} s  mono"),
            }
            mid = 0.0;
            side = 0.0;
        }
    }
    w.finish(&format!("rec_type=audio\nchannels={ch}")).unwrap();
    println!(
        "{total:.1} s, stereo locked {:.0}% of the time",
        100.0 * locked_s / total.max(1e-9)
    );
}
