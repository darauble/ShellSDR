//! The SITOR-B receiver (spec 34.2): ITU-R M.625 collective B mode at 100
//! baud, 170 Hz shift, the CCIR 476 7-bit constant-ratio code (four marks,
//! three spaces) with time diversity: every character is sent twice, five
//! character slots apart, so the stream alternates leading copies and the
//! repeats of the characters sent five slots before.
//!
//! The demodulator is fldigi's (see [`Receiver`]); the alphabet table, the
//! test signal generator and the AFC's measurement come from sdroxide's
//! `sdroxide-dsp/src/navtex.rs` (GPL-3.0). sdroxide's own receiver was
//! tried first and lost most of a real recording that fldigi's reads.

use num_complex::Complex32;

use crate::dsp::fir::{Fir, low_pass_taps};

/// Shift between mark and space (Hz); the tones are at +/- half of it.
pub const SHIFT_HZ: f32 = 170.0;
/// Symbol rate.
pub const BAUD: f64 = 100.0;

/// Bits in one character.
const BITS: usize = 7;
/// Character slots between a character and its repeat.
const FEC_CHARS: usize = 5;

// ── CCIR 476 ─────────────────────────────────────────────────────────────

/// Letter shift.
pub const CODE_LTRS: u8 = 0x5a;
/// Figure shift.
pub const CODE_FIGS: u8 = 0x36;
/// Idle alpha: half of the phasing pair and the filler between characters.
pub const CODE_ALPHA: u8 = 0x0f;
/// Idle beta.
pub const CODE_BETA: u8 = 0x33;
/// Rep: the other half of the phasing pair.
pub const CODE_REP: u8 = 0x66;
/// Signal repetition (character 32).
pub const CODE_CHAR32: u8 = 0x6a;

/// The CCIR 476 alphabet: (code, letter, figure), bit 0 first in time.
/// With the six control codes above, all 35 seven-bit patterns with four
/// mark bits.
const ALPHABET: [(u8, char, char); 29] = [
    (0x17, 'J', '\''),
    (0x1b, 'F', '!'),
    (0x1d, 'C', ':'),
    (0x1e, 'K', '('),
    (0x27, 'W', '2'),
    (0x2b, 'Y', '6'),
    (0x2d, 'P', '0'),
    (0x2e, 'Q', '1'),
    (0x35, 'G', '&'),
    (0x39, 'M', '.'),
    (0x3a, 'X', '/'),
    (0x3c, 'V', ';'),
    (0x47, 'A', '-'),
    (0x4b, 'S', '\u{7}'),
    (0x4d, 'I', '8'),
    (0x4e, 'U', '7'),
    (0x53, 'D', '$'),
    (0x55, 'R', '4'),
    (0x56, 'E', '3'),
    (0x59, 'N', ','),
    (0x5c, ' ', ' '),
    (0x63, 'Z', '"'),
    (0x65, 'L', ')'),
    (0x69, 'H', '#'),
    (0x6c, '\n', '\n'),
    (0x71, 'O', '9'),
    (0x72, 'B', '?'),
    (0x74, 'T', '5'),
    (0x78, '\r', '\r'),
];

/// Whether a 7-bit pattern is a legal code: four marks, three spaces.
pub fn is_valid_code(code: u8) -> bool {
    code < 0x80 && code.count_ones() == 4
}

/// The character of a code in the current shift; None for a control code.
pub fn code_to_char(code: u8, figures: bool) -> Option<char> {
    ALPHABET
        .iter()
        .find(|&&(c, _, _)| c == code)
        .map(|&(_, l, f)| if figures { f } else { l })
}

/// The code of a character in the letter shift.
pub fn char_to_code(ch: char) -> Option<u8> {
    let up = ch.to_ascii_uppercase();
    ALPHABET
        .iter()
        .find(|&&(_, l, _)| l == up)
        .map(|&(c, _, _)| c)
}

/// The code of a character in the figure shift.
pub fn figure_to_code(ch: char) -> Option<u8> {
    ALPHABET
        .iter()
        .find(|&&(_, _, f)| f == ch)
        .map(|&(c, _, _)| c)
}

// ── the receiver (fldigi's) ──────────────────────────────────────────────

/// The rate the tone filters and bit decisions run at, about (Hz).
const WORK_RATE: f64 = 2_000.0;
/// The input's RMS after the receiver's AGC (16-bit scale: the soft bit
/// values are logarithms of the discriminator's output, tuned on audio).
const AGC_RMS: f32 = 8_000.0;
/// The AGC's averaging time (s).
const AGC_TIME_S: f64 = 1.0;
/// fldigi's raised-cosine tone filter: its bandwidth factor (fldigi measured
/// the lowest character error rate with 1.4 at -9 dB S/N).
const FILTER_K: f64 = 1.4;
/// Bits held: one second.
const HELD_BITS: usize = 100;
/// The repeat is 35 bits (five characters) before its leading copy.
const FEC_OFFSET: usize = 35;
/// Errors (net of good characters) before the phase is searched again.
const ERROR_LIMIT: i32 = 5;
/// The widest tuning error the AFC follows (Hz).
pub const AFC_LIMIT_HZ: f32 = 150.0;
/// AFC gain per bit.
const AFC_GAIN: f32 = 0.02;

