//! The RTTY receiver: a port of fldigi's `rtty::rx_process` (W1HKJ,
//! DL1SMF; GPL) to channel IQ with the signal centred on DC.
//!
//! Mark and space are mixed to DC apart and low-pass filtered by fldigi's
//! raised-cosine matched filter (cos^2 response out to 1.4 x the baud rate,
//! the factor fldigi found best at -9 dB S/N). Each tone's envelope and
//! noise floor are tracked, and the bit is fldigi's "optimal ATC" decision,
//! which refers each tone to its own level so a selective fade of one tone
//! does not decide the bit. A bit buffer one symbol long finds the start
//! bit's edge, the character is read at the bit centres and kept only when
//! its stop bit is a mark. AFC follows the mark (or space) tone's phase.
//!
//! Additions: a signal-to-noise estimate for the squelch (the tones' power
//! against two probes of the same filter just outside the signal, as fldigi
//! measures its noise on the waterfall), CR / LF folded to line breaks, and
//! the text out as a `String`.

use num_complex::Complex32;
use std::f64::consts::{PI, TAU};

use super::baudot;
use super::pairs::Pair;

/// The receiver's settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Config {
    pub pair: Pair,
    /// Mark is the higher tone (the amateur sense); normally it is the
    /// lower one (ITU: the weather, press and military services).
    pub reverse: bool,
    pub afc: bool,
    /// Characters below this S/N (dB) are dropped; 0 = off.
    pub squelch_db: f32,
    /// Unshift on space.
    pub uos: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pair: super::pairs::DEFAULT,
            reverse: false,
            afc: true,
            squelch_db: 0.0,
            // off: the weather and press services (DWD) send figures
            // after a space without a new shift
            uos: false,
        }
    }
}

/// The channel rate the receiver wants for `pair`: the tones, the noise
/// probes past them and room for the AFC, and about 64 samples a bit for
/// the timing.
pub fn min_rate(pair: Pair) -> f64 {
    (pair.shift + 2.0 * 3.0 * BW_FACTOR * pair.baud + 300.0)
        .max(64.0 * pair.baud)
        .max(2000.0)
}

/// The matched filter's edge in baud (fldigi's heuristic 1.4).
const BW_FACTOR: f64 = 1.4;

/// The noise probes' distance from the tones in filter widths.
fn probe_offset(pair: Pair) -> f64 {
    pair.shift / 2.0 + 2.0 * BW_FACTOR * pair.baud
}

/// fldigi's `decayavg`.
fn decay(avg: f64, x: f64, weight: f64) -> f64 {
    if weight <= 1.0 {
        x
    } else {
        avg + (x - avg) / weight
    }
}

/// The matched filter's taps: the impulse response of
/// H(f) = cos^2(pi f / 2B), |f| < B, B = 1.4 baud, i.e.
/// h(t) = B sinc(2Bt) / (1 - (2Bt)^2), out to |2Bt| = 4, unity gain.
fn matched_taps(baud: f64, rate: f64) -> Vec<f32> {
    let b = BW_FACTOR * baud;
    let half = (2.0 * rate / b).ceil() as i64;
    let mut h: Vec<f64> = (-half..=half)
        .map(|n| {
            let x = 2.0 * b * n as f64 / rate;
            let sinc = if x.abs() < 1e-9 {
                1.0
            } else {
                (PI * x).sin() / (PI * x)
            };
            let d = 1.0 - x * x;
            if d.abs() < 1e-9 {
                0.5 // the limit at |x| = 1
            } else {
                sinc / d
            }
        })
        .collect();
    let sum: f64 = h.iter().sum();
    for t in &mut h {
        *t /= sum;
    }
    h.into_iter().map(|t| t as f32).collect()
}

/// A complex FIR over a ring buffer.
struct Fir {
    taps: Vec<f32>,
    buf: Vec<Complex32>,
    at: usize,
}

impl Fir {
    fn new(taps: Vec<f32>) -> Self {
        let n = taps.len();
        Self {
            taps,
            buf: vec![Complex32::new(0.0, 0.0); 2 * n],
            at: 0,
        }
    }

