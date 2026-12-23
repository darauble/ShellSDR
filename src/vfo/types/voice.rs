//! The `Voice` VFO type: the audio demodulators (NFM/WFM/AM/DSB/USB/LSB/CW)
//! with SDR++'s chain (`dsp::chain::VfoChain`).

use num_complex::Complex32;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    DataItem, NativeOutput, ProcessorMeters, Schema, Settings, VOICE, VfoProcessor, VfoType,
};
use crate::dsp::audio_nr::{AudioNr, Kind as AudioNrKind};
use crate::dsp::chain::VfoChain;
use crate::vfo::front::Conditioning;
use crate::vfo::model::{AmAgcMode, CW_TONE_MAX_HZ, CW_TONE_MIN_HZ, DeemphMode, Mode};

/// Highest bandwidth the Bandwidth field allows (Hz; WFM is 150 kHz).
pub const MAX_BANDWIDTH_HZ: f64 = 500_000.0;

/// Voice settings as a typed struct (the JSON object's keys).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceSettings {
    pub mode: Mode,
    pub bandwidth_hz: f64,
    pub snap_hz: u64,
    pub cw_tone_hz: f64,
    pub am_agc: AmAgcMode,
    /// WFM: decode stereo (0.6.6-b; on by default).
    pub stereo: bool,
    /// WFM: the de-emphasis (0.6.6-b; 50 µs by default).
    pub deemphasis: DeemphMode,
    /// WFM: decode RDS (0.6.7-b; on by default).
    pub rds: bool,
}

/// The RDS log's memory (MB, 1..5; 0.6.7-b). Not a [`VoiceSettings`]
/// field: a change does not rebuild the processor.
pub const RDS_MEMORY: &str = "rds_memory_mb";

/// The FM band scan's settings (0.6.8-b, spec 65.7): not bookmark fields,
/// no rebuild of the processor.
pub const SCAN_BAND: &str = "scan_band";
pub const SCAN_FROM: &str = "scan_from_mhz";
pub const SCAN_TO: &str = "scan_to_mhz";
pub const SCAN_STEP: &str = "scan_step_khz";
pub const SCAN_DWELL: &str = "scan_dwell_s";
pub const SCAN_THRESHOLD: &str = "scan_threshold_db";

/// The scan settings of a VFO's settings.
#[derive(Debug, Clone, PartialEq)]
pub struct ScanSettings {
    pub band: crate::rds::scan::ScanBand,
    pub plan: crate::rds::scan::BandPlan,
    pub dwell_s: f64,
    pub threshold_db: f32,
}

pub fn scan_settings(s: &Settings) -> ScanSettings {
    let num = |k: &str, d: f64, lo: f64, hi: f64| {
        s.get(k).and_then(Value::as_f64).unwrap_or(d).clamp(lo, hi)
    };
    let band = s
        .get(SCAN_BAND)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let custom = (
        num(SCAN_FROM, 64.0, 30.0, 300.0),
        num(SCAN_TO, 108.0, 30.0, 300.0),
        num(SCAN_STEP, 100.0, 10.0, 1000.0),
    );
    ScanSettings {
        band,
        plan: crate::rds::scan::BandPlan::of(band, custom),
        dwell_s: num(SCAN_DWELL, 6.0, 2.0, 20.0),
        threshold_db: num(SCAN_THRESHOLD, 12.0, 6.0, 30.0) as f32,
    }
}

/// The RDS memory of a VFO's settings (MB, 1..5, default 1).
pub fn rds_memory_mb(s: &Settings) -> usize {
    s.get(RDS_MEMORY)
        .and_then(Value::as_f64)
        .map_or(1, |m| m.round().clamp(1.0, 5.0) as usize)
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self::for_mode(Mode::Nfm)
    }
}

impl VoiceSettings {
    /// The defaults of `mode`.
    pub fn for_mode(mode: Mode) -> Self {
        Self {
            mode,
            bandwidth_hz: mode.default_bandwidth(),
            snap_hz: mode.default_snap_hz(),
            cw_tone_hz: crate::dsp::chain::DEFAULT_CW_TONE_HZ,
            am_agc: AmAgcMode::default(),
            stereo: true,
            deemphasis: DeemphMode::default(),
            rds: true,
        }
    }