/// fldigi's `decayavg`: one step of an average of weight `w`.
fn decayavg(avg: f64, x: f64, w: f64) -> f64 {
    if w <= 1.0 { x } else { avg + (x - avg) / w }
}

/// fldigi's `rtty_filter` response at `hz` for `baud` (amplitude): a
/// raised cosine squared, zero from 1.4 * baud up, with fldigi's slight
/// sinc equalization (its argument as fldigi computes it for a 512 point
/// filter at 11025 Hz).
fn tone_filter_response(hz: f64, baud: f64) -> f64 {
    let edge = FILTER_K * baud;
    let a = hz.abs();
    if a >= edge {
        return 0.0;
    }
    let c = (std::f64::consts::PI * a / (2.0 * edge)).cos();
    let x = a * 2.0 * 512.0 * FILTER_K * baud / (11_025.0 * 11_025.0);
    let sinc = if x < 1e-10 {
        1.0
    } else {
        (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
    };
    c * c / sinc
}

/// The tone filter's taps at `rate`: the response sampled finely and
/// transformed, 25 ms each side, Hann windowed, unity gain at DC.
fn tone_filter_taps(rate: f64, baud: f64) -> Vec<f32> {
    let half = (0.025 * rate).round() as i64;
    let df = 0.5;
    let n_f = (FILTER_K * baud / df).ceil() as i64;
    let mut taps: Vec<f64> = (-half..=half)
        .map(|n| {
            let t = n as f64 / rate;
            let mut acc = tone_filter_response(0.0, baud);
            for k in 1..=n_f {
                let f = k as f64 * df;
                acc += 2.0 * tone_filter_response(f, baud) * (std::f64::consts::TAU * f * t).cos();
            }
            let w = 0.5 + 0.5 * (std::f64::consts::PI * n as f64 / (half + 1) as f64).cos();
            acc * w
        })
        .collect();
    let sum: f64 = taps.iter().sum();
    taps.iter_mut().for_each(|t| *t /= sum);
    taps.into_iter().map(|t| t as f32).collect()
}

/// The receiver's state (fldigi's `State`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    SyncSetup,
    Sync,
    ReadData,
}

/// The SITOR-B receiver: channel IQ in (the assigned frequency at DC),
/// text out. fldigi's NAVTEX demodulator (Rik van Riel, AB1KW), as
/// fventuri's `navtex` library carries it: the two tones mixed to DC and
/// low-passed by a raised-cosine filter, the W7AY automatic threshold
/// correction against each tone's envelope and the noise floor, the
/// logarithm of the discriminator as the soft value of a sample, the bit
/// clock from early, prompt and late correlators, the character phase from
/// the valid codes and their repeats in the last second, and the soft time
/// diversity (the leading copy, its repeat, their sum, or one of them with
/// its least certain bit flipped).
pub struct Receiver {
    rate_in: f64,
    /// The work rate after the anti-alias filter and decimation.
    rate: f64,
    decim: usize,
    decim_pos: usize,
    power: Option<f64>,
    afc_ph: f64,
    afc_enabled: bool,
    afc_hz: f32,
    anti_alias: Fir,
    mark_ph: f64,
    space_ph: f64,
    mark_lpf: Fir,
    space_lpf: Fir,
    reverse: bool,
    // the discriminator
    mark_env: f64,
    space_env: f64,
    mark_noise: f64,
    space_noise: f64,
    level: f64,
    // the bit clock
    sample_count: u64,
    spb: f64,
    corr_every: u64,
    early_acc: f64,
    prompt_acc: f64,
    late_acc: f64,
    next_early: f64,
    next_prompt: f64,
    next_late: f64,
    avg_early: f64,
    avg_prompt: f64,
    avg_late: f64,
    // the AFC's measurement over the current bit
    afc_prev: Option<(bool, Complex32)>,
    afc_sum: f32,
    afc_n: u32,
    // characters
    state: State,
    bits: Vec<i32>,
    cursor: usize,
    alpha_phase: bool,
    error_count: i32,
    figures: bool,
    last_code: u8,
    direct: u64,
    repaired: u64,
    lost: u64,
}

