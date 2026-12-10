//! An ALE modulator written from MIL-STD-188-141B A.5.1, for test signals
//! (the receiver's tests and `examples/ale_signal.rs`): eight tones of
//! 8 ms, phase continuous, three bits each.

use super::word::{Preamble, Word, address_words};

/// Symbols a second.
pub const BAUD: f64 = 125.0;

/// The tone of each 3-bit value (A.5.1.2, a Gray code: neighbouring tones
/// differ in one bit).
pub const TONE_HZ: [f64; 8] = [
    750.0,  // 000
    1000.0, // 001
    1500.0, // 010
    1250.0, // 011
    2500.0, // 100
    2250.0, // 101
    1750.0, // 110
    2000.0, // 111
];

/// The symbols of `words`, each word sent three times: 49 symbols a word,
/// the first bit the symbol's most significant.
pub fn symbols(words: &[Word]) -> Vec<u8> {
    let mut bits = Vec::with_capacity(words.len() * 147);
    for w in words {
        let one = w.fec_bits();
        for _ in 0..3 {
            bits.extend_from_slice(&one);
        }
    }
    bits.chunks(3)
        .map(|c| c.iter().fold(0, |v, &b| v << 1 | b))
        .collect()
}

/// Audio samples of symbols at a sample rate, phase continuous.
pub struct Modulator {
    rate: f64,
    /// Added to every tone (a mistuned receiver).
    offset_hz: f64,
    phase: f64,
    /// Time in symbols, for the sample count of each symbol at any rate.
    t: f64,
    done: usize,
}

impl Modulator {
    pub fn new(rate: f64) -> Modulator {
        Modulator {
            rate,
            offset_hz: 0.0,
            phase: 0.0,
            t: 0.0,
            done: 0,
        }
    }

    pub fn with_offset(mut self, hz: f64) -> Modulator {
        self.offset_hz = hz;
        self
    }

    /// The samples of `symbols`, amplitude 1.
    pub fn tones(&mut self, symbols: &[u8]) -> Vec<f32> {
        let mut out = Vec::new();
        for &s in symbols {
            self.t += 1.0;
            let end = (self.t * self.rate / BAUD).round() as usize;
            let step =
                std::f64::consts::TAU * (TONE_HZ[usize::from(s & 7)] + self.offset_hz) / self.rate;
            for _ in self.done..end {
                out.push(self.phase.cos() as f32);
                self.phase = (self.phase + step) % std::f64::consts::TAU;
            }
            self.done = end;
        }
        out
    }
}

/// A sounding (A.5.3): the station's address in TWAS (or TIS) words,
/// `repeats` times.
pub fn sounding(address: &str, twas: bool, repeats: usize) -> Vec<Word> {
    let p = if twas { Preamble::Twas } else { Preamble::Tis };
    let one = address_words(p, address);
    (0..repeats).flat_map(|_| one.clone()).collect()
}

/// An individual call: `to` sent `scan` times (the scanning call), once
/// more as the leading call, an optional AMD text, then `from` with TIS.
pub fn call(to: &str, from: &str, scan: usize, amd: Option<&str>) -> Vec<Word> {
    let to_words = address_words(Preamble::To, to);
    let mut out = Vec::new();
    for _ in 0..scan + 1 {
        out.extend(to_words.iter().copied());
    }
    if let Some(text) = amd {
        out.extend(amd_words(text));
    }
    out.extend(address_words(Preamble::Tis, from));
    out
}

/// An AMD message (A.5.7.2.2): CMD with the first three characters, then
/// DATA and REP alternately, the last word stuffed with spaces.
pub fn amd_words(text: &str) -> Vec<Word> {
    let bytes: Vec<u8> = text.bytes().map(|b| b.to_ascii_uppercase()).collect();
    bytes
        .chunks(3)
        .enumerate()
        .map(|(i, part)| {
            let p = match i {
                0 => Preamble::Cmd,
                i if i % 2 == 1 => Preamble::Data,
                _ => Preamble::Rep,
            };
            Word::text(p, std::str::from_utf8(part).unwrap_or("   "), b' ')
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The power of `f` Hz in `x` (Goertzel).
    fn power(x: &[f32], rate: f64, f: f64) -> f64 {
        let w = std::f64::consts::TAU * f / rate;
        let c = 2.0 * w.cos();
        let (mut s1, mut s2) = (0.0, 0.0);
        for &v in x {
            let s = f64::from(v) + c * s1 - s2;
            s2 = s1;
            s1 = s;
        }
        s1 * s1 + s2 * s2 - c * s1 * s2
    }

    #[test]
    fn each_symbol_is_its_gray_coded_tone() {
        let rate = 8000.0;
        let syms: Vec<u8> = (0..8).collect();
        let audio = Modulator::new(rate).tones(&syms);
        assert_eq!(audio.len(), 8 * 64);
        for (i, chunk) in audio.chunks(64).enumerate() {
            let best = (0..8)
                .max_by(|&a, &b| {
                    power(chunk, rate, TONE_HZ[a]).total_cmp(&power(chunk, rate, TONE_HZ[b]))
                })
                .unwrap();
            assert_eq!(best, i, "symbol {i}");
        }
        // Neighbouring tones differ in one bit.
        let mut by_tone: Vec<(f64, u8)> = (0..8u8).map(|v| (TONE_HZ[v as usize], v)).collect();
        by_tone.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert!(
            by_tone
                .windows(2)
                .all(|p| (p[0].1 ^ p[1].1).count_ones() == 1)
        );
    }

    #[test]
    fn the_tones_are_phase_continuous_at_any_rate() {
        for rate in [8000.0, 11025.0, 12000.0, 48000.0] {
            let audio = Modulator::new(rate).tones(&[0, 4, 1, 7, 2]);
            let n = (5.0 * rate / BAUD).round() as usize;
            assert_eq!(audio.len(), n);
            let max_step = std::f64::consts::TAU * 2500.0 / rate;
            assert!(
                audio
                    .windows(2)
                    .all(|p| f64::from((p[1] - p[0]).abs()) <= max_step + 1e-3),
                "no jumps at {rate}"
            );
        }
    }

    #[test]
    fn a_word_is_49_symbols() {
        let w = sounding("HFL", true, 1);
        assert_eq!(symbols(&w).len(), 49);
        assert_eq!(symbols(&sounding("KQ6XA", true, 2)).len(), 4 * 49);
    }

    #[test]
    fn calls_and_amd_have_their_words() {
        let words = call("ABC", "XYZ1", 2, Some("HELLO"));
        let p: Vec<_> = words.iter().map(|w| w.preamble).collect();
        use Preamble::*;
        assert_eq!(p, [To, To, To, Cmd, Data, Tis, Data]);
        assert_eq!(words[4].chars_text(), "LO ");
        assert_eq!(words[6].chars_text(), "1@@");
    }
}