    fn push(&mut self, z: Complex32) -> Complex32 {
        let n = self.taps.len();
        // two copies so the window is one slice
        self.buf[self.at] = z;
        self.buf[self.at + n] = z;
        self.at = (self.at + 1) % n;
        let w = &self.buf[self.at..self.at + n];
        let (mut re, mut im) = (0.0f32, 0.0f32);
        for (t, s) in self.taps.iter().zip(w) {
            re += t * s.re;
            im += t * s.im;
        }
        Complex32::new(re, im)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Idle,
    Start,
    Data,
    Stop,
}

/// The RTTY receiver for channel IQ at `rate` Hz.
pub struct Receiver {
    cfg: Config,
    rate: f64,
    symbollen: usize,
    /// How far from half a symbol the edge may be found (samples).
    edge_tol: i64,
    mark_ph: f64,
    space_ph: f64,
    mark_filt: Fir,
    space_filt: Fir,
    /// The noise probes above and below the signal, their phases and mean
    /// powers; the tones' mean power.
    probe_filt: [Fir; 2],
    probe_ph: [f64; 2],
    probe_pow: [f64; 2],
    tone_pow: f64,
    mark_env: f64,
    space_env: f64,
    mark_noise: f64,
    space_noise: f64,
    /// The last symbol's bits, oldest first (a ring).
    bits: Vec<bool>,
    bits_at: usize,
    state: State,
    counter: i64,
    bitcntr: u32,
    rxdata: u32,
    baudot: baudot::Decoder,
    /// The last two filter outputs of the tone the AFC follows.
    hist: [Complex32; 2],
    freqerr: f64,
    /// The AFC's offset from the channel centre (Hz).
    afc_hz: f64,
    /// A CR not yet followed by a LF.
    cr: bool,
    /// The S/N estimate (dB) and whether characters came lately.
    snr_db: f64,
    since_char: u64,
    chars: u64,
}

impl Receiver {
    pub fn new(rate: f64, cfg: Config) -> Self {
        let symbollen = (rate / cfg.pair.baud).round().max(4.0) as usize;
        let taps = matched_taps(cfg.pair.baud, rate);
        Self {
            cfg,
            rate,
            symbollen,
            // fldigi: 6 samples of a 45.45 Bd symbol at 8 kHz (3.4 %)
            edge_tol: ((symbollen as f64 * 0.035).round() as i64).max(2),
            mark_ph: 0.0,
            space_ph: 0.0,
            mark_filt: Fir::new(taps.clone()),
            space_filt: Fir::new(taps.clone()),
            probe_filt: [Fir::new(taps.clone()), Fir::new(taps)],
            probe_ph: [0.0; 2],
            probe_pow: [0.0; 2],
            tone_pow: 0.0,
            mark_env: 0.0,
            space_env: 0.0,
            mark_noise: 0.0,
            space_noise: 0.0,
            bits: vec![false; symbollen],
            bits_at: 0,
            state: State::Idle,
            counter: 0,
            bitcntr: 0,
            rxdata: 0,
            baudot: baudot::Decoder::new(cfg.uos),
            hist: [Complex32::new(0.0, 0.0); 2],
            freqerr: 0.0,
            afc_hz: 0.0,
            cr: false,
            snr_db: 0.0,
            since_char: u64::MAX / 2,
            chars: 0,
        }
    }

    pub fn config(&self) -> Config {
        self.cfg
    }

    /// Change the settings that need no new filters (all but the pair).
    pub fn set_config(&mut self, cfg: Config) {
        let pair = self.cfg.pair;
        self.cfg = Config { pair, ..cfg };
        self.baudot.uos = cfg.uos;
        if !cfg.afc {
            self.afc_hz = 0.0;
        }
    }

    pub fn rate(&self) -> f64 {
        self.rate
    }

    /// The AFC's offset from the VFO (Hz).
    pub fn afc_hz(&self) -> f32 {
        self.afc_hz as f32
    }

    /// The signal-to-noise estimate (dB).
    pub fn snr_db(&self) -> f32 {
        self.snr_db as f32
    }