impl Receiver {
    /// A receiver for channel IQ at `rate_in` Hz (4 kHz or more).
    pub fn new(rate_in: f64) -> Self {
        let decim = ((rate_in / WORK_RATE).floor() as usize).max(1);
        let rate = rate_in / decim as f64;
        // the tones, the filters' skirts and the AFC range
        let edge = 85.0 + FILTER_K * BAUD + f64::from(AFC_LIMIT_HZ) + 20.0;
        let anti_alias = Fir::new(low_pass_taps(edge, 150.0, rate_in));
        let spb = rate / BAUD;
        Self {
            rate_in,
            rate,
            decim,
            decim_pos: 0,
            power: None,
            afc_ph: 0.0,
            afc_enabled: true,
            afc_hz: 0.0,
            anti_alias,
            mark_ph: 0.0,
            space_ph: 0.0,
            mark_lpf: Fir::new(tone_filter_taps(rate, BAUD)),
            space_lpf: Fir::new(tone_filter_taps(rate, BAUD)),
            reverse: false,
            mark_env: 0.0,
            space_env: 0.0,
            mark_noise: 0.0,
            space_noise: 0.0,
            level: 0.0,
            sample_count: 0,
            spb,
            corr_every: (spb * 8.0) as u64,
            early_acc: 0.0,
            prompt_acc: 0.0,
            late_acc: 0.0,
            next_early: 0.0,
            next_prompt: spb / 5.0,
            next_late: spb * 2.0 / 5.0,
            avg_early: 0.0,
            avg_prompt: 0.0,
            avg_late: 0.0,
            afc_prev: None,
            afc_sum: 0.0,
            afc_n: 0,
            state: State::SyncSetup,
            bits: vec![0; HELD_BITS],
            cursor: 0,
            alpha_phase: false,
            error_count: 0,
            figures: false,
            last_code: 0,
            direct: 0,
            repaired: 0,
            lost: 0,
        }
    }

    /// The rate the bit decisions run at.
    pub fn rate(&self) -> f64 {
        self.rate
    }

    /// Swap the tones (a transmitter keyed the other way).
    pub fn set_reverse(&mut self, on: bool) {
        self.reverse = on;
    }

    pub fn reverse(&self) -> bool {
        self.reverse
    }

    /// The AFC on (default) or off.
    pub fn set_afc(&mut self, on: bool) {
        self.afc_enabled = on;
        if !on {
            self.afc_hz = 0.0;
        }
    }

    /// How far the signal is from the VFO (Hz), as the AFC found it.
    pub fn afc_hz(&self) -> f32 {
        self.afc_hz
    }

    /// The share of the tones in the channel after the AGC, 0..1.
    pub fn level(&self) -> f32 {
        (self.level / f64::from(AGC_RMS)).clamp(0.0, 1.0) as f32
    }

    /// Whether a character phase is held.
    pub fn in_sync(&self) -> bool {
        self.state == State::ReadData
    }

    /// (read directly, repaired from the repeat, lost) since the start.
    pub fn counts(&self) -> (u64, u64, u64) {
        (self.direct, self.repaired, self.lost)
    }

    /// Feed channel IQ; returns the text it completed.
    pub fn process(&mut self, iq: &[Complex32]) -> String {
        let mut out = String::new();
        if iq.is_empty() {
            return out;
        }
        // a slow AGC to the scale the soft values were tuned at
        let block = iq.iter().map(|z| f64::from(z.norm_sqr())).sum::<f64>() / iq.len() as f64;
        let w = (iq.len() as f64 / (self.rate_in * AGC_TIME_S)).min(1.0);
        let p = match self.power {
            None => block,
            Some(p) => p + (block - p) * w,
        };
        self.power = Some(p);
        let gain = if p > 1e-30 {
            AGC_RMS / p.sqrt() as f32
        } else {
            0.0
        };
        let inc = -std::f64::consts::TAU * f64::from(self.afc_hz) / self.rate_in;
        let mixed: Vec<Complex32> = iq
            .iter()
            .map(|&z| {
                let (s, c) = self.afc_ph.sin_cos();
                self.afc_ph = (self.afc_ph + inc).rem_euclid(std::f64::consts::TAU);
                z * gain * Complex32::new(c as f32, s as f32)
            })
            .collect();
        let filtered = self.anti_alias.process(&mixed);
        let mut work = Vec::with_capacity(filtered.len() / self.decim + 1);
        for z in filtered {
            if self.decim_pos == 0 {
                work.push(z);
            }
            self.decim_pos = (self.decim_pos + 1) % self.decim;
        }
        let tone = std::f64::consts::TAU * 85.0 / self.rate;
        let mut zm = Vec::with_capacity(work.len());
        let mut zs = Vec::with_capacity(work.len());
        for z in &work {
            let (s, c) = self.mark_ph.sin_cos();
            zm.push(z * Complex32::new(c as f32, s as f32));
            let (s, c) = self.space_ph.sin_cos();
            zs.push(z * Complex32::new(c as f32, s as f32));
            self.mark_ph = (self.mark_ph - tone).rem_euclid(std::f64::consts::TAU);
            self.space_ph = (self.space_ph + tone).rem_euclid(std::f64::consts::TAU);
        }
        let zm = self.mark_lpf.process(&zm);
        let zs = self.space_lpf.process(&zs);
        for (m, s) in zm.into_iter().zip(zs) {
            self.sample(m, s, &mut out);
        }
        out
    }

