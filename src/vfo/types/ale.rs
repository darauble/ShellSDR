//! The `ALE` VFO type (0.6.0, spec 60): the VFO decodes every chosen 2G ALE
//! channel inside its span at once (the HFDL way) with
//! `crate::ale::rx::Receiver`. Which channels: the app writes those of the
//! networks switched on and the user's own, inside the span, into the
//! settings' `channels` (`ale_app`); the processor takes the ones inside
//! the received band, at most 64. No audio: the native output is the calls,
//! written to the day file by `crate::ale::service`.

use num_complex::Complex32;
use serde_json::{Value, json};

use super::{
    ALE, DataItem, DecoderMeter, NativeOutput, ProcessorMeters, Schema, Settings, VfoProcessor,
    VfoType,
};
use crate::ale::rx::{self, Channel, Receiver};

pub use super::dsc::{MESSAGE_DIR, message_dir};

/// The settings key of the span around the VFO whose channels are decoded.
pub const SPAN_KHZ: &str = "span_khz";
pub const DEFAULT_SPAN_KHZ: f64 = 1000.0;
const MIN_SPAN_KHZ: f64 = 10.0;
const MAX_SPAN_KHZ: f64 = 20_000.0;
/// The settings key of the channels to decode (`rx::format_channels`),
/// kept by the app; not a field of the schema.
pub const CHANNELS: &str = "channels";
/// Whole kHz: the lists give dials to 0.1 kHz, the VFO only marks the span.
pub const SNAP_HZ: u64 = 1000;

/// The span of `settings` (kHz).
pub fn span_khz(settings: &Settings) -> f64 {
    settings
        .get(SPAN_KHZ)
        .and_then(Value::as_f64)
        .unwrap_or(DEFAULT_SPAN_KHZ)
        .clamp(MIN_SPAN_KHZ, MAX_SPAN_KHZ)
}

/// The channels of `settings`.
pub fn channels(settings: &Settings) -> Vec<Channel> {
    settings
        .get(CHANNELS)
        .and_then(Value::as_str)
        .map(rx::parse_channels)
        .unwrap_or_default()
}

/// The ALE type.
pub struct AleType;

impl VfoType for AleType {
    fn id(&self) -> &'static str {
        ALE
    }

    fn schema(&self, _: &Settings) -> Schema {
        serde_json::from_value(json!({
            "vfo_type": ALE,
            "fields": [
                {"key": SPAN_KHZ, "label": "Span", "kind": "number", "default": DEFAULT_SPAN_KHZ,
                 "min": MIN_SPAN_KHZ, "max": MAX_SPAN_KHZ, "step": 10.0, "unit": "kHz",
                 "bookmark": true},
                {"key": MESSAGE_DIR, "label": "Messages", "kind": "path", "default": ""}
            ]
        }))
        .expect("ale schema is valid")
    }

    fn normalize(&self, settings: &mut Settings, _: Option<&str>) {
        if !settings.get(MESSAGE_DIR).is_some_and(Value::is_string) {
            settings.insert(MESSAGE_DIR.into(), Value::from(""));
        }
        if !settings.get(CHANNELS).is_some_and(Value::is_string) {
            settings.insert(CHANNELS.into(), Value::from(""));
        }
        let span = span_khz(settings);
        settings.insert(SPAN_KHZ.into(), json!(span));
    }

    fn native_output(&self) -> NativeOutput {
        NativeOutput::Data
    }

    fn native_always_on(&self) -> bool {
        true
    }

    fn dsp_settings(&self, settings: &Settings) -> Settings {
        let mut s = Settings::new();
        s.insert(SPAN_KHZ.into(), json!(span_khz(settings)));
        s.insert(
            CHANNELS.into(),
            settings.get(CHANNELS).cloned().unwrap_or(Value::from("")),
        );
        s
    }

    fn native_token(&self) -> &'static str {
        "ale"
    }

    fn min_baseband_rate(&self, settings: &Settings) -> f64 {
        // the receiver uses 90 % of the band
        span_khz(settings) * 1000.0 / 0.9
    }

    fn bandwidth_hz(&self, settings: &Settings) -> f64 {
        span_khz(settings) * 1000.0
    }

    fn snap_hz(&self, _: &Settings) -> u64 {
        SNAP_HZ
    }

    fn mode_label(&self, _: &Settings) -> String {
        ALE.to_string()
    }

    fn summary(&self, settings: &Settings) -> String {
        format!("ALE {:.0} kHz", span_khz(settings))
    }

    fn build_processor(
        &self,
        settings: &Settings,
        source_rate_hz: f64,
        offset_hz: f64,
    ) -> Box<dyn VfoProcessor> {
        let get = |k| settings.get(k).and_then(Value::as_f64);
        let center = get(super::hfdl::CENTER_HZ_KEY).unwrap_or(0.0);
        let vfo = get(super::hfdl::VFO_HZ_KEY).unwrap_or(center + offset_hz);
        let (chosen, _) = rx::pick(
            &channels(settings),
            vfo,
            span_khz(settings),
            center,
            source_rate_hz,
        );
        Box::new(AleProcessor::new(source_rate_hz, center, &chosen))
    }
}

