//! Audio noise reduction after the demodulator (spec 72.2, step 3; 72.9,
//! 72.10). One choice of engine, each on 48 kHz mono audio, each giving as
//! many samples as it takes, a constant [`AudioNr::delay`] late:
//!
//! - **RNNoise** (Xiph; the pure-Rust port `nnnoiseless`, BSD-3-Clause, its
//!   model built in): a small recurrent network trained on speech, which
//!   takes the gain of 22 bands from frame to frame; 10 ms frames scaled
//!   as 16-bit PCM; 20 ms late; the very first frame (its fade-in) comes
//!   out as silence.
//! - **OMLSA** (`dsp::omlsa`): SDR++Brown's OMLSA-MCRA, statistical, no
//!   training; 21 ms late.
//! - **NR2** (`dsp::emnr`): WDSP's EMNR as in Thetis; 85 ms late.
//! - **DFN3** (`dfn3` cargo feature only): DeepFilterNet3 through tract,
//!   its model built in (MIT / Apache-2.0); 40 ms late.

use std::collections::VecDeque;

use nnnoiseless::DenoiseState;

use super::emnr::Emnr;
use super::omlsa::Omlsa;

/// The audio rate the engines work at (Hz).
pub const RATE_HZ: f64 = 48_000.0;
const FRAME: usize = DenoiseState::FRAME_SIZE;
/// 16-bit PCM scale, as RNNoise wants its samples.
const PCM: f32 = 32_768.0;
/// The level the engines see the audio at (−18 dB).
const HEADROOM: f32 = 0.125;

/// Which audio noise reduction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Off,
    RnNoise,
    Omlsa,
    Nr2,
    Dfn3,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Off, Kind::RnNoise, Kind::Omlsa, Kind::Nr2, Kind::Dfn3];

    /// The settings value and label.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Off => "Off",
            Kind::RnNoise => "RNNoise",
            Kind::Omlsa => "OMLSA",
            Kind::Nr2 => "NR2",
            Kind::Dfn3 => "DFN3",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|k| k.name().eq_ignore_ascii_case(s))
    }

    /// Whether this build has it (DFN3 only with the `dfn3` feature).
    pub fn available(self) -> bool {
        self != Kind::Dfn3 || cfg!(feature = "dfn3")
    }
}

/// RNNoise on a stream of 48 kHz mono audio.
struct RnNoise {
    state: Box<DenoiseState<'static>>,
    pending: Vec<f32>,
    out: VecDeque<f32>,
    frame: Vec<f32>,
    frames: u64,
}

impl RnNoise {
    fn new() -> Self {
        Self {
            state: DenoiseState::new(),
            pending: Vec::with_capacity(2 * FRAME),
            // a frame ahead, so a block's worth is always there
            out: std::iter::repeat_n(0.0, FRAME).collect(),
            frame: vec![0.0; FRAME],
            frames: 0,
        }
    }

    fn process(&mut self, audio: &mut [f32]) {
        self.pending
            .extend(audio.iter().map(|x| (x * PCM).clamp(-PCM, PCM - 1.0)));
        let mut at = 0;
        while self.pending.len() - at >= FRAME {
            self.state
                .process_frame(&mut self.frame, &self.pending[at..at + FRAME]);
            self.frames += 1;
            if self.frames == 1 {
                self.out.extend(std::iter::repeat_n(0.0, FRAME));
            } else {
                self.out.extend(self.frame.iter().map(|x| x / PCM));
            }
            at += FRAME;
        }
        self.pending.drain(..at);
        for x in audio.iter_mut() {
            *x = self.out.pop_front().unwrap_or(0.0);
        }
    }
}

/// DeepFilterNet3 on a stream of 48 kHz mono audio (`dfn3` feature).
/// tract's model state is not `Send`, so the model lives on a thread of its
/// own; frames go to it and come back at once (the output is as if it ran
/// here).
#[cfg(feature = "dfn3")]
struct Dfn3 {
    to: std::sync::mpsc::Sender<Vec<f32>>,
    from: std::sync::mpsc::Receiver<Vec<f32>>,
    hop: usize,
    /// The model's look-ahead and its STFT's overlap (samples).
    latency: usize,
    pending: Vec<f32>,
    out: VecDeque<f32>,
}