    /// fldigi's `process_fft_output` for one sample.
    fn sample(&mut self, zm: Complex32, zs: Complex32, out: &mut String) {
        let spb = self.spb;
        let mut mark_abs = f64::from(zm.norm());
        let mut space_abs = f64::from(zs.norm());
        self.level = decayavg(self.level, mark_abs.max(space_abs), spb * 4.0);
        if self.corr_every > 0 && self.sample_count.is_multiple_of(self.corr_every) {
            self.multicorrelator();
        }
        // envelopes rise fast and fall slow, noise floors the other way
        let env = |avg: f64, v: f64| {
            let w = if v > avg {
                (spb / 4.0).floor()
            } else {
                (spb * 16.0).floor()
            };
            decayavg(avg, v, w)
        };
        let noise = |avg: f64, v: f64| {
            let w = if v < avg {
                (spb / 4.0).floor()
            } else {
                (spb * 48.0).floor()
            };
            decayavg(avg, v, w)
        };
        self.mark_env = env(self.mark_env, mark_abs);
        self.mark_noise = noise(self.mark_noise, mark_abs);
        self.space_env = env(self.space_env, space_abs);
        self.space_noise = noise(self.space_noise, space_abs);
        let floor = (self.space_noise + self.mark_noise) / 2.0;
        mark_abs = mark_abs.min(self.mark_env).max(floor);
        space_abs = space_abs.min(self.space_env).max(floor);
        // the W7AY automatic threshold correction
        let me = self.mark_env - floor;
        let se = self.space_env - floor;
        let logic = (mark_abs - floor) * me - (space_abs - floor) * se - 0.5 * (me * me - se * se);
        // the logarithm tells the bit decisions how sure a sample is
        let mut state = (1.0 + logic.abs()).ln().trunc();
        if logic < 0.0 {
            state = -state;
        }
        self.early_acc += state;
        self.prompt_acc += state;
        self.late_acc += state;
        self.afc_measure(logic, zm, zs);
        let n = self.sample_count as f64;
        if n >= self.next_early {
            self.avg_early = decayavg(self.avg_early, self.early_acc.abs(), 64.0);
            self.next_early += spb;
            self.early_acc = 0.0;
        }
        if n >= self.next_late {
            self.avg_late = decayavg(self.avg_late, self.late_acc.abs(), 64.0);
            self.next_late += spb;
            self.late_acc = 0.0;
        }
        if n >= self.next_prompt {
            self.avg_prompt = decayavg(self.avg_prompt, self.prompt_acc.abs(), 64.0);
            self.next_prompt += spb;
            let mut bit = self.prompt_acc as i32;
            if self.reverse {
                bit = -bit;
            }
            self.prompt_acc = 0.0;
            self.afc_bit();
            match self.state {
                State::SyncSetup => {
                    self.error_count = 0;
                    self.figures = false;
                    self.state = State::Sync;
                }
                State::Sync | State::ReadData => self.handle_bit(bit, out),
            }
        } else if self.state == State::SyncSetup {
            self.error_count = 0;
            self.figures = false;
            self.state = State::Sync;
        }
        self.sample_count += 1;
    }

    /// The AFC's measurement: the phase advance of the winning tone's
    /// filtered output, which turns at the tuning error, on samples where
    /// one tone clearly wins and won the sample before.
    fn afc_measure(&mut self, logic: f64, zm: Complex32, zs: Complex32) {
        if !self.afc_enabled {
            return;
        }
        let mark = logic > 0.0;
        let z = if mark { zm } else { zs };
        let strong = (1.0 + logic.abs()).ln() > 10.0;
        if let Some((was, prev)) = self.afc_prev
            && was == mark
            && strong
        {
            let d = z * prev.conj();
            if d.norm_sqr() > 1e-12 {
                self.afc_sum += d.arg();
                self.afc_n += 1;
            }
        }
        self.afc_prev = Some((mark, z));
    }

    /// Once a bit: move the AFC by the error measured over it.
    fn afc_bit(&mut self) {
        if !self.afc_enabled
            || self.afc_n < (self.spb / 4.0) as u32
            || self.state != State::ReadData
        {
            self.afc_sum = 0.0;
            self.afc_n = 0;
            return;
        }
        let err = self.afc_sum / self.afc_n as f32 * self.rate as f32 / std::f32::consts::TAU;
        self.afc_hz = (self.afc_hz + AFC_GAIN * err).clamp(-AFC_LIMIT_HZ, AFC_LIMIT_HZ);
        self.afc_sum = 0.0;
        self.afc_n = 0;
    }