    /// Whether characters are being framed (one within the last two
    /// character times).
    pub fn in_sync(&self) -> bool {
        self.since_char < (self.symbollen as u64) * 16
    }

    /// Characters framed so far.
    pub fn chars(&self) -> u64 {
        self.chars
    }

    fn mix(ph: &mut f64, f: f64, rate: f64, z: Complex32) -> Complex32 {
        let r = z * Complex32::new(ph.cos() as f32, ph.sin() as f32);
        *ph = (*ph - TAU * f / rate).rem_euclid(TAU);
        r
    }

    fn bit_at(&self, i: usize) -> bool {
        self.bits[(self.bits_at + i) % self.symbollen]
    }

    /// fldigi's `is_mark_space`: a space-to-... edge with the transition in
    /// the middle of the buffer; the samples to the bit centre.
    fn is_mark_space(&self) -> Option<i64> {
        let n = self.symbollen;
        if self.bit_at(0) && !self.bit_at(n - 1) {
            let marks = (0..n).filter(|&i| self.bit_at(i)).count() as i64;
            if (n as i64 / 2 - marks).abs() < self.edge_tol {
                return Some(marks);
            }
        }
        None
    }

    fn is_mark(&self) -> bool {
        self.bit_at(self.symbollen / 2)
    }

    /// One bit decision in; a framed character's code out.
    fn rx(&mut self, bit: bool) -> Option<u8> {
        self.bits[self.bits_at] = bit;
        self.bits_at = (self.bits_at + 1) % self.symbollen;
        match self.state {
            State::Idle => {
                if let Some(c) = self.is_mark_space() {
                    self.state = State::Start;
                    self.counter = c.max(1);
                }
            }
            State::Start => {
                self.counter -= 1;
                if self.counter <= 0 {
                    if !self.is_mark() {
                        self.state = State::Data;
                        self.counter = self.symbollen as i64;
                        self.bitcntr = 0;
                        self.rxdata = 0;
                    } else {
                        self.state = State::Idle;
                    }
                }
            }
            State::Data => {
                self.counter -= 1;
                if self.counter <= 0 {
                    self.rxdata |= u32::from(self.is_mark()) << self.bitcntr;
                    self.bitcntr += 1;
                    self.counter = self.symbollen as i64;
                }
                if self.bitcntr == 5 {
                    self.state = State::Stop;
                }
            }
            State::Stop => {
                self.counter -= 1;
                if self.counter <= 0 {
                    self.state = State::Idle;
                    if self.is_mark() {
                        return Some((self.rxdata & 0x1F) as u8);
                    }
                }
            }
        }
        None
    }

    fn put(&mut self, ch: char, out: &mut String) {
        match ch {
            '\r' => {
                if self.cr {
                    return; // CR CR: one break
                }
                self.cr = true;
            }
            '\n' => {
                self.cr = false;
                out.push('\n');
            }
            c => {
                if self.cr {
                    out.push('\n'); // a CR without LF
                    self.cr = false;
                }
                out.push(c);
            }
        }
    }

