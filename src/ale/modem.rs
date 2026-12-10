//! The 2G ALE receiver (spec 60.2, 60.9-2), written from MIL-STD-188-141B
//! A.5: complex samples at 8 kHz in (the USB channel: tones at +750 to
//! +2500 Hz; real audio works too), ALE words out.
//!
//! The eight tones are measured over the last 64 samples (one 8 ms symbol)
//! at every sample, so every one of the 64 possible symbol timings has its
//! own symbol stream. After each symbol of a timing the last 49 symbols
//! (147 bits, a word and its two copies) are voted 2 of 3 and Golay decoded.
//! There are no sync bits (A.5.2.6): a word is taken when the vote is
//! clear, both halves decode and its characters fit its preamble. Without a
//! word to follow the test is strict (at most one bit corrected a half);
//! one word period (3136 samples) after a word, at the same timing give or
//! take a few samples, it is lenient, as the standard's word sync allows.
//! Of the timings that decode the same word the clearest is kept, and no
//! word may overlap the last one.

use super::word::Word;
use super::word::{
    Decoded, Preamble, TRIPLE_BITS, WORD_BITS, decode_fec, is_basic38, is_expanded64,
};
use num_complex::Complex32;

/// The receiver's sample rate.
pub const RATE: f64 = 8000.0;
/// Samples of a symbol at `RATE`.
pub const SPS: usize = 64;
/// Symbols of a word with its copies.
pub const WORD_SYMBOLS: usize = TRIPLE_BITS / 3;
/// Samples of a word with its copies (392 ms).
pub const WORD_SAMPLES: u64 = (WORD_SYMBOLS * SPS) as u64;

/// The tones by 3-bit value (A.5.1.2).
const TONE_HZ: [f64; 8] = super::tx::TONE_HZ;

/// How strict the tests are.
#[derive(Debug, Clone, Copy)]
pub struct Thresholds {
    /// Without a word to follow: unanimous votes of 48 and bits corrected
    /// in the worse half.
    pub acquire_unanimous: u8,
    pub acquire_corrected: u8,
    /// Following a word.
    pub hold_unanimous: u8,
    pub hold_corrected: u8,
}

impl Default for Thresholds {
    fn default() -> Self {
        Thresholds {
            acquire_unanimous: 30,
            acquire_corrected: 1,
            hold_unanimous: 20,
            hold_corrected: 2,
        }
    }
}

/// A word as received.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RxWord {
    pub word: Word,
    /// The sample after its last one, counted from the receiver's start.
    pub end: u64,
    /// Unanimous votes of 48 (A.5.2.2.4).
    pub unanimous: u8,
    /// Bits the Golay decoder corrected in the worse half.
    pub corrected: u8,
    /// The chosen tone's power over the others', in dB, over the word.
    pub snr_db: f32,
}

impl RxWord {
    /// The bit error rate figure of the LQA table A-XIII: split votes.
    pub fn split_votes(&self) -> u8 {
        48 - self.unanimous
    }
}

/// What one symbol timing keeps.
#[derive(Clone)]
struct Lane {
    /// The last 49 symbols, oldest first from `head`.
    syms: [u8; WORD_SYMBOLS],
    /// Chosen and other tones' power of each symbol.
    sig: [f32; WORD_SYMBOLS],
    rest: [f32; WORD_SYMBOLS],
    head: usize,
    filled: usize,
}

impl Lane {
    fn new() -> Lane {
        Lane {
            syms: [0; WORD_SYMBOLS],
            sig: [0.0; WORD_SYMBOLS],
            rest: [0.0; WORD_SYMBOLS],
            head: 0,
            filled: 0,
        }
    }

    fn push(&mut self, sym: u8, sig: f32, rest: f32) {
        self.syms[self.head] = sym;
        self.sig[self.head] = sig;
        self.rest[self.head] = rest;
        self.head = (self.head + 1) % WORD_SYMBOLS;
        self.filled = (self.filled + 1).min(WORD_SYMBOLS);
    }

    /// The 147 bits, oldest first.
    fn bits(&self, out: &mut [u8; TRIPLE_BITS]) {
        for i in 0..WORD_SYMBOLS {
            let s = self.syms[(self.head + i) % WORD_SYMBOLS];
            out[3 * i] = s >> 2 & 1;
            out[3 * i + 1] = s >> 1 & 1;
            out[3 * i + 2] = s & 1;
        }
    }