    /// fldigi's `process_multicorrelator`: every 8 bits, move the sampling
    /// towards where the bit's sum is largest.
    fn multicorrelator(&mut self) {
        let spb = self.spb;
        let mut slope = self.avg_late - self.avg_early;
        if self.avg_prompt * 1.05 < self.avg_early && self.avg_prompt * 1.05 < self.avg_late {
            // at a minimum: jump
            if self.avg_early > self.avg_late {
                slope = self.next_early - self.next_prompt;
                slope = (slope - spb) % spb;
                self.avg_late = self.avg_prompt;
                self.avg_prompt = self.avg_early;
            } else {
                slope = self.next_late - self.next_prompt;
                slope = (slope + spb) % spb;
                self.avg_early = self.avg_prompt;
                self.avg_prompt = self.avg_late;
            }
        } else {
            slope /= 1024.0;
        }
        if slope != 0.0 {
            self.next_early += slope;
            self.next_prompt += slope;
            self.next_late += slope;
        }
    }

    /// fldigi's `handle_bit_value`: a bit's soft value into the second
    /// held; find the character phase, then read every other character.
    fn handle_bit(&mut self, value: i32, out: &mut String) {
        self.bits.rotate_left(1);
        self.bits[HELD_BITS - 1] = value;
        self.cursor = self.cursor.saturating_sub(1);
        if self.state == State::Sync {
            match self.find_alpha() {
                Some(offset) => {
                    self.state = State::ReadData;
                    self.cursor = offset;
                    self.alpha_phase = true;
                }
                None => self.state = State::SyncSetup,
            }
        }
        if self.state == State::ReadData && self.cursor < HELD_BITS - BITS {
            if self.alpha_phase {
                let r = self.process_bytes(self.cursor, out);
                self.error_count -= r;
                if self.error_count > ERROR_LIMIT {
                    self.state = State::SyncSetup;
                }
                self.error_count = self.error_count.max(0);
            }
            self.alpha_phase = !self.alpha_phase;
            self.cursor += BITS;
        }
    }

    fn code_at(&self, i: usize) -> u8 {
        code_of(&self.bits[i..i + BITS])
    }

    /// fldigi's `find_alpha_characters`: of the 14 offsets, the one with the
    /// most valid characters and repeats in place (at least 3 repeats and a
    /// score over 8).
    fn find_alpha(&self) -> Option<usize> {
        let mut best = (0, 0usize);
        let limit = HELD_BITS - BITS;
        for offset in FEC_OFFSET..FEC_OFFSET + 2 * BITS {
            let mut score = 0;
            let mut reps = 0;
            let mut i = offset;
            while i < limit {
                let code = self.code_at(i);
                if is_valid_code(code) {
                    let rep = self.code_at(i - FEC_OFFSET);
                    score += 1;
                    if code == rep {
                        if code == CODE_ALPHA || code == CODE_REP {
                            // alpha and rep spaced wrongly: not this offset
                            score = 0;
                            i += BITS;
                            continue;
                        }
                        reps += 1;
                    } else if code == CODE_ALPHA && self.code_at(i - BITS) == CODE_REP {
                        reps += 1;
                    }
                }
                i += BITS;
            }
            if reps >= 3 && score + reps > best.0 {
                best = (score + reps, offset);
            }
        }
        (best.0 > 8).then_some(best.1)
    }

    /// fldigi's `process_bytes`: 1 for a valid leading copy, 0 for the
    /// repeat, -1 for a soft repair, -2 for a loss (shown as `*`).
    fn process_bytes(&mut self, at: usize, out: &mut String) -> i32 {
        let code = self.code_at(at);
        if is_valid_code(code) {
            self.direct += 1;
            self.process_char(code, out);
            return 1;
        }
        let Some(rp) = at.checked_sub(FEC_OFFSET) else {
            return -1;
        };
        let rep = self.code_at(rp);
        if is_valid_code(rep) {
            // the leading copy is probably alpha: do not switch phase
            if rep == CODE_REP {
                return 0;
            }
            self.repaired += 1;
            self.process_char(rep, out);
            return 0;
        }
        let mut avg = [0i32; BITS];
        for (k, a) in avg.iter_mut().enumerate() {
            *a = self.bits[at + k] + self.bits[rp + k];
        }
        let mut tries: Vec<[i32; BITS]> = vec![avg];
        let mut alpha = [0i32; BITS];
        alpha.copy_from_slice(&self.bits[at..at + BITS]);
        flip_smallest_bit(&mut alpha);
        tries.push(alpha);
        let mut rep_bits = [0i32; BITS];
        rep_bits.copy_from_slice(&self.bits[rp..rp + BITS]);
        flip_smallest_bit(&mut rep_bits);
        tries.push(rep_bits);
        let mut avg2 = avg;
        flip_smallest_bit(&mut avg2);
        tries.push(avg2);
        // fldigi keeps the flipped bits in the history
        self.bits[at..at + BITS].copy_from_slice(&alpha);
        self.bits[rp..rp + BITS].copy_from_slice(&rep_bits);
        for t in tries {
            let c = code_of(&t);
            if is_valid_code(c) {
                self.repaired += 1;
                self.process_char(c, out);
                return -1;
            }
        }
        self.lost += 1;
        out.push('*');
        -2
    }