/// The ALE DSP: the band receiver over the chosen channels.
pub struct AleProcessor {
    rx: Option<Receiver>,
    rate: f64,
    fed: u64,
    next_status: u64,
    found: Vec<DataItem>,
}

impl AleProcessor {
    /// For IQ at `rate` centred at `center_hz`, decoding `channels`.
    pub fn new(rate: f64, center_hz: f64, channels: &[Channel]) -> Self {
        Self {
            rx: (!channels.is_empty()).then(|| Receiver::new(rate, center_hz, channels)),
            rate,
            fed: 0,
            next_status: 0,
            found: Vec::new(),
        }
    }

    /// The channels decoded.
    pub fn channels(&self) -> Vec<Channel> {
        self.rx.as_ref().map(Receiver::channels).unwrap_or_default()
    }

    fn take_calls(&mut self) {
        if let Some(rx) = self.rx.as_mut() {
            for c in rx.take() {
                self.found.push(DataItem::AleCall(Box::new(c)));
            }
        }
    }
}

impl VfoProcessor for AleProcessor {
    fn process(&mut self, wideband: &[Complex32]) -> Vec<f32> {
        let Some(rx) = self.rx.as_mut() else {
            return Vec::new();
        };
        rx.process(wideband);
        self.fed += wideband.len() as u64;
        self.take_calls();
        if self.fed >= self.next_status {
            self.next_status = self.fed + (rx::STATUS_EVERY_S * self.rate) as u64;
            let channels = self.rx.as_ref().map(Receiver::status).unwrap_or_default();
            self.found.push(DataItem::AleStatus { channels });
        }
        Vec::new()
    }

    fn meters(&self) -> ProcessorMeters {
        let st = self.rx.as_ref().map(Receiver::status).unwrap_or_default();
        let level = st.iter().map(|c| c.level_db).fold(-200.0f32, f32::max);
        ProcessorMeters {
            level_db: level,
            agc_gain_db: None,
            decoder: Some(DecoderMeter {
                level: ((level + 100.0) / 80.0).clamp(0.0, 1.0),
                decoding: st.iter().any(|c| c.busy.is_some()),
            }),
        }
    }

    fn take_data(&mut self) -> Vec<DataItem> {
        std::mem::take(&mut self.found)
    }

    fn finish(&mut self) {
        if let Some(rx) = self.rx.as_mut() {
            rx.finish();
        }
        self.take_calls();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_span_and_channels_rebuild_the_processor() {
        let t = AleType;
        let mut s = t.defaults();
        t.normalize(&mut s, None);
        s.insert("watch".into(), json!("PLA"));
        let d = t.dsp_settings(&s);
        assert_eq!(d.len(), 2);
        assert!(d.contains_key(SPAN_KHZ) && d.contains_key(CHANNELS));
    }

    #[test]
    fn the_processor_decodes_the_channels_inside_the_band() {
        let t = AleType;
        let mut s = t.defaults();
        s.insert(CHANNELS.into(), json!("11226.0,11175.0,9025.0"));
        s.insert(super::super::hfdl::VFO_HZ_KEY.into(), json!(11_200_000.0));
        s.insert(
            super::super::hfdl::CENTER_HZ_KEY.into(),
            json!(11_200_000.0),
        );
        let mut p = t.build_processor(&s, 250_000.0, 0.0);
        p.process(&vec![Complex32::new(0.0, 0.0); 200_000]);
        let d = p.take_data();
        let Some(DataItem::AleStatus { channels }) = d.last() else {
            panic!("{d:?}");
        };
        let khz: Vec<f64> = channels.iter().map(|c| c.channel.khz).collect();
        assert_eq!(khz, [11175.0, 11226.0], "9025 is outside the band");
    }

    #[test]
    fn no_channels_is_a_silent_processor() {
        let mut p = AleProcessor::new(48_000.0, 7_000_000.0, &[]);
        assert!(p.process(&[Complex32::new(0.1, 0.0); 4800]).is_empty());
        p.finish();
        assert!(p.take_data().is_empty());
        assert!(p.channels().is_empty());
    }
}