    fn snr_db(&self) -> f32 {
        let s: f32 = self.sig.iter().sum();
        let r: f32 = self.rest.iter().sum::<f32>() / 7.0;
        10.0 * (s.max(1e-20) / r.max(1e-20)).log10()
    }
}

/// A word some timing decoded, waiting for its neighbours to be compared.
#[derive(Clone, Copy)]
struct Candidate {
    rx: RxWord,
    /// The vote with the tone clarity, to choose among timings.
    score: f32,
}

/// The receiver of one channel.
pub struct Modem {
    th: Thresholds,
    /// Per tone: the phasor e^{-jwn}, its step, the products of the window
    /// and their running sum.
    phasor: [Complex32; 8],
    step: [Complex32; 8],
    window: Vec<[Complex32; 8]>,
    sum: [Complex32; 8],
    n: u64,
    lanes: Vec<Lane>,
    bits: [u8; TRIPLE_BITS],
    pending: Option<Candidate>,
    /// The last word given out: its end, for the next word's time.
    last_end: Option<u64>,
    out: Vec<RxWord>,
}

impl Default for Modem {
    fn default() -> Self {
        Self::new()
    }
}

impl Modem {
    pub fn new() -> Modem {
        Modem::with(0.0, Thresholds::default())
    }

    /// A receiver whose tones are `offset_hz` off (a mistuned channel).
    pub fn with(offset_hz: f64, th: Thresholds) -> Modem {
        let step = TONE_HZ.map(|f| {
            let w = -std::f64::consts::TAU * (f + offset_hz) / RATE;
            Complex32::new(w.cos() as f32, w.sin() as f32)
        });
        Modem {
            th,
            phasor: [Complex32::new(1.0, 0.0); 8],
            step,
            window: vec![[Complex32::new(0.0, 0.0); 8]; SPS],
            sum: [Complex32::new(0.0, 0.0); 8],
            n: 0,
            lanes: vec![Lane::new(); SPS],
            bits: [0; TRIPLE_BITS],
            pending: None,
            last_end: None,
            out: Vec::new(),
        }
    }

    /// Samples taken so far.
    pub fn samples(&self) -> u64 {
        self.n
    }

    /// Feed samples; the words decoded come out of `take`.
    pub fn process(&mut self, x: &[Complex32]) {
        for &s in x {
            self.sample(s);
        }
    }

    /// Feed real audio samples.
    pub fn process_real(&mut self, x: &[f32]) {
        for &s in x {
            self.sample(Complex32::new(s, 0.0));
        }
    }

    /// The words decoded since the last call.
    pub fn take(&mut self) -> Vec<RxWord> {
        std::mem::take(&mut self.out)
    }

    /// Give out a word still being compared (at the end of a file).
    pub fn flush(&mut self) {
        if let Some(c) = self.pending.take() {
            self.emit(c.rx);
        }
    }

    fn sample(&mut self, x: Complex32) {
        let slot = (self.n % SPS as u64) as usize;
        let mut power = [0f32; 8];
        for (t, pw) in power.iter_mut().enumerate() {
            let p = x * self.phasor[t];
            self.sum[t] += p - self.window[slot][t];
            self.window[slot][t] = p;
            self.phasor[t] *= self.step[t];
            *pw = self.sum[t].norm_sqr();
        }
        self.n += 1;
        if self.n.is_multiple_of(1024) {
            // Rounding builds up in the running sums and the phasors.
            for t in 0..8 {
                self.sum[t] = self.window.iter().map(|w| w[t]).sum();
                self.phasor[t] /= self.phasor[t].norm();
            }
        }
        if self.n < SPS as u64 {
            return;
        }
        let (mut best, mut bp, mut total) = (0usize, 0f32, 0f32);
        for (t, &p) in power.iter().enumerate() {
            total += p;
            if p > bp {
                bp = p;
                best = t;
            }
        }
        let lane = &mut self.lanes[slot];
        lane.push(best as u8, bp, total - bp);
        if lane.filled == WORD_SYMBOLS {
            self.try_word(slot);
        }
        if let Some(c) = self.pending
            && self.n > c.rx.end + SPS as u64
        {
            self.pending = None;
            self.emit(c.rx);
        }
    }