    /// fldigi's `process_char`.
    fn process_char(&mut self, code: u8, out: &mut String) {
        match code {
            CODE_REP => {
                // two reps in a row: the rep/alpha phase was wrong
                if self.last_code == CODE_REP {
                    self.alpha_phase = false;
                }
            }
            CODE_ALPHA | CODE_BETA | CODE_CHAR32 => {}
            CODE_LTRS => self.figures = false,
            CODE_FIGS => self.figures = true,
            _ => {
                if let Some(c) = code_to_char(code, self.figures) {
                    out.push(c);
                }
            }
        }
        self.last_code = code;
    }
}

/// Seven soft bits (positive: mark) as a code, bit 0 first.
fn code_of(bits: &[i32]) -> u8 {
    bits.iter()
        .take(BITS)
        .enumerate()
        .fold(0u8, |c, (i, &b)| c | (u8::from(b > 0) << i))
}

/// Flip the least certain bit of a character with one mark too few or too
/// many (fldigi's `flip_smallest_bit`, which counted the marks from 1 and so
/// never flipped a mark).
fn flip_smallest_bit(pos: &mut [i32; BITS]) {
    let ones = pos.iter().filter(|&&v| v > 0).count();
    let pick = |want_one: bool| {
        pos.iter()
            .enumerate()
            .filter(|&(_, &v)| (v > 0) == want_one)
            .min_by_key(|&(_, &v)| v.abs())
            .map(|(i, _)| i)
    };
    let i = match ones {
        3 => pick(false),
        5 => pick(true),
        _ => None,
    };
    if let Some(i) = i {
        pos[i] = if pos[i] == 0 { 1 } else { -pos[i] };
    }
}

/// Text as a SITOR-B bit stream: a leading copy in every even slot and its
/// repeat five slots later; the phasing pair where there is nothing (tests,
/// and anyone checking a receiver).
pub fn encode_bits(text: &str) -> Vec<bool> {
    let mut codes: Vec<u8> = Vec::new();
    let mut figures = false;
    for ch in text.chars() {
        let shared = matches!(ch, ' ' | '\r' | '\n');
        if let Some(c) = figure_to_code(ch).filter(|_| !shared && char_to_code(ch).is_none()) {
            if !figures {
                codes.push(CODE_FIGS);
                figures = true;
            }
            codes.push(c);
        } else if let Some(c) = char_to_code(ch) {
            if figures && !shared {
                codes.push(CODE_LTRS);
                figures = false;
            }
            codes.push(c);
        }
    }
    let lead = 20usize;
    let total = lead + 2 * codes.len() + FEC_CHARS + 8;
    let mut slots: Vec<Option<u8>> = vec![None; total];
    for (k, &code) in codes.iter().enumerate() {
        slots[lead + 2 * k] = Some(code);
        slots[lead + 2 * k + FEC_CHARS] = Some(code);
    }
    let mut bits = Vec::with_capacity(total * BITS);
    for (i, slot) in slots.iter().enumerate() {
        let code = slot.unwrap_or(if i % 2 == 0 { CODE_REP } else { CODE_ALPHA });
        for b in 0..BITS {
            bits.push(code & (1 << b) != 0);
        }
    }
    bits
}