#[cfg(feature = "dfn3")]
impl Dfn3 {
    fn new() -> Option<Self> {
        use std::sync::mpsc::channel;
        let (to, rx_in) = channel::<Vec<f32>>();
        let (tx_out, from) = channel::<Vec<f32>>();
        let (ready_tx, ready) = channel::<Option<(usize, usize)>>();
        std::thread::Builder::new()
            .name("dfn3".into())
            .spawn(move || {
                // the thresholds of DeepFilterNet's own `deep-filter` tool:
                // the library's (−10 dB) zeroed the quieter half of an SSB
                // VOLMET, speech included (its SNR estimate stops at −15)
                let params =
                    df::tract::RuntimeParams::default_with_ch(1).with_thresholds(-15.0, 35.0, 35.0);
                let model = df::tract::DfTract::new(df::tract::DfParams::default(), &params);
                let Ok(mut model) = model else {
                    let _ = ready_tx.send(None);
                    return;
                };
                let hop = model.hop_size;
                let latency = model.fft_size - hop + model.lookahead * hop;
                let _ = ready_tx.send(Some((hop, latency)));
                let mut noisy = ndarray::Array2::<f32>::zeros((1, hop));
                let mut enh = ndarray::Array2::<f32>::zeros((1, hop));
                while let Ok(mut frame) = rx_in.recv() {
                    for (d, s) in noisy.iter_mut().zip(&frame) {
                        *d = *s;
                    }
                    let r = model.process(noisy.view(), enh.view_mut());
                    let ok = r.is_ok();
                    for (d, s) in frame.iter_mut().zip(enh.iter()) {
                        *d = if ok { *s } else { 0.0 };
                    }
                    if tx_out.send(frame).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        let (hop, latency) = ready.recv().ok()??;
        Some(Self {
            to,
            from,
            hop,
            latency,
            pending: Vec::with_capacity(2 * hop),
            out: std::iter::repeat_n(0.0, hop).collect(),
        })
    }

    fn process(&mut self, audio: &mut [f32]) {
        self.pending.extend_from_slice(audio);
        let mut at = 0;
        let mut sent = 0;
        while self.pending.len() - at >= self.hop {
            if self
                .to
                .send(self.pending[at..at + self.hop].to_vec())
                .is_ok()
            {
                sent += 1;
            }
            at += self.hop;
        }
        for _ in 0..sent {
            match self.from.recv() {
                Ok(f) => self.out.extend(f),
                Err(_) => self.out.extend(std::iter::repeat_n(0.0, self.hop)),
            }
        }
        // a lost thread: silence, the sample count kept
        let short = at / self.hop - sent;
        self.out.extend(std::iter::repeat_n(0.0, short * self.hop));
        self.pending.drain(..at);
        for x in audio.iter_mut() {
            *x = self.out.pop_front().unwrap_or(0.0);
        }
    }
}

enum Engine {
    RnNoise(RnNoise),
    Omlsa(Box<Omlsa>),
    Nr2(Box<Emnr>),
    #[cfg(feature = "dfn3")]
    Dfn3(Dfn3),
}

/// An audio noise reduction engine on a stream of 48 kHz mono audio.
pub struct AudioNr {
    kind: Kind,
    engine: Engine,
}

impl AudioNr {
    /// The engine of `kind`; none for `Off` or one this build lacks.
    pub fn new(kind: Kind) -> Option<Self> {
        let engine = match kind {
            Kind::Off => return None,
            Kind::RnNoise => Engine::RnNoise(RnNoise::new()),
            Kind::Omlsa => Engine::Omlsa(Box::new(Omlsa::new(RATE_HZ))),
            Kind::Nr2 => Engine::Nr2(Box::new(Emnr::new(RATE_HZ))),
            #[cfg(feature = "dfn3")]
            Kind::Dfn3 => Engine::Dfn3(Dfn3::new()?),
            #[cfg(not(feature = "dfn3"))]
            Kind::Dfn3 => return None,
        };
        Some(Self { kind, engine })
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The constant delay from input to output (samples at 48 kHz).
    pub fn delay(&self) -> usize {
        match &self.engine {
            Engine::RnNoise(_) => 2 * FRAME,
            Engine::Omlsa(e) => e.delay(),
            Engine::Nr2(e) => e.delay(),
            // a hop of buffering, the STFT's overlap and the look-ahead
            #[cfg(feature = "dfn3")]
            Engine::Dfn3(e) => e.hop + e.latency,
        }
    }

    /// Clean `audio` (48 kHz mono, the chain's level) in place.
    pub fn process(&mut self, audio: &mut [f32]) {
        // the chain's audio before the volume peaks up to 10 (the AGC's
        // most), the engines want full scale 1: down 18 dB and back
        for x in audio.iter_mut() {
            *x *= HEADROOM;
        }
        self.run(audio);
        for x in audio.iter_mut() {
            *x /= HEADROOM;
        }
    }

    fn run(&mut self, audio: &mut [f32]) {
        match &mut self.engine {
            Engine::RnNoise(e) => e.process(audio),
            Engine::Omlsa(e) => e.process(audio),
            Engine::Nr2(e) => e.process(audio),
            #[cfg(feature = "dfn3")]
            Engine::Dfn3(e) => e.process(audio),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, sigma: f32, seed: &mut u64) -> Vec<f32> {
        (0..n)
            .map(|_| {
                let mut s = 0.0;
                for _ in 0..12 {
                    *seed ^= *seed << 13;
                    *seed ^= *seed >> 7;
                    *seed ^= *seed << 17;
                    s += (*seed >> 40) as f32 / (1u64 << 24) as f32 - 0.5;
                }
                s * sigma
            })
            .collect()
    }

    fn db(x: &[f32]) -> f32 {
        10.0 * (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).log10()
    }

    #[test]
    fn kinds_parse_and_print() {
        assert_eq!(Kind::parse("rnnoise"), Some(Kind::RnNoise));
        assert_eq!(Kind::parse("nr2"), Some(Kind::Nr2));
        assert_eq!(Kind::parse("OMLSA"), Some(Kind::Omlsa));
        assert_eq!(Kind::Dfn3.available(), cfg!(feature = "dfn3"));
        assert!(AudioNr::new(Kind::Off).is_none());
        assert_eq!(Kind::parse("Off"), Some(Kind::Off));
        assert_eq!(Kind::parse("x"), None);
        assert_eq!(Kind::RnNoise.name(), "RNNoise");
    }

    /// The engines this build has.
    fn engines() -> Vec<Kind> {
        Kind::ALL
            .into_iter()
            .filter(|k| *k != Kind::Off && k.available())
            .collect()
    }

    #[test]
    fn noise_is_taken_down_and_the_sample_count_kept() {
        for kind in engines() {
            let mut seed = 0x1234_5678_9abc_def1;
            // at the chain's level (its AGC holds about 1)
            let x = noise(48_000 * 6, 0.3, &mut seed);
            let mut nr = AudioNr::new(kind).expect("an engine");
            assert_eq!(nr.kind(), kind);
            let mut y = Vec::new();
            // odd blocks, as the chain gives them
            for b in x.chunks(733) {
                let mut b = b.to_vec();
                nr.process(&mut b);
                y.extend(b);
            }
            assert_eq!(y.len(), x.len());
            assert!(
                y[..nr.delay().min(FRAME)].iter().all(|v| *v == 0.0),
                "the delay"
            );
            let (before, after) = (db(&x[48_000 * 4..]), db(&y[48_000 * 4..]));
            println!(
                "{}: white noise {before:.1} -> {after:.1} dBFS",
                kind.name()
            );
            assert!(
                after < before - 10.0,
                "{}: {before} -> {after}",
                kind.name()
            );
        }
    }

    #[test]
    fn a_voiced_sound_comes_out_as_late_as_said() {
        // glottal pulses (a wandering pitch, 110 to 190 Hz, so the
        // correlation has one peak) through a 700 Hz formant, in syllables
        let n = 48_000 * 3;
        let (r, w) = (0.97f32, std::f32::consts::TAU * 700.0 / 48_000.0);
        let (mut y1, mut y2) = (0.0f32, 0.0f32);
        let mut next = 0usize;
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let x: Vec<f32> = (0..n)
            .map(|i| {
                let e = if i == next {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    next += 253 + (seed % 184) as usize;
                    1.0
                } else {
                    0.0
                };
                let y = e + 2.0 * r * w.cos() * y1 - r * r * y2;
                (y2, y1) = (y1, y);
                let syl = (i as f32 / 48_000.0 * std::f32::consts::TAU * 2.0)
                    .sin()
                    .max(0.0);
                0.5 * y * syl
            })
            .collect();
        for kind in engines() {
            let mut z = x.clone();
            let mut nr = AudioNr::new(kind).expect("an engine");
            for b in z.chunks_mut(480) {
                nr.process(b);
            }
            let d = nr.delay();
            let corr = |d: usize| -> f32 { (48_000..n - 5000).map(|i| x[i] * z[i + d]).sum() };
            let best = (d.saturating_sub(600)..d + 600)
                .max_by(|a, b| corr(*a).total_cmp(&corr(*b)))
                .unwrap();
            assert_eq!(best, d, "{}", kind.name());
            // and the sound comes through (not for DFN3: its network takes
            // this buzz, which is no speech, for noise; on real speech see
            // `examples/audio_nr_file`, spec 72.10)
            if kind == Kind::Dfn3 {
                continue;
            }
            let (a, b) = (db(&x[48_000..n - 5000]), db(&z[48_000 + d..n - 5000 + d]));
            assert!(b > a - 6.0, "{}: {a} -> {b}", kind.name());
        }
    }
}
