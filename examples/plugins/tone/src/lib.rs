//! `TONE`: an example ShellSDR plugin (SPECIFICATION.md 47.13), a CW
//! receiver. It asks for one channel at the VFO at exactly 12 kHz, filters
//! it to the bandwidth, moves the carrier to the pitch and plays it.
//!
//! Build: `cargo build --release --manifest-path examples/plugins/Cargo.toml`
//! and copy `target/release/libtone.so` to `~/.local/lib/shellsdr/plugins/`.
//!
//! Licence: GPL-3.0-or-later, as ShellSDR.

use shellsdr_plugin::serde_json::json;
use shellsdr_plugin::{
    Block, ChannelWant, Complex32, Describe, Facts, Grant, Meters, Native, Plan, Plugin, Proc,
    Settings, Tuning, export_plugin,
};

/// The channel's rate.
pub const RATE: f64 = 12_000.0;
/// The audio rate (4 times the channel's).
const UP: usize = 4;
pub const PITCH: &str = "pitch";
pub const BANDWIDTH: &str = "bandwidth";

fn num(s: &Settings, key: &str, default: f64, lo: f64, hi: f64) -> f64 {
    s.get(key)
        .and_then(|v| v.as_f64())
        .unwrap_or(default)
        .clamp(lo, hi)
}

/// The pitch (Hz) of `s`.
pub fn pitch(s: &Settings) -> f64 {
    num(s, PITCH, 700.0, 200.0, 1500.0)
}

/// The bandwidth (Hz) of `s`.
pub fn bandwidth(s: &Settings) -> f64 {
    num(s, BANDWIDTH, 500.0, 50.0, 3000.0)
}

/// The type.
pub struct Tone;

impl Plugin for Tone {
    const ID: &'static str = "TONE";
    type Proc = ToneProc;
    type Service = shellsdr_plugin::NoService;

    fn describe() -> Describe {
        Describe {
            stereo: false,
            name: "Tone (example: a CW receiver)".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            author: "ShellSDR".into(),
            url: String::new(),
            schema: vec![
                json!({"key": PITCH, "label": "Pitch", "kind": "integer", "default": 700,
                       "min": 200, "max": 1500, "step": 10, "unit": "Hz", "bookmark": true}),
                json!({"key": BANDWIDTH, "label": "Bandwidth", "kind": "integer", "default": 500,
                       "min": 50, "max": 3000, "step": 50, "unit": "Hz", "bookmark": true}),
            ],
            native: Native::Audio,
            token: "tone".into(),
            plays_audio: None,
            help: vec![(
                "Tuning".into(),
                "VFO on the carrier: heard at the pitch".into(),
            )],
            records: None,
            plots: Vec::new(),
        }
    }

    fn normalize(s: &mut Settings, _: Option<&str>) {
        let p = pitch(s).round() as i64;
        let b = bandwidth(s).round() as i64;
        s.insert(PITCH.into(), json!(p));
        s.insert(BANDWIDTH.into(), json!(b));
    }

    fn facts(s: &Settings) -> Facts {
        let bw = bandwidth(s);
        Facts {
            bandwidth_hz: bw,
            snap_hz: 10,
            mode_label: "TONE".into(),
            summary: format!("TONE {bw:.0} Hz"),
            min_baseband_hz: RATE,
            native_always_on: false,
        }
    }

    fn plan(s: &Settings, at: &Tuning) -> Plan {
        Plan {
            stereo: false,
            channels: vec![ChannelWant::new("cw", at.vfo_hz, RATE, bandwidth(s)).exact()],
            wideband: false,
            audio: true,
        }
    }

    fn create_proc(s: &Settings, grant: &Grant) -> Result<ToneProc, String> {
        let rate = grant
            .channels
            .first()
            .map(|c| c.rate_hz)
            .ok_or("the channel was not granted")?;
        Ok(ToneProc::new(rate, pitch(s), bandwidth(s)))
    }
}

/// A windowed-sinc low-pass (Blackman), `n` taps, cut-off `fc` of `rate`.
fn low_pass(fc: f64, rate: f64, n: usize) -> Vec<f32> {
    let m = (n - 1) as f64;
    let w = fc / rate;
    let mut h: Vec<f64> = (0..n)
        .map(|i| {
            let x = i as f64 - m / 2.0;
            let sinc = if x == 0.0 {
                2.0 * w
            } else {
                (std::f64::consts::TAU * w * x).sin() / (std::f64::consts::PI * x)
            };
            let a = std::f64::consts::TAU * i as f64 / m;
            sinc * (0.42 - 0.5 * a.cos() + 0.08 * (2.0 * a).cos())
        })
        .collect();
    let sum: f64 = h.iter().sum();
    h.iter_mut().for_each(|x| *x /= sum);
    h.into_iter().map(|x| x as f32).collect()
}

/// The DSP half.
pub struct ToneProc {
    rate: f64,
    taps: Vec<f32>,
    hist: Vec<Complex32>,
    phase: f64,
    step: f64,
    peak: f32,
    level_db: f32,
    gain_db: f32,
    last: f32,
}