/// Channel IQ keying `bits` at `rate`: mark (true) at `offset + 85` Hz,
/// space at `offset - 85` Hz, amplitude `amp`.
pub fn synth_iq(bits: &[bool], rate: f64, offset_hz: f64, amp: f32) -> Vec<Complex32> {
    let spb = rate / BAUD;
    let n = (bits.len() as f64 * spb) as usize;
    let mut out = Vec::with_capacity(n);
    let mut ph = 0.0f64;
    for i in 0..n {
        let b = bits[((i as f64) / spb) as usize];
        let hz = offset_hz + if b { 85.0 } else { -85.0 };
        out.push(Complex32::new(ph.cos() as f32, ph.sin() as f32) * amp);
        ph = (ph + std::f64::consts::TAU * hz / rate).rem_euclid(std::f64::consts::TAU);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny deterministic noise source (no rand dependency in tests).
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> f32 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((self.0 >> 40) as f32 / (1u64 << 24) as f32) - 0.5
        }
        fn gauss(&mut self) -> f32 {
            (0..12).map(|_| self.next()).sum::<f32>()
        }
    }

    fn silence(rate: f64, s: f64) -> Vec<Complex32> {
        vec![Complex32::new(0.0, 0.0); (rate * s) as usize]
    }

    fn decode(rx: &mut Receiver, iq: &[Complex32]) -> String {
        let mut out = String::new();
        for b in iq.chunks(1000) {
            out.push_str(&rx.process(b));
        }
        out
    }

    fn signal(text: &str, rate: f64, offset: f64) -> Vec<Complex32> {
        let mut iq = silence(rate, 1.0);
        iq.extend(synth_iq(&encode_bits(text), rate, offset, 0.3));
        iq.extend(silence(rate, 1.0));
        iq
    }

    const MSG: &str = "ZCZC FA12\nGALE WARNING NORTH SEA\nNNNN\n";

    #[test]
    fn the_alphabet_is_a_constant_ratio_code() {
        let mut codes: Vec<u8> = ALPHABET.iter().map(|a| a.0).collect();
        codes.extend([
            CODE_LTRS,
            CODE_FIGS,
            CODE_ALPHA,
            CODE_BETA,
            CODE_REP,
            CODE_CHAR32,
        ]);
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), 35);
        assert!(codes.iter().all(|&c| is_valid_code(c)));
        assert_eq!((0u8..128).filter(|&c| is_valid_code(c)).count(), 35);
        assert_eq!(code_to_char(0x47, false), Some('A'));
        assert_eq!(code_to_char(0x47, true), Some('-'));
    }

    #[test]
    fn a_clean_broadcast_decodes_at_every_channel_rate() {
        for rate in [7_812.5, 8_000.0, 11_025.0, 12_000.0, 15_625.0] {
            let mut rx = Receiver::new(rate);
            let got = decode(&mut rx, &signal(MSG, rate, 0.0));
            assert!(got.contains("ZCZC FA12"), "{rate}: {got:?}");
            assert!(got.contains("GALE WARNING NORTH SEA"), "{rate}: {got:?}");
            assert!(got.contains("NNNN"), "{rate}: {got:?}");
        }
    }

    #[test]
    fn a_second_transmission_after_a_gap_decodes_too() {
        let rate = 12_000.0;
        let mut iq = signal("ZCZC OA01\nFIRST MESSAGE TEXT\nNNNN\n", rate, 0.0);
        iq.extend(silence(rate, 5.0));
        iq.extend(signal("ZCZC OA02\nSECOND MESSAGE TEXT\nNNNN\n", rate, 0.0));
        let got = decode(&mut Receiver::new(rate), &iq);
        assert!(got.contains("FIRST MESSAGE TEXT"), "{got:?}");
        assert!(got.contains("SECOND MESSAGE TEXT"), "{got:?}");
        assert_eq!(got.matches("ZCZC").count(), 2, "{got:?}");
    }

    #[test]
    fn noise_does_not_stop_it() {
        let rate = 12_000.0;
        let mut iq = signal(MSG, rate, 0.0);
        let mut n = Lcg(7);
        // about 10 dB SNR in the channel
        for z in &mut iq {
            *z += Complex32::new(n.gauss(), n.gauss()) * 0.25;
        }
        let got = decode(&mut Receiver::new(rate), &iq);
        assert!(got.contains("GALE WARNING NORTH SEA"), "{got:?}");
    }

    #[test]
    fn a_burst_over_the_leading_copies_is_repaired_from_the_repeats() {
        let rate = 12_000.0;
        let text = "ZCZC FA12\nTHE QUICK BROWN FOX JUMPS OVER THE LAZY DOG\nNNNN\n";
        let mut iq = signal(text, rate, 0.0);
        // 100 ms of a steady mark (less than the 350 ms between the copies)
        // over the body: the characters under it have too many marks
        // the body starts 1 s + 20 idle slots + 10 header characters in
        let at = (rate * 4.5) as usize;
        for (k, z) in iq[at..at + (rate * 0.1) as usize].iter_mut().enumerate() {
            let ph = std::f64::consts::TAU * 85.0 * k as f64 / rate;
            *z = Complex32::new(ph.cos() as f32, ph.sin() as f32) * 0.3;
        }
        let mut rx = Receiver::new(rate);
        let got = decode(&mut rx, &iq);
        // the stars after NNNN are the station stopping, not the burst
        assert!(
            got.contains("THE QUICK BROWN FOX JUMPS OVER THE LAZY DOG\nNNNN"),
            "{got:?}"
        );
        assert!(rx.counts().1 > 0, "repaired: {:?} {got:?}", rx.counts());
    }

    #[test]
    fn figures_survive_the_round_trip() {
        let rate = 8_000.0;
        let text = "ZCZC FA12\nPOSITION 54-12.5N 012-30.0E AT 1430 UTC\nNNNN\n";
        let got = decode(&mut Receiver::new(rate), &signal(text, rate, 0.0));
        assert!(got.contains("54-12.5N 012-30.0E AT 1430 UTC"), "{got:?}");
    }

    #[test]
    fn reverse_reads_a_signal_keyed_the_other_way() {
        let rate = 12_000.0;
        let bits: Vec<bool> = encode_bits(MSG).iter().map(|b| !b).collect();
        let mut iq = silence(rate, 1.0);
        iq.extend(synth_iq(&bits, rate, 0.0, 0.3));
        iq.extend(silence(rate, 1.0));
        assert!(!decode(&mut Receiver::new(rate), &iq).contains("GALE"));
        let mut rx = Receiver::new(rate);
        rx.set_reverse(true);
        assert!(decode(&mut rx, &iq).contains("GALE WARNING NORTH SEA"));
    }

    /// IQ keying `bits` with the tones drifting from `from` to `to` Hz.
    fn drifting(bits: &[bool], rate: f64, from: f64, to: f64) -> Vec<Complex32> {
        let spb = rate / BAUD;
        let n = (bits.len() as f64 * spb) as usize;
        let mut ph = 0.0f64;
        (0..n)
            .map(|i| {
                let off = from + (to - from) * i as f64 / n as f64;
                let hz = off
                    + if bits[(i as f64 / spb) as usize] {
                        85.0
                    } else {
                        -85.0
                    };
                let z = Complex32::new(ph.cos() as f32, ph.sin() as f32) * 0.3;
                ph = (ph + std::f64::consts::TAU * hz / rate).rem_euclid(std::f64::consts::TAU);
                z
            })
            .collect()
    }

    #[test]
    fn the_afc_follows_a_drifting_signal() {
        let rate = 12_000.0;
        let body = "GALE WARNING NORTH SEA. ".repeat(12);
        let text = format!("ZCZC FA12\n{body}\nEND OF MESSAGE\nNNNN\n");
        let mut iq = silence(rate, 1.0);
        iq.extend(drifting(&encode_bits(&text), rate, 0.0, 120.0));
        iq.extend(silence(rate, 1.0));
        let mut rx = Receiver::new(rate);
        let got = decode(&mut rx, &iq);
        assert!(got.contains("END OF MESSAGE"), "{got:?}");
        assert!((rx.afc_hz() - 120.0).abs() < 25.0, "{}", rx.afc_hz());
        let mut off = Receiver::new(rate);
        off.set_afc(false);
        assert!(!decode(&mut off, &iq).contains("END OF MESSAGE"));
    }

    #[test]
    fn idle_phasing_alone_prints_nothing() {
        let rate = 12_000.0;
        let mut iq = silence(rate, 0.5);
        iq.extend(synth_iq(&encode_bits(""), rate, 0.0, 0.3));
        iq.extend(synth_iq(&encode_bits(""), rate, 0.0, 0.3));
        // at most the stars of the signal going away
        let got = decode(&mut Receiver::new(rate), &iq);
        assert!(
            got.chars().all(|c| c == '*' || c.is_whitespace()),
            "{got:?}"
        );
    }

    /// fventuri's `navtex` examples (16-bit audio at 11025 Hz, tones around
    /// 1000 Hz), when the sibling checkout is there.
    fn example(name: &str) -> Option<Vec<Complex32>> {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../navtex/examples")
            .join(name);
        let bytes = std::fs::read(&p).ok()?;
        let rate = 11_025.0;
        Some(
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    let x = f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0;
                    let ph = -std::f64::consts::TAU * 1000.0 * i as f64 / rate;
                    Complex32::new(ph.cos() as f32, ph.sin() as f32) * x
                })
                .collect(),
        )
    }

    #[test]
    fn the_real_example_recordings_decode_their_headers() {
        for (name, want) in [
            (
                "navtex_example.res11k025",
                "NOW IS THE TIME FOR ALL GOOD MEN TO COME TO THE AID OF THEIR COUNTRY.",
            ),
            ("navtex_mondolfo.res11k025", "ZCZC"),
        ] {
            let Some(iq) = example(name) else {
                eprintln!("skipped: ../navtex/examples/{name} not found");
                continue;
            };
            // the normal tone sense (mark on the upper tone) reads them
            let mut rx = Receiver::new(11_025.0);
            let got = decode(&mut rx, &iq);
            eprintln!(
                "{name}: afc {:.0} Hz, counts {:?}\n{got}",
                rx.afc_hz(),
                rx.counts()
            );
            assert!(got.contains(want), "{name}");
        }
    }
}
