//! The `NAVTEX` VFO type (0.4.13, spec 34): NAVTEX and the other SITOR-B
//! broadcasts. The VFO sits on the assigned frequency (the center between
//! the tones); the processor shifts it to DC, decimates to a channel of at
//! least 8 kHz and runs `crate::navtex::sitor::Receiver` on it. No audio:
//! the native output is the decoded text, framed into messages by the UI
//! (`crate::navtex::service`).

use num_complex::Complex32;
use serde_json::{Value, json};

use super::{
    DataItem, DecoderMeter, NAVTEX, NativeOutput, ProcessorMeters, Schema, Settings, VfoProcessor,
    VfoType,
};
use crate::dsp::channelizer::Channelizer;
use crate::dsp::nco::Nco;
use crate::navtex::sitor::Receiver;

pub use super::dsc::{MESSAGE_DIR, message_dir};

/// The settings key of the tone sense.
pub const REVERSE: &str = "reverse";
/// The lowest channel rate.
pub const MIN_IQ_RATE: f64 = 8_000.0;
/// Channel width for markers and channel fit (Hz): the two tones at +/-85
/// Hz with their 100 Bd keying.
pub const BANDWIDTH_HZ: f64 = 400.0;
/// The tuning snap (Hz): the channels end in .0 or .5 kHz, a few
/// broadcasts elsewhere.
pub const SNAP_HZ: u64 = 100;
/// Seconds of signal between two status items.
const STATUS_EVERY_S: f64 = 0.5;

/// Whether `settings` reverse the tones.
pub fn reverse(settings: &Settings) -> bool {
    settings
        .get(REVERSE)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// The NAVTEX type.
pub struct NavtexType;

impl VfoType for NavtexType {
    fn id(&self) -> &'static str {
        NAVTEX
    }

    fn schema(&self, _: &Settings) -> Schema {
        serde_json::from_value(json!({
            "vfo_type": NAVTEX,
            "fields": [
                {"key": REVERSE, "label": "Reverse", "kind": "bool", "default": false,
                 "bookmark": true},
                {"key": MESSAGE_DIR, "label": "Messages", "kind": "path", "default": ""}
            ]
        }))
        .expect("navtex schema is valid")
    }

    fn normalize(&self, settings: &mut Settings, _: Option<&str>) {
        if !settings.get(MESSAGE_DIR).is_some_and(Value::is_string) {
            settings.insert(MESSAGE_DIR.into(), Value::from(""));
        }
        let r = reverse(settings);
        settings.insert(REVERSE.into(), Value::from(r));
    }

    fn native_output(&self) -> NativeOutput {
        NativeOutput::Data
    }

    fn native_always_on(&self) -> bool {
        true
    }

    fn dsp_settings(&self, settings: &Settings) -> Settings {
        let mut s = Settings::new();
        s.insert(REVERSE.into(), Value::from(reverse(settings)));
        s
    }

    fn native_token(&self) -> &'static str {
        "navtex"
    }

    fn min_baseband_rate(&self, _: &Settings) -> f64 {
        MIN_IQ_RATE
    }

    fn bandwidth_hz(&self, _: &Settings) -> f64 {
        BANDWIDTH_HZ
    }

    fn snap_hz(&self, _: &Settings) -> u64 {
        SNAP_HZ
    }

    fn mode_label(&self, _: &Settings) -> String {
        NAVTEX.to_string()
    }

    fn summary(&self, settings: &Settings) -> String {
        if reverse(settings) {
            "NAVTEX reverse".into()
        } else {
            NAVTEX.to_string()
        }
    }

    fn build_processor(
        &self,
        settings: &Settings,
        source_rate_hz: f64,
        offset_hz: f64,
    ) -> Box<dyn VfoProcessor> {
        let mut p = NavtexProcessor::new(source_rate_hz, offset_hz);
        p.rx.set_reverse(reverse(settings));
        Box::new(p)
    }
}

/// The NAVTEX DSP: NCO -> channelizer -> SITOR-B receiver.
pub struct NavtexProcessor {
    nco: Nco,
    chan: Channelizer,
    rate: f64,
    rx: Receiver,
    /// Channel samples fed so far, and when the last status went out.
    fed: u64,
    status_at: u64,
    power: f64,
    last_chan: Vec<Complex32>,
    found: Vec<DataItem>,
}

impl NavtexProcessor {
    /// For wideband IQ at `source_rate` with the NAVTEX frequency `offset`
    /// Hz from its centre.
    pub fn new(source_rate: f64, offset: f64) -> Self {
        let chan = Channelizer::new(source_rate, MIN_IQ_RATE);
        let rate = chan.out_rate();
        Self {
            nco: Nco::new(-offset, source_rate),
            chan,
            rate,
            rx: Receiver::new(rate),
            fed: 0,
            status_at: 0,
            power: 0.0,
            last_chan: Vec::new(),
            found: Vec::new(),
        }
    }

    /// The channel rate the receiver runs at.
    pub fn channel_rate(&self) -> f64 {
        self.rate
    }
}

