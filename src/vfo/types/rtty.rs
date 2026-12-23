//! The `RTTY` VFO type (0.4.29): Baudot FSK at a baud / shift pair. The
//! VFO sits on the centre between the tones (as NAVTEX); the processor
//! shifts it to DC, decimates to a channel wide enough for the pair and
//! runs `crate::rtty::decoder::Receiver` on it. No audio: the native output
//! is the decoded text, kept by the UI (`crate::rtty_app`) and written all
//! the time as messages (`crate::rtty::messages`, 0.4.31).

use num_complex::Complex32;
use serde_json::{Value, json};

use super::{
    DataItem, DecoderMeter, NativeOutput, ProcessorMeters, RTTY, Schema, Settings, VfoProcessor,
    VfoType,
};
use crate::rtty::decoder::{Config, Receiver, min_rate};
use crate::rtty::pairs::{self, Pair};
use crate::vfo::front::{self, Conditioning, Front, FrontSpec};

/// Settings keys.
pub const PAIR: &str = "pair";
pub const REVERSE: &str = "reverse";
pub const AFC: &str = "afc";
pub const SQUELCH: &str = "squelch_db";
pub const UOS: &str = "uos";
/// The messages' folder (0.4.31; empty: the recordings folder, 0.4.33).
pub const MESSAGE_DIR: &str = "message_dir";

/// The squelch's default and range (dB S/N in the matched filter).
pub const DEFAULT_SQUELCH: i64 = 5;
pub const SQUELCH_MAX: i64 = 30;
/// The tuning snap (Hz).
pub const SNAP_HZ: u64 = 10;
/// Seconds of signal between two status items.
const STATUS_EVERY_S: f64 = 0.5;

/// The pair in `settings` (the default when missing or unreadable).
pub fn pair(settings: &Settings) -> Pair {
    settings
        .get(PAIR)
        .and_then(Value::as_str)
        .and_then(Pair::parse)
        .unwrap_or(pairs::DEFAULT)
}

/// The receiver's settings from a VFO's `RTTY` table.
pub fn config(s: &Settings) -> Config {
    let flag = |k: &str, d: bool| s.get(k).and_then(Value::as_bool).unwrap_or(d);
    Config {
        pair: pair(s),
        reverse: flag(REVERSE, false),
        afc: flag(AFC, true),
        squelch_db: s
            .get(SQUELCH)
            .and_then(Value::as_f64)
            .unwrap_or(DEFAULT_SQUELCH as f64) as f32,
        uos: flag(UOS, false),
    }
}

/// The folder of the messages' day files: `message_dir`, else the type's
/// recordings folder `rec` (as NAVTEX's, 0.4.33).
pub use super::dsc::message_dir;

/// The RTTY type.
pub struct RttyType;