impl ToneProc {
    pub fn new(rate: f64, pitch: f64, bandwidth: f64) -> Self {
        let taps = low_pass(bandwidth / 2.0, rate, 127);
        Self {
            rate,
            hist: vec![Complex32::new(0.0, 0.0); taps.len() - 1],
            taps,
            phase: 0.0,
            step: std::f64::consts::TAU * pitch / rate,
            peak: 1e-6,
            level_db: -120.0,
            gain_db: 0.0,
            last: 0.0,
        }
    }
}

impl Proc for ToneProc {
    fn process(&mut self, blocks: &[Block<'_>], audio: &mut Vec<f32>) {
        let Some(b) = blocks.first() else {
            return;
        };
        if b.gap {
            self.hist
                .iter_mut()
                .for_each(|x| *x = Complex32::new(0.0, 0.0));
        }
        debug_assert_eq!(b.rate_hz, self.rate);
        let mut buf = std::mem::take(&mut self.hist);
        let keep = buf.len();
        buf.extend_from_slice(b.iq);
        let mut power = 0.0f64;
        for i in 0..b.iq.len() {
            // the channel filter
            let w = &buf[i..i + self.taps.len()];
            let y: Complex32 = w.iter().zip(&self.taps).map(|(x, h)| x * h).sum();
            power += f64::from(y.norm_sqr());
            // the carrier up to the pitch
            let osc = Complex32::new(self.phase.cos() as f32, self.phase.sin() as f32);
            self.phase = (self.phase + self.step) % std::f64::consts::TAU;
            let s = (y * osc).re;
            // a simple AGC: 0.3 at the decaying peak
            self.peak = (self.peak * 0.9995).max(s.abs()).max(1e-6);
            let g = 0.3 / self.peak;
            let out = s * g;
            // up to 48 kHz by linear interpolation
            for k in 1..=UP {
                let t = k as f32 / UP as f32;
                audio.push(self.last + (out - self.last) * t);
            }
            self.last = out;
            self.gain_db = 20.0 * g.log10();
        }
        let n = b.iq.len();
        self.hist = buf[buf.len() - keep..].to_vec();
        if n > 0 {
            self.level_db = 10.0 * ((power / n as f64).max(1e-20)).log10() as f32;
        }
    }

    fn meters(&self) -> Meters {
        Meters {
            level_db: self.level_db,
            agc_gain_db: Some(self.gain_db),
            decoder: None,
        }
    }
}

export_plugin!(Tone);

#[cfg(test)]
mod tests {
    use super::*;

    fn carrier(offset_hz: f64, rate: f64, n: usize) -> Vec<Complex32> {
        (0..n)
            .map(|i| {
                let p = std::f64::consts::TAU * offset_hz * i as f64 / rate;
                Complex32::new(p.cos() as f32, p.sin() as f32) * 0.1
            })
            .collect()
    }

    /// Power of `x` at `f` Hz (one DFT bin).
    fn at(x: &[f32], f: f64, rate: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, &s) in x.iter().enumerate() {
            let p = std::f64::consts::TAU * f * i as f64 / rate;
            re += f64::from(s) * p.cos();
            im += f64::from(s) * p.sin();
        }
        (re * re + im * im) / (x.len() as f64).powi(2)
    }

    #[test]
    fn a_carrier_is_heard_at_the_pitch_and_four_times_as_many_samples() {
        let mut p = ToneProc::new(RATE, 700.0, 500.0);
        let iq = carrier(0.0, RATE, 12_000);
        let mut audio = Vec::new();
        for chunk in iq.chunks(997) {
            let b = Block {
                key: "cw",
                hz: 7e6,
                rate_hz: RATE,
                iq: chunk,
                t0: 0.0,
                gap: false,
            };
            p.process(&[b], &mut audio);
        }
        assert_eq!(audio.len(), 48_000);
        let tail = &audio[24_000..];
        let on = at(tail, 700.0, 48_000.0);
        let off = at(tail, 1100.0, 48_000.0);
        assert!(on > 1000.0 * off, "pitch {on} vs {off}");
    }

    #[test]
    fn a_signal_outside_the_bandwidth_is_filtered_out() {
        let level = |offset| {
            let mut p = ToneProc::new(RATE, 700.0, 500.0);
            let iq = carrier(offset, RATE, 12_000);
            let b = Block {
                key: "cw",
                hz: 7e6,
                rate_hz: RATE,
                iq: &iq,
                t0: 0.0,
                gap: false,
            };
            p.process(&[b], &mut Vec::new());
            p.meters().level_db
        };
        assert!(level(0.0) - level(1500.0) > 40.0);
    }

    #[test]
    fn the_plan_asks_for_one_exact_channel_at_the_vfo() {
        let mut s = Settings::new();
        Tone::normalize(&mut s, None);
        let at = Tuning {
            vfo_hz: 7_030_000.0,
            center_hz: 7_000_000.0,
            source_rate_hz: 250_000.0,
            band_hz: 225_000.0,
        };
        let p = Tone::plan(&s, &at);
        assert!(p.audio && !p.wideband);
        assert_eq!(p.channels.len(), 1);
        assert_eq!(p.channels[0].hz, 7_030_000.0);
        assert!(p.channels[0].exact);
        assert_eq!(Tone::facts(&s).bandwidth_hz, 500.0);
    }
}
