//! The channel front end (spec 72.2, NR step 1, 0.6.26-b): the host's part
//! between the band IQ and a type's demodulator or decoder.
//!
//! ```text
//!  band IQ ─▶ extraction (NCO + decimation) ─▶ conditioning ─▶ the type
//! ```
//!
//! - **Extraction**: the channel's centre is mixed to DC and the band is
//!   decimated by filtered halvings (`dsp::channelizer`) to the first rate
//!   at or above the one the type asks for.
//! - **Conditioning** on the channel IQ, from host-owned settings keys that
//!   are the same for every type, in this order: the noise blanker
//!   (`dsp::blanker`, 0.6.27-b), the notches (spec 35, 0.4.14; moved here
//!   from Voice in 0.6.26-b), IF noise reduction (`dsp::logmmse`, 0.6.27-b).
//!   Each is taken live. IF NR delays the channel by one 20 ms frame.
//!
//! A type uses it by building a [`Front`] from a [`FrontSpec`] in its
//! `build_processor` and feeding its demodulator the front's output (Voice
//! through `dsp::chain::VfoChain`). Types not moved yet cut their own
//! channel and get no conditioning.

use num_complex::Complex32;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::dsp::blanker::NoiseBlanker;
use crate::dsp::channelizer::Channelizer;
use crate::dsp::logmmse::LogMmse;
use crate::dsp::nco::Nco;
use crate::dsp::notch::{NotchBank, NotchSpec};
use crate::vfo::types::Settings;

/// The settings keys of the notches (0.4.14). Not schema fields: the
/// channel view edits them, bookmarks do not carry them, the VFO keeps them
/// across restarts.
pub const NOTCHES: &str = "notches";
pub const NOTCH_ON: &str = "notch_on";
/// At most this many notches.
pub const MAX_NOTCHES: usize = 8;
/// Notch width limits and the width of a new one (Hz).
pub const NOTCH_MIN_WIDTH_HZ: f64 = 20.0;
pub const NOTCH_MAX_WIDTH_HZ: f64 = 3_000.0;
pub const NOTCH_DEFAULT_WIDTH_HZ: f64 = 100.0;

/// The noise blanker's keys: on, and how far above the average amplitude
/// a sample is cut (dB).
pub const NB: &str = "nb";
pub const NB_LEVEL: &str = "nb_level";
pub const NB_LEVEL_DEFAULT_DB: f64 = 12.0;
/// IF noise reduction's keys: on, and how much of the noise estimate is
/// taken out (%).
pub const NR: &str = "nr";
pub const NR_AMOUNT: &str = "nr_amount";
pub const NR_AMOUNT_DEFAULT: f64 = 100.0;

/// Audio noise reduction's key (after the demodulator, audio types only):
/// `Off`, `RNNoise`, `OMLSA`, `NR2` or (with the `dfn3` feature) `DFN3`
/// (spec 72.9, 72.10).
pub const ANR: &str = "anr";

/// The audio noise reduction `s` asks for.
pub fn audio_nr(s: &Settings) -> crate::dsp::audio_nr::Kind {
    s.get(ANR)
        .and_then(Value::as_str)
        .and_then(crate::dsp::audio_nr::Kind::parse)
        .filter(|k| k.available())
        .unwrap_or_default()
}

/// The audio noise reduction field (bookmarked; off by default).
pub fn audio_field() -> Value {
    let options: Vec<Value> = crate::dsp::audio_nr::Kind::ALL
        .iter()
        .filter(|k| k.available())
        .map(|k| json!({"value": k.name(), "label": k.name()}))
        .collect();
    json!({"key": ANR, "label": "Audio NR", "kind": "choice", "default": "Off",
           "bookmark": true, "options": options})
}

/// Every conditioning key.
pub const KEYS: [&str; 7] = [NB, NB_LEVEL, NR, NR_AMOUNT, NOTCHES, NOTCH_ON, ANR];