impl VfoType for RttyType {
    fn id(&self) -> &'static str {
        RTTY
    }

    /// The pairs are the built-in ones and the user's; a pair the
    /// settings hold that is in neither (a bookmark's, removed since) is
    /// offered too, so it stays valid.
    fn schema(&self, settings: &Settings) -> Schema {
        let mut list = pairs::all();
        if let Some(p) = settings
            .get(PAIR)
            .and_then(Value::as_str)
            .and_then(Pair::parse)
            && !list.iter().any(|o| o.name() == p.name())
        {
            list.push(p);
        }
        let options: Vec<Value> = list
            .iter()
            .map(|p| json!({"value": p.name(), "label": format!("{} Bd {} Hz", p.name().split('/').next().unwrap_or(""), p.name().split('/').nth(1).unwrap_or(""))}))
            .collect();
        let mut schema = json!({
            "vfo_type": RTTY,
            "fields": [
                {"key": PAIR, "label": "Pair", "kind": "choice", "default": pairs::DEFAULT.name(),
                 "bookmark": true, "options": options},
                {"key": REVERSE, "label": "Reverse", "kind": "bool", "default": false,
                 "bookmark": true},
                {"key": AFC, "label": "AFC", "kind": "bool", "default": true},
                {"key": SQUELCH, "label": "Squelch", "kind": "integer", "default": DEFAULT_SQUELCH,
                 "min": 0, "max": SQUELCH_MAX, "step": 1, "unit": "dB"},
                {"key": UOS, "label": "Unshift", "kind": "bool", "default": false,
                 "bookmark": true},
                {"key": MESSAGE_DIR, "label": "Messages", "kind": "path", "default": ""}
            ]
        });
        schema["fields"] =
            front::with_fields(schema["fields"].as_array().cloned().unwrap_or_default());
        serde_json::from_value(schema).expect("rtty schema is valid")
    }

    fn normalize(&self, settings: &mut Settings, _: Option<&str>) {
        for (k, v) in self.defaults() {
            settings.entry(k).or_insert(v);
        }
        let c = config(settings);
        settings.insert(PAIR.into(), json!(c.pair.name()));
        settings.insert(REVERSE.into(), json!(c.reverse));
        settings.insert(AFC.into(), json!(c.afc));
        settings.insert(
            SQUELCH.into(),
            json!((c.squelch_db.round() as i64).clamp(0, SQUELCH_MAX)),
        );
        settings.insert(UOS.into(), json!(c.uos));
        if !settings.get(MESSAGE_DIR).is_some_and(Value::is_string) {
            settings.insert(MESSAGE_DIR.into(), json!(""));
        }
    }

    fn native_output(&self) -> NativeOutput {
        NativeOutput::Data
    }

    /// Every entry is written as it closes (0.4.31): a Tune only job
    /// records too, [Record] records the baseband.
    fn native_always_on(&self) -> bool {
        true
    }

    /// The receiver's settings only (the folder is the UI's).
    fn dsp_settings(&self, settings: &Settings) -> Settings {
        let mut s = settings.clone();
        self.normalize(&mut s, None);
        s.remove(MESSAGE_DIR);
        s
    }

    fn native_token(&self) -> &'static str {
        "rtty"
    }

    fn min_baseband_rate(&self, settings: &Settings) -> f64 {
        min_rate(pair(settings))
    }

    /// The two tones and their keying.
    fn bandwidth_hz(&self, settings: &Settings) -> f64 {
        let p = pair(settings);
        p.shift + 2.0 * p.baud
    }

    fn snap_hz(&self, _: &Settings) -> u64 {
        SNAP_HZ
    }

    fn mode_label(&self, _: &Settings) -> String {
        RTTY.to_string()
    }

    fn summary(&self, settings: &Settings) -> String {
        let c = config(settings);
        format!(
            "RTTY {}{}",
            c.pair.name(),
            if c.reverse { " reverse" } else { "" }
        )
    }

    fn build_processor(
        &self,
        settings: &Settings,
        source_rate_hz: f64,
        offset_hz: f64,
    ) -> Box<dyn VfoProcessor> {
        let mut p = RttyProcessor::new(source_rate_hz, offset_hz, config(settings));
        p.set_conditioning(&Conditioning::for_decoder(settings));
        Box::new(p)
    }
}

/// The RTTY DSP: NCO -> channelizer -> receiver.
pub struct RttyProcessor {
    front: Front,
    rate: f64,
    rx: Receiver,
    fed: u64,
    status_at: u64,
    power: f64,
    found: Vec<DataItem>,
}

impl RttyProcessor {
    pub fn new(source_rate: f64, offset: f64, cfg: Config) -> Self {
        let front = Front::new(FrontSpec {
            source_rate_hz: source_rate,
            center_hz: offset,
            rate_hz: min_rate(cfg.pair),
            dial_offset_hz: 0.0,
        });
        let rate = front.rate();
        Self {
            front,
            rate,
            rx: Receiver::new(rate, cfg),
            fed: 0,
            status_at: 0,
            power: 0.0,
            found: Vec::new(),
        }
    }

    pub fn channel_rate(&self) -> f64 {
        self.rate
    }

    /// The host's conditioning of the channel (spec 72.7), live.
    pub fn set_conditioning(&mut self, c: &Conditioning) {
        self.front.set_conditioning(c);
    }
}

impl VfoProcessor for RttyProcessor {
    fn process(&mut self, wideband: &[Complex32]) -> Vec<f32> {
        let y = self.front.process(wideband);
        if y.is_empty() {
            return Vec::new();
        }
        let block = y.iter().map(|z| f64::from(z.norm_sqr())).sum::<f64>() / y.len() as f64;
        self.power += (block - self.power) * (y.len() as f64 / self.rate).min(1.0);
        let text = self.rx.process(y);
        self.fed += y.len() as u64;
        let due = (self.fed - self.status_at) as f64 >= self.rate * STATUS_EVERY_S;
        if !text.is_empty() || due {
            self.status_at = self.fed;
            self.found.push(DataItem::RttyText {
                text,
                afc_hz: self.rx.afc_hz(),
                snr_db: self.rx.snr_db(),
                sync: self.rx.in_sync(),
            });
        }
        Vec::new()
    }