    /// From a settings object (missing or bad keys = defaults).
    pub fn from_settings(s: &Settings) -> Self {
        let mut out = Self::default();
        if let Some(m) = s
            .get("mode")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
        {
            out = Self::for_mode(m);
        }
        if let Some(bw) = s.get("bandwidth_hz").and_then(Value::as_f64) {
            out.bandwidth_hz = bw;
        }
        if let Some(sn) = s.get("snap_hz").and_then(Value::as_u64) {
            out.snap_hz = sn;
        }
        if let Some(t) = s.get("cw_tone_hz").and_then(Value::as_f64) {
            out.cw_tone_hz = t;
        }
        if let Some(a) = s
            .get("am_agc")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
        {
            out.am_agc = a;
        }
        if let Some(b) = s.get("stereo").and_then(Value::as_bool) {
            out.stereo = b;
        }
        if let Some(b) = s.get("rds").and_then(Value::as_bool) {
            out.rds = b;
        }
        if let Some(d) = s
            .get("deemphasis")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
        {
            out.deemphasis = d;
        }
        out
    }

    /// As a settings object.
    pub fn to_settings(&self) -> Settings {
        match serde_json::to_value(self) {
            Ok(Value::Object(m)) => m,
            _ => Settings::new(),
        }
    }

    /// Clamp into the allowed ranges.
    pub fn clamped(mut self) -> Self {
        self.bandwidth_hz = self
            .bandwidth_hz
            .clamp(self.mode.min_bandwidth(), MAX_BANDWIDTH_HZ);
        self.cw_tone_hz = self.cw_tone_hz.clamp(CW_TONE_MIN_HZ, CW_TONE_MAX_HZ);
        self
    }

    /// The lowest IQ rate these settings decode from (spec 13.6): AM/FM need
    /// the channel (1.25 x bandwidth); SSB/DSB sit beside the dial and are
    /// shifted by bw/2 before `Re()`, so they need 2.2 x bandwidth; CW is
    /// shifted up by the pitch, so it needs 2.2 x (pitch + bw/2).
    pub fn min_baseband_rate(&self) -> f64 {
        match self.mode {
            Mode::Am | Mode::Nfm | Mode::Wfm => 1.25 * self.bandwidth_hz,
            Mode::Dsb | Mode::Usb | Mode::Lsb => 2.2 * self.bandwidth_hz,
            Mode::Cw => 2.2 * (self.cw_tone_hz + self.bandwidth_hz / 2.0),
        }
    }
}

// The notches are the channel front end's (spec 72.2, 0.6.26-b), kept
// under these names for the Voice view.
pub use crate::vfo::front::{
    MAX_NOTCHES, NOTCH_DEFAULT_WIDTH_HZ, NOTCH_MAX_WIDTH_HZ, NOTCH_MIN_WIDTH_HZ, NOTCH_ON, NOTCHES,
    Notch, Notches,
};

/// The host's conditioning for a Voice VFO: as its keys say, without IF
/// NR on WFM (72.7).
fn conditioning(settings: &Settings, mode: Mode) -> Conditioning {
    let mut c = Conditioning::from_settings(settings);
    if mode == Mode::Wfm {
        c.nr = None;
    }
    c
}

/// The modes audio NR is offered on (72.9).
fn speech_modes() -> Vec<Value> {
    [Mode::Am, Mode::Dsb, Mode::Usb, Mode::Lsb, Mode::Nfm]
        .iter()
        .map(|m| json!(m))
        .collect()
}

/// The audio NR a Voice VFO in `mode` runs, as its keys ask (72.9):
/// none on CW and WFM.
fn audio_nr_kind(settings: &Settings, mode: Mode) -> AudioNrKind {
    if matches!(mode, Mode::Cw | Mode::Wfm) {
        AudioNrKind::Off
    } else {
        crate::vfo::front::audio_nr(settings)
    }
}

/// The Voice type.
pub struct VoiceType;

fn options<T: Serialize + Copy>(all: &[T], label: impl Fn(T) -> &'static str) -> Value {
    Value::Array(
        all.iter()
            .map(|m| json!({"value": serde_json::to_value(m).unwrap(), "label": label(*m)}))
            .collect(),
    )
}