/// The conditioning keys of `s` (for a type's `dsp_settings`: a change in
/// them reaches the processor, which takes it live).
pub fn keys_of(s: &Settings) -> Settings {
    s.iter()
        .filter(|(k, _)| KEYS.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// A decoder type's schema `fields` with the noise blanker's after its own
/// (off by default). Decoders get no IF NR: measured, it costs every one
/// of them 3 to 6 dB (spec 72.8, `examples/cond_bench`).
pub fn with_fields(mut fields: Vec<Value>) -> Value {
    fields.extend(schema_fields().into_iter().take(2));
    Value::Array(fields)
}

/// The conditioning fields a type using the front end adds to its schema
/// (shown in the VFO block, kept in bookmarks).
pub fn schema_fields() -> Vec<Value> {
    vec![
        json!({"key": NB, "label": "Noise blanker", "kind": "bool", "default": false, "bookmark": true}),
        json!({"key": NB_LEVEL, "label": "NB level", "kind": "number", "default": NB_LEVEL_DEFAULT_DB,
               "min": 3.0, "max": 30.0, "step": 1.0, "unit": "dB", "bookmark": true,
               "visible_if": {NB: [true]}}),
        json!({"key": NR, "label": "Noise reduction", "kind": "bool", "default": false, "bookmark": true}),
        json!({"key": NR_AMOUNT, "label": "NR amount", "kind": "number", "default": NR_AMOUNT_DEFAULT,
               "min": 25.0, "max": 200.0, "step": 5.0, "unit": "%", "bookmark": true,
               "visible_if": {NR: [true]}}),
    ]
}

/// One notch on the channel: its centre as an offset from the dial
/// frequency (Hz, signed: below the dial is negative) and its -3 dB width.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Notch {
    pub offset_hz: f64,
    pub width_hz: f64,
}

/// The notches of a VFO: the list (by frequency) and the On/Off switch.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Notches {
    pub on: bool,
    pub list: Vec<Notch>,
}

impl Notches {
    /// From a settings object (missing or bad: none, off).
    pub fn from_settings(s: &Settings) -> Self {
        let mut list: Vec<Notch> = s
            .get(NOTCHES)
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        list.retain(|n| n.offset_hz.is_finite() && n.width_hz.is_finite());
        list.truncate(MAX_NOTCHES);
        for n in &mut list {
            n.width_hz = n.width_hz.clamp(NOTCH_MIN_WIDTH_HZ, NOTCH_MAX_WIDTH_HZ);
        }
        list.sort_by(|a, b| a.offset_hz.total_cmp(&b.offset_hz));
        Self {
            on: s.get(NOTCH_ON).and_then(Value::as_bool).unwrap_or(false),
            list,
        }
    }

    /// Write into a settings object (no notches: the keys are removed).
    pub fn write(&self, s: &mut Settings) {
        if self.list.is_empty() && !self.on {
            s.remove(NOTCHES);
            s.remove(NOTCH_ON);
            return;
        }
        s.insert(NOTCHES.into(), json!(self.list));
        s.insert(NOTCH_ON.into(), json!(self.on));
    }

    /// The notches the channel passes through, as (offset, width) (none
    /// while off).
    pub fn active(&self) -> Vec<(f64, f64)> {
        if !self.on {
            return Vec::new();
        }
        self.list
            .iter()
            .map(|n| (n.offset_hz, n.width_hz))
            .collect()
    }
}

/// What the host conditions a channel with: the host-owned keys of a VFO's
/// settings, the same for every type.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Conditioning {
    /// The noise blanker's level (dB), when on.
    pub nb_db: Option<f64>,
    /// The notches in use, as (offset from the dial, width) (Hz).
    pub notches: Vec<(f64, f64)>,
    /// IF noise reduction's amount (1 = the whole noise estimate), when on.
    pub nr: Option<f32>,
}

impl Conditioning {
    /// A decoder's conditioning: as the keys say, without IF NR (72.8).
    pub fn for_decoder(s: &Settings) -> Self {
        Self {
            nr: None,
            ..Self::from_settings(s)
        }
    }

    pub fn from_settings(s: &Settings) -> Self {
        let on = |k: &str| s.get(k).and_then(Value::as_bool).unwrap_or(false);
        let num = |k: &str, d: f64, lo: f64, hi: f64| {
            s.get(k)
                .and_then(Value::as_f64)
                .filter(|x| x.is_finite())
                .unwrap_or(d)
                .clamp(lo, hi)
        };
        Self {
            nb_db: on(NB).then(|| num(NB_LEVEL, NB_LEVEL_DEFAULT_DB, 3.0, 30.0)),
            notches: Notches::from_settings(s).active(),
            nr: on(NR).then(|| (num(NR_AMOUNT, NR_AMOUNT_DEFAULT, 25.0, 200.0) / 100.0) as f32),
        }
    }
}

/// The channel a type wants cut out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrontSpec {
    /// The band's sample rate (Hz).
    pub source_rate_hz: f64,
    /// The channel's centre relative to the band's centre (Hz, signed).
    pub center_hz: f64,
    /// The least channel rate the type needs (Hz); the rate given is the
    /// first halving of the band's rate at or above it.
    pub rate_hz: f64,
    /// The channel's centre relative to the dial (Hz; USB `+bw/2`, LSB
    /// `-bw/2`, else 0): notches are placed from the dial.
    pub dial_offset_hz: f64,
}