    fn channel_iq(&self) -> (&[Complex32], f64) {
        (self.front.last_channel(), self.rate)
    }

    fn meters(&self) -> ProcessorMeters {
        ProcessorMeters {
            pilot: None,
            level_db: if self.power > 0.0 {
                (10.0 * self.power.log10()) as f32
            } else {
                -200.0
            },
            agc_gain_db: None,
            decoder: Some(DecoderMeter {
                level: (self.rx.snr_db() / 30.0).clamp(0.0, 1.0),
                decoding: self.rx.in_sync(),
            }),
        }
    }

    fn take_data(&mut self) -> Vec<DataItem> {
        std::mem::take(&mut self.found)
    }

    /// Reverse, AFC, squelch and unshift change live; another pair needs
    /// other filters and maybe another channel rate.
    fn update_settings(&mut self, settings: &Settings) -> bool {
        let c = config(settings);
        if c.pair != self.rx.config().pair {
            return false;
        }
        self.rx.set_config(c);
        self.set_conditioning(&Conditioning::for_decoder(settings));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rtty::decoder::synth_iq;

    const MSG: &str = "ZCZC 388\nWEATHER AND SEA BULLETIN 30.11.26 00 UTC\nNNNN\n";

    fn wideband(pair: Pair, rate: f64, offset: f64) -> Vec<Complex32> {
        let ch = 8_000.0;
        let iq = synth_iq(MSG, pair, ch, 0.0, 0.3);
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

    fn run(p: &mut RttyProcessor, iq: &[Complex32]) -> String {
        let mut text = String::new();
        for b in iq.chunks(4096) {
            assert!(p.process(b).is_empty(), "no audio");
            for it in p.take_data() {
                if let DataItem::RttyText { text: t, .. } = it {
                    text.push_str(&t);
                }
            }
        }
        text
    }

    #[test]
    fn a_signal_off_the_source_centre_is_decoded() {
        let pair = Pair::new(50.0, 450.0);
        let rate = 128_000.0;
        let iq = wideband(pair, rate, 20_000.0);
        let cfg = Config {
            pair,
            ..Config::default()
        };
        let mut p = RttyProcessor::new(rate, 20_000.0, cfg);
        assert!(p.channel_rate() >= min_rate(pair));
        let text = run(&mut p, &iq);
        assert!(
            text.contains("WEATHER AND SEA BULLETIN 30.11.26 00 UTC"),
            "{text:?}"
        );
        let mut q = RttyProcessor::new(rate, 0.0, cfg);
        assert!(!run(&mut q, &iq).contains("WEATHER"), "another frequency");
    }

    #[test]
    fn settings_fill_in_keep_a_removed_pair_and_change_live() {
        let t = RttyType;
        let d = t.defaults();
        assert_eq!(d[PAIR], "50/450");
        assert_eq!(t.schema(&d).validate(&d), Ok(()));
        let mut s = Settings::new();
        s.insert(PAIR.into(), json!("110/850"));
        s.insert(SQUELCH.into(), json!(99));
        t.normalize(&mut s, None);
        assert_eq!(s[SQUELCH], SQUELCH_MAX);
        assert_eq!(t.schema(&s).validate(&s), Ok(()), "a pair not in the list");
        assert_eq!(t.summary(&s), "RTTY 110/850");
        assert_eq!(t.min_baseband_rate(&s), 7040.0);
        let mut p = RttyProcessor::new(48_000.0, 0.0, config(&s));
        s.insert(REVERSE.into(), json!(true));
        assert!(p.update_settings(&s), "reverse: live");
        s.insert(PAIR.into(), json!("50/85"));
        assert!(!p.update_settings(&s), "another pair: rebuilt");
        let keys: Vec<String> = t.schema(&s).fields.iter().map(|f| f.key.clone()).collect();
        assert!(
            keys.contains(&"nb_level".to_string()) && !keys.contains(&"nr".to_string()),
            "{keys:?}"
        );
        assert_eq!(t.defaults()["nb"], false, "the blanker off by default");
        assert!(t.native_always_on());
        assert!(!t.dsp_settings(&s).contains_key(MESSAGE_DIR));
        let rec = std::path::Path::new("/rec");
        assert_eq!(message_dir(&s, rec), rec);
        s.insert(MESSAGE_DIR.into(), json!("/m"));
        assert_eq!(message_dir(&s, rec), std::path::Path::new("/m"));
    }
}
