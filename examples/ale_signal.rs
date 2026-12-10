//! Write a synthetic 2G ALE audio WAV (spec 60, step 1): what a receiver
//! hears on USB on one ALE channel. Soundings, an individual call and a
//! call with an AMD text, over a little noise, from `ale::tx` (written from
//! MIL-STD-188-141B, not from another decoder).
//!
//! `cargo run --release --example ale_signal -- out.wav [rate] [offset_hz] [snr_db]`
//! (defaults 8000, 0, 20). `offset_hz` moves every tone (a mistuned radio);
//! the SNR is in the 3 kHz audio band.

use shellsdr::ale::tx::{self, Modulator};
use shellsdr::record::wav::WavWriter;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let out = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| "ale_signal.wav".into());
    let arg = |i: usize, d: f64| args.get(i).and_then(|a| a.parse().ok()).unwrap_or(d);
    let rate = arg(2, 8000.0);
    let offset = arg(3, 0.0);
    let snr_db = arg(4, 20.0);

    let frames = [
        tx::sounding("HFL", true, 6),
        tx::sounding("KQ6XA", true, 4),
        tx::call("OH2ABC", "SM5XYZ", 3, None),
        tx::sounding("ICZ", false, 4),
        tx::call("ABC", "XYZ1", 2, Some("QSL? 73 DE XYZ1")),
    ];
    let mut m = Modulator::new(rate).with_offset(offset);
    let gap = vec![0.0f32; (rate * 1.5) as usize];
    let mut audio = gap.clone();
    for f in &frames {
        audio.extend(m.tones(&tx::symbols(f)));
        audio.extend_from_slice(&gap);
    }

    // A tone of amplitude a has power a^2/2; white noise of variance v has
    // v * 3000 / (rate / 2) of it in the 3 kHz band.
    let a = 0.3f64;
    let band = 3000.0 / (rate / 2.0);
    let v = (a * a / 2.0) / 10f64.powf(snr_db / 10.0) / band;
    let sd = v.sqrt();
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut uniform = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut gauss = move || {
        let (u1, u2) = (uniform().max(1e-12), uniform());
        (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
    };
    let samples: Vec<f32> = audio
        .iter()
        .map(|&s| (a * f64::from(s) + sd * gauss()) as f32)
        .collect();

    let file = std::io::BufWriter::new(std::fs::File::create(&out).expect("create the file"));
    let mut w = WavWriter::new(file, 1, rate as u32).expect("write the header");
    w.write_f32(&samples).expect("write the samples");
    w.finish("rec_type=audio\nmode=ale")
        .expect("finish the file");
    println!(
        "{out}: {:.1} s at {rate} Hz, tones offset {offset} Hz, SNR {snr_db} dB",
        samples.len() as f64 / rate
    );
}