/// A channel cut out of the band and conditioned.
pub struct Front {
    nco: Nco,
    channelizer: Channelizer,
    rate: f64,
    dial_offset: f64,
    nb: Option<NoiseBlanker>,
    notches: NotchBank,
    nr: Option<LogMmse>,
    /// The last block's output (for the zoomed channel view).
    last: Vec<Complex32>,
}

impl Front {
    pub fn new(spec: FrontSpec) -> Self {
        let channelizer = Channelizer::new(spec.source_rate_hz, spec.rate_hz);
        let rate = channelizer.out_rate();
        Self {
            nco: Nco::new(-spec.center_hz, spec.source_rate_hz),
            channelizer,
            rate,
            dial_offset: spec.dial_offset_hz,
            nb: None,
            notches: NotchBank::new(rate),
            nr: None,
            last: Vec::new(),
        }
    }

    /// The channel's sample rate (Hz).
    pub fn rate(&self) -> f64 {
        self.rate
    }

    /// The channel's centre relative to the dial (Hz).
    pub fn dial_offset(&self) -> f64 {
        self.dial_offset
    }

    /// Take new conditioning (live: the extraction is untouched; a stage
    /// already on keeps its state, NR its noise estimate).
    pub fn set_conditioning(&mut self, c: &Conditioning) {
        match (c.nb_db, &mut self.nb) {
            (None, _) => self.nb = None,
            (Some(db), Some(nb)) => nb.set_level(db),
            (Some(db), None) => self.nb = Some(NoiseBlanker::new(self.rate, db)),
        }
        match (c.nr, &mut self.nr) {
            (None, _) => self.nr = None,
            (Some(a), Some(nr)) => nr.set_amount(a),
            (Some(a), None) => self.nr = Some(LogMmse::new(self.rate, a)),
        }
        let specs: Vec<NotchSpec> = c
            .notches
            .iter()
            .map(|&(offset_hz, width_hz)| NotchSpec {
                hz: offset_hz - self.dial_offset,
                width_hz,
            })
            .collect();
        self.notches.set(&specs);
    }

    /// Cut a block of band IQ into channel IQ, conditioned (kept until
    /// the next block: [`Front::last_channel`]).
    pub fn process(&mut self, band: &[Complex32]) -> &[Complex32] {
        let mut iq = band.to_vec();
        self.nco.mix(&mut iq);
        self.last = self.channelizer.process(&iq);
        if let Some(nb) = &mut self.nb {
            nb.process(&mut self.last);
        }
        self.notches.process(&mut self.last);
        if let Some(nr) = &mut self.nr {
            nr.process(&mut self.last);
        }
        &self.last
    }

    /// The last block's channel IQ (after the conditioning).
    pub fn last_channel(&self) -> &[Complex32] {
        &self.last
    }
}

/// `s` without the conditioning keys: what a type compares to tell a change
/// it takes live (only those keys) from one that rebuilds its processor.
pub fn without_keys(mut s: Settings) -> Settings {
    s.retain(|k, _| !KEYS.contains(&k.as_str()));
    s
}

/// The noise blanker on a band receiver's whole band (WSJT, HFDL, ALE:
/// they split the band themselves, so it runs before them, at the band's
/// rate, where an impulse is shortest; spec 72.12). Off, the band passes
/// as it is, uncopied.
pub struct BandBlanker {
    rate: f64,
    nb: Option<NoiseBlanker>,
    buf: Vec<Complex32>,
}

impl BandBlanker {
    pub fn new(band_rate_hz: f64) -> Self {
        Self {
            rate: band_rate_hz,
            nb: None,
            buf: Vec::new(),
        }
    }

    /// Take the blanker's settings (live: on, it keeps its average).
    pub fn set_conditioning(&mut self, c: &Conditioning) {
        match (c.nb_db, &mut self.nb) {
            (None, _) => {
                self.nb = None;
                self.buf = Vec::new();
            }
            (Some(db), Some(nb)) => nb.set_level(db),
            (Some(db), None) => self.nb = Some(NoiseBlanker::new(self.rate, db)),
        }
    }