    /// Try the last 147 bits of the timing `slot` as a word.
    fn try_word(&mut self, slot: usize) {
        let end = self.n;
        if let Some(last) = self.last_end
            && end < last + WORD_SAMPLES - SPS as u64 / 2
        {
            return; // it would overlap the last word
        }
        let following = self
            .last_end
            .is_some_and(|last| end.abs_diff(last + WORD_SAMPLES) <= 4);
        let (min_unanimous, max_corrected) = if following {
            (self.th.hold_unanimous, self.th.hold_corrected)
        } else {
            (self.th.acquire_unanimous, self.th.acquire_corrected)
        };
        let lane = &self.lanes[slot];
        lane.bits(&mut self.bits);
        let (maj, unanimous) = super::word::majority(&self.bits);
        if unanimous < min_unanimous {
            return;
        }
        let Some(Decoded { word, corrected }) = decode_fec(&maj) else {
            return;
        };
        if corrected > max_corrected || !acceptable(&word, following && corrected <= 1) {
            return;
        }
        let snr_db = lane.snr_db();
        let rx = RxWord {
            word,
            end,
            unanimous,
            corrected,
            snr_db,
        };
        let off = self
            .last_end
            .map_or(0, |last| end.abs_diff(last + WORD_SAMPLES).min(64)) as f32;
        let score = f32::from(unanimous) - 4.0 * f32::from(corrected) + snr_db / 10.0 - off / 32.0;
        match self.pending {
            Some(p) if end <= p.rx.end + SPS as u64 => {
                if score > p.score {
                    self.pending = Some(Candidate { rx, score });
                }
            }
            Some(p) => {
                self.emit(p.rx);
                self.pending = Some(Candidate { rx, score });
            }
            None => self.pending = Some(Candidate { rx, score }),
        }
    }

    fn emit(&mut self, rx: RxWord) {
        if self
            .last_end
            .is_some_and(|last| rx.end < last + WORD_SAMPLES - SPS as u64 / 2)
        {
            return;
        }
        self.last_end = Some(rx.end);
        self.out.push(rx);
    }
}

/// Whether a word's characters fit its preamble (A.5.2.6.3): addresses in
/// Basic 38, DATA and REP in Expanded 64 (AMD text), a CMD in Expanded 64
/// (AMD); with `binary` (following a frame, the word almost clean) any
/// characters in CMD, DATA and REP (the other commands start with a
/// lower-case letter, DTM carries any).
fn acceptable(w: &Word, binary: bool) -> bool {
    let all = |f: fn(u8) -> bool| w.chars.iter().all(|&c| f(c));
    match w.preamble {
        Preamble::To | Preamble::Tis | Preamble::Twas | Preamble::From | Preamble::Thru => {
            all(is_basic38)
        }
        Preamble::Data | Preamble::Rep | Preamble::Cmd => all(is_expanded64) || binary,
    }
}