impl VfoType for VoiceType {
    fn id(&self) -> &'static str {
        VOICE
    }

    fn schema(&self, settings: &Settings) -> Schema {
        let v = VoiceSettings::from_settings(settings);
        let d = VoiceSettings::for_mode(v.mode);
        let schema = json!({
            "vfo_type": VOICE,
            "fields": [
                {"key": "mode", "label": "Mode", "kind": "choice", "default": "Nfm",
                 "bookmark": true, "options": options(&Mode::ALL, Mode::label),
                 "radio_columns": 3},
                {"key": "bandwidth_hz", "label": "Bandwidth", "kind": "number",
                 "default": d.bandwidth_hz, "min": v.mode.min_bandwidth(),
                 "max": MAX_BANDWIDTH_HZ, "step": v.mode.bandwidth_step(), "unit": "Hz",
                 "bookmark": true},
                {"key": "cw_tone_hz", "label": "CW tone", "kind": "number",
                 "default": d.cw_tone_hz, "min": CW_TONE_MIN_HZ, "max": CW_TONE_MAX_HZ,
                 "step": 10.0, "unit": "Hz", "bookmark": true,
                 "visible_if": {"mode": ["Cw"]}},
                {"key": "am_agc", "label": "AM AGC", "kind": "choice", "default": "Audio",
                 "bookmark": true, "options": options(&AmAgcMode::ALL, AmAgcMode::label),
                 "visible_if": {"mode": ["Am"]}},
                {"key": "stereo", "label": "Stereo", "kind": "bool", "default": true,
                 "bookmark": true, "visible_if": {"mode": ["Wfm"]}},
                {"key": "deemphasis", "label": "De-emphasis", "kind": "choice",
                 "default": "Us50", "bookmark": true,
                 "options": options(&DeemphMode::ALL, DeemphMode::label),
                 "visible_if": {"mode": ["Wfm"]}},
                {"key": "rds", "label": "RDS", "kind": "bool", "default": true,
                 "bookmark": true, "visible_if": {"mode": ["Wfm"]}},
                {"key": RDS_MEMORY, "label": "RDS memory", "kind": "number", "default": 1,
                 "min": 1, "max": 5, "step": 1, "unit": "MB",
                 "visible_if": {"mode": ["Wfm"]}},
                {"key": SCAN_BAND, "label": "Scan band", "kind": "choice", "default": "Europe",
                 "options": options(&crate::rds::scan::ScanBand::ALL, crate::rds::scan::ScanBand::label),
                 "visible_if": {"mode": ["Wfm"]}},
                {"key": SCAN_FROM, "label": "Scan from", "kind": "number", "default": 64.0,
                 "min": 30.0, "max": 300.0, "step": 0.1, "unit": "MHz",
                 "visible_if": {"mode": ["Wfm"], SCAN_BAND: ["Custom"]}},
                {"key": SCAN_TO, "label": "Scan to", "kind": "number", "default": 108.0,
                 "min": 30.0, "max": 300.0, "step": 0.1, "unit": "MHz",
                 "visible_if": {"mode": ["Wfm"], SCAN_BAND: ["Custom"]}},
                {"key": SCAN_STEP, "label": "Scan step", "kind": "number", "default": 100.0,
                 "min": 10.0, "max": 1000.0, "step": 10.0, "unit": "kHz",
                 "visible_if": {"mode": ["Wfm"], SCAN_BAND: ["Custom"]}},
                {"key": SCAN_DWELL, "label": "Scan dwell", "kind": "number", "default": 6,
                 "min": 2, "max": 20, "step": 1, "unit": "s",
                 "visible_if": {"mode": ["Wfm"]}},
                {"key": SCAN_THRESHOLD, "label": "Scan threshold", "kind": "number", "default": 12,
                 "min": 6, "max": 30, "step": 1, "unit": "dB",
                 "visible_if": {"mode": ["Wfm"]}}
            ]
        });
        let mut schema = schema;
        // the host's conditioning (spec 72.2)
        if let Some(f) = schema["fields"].as_array_mut() {
            let not_wfm: Vec<Value> = Mode::ALL
                .iter()
                .filter(|m| **m != Mode::Wfm)
                .map(|m| json!(m))
                .collect();
            for mut field in crate::vfo::front::schema_fields() {
                // no IF NR on WFM: a Pi 3 core would not keep up (72.7)
                if [crate::vfo::front::NR, crate::vfo::front::NR_AMOUNT]
                    .contains(&field["key"].as_str().unwrap_or(""))
                {
                    field["visible_if"]["mode"] = json!(not_wfm);
                }
                f.push(field);
            }
            // audio NR on speech: not CW (RNNoise takes a tone for noise)
            // nor WFM (stereo, broadcast quality) (72.9)
            let mut anr = crate::vfo::front::audio_field();
            anr["visible_if"] = json!({"mode": speech_modes()});
            f.push(anr);
        }
        serde_json::from_value(schema).expect("voice schema is valid")
    }

    fn normalize(&self, settings: &mut Settings, changed: Option<&str>) {
        let mut v = VoiceSettings::from_settings(settings);
        if changed == Some("mode") {
            // A mode change resets bandwidth and snap to the mode defaults.
            let d = VoiceSettings::for_mode(v.mode);
            v.bandwidth_hz = d.bandwidth_hz;
            v.snap_hz = d.snap_hz;
        }
        let keep: Vec<(String, Value)> = settings
            .iter()
            .filter(|(k, _)| !VOICE_KEYS.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        *settings = v.clamped().to_settings();
        // Keys this build does not know are kept (forward compatibility).
        settings.extend(keep);
    }

    fn native_output(&self) -> NativeOutput {
        NativeOutput::Audio
    }

    fn native_channels(&self, settings: &Settings) -> u16 {
        // WFM records stereo, also with Stereo off or while the pilot is
        // lost (L = R): a recording never changes its format (spec 65.1).
        if VoiceSettings::from_settings(settings).mode == Mode::Wfm {
            2
        } else {
            1
        }
    }

    fn native_token(&self) -> &'static str {
        "audio"
    }

    fn min_baseband_rate(&self, settings: &Settings) -> f64 {
        VoiceSettings::from_settings(settings).min_baseband_rate()
    }

    fn bandwidth_hz(&self, settings: &Settings) -> f64 {
        VoiceSettings::from_settings(settings).bandwidth_hz
    }

    fn snap_hz(&self, settings: &Settings) -> u64 {
        VoiceSettings::from_settings(settings).snap_hz
    }

    fn mode_label(&self, settings: &Settings) -> String {
        VoiceSettings::from_settings(settings)
            .mode
            .label()
            .to_string()
    }

    fn summary(&self, settings: &Settings) -> String {
        let v = VoiceSettings::from_settings(settings);
        let mut s = format!(
            "{} {}",
            v.mode.label(),
            super::schema::hz_label(v.bandwidth_hz)
        );
        match v.mode {
            Mode::Cw => s.push_str(&format!(" {}Hz", super::schema::fmt_num(v.cw_tone_hz))),
            Mode::Am => s.push_str(&format!(" {}", v.am_agc.label())),
            Mode::Wfm if v.stereo => s.push_str(" Stereo"),
            _ => {}
        }
        s
    }

    fn build_processor(
        &self,
        settings: &Settings,
        source_rate_hz: f64,
        offset_hz: f64,
    ) -> Box<dyn VfoProcessor> {
        let v = VoiceSettings::from_settings(settings);
        let chain = VfoChain::new_with_tone(
            source_rate_hz,
            offset_hz,
            v.mode,
            v.bandwidth_hz,
            v.am_agc,
            v.cw_tone_hz,
        );
        let mut chain = chain.with_wfm(v.stereo, v.deemphasis).with_rds(v.rds);
        chain.set_conditioning(&conditioning(settings, v.mode));
        Box::new(VoiceProcessor {
            anr: AudioNr::new(audio_nr_kind(settings, v.mode)),
            chain,
            settings: v,
            freq_hz: settings
                .get("_vfo_hz")
                .and_then(Value::as_f64)
                .map_or(0, |f| f.round().max(0.0) as u64),
            rds_every: (source_rate_hz * RDS_REPORT_S) as usize,
            rds_fed: 0,
            rds_last: None,
            rds_out: Vec::new(),
        })
    }
}