    /// The band, blanked when on (the engine's block is left alone).
    pub fn process<'a>(&'a mut self, band: &'a [Complex32]) -> &'a [Complex32] {
        let Some(nb) = &mut self.nb else {
            return band;
        };
        self.buf.clear();
        self.buf.extend_from_slice(band);
        nb.process(&mut self.buf);
        &self.buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_band_blanker_passes_the_band_when_off_and_cuts_impulses_on() {
        let mut x: Vec<Complex32> = (0..25_000)
            .map(|i| Complex32::from_polar(0.01, i as f32 * 0.3))
            .collect();
        for i in (5_000..25_000).step_by(2_500) {
            x[i] *= 300.0;
        }
        let mut b = BandBlanker::new(250_000.0);
        assert_eq!(b.process(&x).as_ptr(), x.as_ptr(), "off: the band itself");
        let mut s = Settings::new();
        s.insert(NB.into(), json!(true));
        b.set_conditioning(&Conditioning::for_decoder(&s));
        let peak = b.process(&x)[5_000..]
            .iter()
            .map(|z| z.norm())
            .fold(0.0f32, f32::max);
        assert!(peak < 0.05, "on: the impulses cut: {peak}");
        assert!(x[5_000].norm() > 2.9, "the engine's block untouched");
        b.set_conditioning(&Conditioning::default());
        assert_eq!(b.process(&x).as_ptr(), x.as_ptr(), "off again");
        s.insert(NR.into(), json!(true));
        s.insert(ANR.into(), json!("RNNoise"));
        assert_eq!(
            without_keys(s.clone()),
            Settings::new(),
            "every conditioning key goes"
        );
    }

    fn tone(hz: f64, rate: f64, n: usize) -> Vec<Complex32> {
        (0..n)
            .map(|i| {
                let ph = std::f64::consts::TAU * hz * i as f64 / rate;
                Complex32::new(ph.cos() as f32, ph.sin() as f32) * 0.1
            })
            .collect()
    }

    fn power(x: &[Complex32]) -> f32 {
        x.iter().map(|z| z.norm_sqr()).sum::<f32>() / x.len().max(1) as f32
    }

    #[test]
    fn a_channel_is_cut_to_its_rate_and_a_notch_takes_a_tone_out() {
        let rate = 250_000.0;
        // the dial 20 kHz above the band's centre, USB 2.8 kHz: the
        // channel's centre 1.4 kHz above the dial
        let spec = FrontSpec {
            source_rate_hz: rate,
            center_hz: 21_400.0,
            rate_hz: 12_000.0,
            dial_offset_hz: 1_400.0,
        };
        let mut f = Front::new(spec);
        assert_eq!(f.rate(), 15_625.0, "the first halving at or above 12 kHz");
        // a tone 1 kHz above the dial
        let x = tone(21_000.0, rate, 100_000);
        let open = f.process(&x).to_vec();
        assert_eq!(open.len(), 100_000 / 16);
        assert!(power(&open[2000..]) > 0.005, "{}", power(&open[2000..]));
        assert_eq!(f.last_channel().len(), open.len());

        let mut f = Front::new(spec);
        let mut s = Settings::new();
        Notches {
            on: true,
            list: vec![Notch {
                offset_hz: 1_000.0,
                width_hz: 100.0,
            }],
        }
        .write(&mut s);
        f.set_conditioning(&Conditioning::from_settings(&s));
        let cut = f.process(&x).to_vec();
        assert!(
            power(&cut[3000..]) < 1e-5,
            "notched: {}",
            power(&cut[3000..])
        );
        // switched off live: the tone is back
        f.set_conditioning(&Conditioning::default());
        let back = f.process(&x).to_vec();
        assert!(power(&back[3000..]) > 0.005, "{}", power(&back[3000..]));

        // the blanker and NR from their keys, off without them
        let mut s = Settings::new();
        s.insert(NB.into(), json!(true));
        s.insert(NR.into(), json!(true));
        s.insert(NR_AMOUNT.into(), json!(500.0));
        let c = Conditioning::from_settings(&s);
        assert_eq!(
            (c.nb_db, c.nr),
            (Some(NB_LEVEL_DEFAULT_DB), Some(2.0)),
            "the default level, the amount clamped"
        );
        f.set_conditioning(&c);
        assert!(f.nb.is_some() && f.nr.is_some());
        let n = f.process(&x).len();
        assert_eq!(n, 100_000 / 16, "NR gives as many samples as come in");
        f.set_conditioning(&Conditioning::default());
        assert!(f.nb.is_none() && f.nr.is_none());
        let mut d = Settings::new();
        d.insert(NR.into(), json!(true));
        d.insert(NB.into(), json!(true));
        assert!(Conditioning::from_settings(&d).nr.is_some());
        assert_eq!(
            Conditioning::for_decoder(&d).nr,
            None,
            "no IF NR for a decoder"
        );
        assert_eq!(
            Conditioning::for_decoder(&d).nb_db,
            Some(NB_LEVEL_DEFAULT_DB)
        );
        assert_eq!(keys_of(&d).len(), 2);
        let names: Vec<String> = schema_fields()
            .iter()
            .map(|v| v["key"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names, [NB, NB_LEVEL, NR, NR_AMOUNT]);
        assert_eq!(
            Conditioning::from_settings(&Settings::new()),
            Conditioning::default()
        );
    }
}