impl VfoProcessor for NavtexProcessor {
    fn process(&mut self, wideband: &[Complex32]) -> Vec<f32> {
        let mut x = wideband.to_vec();
        self.nco.mix(&mut x);
        let y = self.chan.process(&x);
        if y.is_empty() {
            return Vec::new();
        }
        let block = y.iter().map(|z| f64::from(z.norm_sqr())).sum::<f64>() / y.len() as f64;
        self.power += (block - self.power) * (y.len() as f64 / self.rate).min(1.0);
        let text = self.rx.process(&y);
        self.fed += y.len() as u64;
        let due = (self.fed - self.status_at) as f64 >= self.rate * STATUS_EVERY_S;
        if !text.is_empty() || due {
            self.status_at = self.fed;
            self.found.push(DataItem::NavtexText {
                text,
                // the characters come out about a character pair late
                age_s: 0.0,
                afc_hz: self.rx.afc_hz(),
                sync: self.rx.in_sync(),
            });
        }
        self.last_chan = y;
        Vec::new()
    }

    fn channel_iq(&self) -> (&[Complex32], f64) {
        (&self.last_chan, self.rate)
    }

    fn meters(&self) -> ProcessorMeters {
        ProcessorMeters {
            level_db: if self.power > 0.0 {
                (10.0 * self.power.log10()) as f32
            } else {
                -200.0
            },
            agc_gain_db: None,
            decoder: Some(DecoderMeter {
                level: self.rx.level(),
                decoding: self.rx.in_sync(),
            }),
        }
    }

    fn take_data(&mut self) -> Vec<DataItem> {
        std::mem::take(&mut self.found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::navtex::sitor::{encode_bits, synth_iq};

    const MSG: &str = "ZCZC FA12\nGALE WARNING NORTH SEA\nNNNN\n";

    fn run(p: &mut NavtexProcessor, iq: &[Complex32], block: usize) -> (String, usize) {
        let mut text = String::new();
        let mut items = 0;
        for b in iq.chunks(block) {
            assert!(p.process(b).is_empty(), "no audio");
            for it in p.take_data() {
                items += 1;
                if let DataItem::NavtexText { text: t, .. } = it {
                    text.push_str(&t);
                }
            }
        }
        (text, items)
    }

    fn wideband(rate: f64, offset: f64) -> Vec<Complex32> {
        // the message at the channel rate, then up to `rate` by holding
        // each sample (images fall outside the channel filter)
        let ch = 8_000.0;
        let mut iq = vec![Complex32::new(0.0, 0.0); (ch * 0.5) as usize];
        iq.extend(synth_iq(&encode_bits(MSG), ch, 0.0, 0.2));
        iq.extend(vec![Complex32::new(0.0, 0.0); (ch * 1.0) as usize]);
        let k = (rate / ch) as usize;
        let mut ph = 0.0f64;
        let mut out = Vec::with_capacity(iq.len() * k);
        for z in iq {
            for _ in 0..k {
                out.push(z * Complex32::new(ph.cos() as f32, ph.sin() as f32));
                ph = (ph + std::f64::consts::TAU * offset / rate).rem_euclid(std::f64::consts::TAU);
            }
        }
        out
    }

    #[test]
    fn a_message_off_the_source_centre_is_decoded() {
        let rate = 96_000.0;
        let iq = wideband(rate, 12_000.0);
        let mut p = NavtexProcessor::new(rate, 12_000.0);
        assert_eq!(p.channel_rate(), 12_000.0);
        let (text, items) = run(&mut p, &iq, 4096);
        assert!(
            text.contains("ZCZC FA12\nGALE WARNING NORTH SEA\nNNNN"),
            "{text:?}"
        );
        // status items about twice a second even without text
        let secs = iq.len() as f64 / rate;
        assert!(items as f64 >= secs * 2.0 - 1.0, "{items} in {secs} s");
        let m = p.meters().decoder.unwrap();
        assert!(m.level >= 0.0);
    }

    #[test]
    fn another_frequency_is_not_decoded() {
        let rate = 48_000.0;
        let iq = wideband(rate, 3_000.0);
        let mut p = NavtexProcessor::new(rate, 0.0);
        assert!(!run(&mut p, &iq, 4096).0.contains("GALE"));
    }

    #[test]
    fn settings_hold_the_tone_sense_and_the_message_folder() {
        let t = NavtexType;
        let d = t.defaults();
        assert_eq!(d.get(MESSAGE_DIR), Some(&Value::from("")));
        assert_eq!(d.get(REVERSE), Some(&Value::from(false)));
        let mut s = Settings::new();
        s.insert("filter_safety".into(), Value::from(true));
        t.normalize(&mut s, None);
        assert_eq!(s["filter_safety"], true, "menu settings are kept");
        assert_eq!(t.dsp_settings(&s).len(), 1, "only the tone sense rebuilds");
        s.insert(REVERSE.into(), Value::from(true));
        assert_eq!(t.summary(&s), "NAVTEX reverse");
        assert!(t.native_always_on());
        assert_eq!(t.native_output(), NativeOutput::Data);
        assert_eq!(t.snap_hz(&s), 100);
    }
}