/// The Voice processor: the chain and the settings it was built for (a
/// change of only the notches is taken live).
struct VoiceProcessor {
    chain: VfoChain,
    /// Audio NR after the demodulator, when on (72.9).
    anr: Option<AudioNr>,
    settings: VoiceSettings,
    /// The frequency it was built for (Hz; 0 when not told), stamped on
    /// the RDS reports.
    freq_hz: u64,
    /// Input samples between RDS reports, and fed since the last.
    rds_every: usize,
    rds_fed: usize,
    /// What the last report said (an unchanged one is not sent).
    rds_last: Option<crate::rds::RdsInfo>,
    rds_out: Vec<DataItem>,
}

/// Seconds between RDS reports.
const RDS_REPORT_S: f64 = 0.5;

impl VfoProcessor for VoiceProcessor {
    fn process(&mut self, wideband: &[Complex32]) -> Vec<f32> {
        let mut audio = self.chain.process(wideband);
        if let Some(nr) = &mut self.anr
            && !self.chain.stereo()
        {
            nr.process(&mut audio);
        }
        self.rds_fed += wideband.len();
        if self.rds_fed >= self.rds_every {
            self.rds_fed = 0;
            let stereo = self.chain.pilot().is_some_and(|p| p.locked);
            if let Some(mut r) = self.chain.rds_report() {
                r.stereo = stereo;
                r.freq_hz = self.freq_hz;
                if !r.events.is_empty() || self.rds_last.as_ref() != Some(&r.info) {
                    self.rds_last = Some(r.info.clone());
                    self.rds_out.push(DataItem::Rds(Box::new(r)));
                }
            }
        }
        audio
    }