    /// Channel IQ in (the signal centred on DC); the text decoded.
    pub fn process(&mut self, iq: &[Complex32]) -> String {
        let mut out = String::new();
        let half = self.cfg.pair.shift / 2.0;
        let probe = probe_offset(self.cfg.pair);
        let sl = self.symbollen as f64;
        for &z in iq {
            let f0 = self.afc_hz;
            let zm = Self::mix(&mut self.mark_ph, f0 - half, self.rate, z);
            let zs = Self::mix(&mut self.space_ph, f0 + half, self.rate, z);
            let zm = self.mark_filt.push(zm);
            let zs = self.space_filt.push(zs);
            for (k, f) in [probe, -probe].into_iter().enumerate() {
                let p = Self::mix(&mut self.probe_ph[k], f0 + f, self.rate, z);
                let p = f64::from(self.probe_filt[k].push(p).norm_sqr());
                self.probe_pow[k] = decay(self.probe_pow[k], p, sl * 8.0);
            }
            let tones = f64::from(zm.norm_sqr() + zs.norm_sqr());
            self.tone_pow = decay(self.tone_pow, tones, sl * 8.0);
            let (mut zm, mut zs) = (zm, zs);
            if self.cfg.reverse {
                std::mem::swap(&mut zm, &mut zs);
            }
            let mark_mag = f64::from(zm.norm());
            let space_mag = f64::from(zs.norm());
            self.mark_env = decay(
                self.mark_env,
                mark_mag,
                if mark_mag > self.mark_env {
                    sl / 4.0
                } else {
                    sl * 16.0
                },
            );
            self.mark_noise = decay(
                self.mark_noise,
                mark_mag,
                if mark_mag < self.mark_noise {
                    sl / 4.0
                } else {
                    sl * 48.0
                },
            );
            self.space_env = decay(
                self.space_env,
                space_mag,
                if space_mag > self.space_env {
                    sl / 4.0
                } else {
                    sl * 16.0
                },
            );
            self.space_noise = decay(
                self.space_noise,
                space_mag,
                if space_mag < self.space_noise {
                    sl / 4.0
                } else {
                    sl * 48.0
                },
            );
            let nf = self.mark_noise.min(self.space_noise);
            let mclip = mark_mag.min(self.mark_env).max(nf);
            let sclip = space_mag.min(self.space_env).max(nf);
            // fldigi's optimal ATC
            let (me, se) = (self.mark_env - nf, self.space_env - nf);
            let v = (mclip - nf) * me - (sclip - nf) * se - 0.25 * (me * me - se * se);
            let bit = v > 0.0;
            // S/N: one tone on at a time, so the tones' power is the signal
            // and two filters' noise; the quieter probe is the noise (the
            // other may hold a neighbour)
            let n = self.probe_pow[0].min(self.probe_pow[1]);
            self.snr_db = if n > 0.0 {
                let s = (self.tone_pow - 2.0 * n).max(n * 1e-3);
                10.0 * (s / n).log10()
            } else {
                0.0
            };
            self.hist = [self.hist[1], zm];
            self.since_char = self.since_char.saturating_add(1);
            if let Some(code) = self.rx(bit) {
                self.chars += 1;
                self.since_char = 0;
                let open =
                    self.cfg.squelch_db <= 0.0 || self.snr_db >= f64::from(self.cfg.squelch_db);
                if open && let Some(ch) = self.baudot.decode(code) {
                    self.put(ch, &mut out);
                }
                if self.cfg.afc {
                    self.afc_step();
                }
            }
        }
        out
    }

