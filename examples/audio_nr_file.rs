//! An audio noise reduction (spec 72.10) over a 48 kHz mono 16-bit WAV.
//!
//! `cargo run --release [--features dfn3] --example audio_nr_file -- IN.wav OUT.wav KIND [CLEAN.wav]`
//!
//! KIND is `RNNoise`, `OMLSA`, `NR2` or `DFN3`. The output is aligned
//! (the engine's delay taken off). With CLEAN.wav, the same speech without
//! the noise, it prints the input's and the output's SNR against it
//! (scale-invariant: the best gain of the clean signal is fitted first).

use shellsdr::dsp::audio_nr::{AudioNr, Kind};

fn read(path: &str) -> Vec<f32> {
    let d = std::fs::read(path).expect("read the WAV");
    let mut i = 12;
    while i + 8 <= d.len() {
        let n = u32::from_le_bytes(d[i + 4..i + 8].try_into().unwrap()) as usize;
        if &d[i..i + 4] == b"data" {
            return d[i + 8..(i + 8 + n).min(d.len())]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
                .collect();
        }
        i += 8 + n + (n & 1);
    }
    panic!("no data chunk");
}

fn write(path: &str, x: &[f32]) {
    let n = (x.len() * 2) as u32;
    let mut h = Vec::new();
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&(36 + n).to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&16u32.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes());
    h.extend_from_slice(&48_000u32.to_le_bytes());
    h.extend_from_slice(&96_000u32.to_le_bytes());
    h.extend_from_slice(&2u16.to_le_bytes());
    h.extend_from_slice(&16u16.to_le_bytes());
    h.extend_from_slice(b"data");
    h.extend_from_slice(&n.to_le_bytes());
    for v in x {
        h.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    std::fs::write(path, h).expect("write the WAV");
}

/// The SNR of `x` against `clean` with the best gain of `clean` (dB).
fn si_snr(clean: &[f32], x: &[f32]) -> f64 {
    let n = clean.len().min(x.len());
    let (c, x) = (&clean[..n], &x[..n]);
    let cx: f64 = c
        .iter()
        .zip(x)
        .map(|(a, b)| f64::from(*a) * f64::from(*b))
        .sum();
    let cc: f64 = c.iter().map(|a| f64::from(*a).powi(2)).sum();
    let g = cx / cc;
    let s: f64 = c.iter().map(|a| (g * f64::from(*a)).powi(2)).sum();
    let e: f64 = c
        .iter()
        .zip(x)
        .map(|(a, b)| (f64::from(*b) - g * f64::from(*a)).powi(2))
        .sum();
    10.0 * (s / e).log10()
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (inp, out, kind) = (&a[0], &a[1], &a[2]);
    let kind = Kind::parse(kind).expect("RNNoise, OMLSA, NR2 or DFN3");
    let mut nr = AudioNr::new(kind).expect("an engine in this build");
    let x = read(inp);
    let d = nr.delay();
    // the engines take the chain's level (about 1): the file is near it
    // GAIN: the file's level against the chain's (the engines see the
    // audio 18 dB down; GAIN=8 shows them the file as it is)
    let gain: f32 = std::env::var("GAIN")
        .ok()
        .and_then(|g| g.parse().ok())
        .unwrap_or(1.0);
    let mut y: Vec<f32> = x.iter().map(|v| v * gain).collect();
    y.extend(std::iter::repeat_n(0.0, d));
    for b in y.chunks_mut(480) {
        nr.process(b);
    }
    let y: Vec<f32> = y[d..].iter().map(|v| v / gain).collect();
    write(out, &y);
    if let Some(clean) = a.get(3) {
        let c = read(clean);
        println!(
            "{:<8} SNR in {:6.2} dB, out {:6.2} dB",
            kind.name(),
            si_snr(&c, &x),
            si_snr(&c, &y)
        );
    }
}