    fn take_data(&mut self) -> Vec<DataItem> {
        std::mem::take(&mut self.rds_out)
    }

    fn stereo(&self) -> bool {
        self.chain.stereo()
    }

    fn channel_iq(&self) -> (&[Complex32], f64) {
        (self.chain.last_channel(), self.chain.if_rate())
    }

    fn channel_center_offset(&self) -> f64 {
        self.chain.channel_center_offset()
    }

    fn meters(&self) -> ProcessorMeters {
        VfoProcessor::meters(&self.chain)
    }

    fn update_settings(&mut self, settings: &Settings) -> bool {
        if VoiceSettings::from_settings(settings) != self.settings {
            return false;
        }
        self.chain
            .set_conditioning(&conditioning(settings, self.settings.mode));
        // a stage already on keeps its state
        let kind = audio_nr_kind(settings, self.settings.mode);
        if self.anr.as_ref().map(AudioNr::kind) != Some(kind) {
            self.anr = AudioNr::new(kind);
        }
        true
    }
}

/// The keys Voice owns.
const VOICE_KEYS: [&str; 8] = [
    "mode",
    "bandwidth_hz",
    "snap_hz",
    "cw_tone_hz",
    "am_agc",
    "stereo",
    "deemphasis",
    "rds",
];

impl VfoProcessor for VfoChain {
    fn process(&mut self, wideband: &[Complex32]) -> Vec<f32> {
        VfoChain::process(self, wideband)
    }

    fn stereo(&self) -> bool {
        VfoChain::stereo(self)
    }

    fn channel_iq(&self) -> (&[Complex32], f64) {
        (self.last_channel(), self.if_rate())
    }

    fn channel_center_offset(&self) -> f64 {
        self.channel_center_offset()
    }