// The word layer's constant, here for the receiver's arithmetic.
const _: () = assert!(WORD_BITS * 3 == TRIPLE_BITS);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ale::tx::{self, Modulator};

    fn noise(seed: &mut u64) -> f32 {
        // Gaussian from two uniforms (Box-Muller).
        let mut u = || {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            (*seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let (a, b) = (u().max(1e-12), u());
        ((-2.0 * a.ln()).sqrt() * (std::f64::consts::TAU * b).cos()) as f32
    }

    /// Audio of `words` after `lead` samples of quiet, at `snr_db` in 3 kHz.
    fn audio(words: &[Word], lead: usize, offset: f64, snr_db: f64, seed: u64) -> Vec<f32> {
        let mut x = vec![0.0f32; lead];
        x.extend(
            Modulator::new(RATE)
                .with_offset(offset)
                .tones(&tx::symbols(words)),
        );
        x.extend(vec![0.0f32; 4000]);
        let a = 0.3f64;
        let sd = ((a * a / 2.0) / 10f64.powf(snr_db / 10.0) / (3000.0 / 4000.0)).sqrt();
        let mut s = seed;
        x.iter()
            .map(|&v| (a * f64::from(v)) as f32 + sd as f32 * noise(&mut s))
            .collect()
    }

    fn decode(x: &[f32], offset: f64) -> Vec<RxWord> {
        let mut m = Modem::with(offset, Thresholds::default());
        m.process_real(x);
        m.flush();
        m.take()
    }

    fn texts(words: &[RxWord]) -> Vec<String> {
        words
            .iter()
            .map(|w| format!("{} {}", w.word.preamble.name(), w.word.chars_text()))
            .collect()
    }

    #[test]
    fn a_clean_frame_comes_out_word_for_word_at_any_start() {
        let frame = tx::call("OH2ABC", "SM5XYZ", 1, Some("HELLO THERE"));
        let want: Vec<String> = frame
            .iter()
            .map(|w| format!("{} {}", w.preamble.name(), w.chars_text()))
            .collect();
        for lead in [0, 1, 17, 63, 1000, 3333] {
            let got = decode(&audio(&frame, lead, 0.0, 40.0, 1), 0.0);
            assert_eq!(texts(&got), want, "lead {lead}");
            let first_end = (lead + WORD_SYMBOLS * SPS) as u64;
            assert!(
                got[0].end.abs_diff(first_end) <= 2,
                "{} vs {first_end}",
                got[0].end
            );
            assert!(
                got.windows(2)
                    .all(|p| (p[1].end - p[0].end).abs_diff(WORD_SAMPLES) <= 2),
                "{:?}",
                got.iter().map(|w| w.end).collect::<Vec<_>>()
            );
            assert!(got.iter().all(|w| w.unanimous == 48 && w.corrected == 0));
        }
    }

    #[test]
    fn noise_alone_gives_no_words() {
        let mut s = 99u64;
        let x: Vec<f32> = (0..RATE as usize * 120)
            .map(|_| 0.1 * noise(&mut s))
            .collect();
        assert!(decode(&x, 0.0).is_empty());
    }

    #[test]
    fn weak_and_mistuned_soundings_decode() {
        let frame = tx::sounding("KQ6XA", true, 6);
        for (snr, offset, min) in [
            (6.0, 0.0, 11),
            (3.0, 0.0, 9),
            (10.0, 40.0, 12),
            (10.0, -40.0, 12),
        ] {
            let got = decode(&audio(&frame, 500, offset, snr, 7), 0.0);
            let good = texts(&got)
                .iter()
                .filter(|t| *t == "TWAS KQ6" || *t == "DATA XA@")
                .count();
            assert!(good >= min, "{snr} dB, {offset} Hz: {:?}", texts(&got));
            assert_eq!(
                good,
                got.len(),
                "no wrong words at {snr} dB: {:?}",
                texts(&got)
            );
        }
    }

    #[test]
    fn near_the_limit_words_are_lost_not_wrong() {
        let frame = tx::call("ABC", "XYZ1", 2, Some("QSL? 73 DE XYZ1"));
        let want: Vec<String> = frame
            .iter()
            .map(|w| format!("{} {}", w.preamble.name(), w.chars_text()))
            .collect();
        let mut total = 0;
        for seed in 1..=8 {
            let got = texts(&decode(&audio(&frame, 300, 0.0, -8.0, seed), 0.0));
            assert!(got.iter().all(|t| want.contains(t)), "seed {seed}: {got:?}");
            total += got.len();
        }
        assert!(total >= 8 * want.len() / 3, "{total} of {}", 8 * want.len());
    }

    #[test]
    fn a_known_offset_is_tuned_out() {
        let frame = tx::sounding("HFL", true, 3);
        let got = decode(&audio(&frame, 0, 120.0, 30.0, 3), 120.0);
        assert_eq!(texts(&got), ["TWAS HFL"; 3]);
    }

    /// The user's recordings (tests/data/ale, spec 60.10).
    fn wav(name: &str) -> Vec<f32> {
        let path = format!("{}/tests/data/ale/{name}", env!("CARGO_MANIFEST_DIR"));
        let bytes = std::fs::read(&path).expect(&path);
        let mut r = crate::dsc::wav::WavReader::new(&bytes[..]).expect("wav");
        assert_eq!(r.rate, 8000);
        r.read_all()
            .expect("samples")
            .iter()
            .map(|&v| f32::from(v) / 32768.0)
            .collect()
    }

    #[test]
    fn the_recorded_soundings_decode() {
        let got = texts(&decode(&wav("ale_11226_PLA_20261208T111909Z.wav"), 0.0));
        assert!(got.len() >= 18, "{got:?}");
        assert!(got.iter().all(|t| t == "TWAS PLA"), "{got:?}");

        let got = texts(&decode(&wav("ale_14109_SL3ZXB_20261208T110430Z.wav"), 0.0));
        assert!(got.len() >= 20, "{got:?}");
        for (i, t) in got.iter().enumerate() {
            assert!(t == "TWAS SL3" || t == "DATA ZXB", "{i}: {got:?}");
        }
        assert!(
            got.windows(2).all(|p| p[0] != p[1]),
            "they alternate: {got:?}"
        );
    }
}