    /// fldigi's AFC: the mark tone's phase step at the stop bit, as a
    /// frequency, smoothed; the tones move by it.
    fn afc_step(&mut self) {
        let d = (self.hist[1] * self.hist[0].conj()).arg() as f64;
        let err = d * self.rate / TAU;
        if err.abs() > self.cfg.pair.baud {
            return;
        }
        self.freqerr = decay(self.freqerr, err, 8.0);
        let limit = self.cfg.pair.shift / 2.0;
        self.afc_hz = (self.afc_hz + self.freqerr / 8.0).clamp(-limit, limit);
    }
}

/// Synthesized RTTY as channel IQ (tests and the examples): `text` after a
/// second of mark, 1.5 stop bits, phase-continuous, the tones `offset` Hz
/// off the centre.
pub fn synth_iq(text: &str, pair: Pair, rate: f64, offset: f64, amp: f32) -> Vec<Complex32> {
    let mut bits: Vec<(bool, f64)> = vec![(true, 1.0 * pair.baud)];
    for code in std::iter::once(baudot::LTRS).chain(baudot::encode(text)) {
        bits.push((false, 1.0));
        for i in 0..5 {
            bits.push(((code >> i) & 1 == 1, 1.0));
        }
        bits.push((true, 1.5));
    }
    bits.push((true, 0.5 * pair.baud));
    let mut out = Vec::new();
    let mut ph = 0.0f64;
    let mut t = 0.0f64;
    let spb = rate / pair.baud;
    for (mark, len) in bits {
        t += len * spb;
        let f = offset
            + if mark {
                -pair.shift / 2.0
            } else {
                pair.shift / 2.0
            };
        while (out.len() as f64) < t {
            out.push(Complex32::new(ph.cos() as f32, ph.sin() as f32) * amp);
            ph = (ph + TAU * f / rate).rem_euclid(TAU);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const MSG: &str = "DDH7 RYRYRY WETTERBERICHT 30.11.2026 1200 UTC\nWIND 270/15KT SICHT 10KM\n";

    fn decode(cfg: Config, iq: &[Complex32], rate: f64) -> (String, Receiver) {
        let mut rx = Receiver::new(rate, cfg);
        let mut s = String::new();
        for b in iq.chunks(1000) {
            s.push_str(&rx.process(b));
        }
        (s, rx)
    }

    fn noise(iq: &mut [Complex32], sigma: f32, seed: u64) {
        let mut x = seed;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 11) as f64 / (1u64 << 53) as f64
        };
        for z in iq {
            // Box-Muller
            let (u, v) = (next().max(1e-12), next());
            let r = (-2.0 * u.ln()).sqrt() as f32 * sigma;
            let a = (TAU * v) as f32;
            *z += Complex32::new(r * a.cos(), r * a.sin());
        }
    }

    #[test]
    fn the_matched_filter_has_unity_gain_and_passes_the_keying() {
        let t = matched_taps(50.0, 4000.0);
        assert!((t.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        assert_eq!(t.len() % 2, 1, "symmetric");
    }

    #[test]
    fn every_built_in_pair_decodes_clean_signal() {
        for pair in super::super::pairs::BUILTIN {
            let rate = min_rate(pair);
            let iq = synth_iq(MSG, pair, rate, 0.0, 0.5);
            let cfg = Config {
                pair,
                ..Config::default()
            };
            let (s, rx) = decode(cfg, &iq, rate);
            assert!(
                s.contains("WETTERBERICHT 30.11.2026 1200 UTC\nWIND 270/15KT"),
                "{}: {s:?}",
                pair.name()
            );
            assert!(rx.chars() > 60);
        }
    }

    #[test]
    fn reverse_reads_inverted_tones() {
        let pair = Pair::new(50.0, 450.0);
        let rate = 4000.0;
        let mut iq = synth_iq(MSG, pair, rate, 0.0, 0.5);
        for z in &mut iq {
            *z = z.conj(); // mark above space (amateur)
        }
        let cfg = Config {
            pair,
            ..Config::default()
        };
        assert!(!decode(cfg, &iq, rate).0.contains("WETTERBERICHT"));
        let rev = Config {
            reverse: true,
            ..cfg
        };
        assert!(decode(rev, &iq, rate).0.contains("WETTERBERICHT"));
    }

    #[test]
    fn afc_pulls_in_a_mistuned_signal() {
        let pair = Pair::new(50.0, 450.0);
        let rate = 4000.0;
        let iq = synth_iq(&MSG.repeat(3), pair, rate, 40.0, 0.5);
        let (s, rx) = decode(
            Config {
                pair,
                ..Config::default()
            },
            &iq,
            rate,
        );
        assert!((rx.afc_hz() - 40.0).abs() < 8.0, "{}", rx.afc_hz());
        assert!(s.contains("WIND 270/15KT SICHT 10KM"), "{s:?}");
    }

    #[test]
    fn noisy_signal_decodes_and_the_squelch_shuts_out_noise() {
        let pair = Pair::new(50.0, 450.0);
        let rate = 4000.0;
        let mut iq = synth_iq(&MSG.repeat(2), pair, rate, 0.0, 0.1);
        noise(&mut iq, 0.1, 7);
        let cfg = Config {
            pair,
            squelch_db: 6.0,
            ..Config::default()
        };
        let (s, rx) = decode(cfg, &iq, rate);
        assert!(s.contains("WIND 270/15KT"), "{s:?}");
        assert!(rx.snr_db() > 6.0, "{}", rx.snr_db());
        let mut quiet = vec![Complex32::new(0.0, 0.0); rate as usize * 20];
        noise(&mut quiet, 0.1, 9);
        let (s, rx) = decode(cfg, &quiet, rate);
        assert!(s.len() < 5, "noise: {s:?} at {} dB", rx.snr_db());
    }
}