    fn meters(&self) -> ProcessorMeters {
        ProcessorMeters {
            level_db: self.level_db(),
            agc_gain_db: self.agc_gain_db(),
            decoder: None,
            pilot: self.pilot(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_through_json() {
        let v = VoiceSettings {
            mode: Mode::Usb,
            bandwidth_hz: 2700.0,
            snap_hz: 100,
            cw_tone_hz: 700.0,
            am_agc: AmAgcMode::Carrier,
            stereo: false,
            deemphasis: DeemphMode::Us75,
            rds: false,
        };
        let s = v.to_settings();
        assert_eq!(s["mode"], "Usb");
        assert_eq!(s["am_agc"], "Carrier");
        assert_eq!(s["deemphasis"], "Us75");
        assert_eq!(VoiceSettings::from_settings(&s), v);
    }

    #[test]
    fn normalize_resets_on_mode_change_and_clamps() {
        let t = VoiceType;
        let mut s = VoiceSettings::for_mode(Mode::Usb).to_settings();
        s.insert("mode".into(), json!("Am"));
        t.normalize(&mut s, Some("mode"));
        assert_eq!(s["bandwidth_hz"], 10_000.0);
        assert_eq!(s["snap_hz"], 1_000);
        s.insert("cw_tone_hz".into(), json!(9999.0));
        s.insert("bandwidth_hz".into(), json!(1.0));
        t.normalize(&mut s, None);
        assert_eq!(s["cw_tone_hz"], CW_TONE_MAX_HZ);
        assert_eq!(s["bandwidth_hz"], Mode::Am.min_bandwidth());
    }

    #[test]
    fn normalize_fills_missing_keys_and_keeps_unknown_ones() {
        let mut s = Settings::new();
        s.insert("mode".into(), json!("Cw"));
        s.insert("future_key".into(), json!(true));
        VoiceType.normalize(&mut s, None);
        assert_eq!(s["bandwidth_hz"], 200.0);
        assert_eq!(s["future_key"], true);
    }

    #[test]
    fn schema_shows_cw_tone_only_in_cw_and_am_agc_only_in_am() {
        let t = VoiceType;
        let keys = |m: Mode| -> Vec<String> {
            let s = VoiceSettings::for_mode(m).to_settings();
            t.schema(&s)
                .visible_fields(&s, false)
                .iter()
                .map(|f| f.key.clone())
                .collect()
        };
        assert_eq!(
            keys(Mode::Usb),
            ["mode", "bandwidth_hz", "nb", "nr", "anr"],
            "the step is the VFO's Step row; NB, NR and audio NR are the front end's"
        );
        // their levels only while on
        let mut on = VoiceSettings::for_mode(Mode::Usb).to_settings();
        on.insert("nb".into(), json!(true));
        on.insert("nr".into(), json!(true));
        let shown: Vec<String> = t
            .schema(&on)
            .visible_fields(&on, false)
            .iter()
            .map(|f| f.key.clone())
            .collect();
        assert_eq!(
            shown,
            [
                "mode",
                "bandwidth_hz",
                "nb",
                "nb_level",
                "nr",
                "nr_amount",
                "anr"
            ]
        );
        on.insert("mode".into(), json!("Wfm"));
        let wfm: Vec<String> = t
            .schema(&on)
            .visible_fields(&on, false)
            .iter()
            .map(|f| f.key.clone())
            .collect();
        assert!(
            wfm.contains(&"nb".to_string()) && !wfm.contains(&"nr".to_string()),
            "no NR on WFM: {wfm:?}"
        );
        assert_eq!(conditioning(&on, Mode::Wfm).nr, None);
        assert!(conditioning(&on, Mode::Usb).nr.is_some());
        assert!(!wfm.contains(&"anr".to_string()), "no audio NR on WFM");
        assert!(!keys(Mode::Cw).contains(&"anr".to_string()), "nor on CW");
        for m in [Mode::Am, Mode::Dsb, Mode::Lsb, Mode::Nfm] {
            assert!(keys(m).contains(&"anr".to_string()), "{m:?}");
        }
        on.insert("anr".into(), json!("RNNoise"));
        assert_eq!(audio_nr_kind(&on, Mode::Usb), AudioNrKind::RnNoise);
        assert_eq!(audio_nr_kind(&on, Mode::Cw), AudioNrKind::Off);
        assert_eq!(audio_nr_kind(&on, Mode::Wfm), AudioNrKind::Off);
        on.insert("anr".into(), json!("NR2"));
        assert_eq!(audio_nr_kind(&on, Mode::Lsb), AudioNrKind::Nr2);
        on.insert("anr".into(), json!("RNNoise"));
        assert!(keys(Mode::Cw).contains(&"cw_tone_hz".to_string()));
        assert!(keys(Mode::Am).contains(&"am_agc".to_string()));
        let s = VoiceSettings::for_mode(Mode::Cw).to_settings();
        let bw = t.schema(&s);
        let bw = bw.field("bandwidth_hz").unwrap();
        assert_eq!(
            bw.step(&json!(200.0), -1),
            json!(100.0),
            "CW steps by 100 Hz"
        );
    }

    #[test]
    fn bookmark_part_excludes_snap() {
        let s = VoiceSettings::for_mode(Mode::Usb).to_settings();
        let part = VoiceType.schema(&s).bookmark_part(&s);
        assert!(part.contains_key("mode") && part.contains_key("cw_tone_hz"));
        assert!(!part.contains_key("snap_hz"));
    }

    #[test]
    fn min_baseband_rate_per_mode() {
        let r = |m: Mode| VoiceSettings::for_mode(m).min_baseband_rate();
        assert_eq!(r(Mode::Am), 12_500.0);
        assert_eq!(r(Mode::Usb), 2.2 * 2_800.0);
        assert_eq!(r(Mode::Cw), 2.2 * (800.0 + 100.0));
    }

    #[test]
    fn summary_and_mode_label() {
        let mut v = VoiceSettings::for_mode(Mode::Cw);
        v.cw_tone_hz = 650.0;
        assert_eq!(VoiceType.summary(&v.to_settings()), "CW 200 Hz 650Hz");
        assert_eq!(VoiceType.mode_label(&v.to_settings()), "CW");
    }

    #[test]
    fn the_registry_processor_sounds_exactly_like_the_chain() {
        // 0.2-2 review: the type seam must not change the audio.
        let sr = 250_000.0;
        let iq: Vec<Complex32> = (0..50_000)
            .map(|n| {
                let p = std::f64::consts::TAU * 31_000.0 * n as f64 / sr;
                Complex32::new(p.cos() as f32, p.sin() as f32) * 0.3
            })
            .collect();
        for mode in Mode::ALL {
            let v = VoiceSettings::for_mode(mode);
            let mut p = VoiceType.build_processor(&v.to_settings(), sr, 30_000.0);
            let mut c = VfoChain::new_with_tone(
                sr,
                30_000.0,
                v.mode,
                v.bandwidth_hz,
                v.am_agc,
                v.cw_tone_hz,
            )
            .with_wfm(v.stereo, v.deemphasis);
            assert_eq!(p.stereo(), mode == Mode::Wfm, "WFM is stereo by default");
            let (a, b): (Vec<f32>, Vec<f32>) = iq
                .chunks(1250)
                .map(|blk| (p.process(blk), c.process(blk)))
                .fold((vec![], vec![]), |(mut x, mut y), (pa, cb)| {
                    x.extend(pa);
                    y.extend(cb);
                    (x, y)
                });
            assert!(!a.is_empty(), "{mode:?} produced audio");
            assert_eq!(a, b, "{mode:?} identical");
        }
    }

    #[test]
    fn a_notch_takes_a_tone_out_live_and_a_mode_change_rebuilds() {
        // USB, a carrier 1 kHz above the dial: a 1 kHz tone.
        let sr = 250_000.0;
        let v = VoiceSettings::for_mode(Mode::Usb);
        let mut s = v.to_settings();
        let mut p = VoiceType.build_processor(&s, sr, 0.0);
        let mut n = 0usize;
        let mut level = |p: &mut Box<dyn VfoProcessor>| {
            let iq: Vec<Complex32> = (n..n + 125_000)
                .map(|i| {
                    let ph = std::f64::consts::TAU * 1_000.0 * i as f64 / sr;
                    Complex32::new(ph.cos() as f32, ph.sin() as f32) * 0.01
                })
                .collect();
            n += 125_000;
            let a: Vec<f32> = iq.chunks(1250).flat_map(|b| p.process(b)).collect();
            let tail = &a[a.len() / 2..];
            (tail.iter().map(|x| x * x).sum::<f32>() / tail.len() as f32).sqrt()
        };
        let open = level(&mut p);
        Notches {
            on: true,
            list: vec![Notch {
                offset_hz: 1_000.0,
                width_hz: 100.0,
            }],
        }
        .write(&mut s);
        assert!(p.update_settings(&s), "notches only: taken live");
        let notched = level(&mut p);
        assert!(
            notched < open * 0.05,
            "the tone is gone: {open} -> {notched}"
        );
        s.insert(NOTCH_ON.into(), json!(false));
        assert!(p.update_settings(&s));
        let again = level(&mut p);
        assert!(again > open * 0.5, "switched off: {again}");
        // the blanker and NR are taken live too; a clean tone stays
        s.insert(crate::vfo::front::NB.into(), json!(true));
        s.insert(crate::vfo::front::NR.into(), json!(true));
        assert!(p.update_settings(&s), "NB and NR: taken live");
        let cleaned = level(&mut p);
        assert!(
            cleaned > open * 0.5,
            "the tone through NB and NR: {open} -> {cleaned}"
        );
        s.insert(crate::vfo::front::NR_AMOUNT.into(), json!(150.0));
        assert!(p.update_settings(&s));
        // audio NR live as well: the block's length is kept
        s.insert(crate::vfo::front::ANR.into(), json!("RNNoise"));
        assert!(p.update_settings(&s), "audio NR: taken live");
        let band = vec![Complex32::new(0.01, 0.0); 4_000];
        let plain = p.process(&band).len();
        assert!(plain > 0);
        assert_eq!(p.process(&band).len(), plain);
        for kind in ["OMLSA", "NR2"] {
            s.insert(crate::vfo::front::ANR.into(), json!(kind));
            assert!(p.update_settings(&s), "{kind}: taken live");
            assert_eq!(p.process(&band).len(), plain);
        }
        s.insert(crate::vfo::front::ANR.into(), json!("Off"));
        assert!(p.update_settings(&s));
        s.insert("mode".into(), json!("Lsb"));
        assert!(!p.update_settings(&s), "another mode: rebuilt");
    }

    #[test]
    fn a_notch_on_one_side_of_an_am_carrier_removes_the_whistle() {
        // AM: a carrier on the dial and a second, weaker carrier 1.2 kHz
        // above it (a 1.2 kHz whistle in the audio). A notch there removes
        // the whistle; one 1.2 kHz below would not.
        let sr = 250_000.0;
        let audio_at = |notch: Option<f64>| {
            let v = VoiceSettings::for_mode(Mode::Am);
            let mut s = v.to_settings();
            if let Some(off) = notch {
                Notches {
                    on: true,
                    list: vec![Notch {
                        offset_hz: off,
                        width_hz: 100.0,
                    }],
                }
                .write(&mut s);
            }
            let mut p = VoiceType.build_processor(&s, sr, 20_000.0);
            let iq: Vec<Complex32> = (0..250_000)
                .map(|i| {
                    let t = i as f64 / sr;
                    let c =
                        Complex32::from_polar(0.1, (std::f64::consts::TAU * 20_000.0 * t) as f32);
                    let w =
                        Complex32::from_polar(0.02, (std::f64::consts::TAU * 21_200.0 * t) as f32);
                    c + w
                })
                .collect();
            let a: Vec<f32> = iq.chunks(1250).flat_map(|b| p.process(b)).collect();
            let tail = &a[a.len() / 2..];
            let m = tail.iter().sum::<f32>() / tail.len() as f32;
            (tail.iter().map(|x| (x - m).powi(2)).sum::<f32>() / tail.len() as f32).sqrt()
        };
        let open = audio_at(None);
        let above = audio_at(Some(1_200.0));
        let below = audio_at(Some(-1_200.0));
        assert!(above < open * 0.05, "whistle gone: {open} -> {above}");
        assert!(below > open * 0.5, "the other side: {open} -> {below}");
    }

    #[test]
    fn notch_settings_round_trip_and_are_cleaned() {
        let mut s = Settings::new();
        assert_eq!(Notches::from_settings(&s), Notches::default());
        s.insert(
            NOTCHES.into(),
            json!([{"offset_hz": 2000.0, "width_hz": 5.0}, {"offset_hz": -500.0, "width_hz": 9000.0}]),
        );
        s.insert(NOTCH_ON.into(), json!(true));
        let n = Notches::from_settings(&s);
        assert!(n.on);
        assert_eq!(n.list[0].offset_hz, -500.0, "sorted");
        assert_eq!(n.list[0].width_hz, NOTCH_MAX_WIDTH_HZ);
        assert_eq!(n.list[1].width_hz, NOTCH_MIN_WIDTH_HZ);
        let mut back = Settings::new();
        n.write(&mut back);
        assert_eq!(Notches::from_settings(&back), n);
        Notches::default().write(&mut back);
        assert!(back.is_empty(), "nothing left behind");
    }

    #[test]
    fn the_voice_processor_feeds_the_view() {
        let sr = 250_000.0;
        let v = VoiceSettings::for_mode(Mode::Usb);
        let mut p = VoiceType.build_processor(&v.to_settings(), sr, 10_000.0);
        assert_eq!(
            p.channel_center_offset(),
            1_400.0,
            "USB: bw/2 above the dial"
        );
        let iq: Vec<Complex32> = (0..25_000)
            .map(|n| {
                let ph = std::f64::consts::TAU * 11_000.0 * n as f64 / sr;
                Complex32::new(ph.cos() as f32, ph.sin() as f32) * 0.1
            })
            .collect();
        for blk in iq.chunks(1250) {
            p.process(blk);
        }
        let (ch, rate) = p.channel_iq();
        assert!(!ch.is_empty());
        assert!((24_000.0..48_000.0).contains(&rate), "the IF rate: {rate}");
        let m = p.meters();
        assert!(m.level_db > -40.0 && m.level_db < 0.0, "{}", m.level_db);
        assert!(m.agc_gain_db.is_some(), "SSB has an AGC");
    }
}
