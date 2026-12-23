//! The `WSJT` VFO type (spec 71): FT8, FT4 and WSPR. *At the VFO* decodes
//! one channel, the VFO's frequency as the dial of the first ticked mode;
//! *In span* every known dial of the ticked modes inside the span, side by
//! side (`crate::wsjt::dials::pick`), at most 64. The processor picks them
//! itself (the dial table is built in, the user's own dials are a setting),
//! cuts the slots on UTC (`VfoProcessor::mark`: the wall clock live, the
//! recording's time in playback) and hands them to the program's decode
//! worker; what comes back goes to the UI as `DataItem::WsjtDone`, written
//! to the day file by `crate::wsjt::service`. No audio.

use std::time::Duration;

use num_complex::Complex32;
use serde_json::{Value, json};

use super::{
    DataItem, DecoderMeter, NativeOutput, ProcessorMeters, Schema, Settings, VfoProcessor, VfoType,
    WSJT,
};
use crate::vfo::front::{self, BandBlanker, Conditioning};
use crate::wsjt::dials::{self, Dial, Picked, Region, Sub};
use crate::wsjt::rx::Receiver;
use crate::wsjt::worker::{self, Job, Pref};

pub use super::dsc::{MESSAGE_DIR, message_dir};

/// The mode boxes' keys, in [`Sub::ALL`]'s order; FT8, FT4 and WSPR are
/// ticked by default, the later modes (71.20) not.
pub const MODE_KEYS: [(&str, Sub); 10] = [
    ("ft8", Sub::Ft8),
    ("ft4", Sub::Ft4),
    ("wspr", Sub::Wspr),
    ("fst4", Sub::Fst4),
    ("fst4w", Sub::Fst4w),
    ("jt9", Sub::Jt9),
    ("jt65", Sub::Jt65),
    ("q65a30", Sub::Q65a30),
    ("q65a60", Sub::Q65a60),
    ("msk144", Sub::Msk144),
];

/// Whether a mode's box is ticked when not set.
fn ticked_by_default(s: Sub) -> bool {
    matches!(s, Sub::Ft8 | Sub::Ft4 | Sub::Wspr)
}
/// `vfo` (At the VFO) or `span` (In span).
pub const CHANNELS: &str = "channels";
pub const AT_VFO: &str = "vfo";
pub const IN_SPAN: &str = "span";
pub const SPAN_KHZ: &str = "span_khz";
pub const DEFAULT_SPAN_KHZ: f64 = 1000.0;
const MIN_SPAN_KHZ: f64 = 10.0;
const MAX_SPAN_KHZ: f64 = 20_000.0;
/// `R1`, `R2`, `R3`: whose built-in dials.
pub const REGION: &str = "region";
/// `Auto`, `Fast`, `Normal`, `Deep`.
pub const DEPTH: &str = "depth";
/// The user's own dials: `FT8 14074, WSPR 10138.7` (kHz).
pub const DIALS: &str = "dials";
const DIALS_MAX: usize = 400;
/// Wait at the end for slots still being decoded (a file's last).
const FINISH_WAIT: Duration = Duration::from_secs(3);
/// How often the status goes out (s).
pub const STATUS_EVERY_S: f64 = 0.5;

/// The ticked modes.
pub fn modes(settings: &Settings) -> Vec<Sub> {
    MODE_KEYS
        .iter()
        .filter(|(k, s)| {
            settings
                .get(*k)
                .and_then(Value::as_bool)
                .unwrap_or(ticked_by_default(*s))
        })
        .map(|&(_, s)| s)
        .collect()
}

/// Whether the VFO decodes its span (not only the VFO's frequency).
pub fn in_span(settings: &Settings) -> bool {
    settings.get(CHANNELS).and_then(Value::as_str) != Some(AT_VFO)
}

pub fn span_khz(settings: &Settings) -> f64 {
    settings
        .get(SPAN_KHZ)
        .and_then(Value::as_f64)
        .unwrap_or(DEFAULT_SPAN_KHZ)
        .clamp(MIN_SPAN_KHZ, MAX_SPAN_KHZ)
}

pub fn region(settings: &Settings) -> Region {
    match settings.get(REGION).and_then(Value::as_str) {
        Some("R2") => Region::R2,
        Some("R3") => Region::R3,
        _ => Region::R1,
    }
}

pub fn depth(settings: &Settings) -> Pref {
    settings
        .get(DEPTH)
        .and_then(Value::as_str)
        .and_then(Pref::parse)
        .unwrap_or_default()
}

/// The user's dials as written (`FT8 14074`), unreadable ones included.
pub fn user_dials(settings: &Settings) -> Vec<String> {
    settings
        .get(DIALS)
        .and_then(Value::as_str)
        .unwrap_or("")
        .split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// What a VFO at `vfo_hz` decodes from IQ at `rate` centred at
/// `center_hz`.
pub fn picked(settings: &Settings, vfo_hz: f64, center_hz: f64, rate: f64) -> Picked {
    let subs = modes(settings);
    if in_span(settings) {
        let all = dials::all(region(settings), &user_dials(settings));
        dials::pick(&all, &subs, vfo_hz, span_khz(settings), center_hz, rate)
    } else {
        dials::at_vfo(vfo_hz, &subs, center_hz, rate)
    }
}

/// The WSJT type.
pub struct WsjtType;

impl VfoType for WsjtType {
    fn id(&self) -> &'static str {
        WSJT
    }

    fn schema(&self, _: &Settings) -> Schema {
        let regions: Vec<Value> = ["R1", "R2", "R3"]
            .iter()
            .map(|r| json!({"value": r, "label": format!("IARU {}", &r[1..])}))
            .collect();
        let depths: Vec<Value> = Pref::ALL
            .iter()
            .map(|p| json!({"value": p.name(), "label": p.name()}))
            .collect();
        let mut schema = json!({
            "vfo_type": WSJT,
            "fields": [
                {"key": "ft8", "label": "FT8", "kind": "bool", "default": true, "bookmark": true},
                {"key": "ft4", "label": "FT4", "kind": "bool", "default": true, "bookmark": true},
                {"key": "wspr", "label": "WSPR", "kind": "bool", "default": true, "bookmark": true},
                {"key": "fst4", "label": "FST4-60", "kind": "bool", "default": false, "bookmark": true},
                {"key": "fst4w", "label": "FST4W-120", "kind": "bool", "default": false, "bookmark": true},
                {"key": "jt9", "label": "JT9", "kind": "bool", "default": false, "bookmark": true},
                {"key": "jt65", "label": "JT65", "kind": "bool", "default": false, "bookmark": true},
                {"key": "q65a30", "label": "Q65-30A", "kind": "bool", "default": false, "bookmark": true},
                {"key": "q65a60", "label": "Q65-60A", "kind": "bool", "default": false, "bookmark": true},
                {"key": "msk144", "label": "MSK144", "kind": "bool", "default": false, "bookmark": true},
                {"key": CHANNELS, "label": "Channels", "kind": "choice", "default": IN_SPAN,
                 "bookmark": true, "options": [
                    {"value": AT_VFO, "label": "At the VFO"},
                    {"value": IN_SPAN, "label": "In span"}]},
                {"key": SPAN_KHZ, "label": "Span", "kind": "number", "default": DEFAULT_SPAN_KHZ,
                 "min": MIN_SPAN_KHZ, "max": MAX_SPAN_KHZ, "step": 10.0, "unit": "kHz",
                 "bookmark": true, "visible_if": {CHANNELS: [IN_SPAN]}},
                {"key": REGION, "label": "Region", "kind": "choice", "default": "R1",
                 "options": regions, "visible_if": {CHANNELS: [IN_SPAN]}},
                {"key": DIALS, "label": "Own dials", "kind": "text", "default": "",
                 "max_len": DIALS_MAX, "visible_if": {CHANNELS: [IN_SPAN]}},
                {"key": DEPTH, "label": "Depth", "kind": "choice", "default": "Auto",
                 "options": depths},
                {"key": MESSAGE_DIR, "label": "Messages", "kind": "path", "default": ""}
            ]
        });
        schema["fields"] =
            front::with_fields(schema["fields"].as_array().cloned().unwrap_or_default());
        serde_json::from_value(schema).expect("wsjt schema is valid")
    }

    fn normalize(&self, settings: &mut Settings, _: Option<&str>) {
        let d = self.defaults();
        for (k, v) in d {
            let keep = match (settings.get(&k), &v) {
                (Some(Value::Bool(_)), Value::Bool(_)) => true,
                (Some(Value::String(_)), Value::String(_)) => true,
                (Some(x), Value::Number(_)) => x.is_number(),
                _ => false,
            };
            if !keep {
                settings.insert(k, v);
            }
        }
        if !matches!(
            settings.get(CHANNELS).and_then(Value::as_str),
            Some(AT_VFO | IN_SPAN)
        ) {
            settings.insert(CHANNELS.into(), json!(IN_SPAN));
        }
        if !matches!(
            settings.get(REGION).and_then(Value::as_str),
            Some("R1" | "R2" | "R3")
        ) {
            settings.insert(REGION.into(), json!("R1"));
        }
        let depth = depth(settings);
        settings.insert(DEPTH.into(), json!(depth.name()));
        let span = span_khz(settings);
        settings.insert(SPAN_KHZ.into(), json!(span));
        let dials: String = user_dials(settings)
            .join(", ")
            .chars()
            .take(DIALS_MAX)
            .collect();
        settings.insert(DIALS.into(), json!(dials));
    }

    fn native_output(&self) -> NativeOutput {
        NativeOutput::Data
    }

    fn native_always_on(&self) -> bool {
        true
    }

    fn dsp_settings(&self, settings: &Settings) -> Settings {
        let mut s = Settings::new();
        for k in MODE_KEYS
            .iter()
            .map(|m| m.0)
            .chain([CHANNELS, SPAN_KHZ, REGION, DIALS, DEPTH])
        {
            if let Some(v) = settings.get(k) {
                s.insert(k.into(), v.clone());
            }
        }
        s.extend(front::keys_of(settings));
        s
    }

    fn native_token(&self) -> &'static str {
        "wsjt"
    }

    fn min_baseband_rate(&self, settings: &Settings) -> f64 {
        if in_span(settings) {
            // the receiver uses 90 % of the band
            span_khz(settings) * 1000.0 / 0.9
        } else {
            // the channel beside the band's center, at 15 kHz or more
            48_000.0
        }
    }

    fn bandwidth_hz(&self, settings: &Settings) -> f64 {
        if in_span(settings) {
            span_khz(settings) * 1000.0
        } else {
            dials::AUDIO_HI_HZ
        }
    }

    fn snap_hz(&self, settings: &Settings) -> u64 {
        // WSPR's dials are on 100 Hz (14095.6)
        if in_span(settings) { 1000 } else { 100 }
    }

    fn mode_label(&self, _: &Settings) -> String {
        WSJT.to_string()
    }

    fn summary(&self, settings: &Settings) -> String {
        let m: Vec<&str> = modes(settings).iter().map(|s| s.name()).collect();
        let m = if m.is_empty() {
            "-".to_string()
        } else {
            m.join("+")
        };
        if in_span(settings) {
            format!("WSJT {m} {:.0} kHz", span_khz(settings))
        } else {
            format!("WSJT {m}")
        }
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
        let p = picked(settings, vfo, center, source_rate_hz);
        let mut p = WsjtProcessor::new(
            source_rate_hz,
            center,
            p,
            depth(settings),
            modes(settings),
            self.dsp_settings(settings),
        );
        p.blanker
            .set_conditioning(&Conditioning::for_decoder(settings));
        Box::new(p)
    }
}

/// The WSJT DSP: the band receiver over the chosen dials; the slots go to
/// the program's worker under this processor's owner id.
pub struct WsjtProcessor {
    rx: Option<Receiver>,
    /// The noise blanker on the whole band, before the receiver (72.12).
    blanker: BandBlanker,
    owner: u64,
    picked: Picked,
    depth: Pref,
    subs: Vec<Sub>,
    /// The settings it was built from (`dsp_settings`): a change of only
    /// the depth is taken without a rebuild.
    built: Settings,
    rate: f64,
    fed: u64,
    next_status: u64,
    levels: Vec<(Dial, f32)>,
    found: Vec<DataItem>,
}

impl WsjtProcessor {
    pub fn new(
        rate: f64,
        center_hz: f64,
        picked: Picked,
        depth: Pref,
        subs: Vec<Sub>,
        built: Settings,
    ) -> Self {
        let rx = (!picked.chans.is_empty()).then(|| Receiver::new(rate, center_hz, &picked.chans));
        Self {
            rx,
            blanker: BandBlanker::new(rate),
            owner: worker::new_owner(),
            picked,
            depth,
            subs,
            built,
            rate,
            fed: 0,
            next_status: 0,
            levels: Vec::new(),
            found: Vec::new(),
        }
    }

    /// The channels decoded.
    pub fn dials(&self) -> Vec<Dial> {
        self.rx.as_ref().map(Receiver::dials).unwrap_or_default()
    }

    fn collect(&mut self) {
        for d in worker::shared().take_for(self.owner) {
            self.found.push(DataItem::WsjtDone(Box::new(d)));
        }
    }

    fn status(&self) -> crate::wsjt::Status {
        let w = worker::shared();
        crate::wsjt::Status {
            channels: self.levels.clone(),
            on_center: self.picked.on_center.clone(),
            over: self.picked.total - self.picked.chans.len(),
            pending: w.pending(self.owner),
            dropped: w.dropped(),
            threads: w.threads(),
            depth: self
                .subs
                .iter()
                .map(|&s| {
                    let d = match self.depth {
                        Pref::Auto => format!("{:?}", w.auto_depth(s)),
                        p => p.name().to_string(),
                    };
                    (s, d)
                })
                .collect(),
        }
    }
}

impl VfoProcessor for WsjtProcessor {
    fn process(&mut self, wideband: &[Complex32]) -> Vec<f32> {
        if let Some(rx) = self.rx.as_mut() {
            rx.process(self.blanker.process(wideband));
            let w = worker::shared();
            for slot in rx.take() {
                w.submit(Job {
                    owner: self.owner,
                    slot,
                    depth: self.depth,
                });
            }
        }
        self.fed += wideband.len() as u64;
        self.collect();
        if self.fed >= self.next_status {
            self.next_status = self.fed + (STATUS_EVERY_S * self.rate) as u64;
            if let Some(rx) = self.rx.as_mut() {
                self.levels = rx.levels();
            }
            self.found
                .push(DataItem::WsjtStatus(Box::new(self.status())));
        }
        Vec::new()
    }

    fn mark(&mut self, utc: f64, gap: bool) {
        if let Some(rx) = self.rx.as_mut() {
            // a short hole is filled with silence, a longer one drops the
            // open slots (a 2 min WSPR slot outlives an overflow)
            if gap {
                rx.gap_at(utc);
            }
            rx.set_time(utc);
        }
    }

    fn update_settings(&mut self, settings: &Settings) -> bool {
        let mut a = front::without_keys(WsjtType.dsp_settings(settings));
        let mut b = front::without_keys(self.built.clone());
        a.remove(DEPTH);
        b.remove(DEPTH);
        if a != b {
            return false;
        }
        self.blanker
            .set_conditioning(&Conditioning::for_decoder(settings));
        self.depth = depth(settings);
        self.built = WsjtType.dsp_settings(settings);
        true
    }

    fn meters(&self) -> ProcessorMeters {
        let level = self.levels.iter().map(|c| c.1).fold(-200.0f32, f32::max);
        ProcessorMeters {
            pilot: None,
            level_db: level,
            agc_gain_db: None,
            decoder: Some(DecoderMeter {
                level: ((level + 100.0) / 80.0).clamp(0.0, 1.0),
                decoding: worker::shared().pending(self.owner) > 0,
            }),
        }
    }

    fn take_data(&mut self) -> Vec<DataItem> {
        std::mem::take(&mut self.found)
    }

    fn finish(&mut self) {
        worker::shared().wait_for(self.owner, FINISH_WAIT);
        self.collect();
    }
}

impl Drop for WsjtProcessor {
    fn drop(&mut self) {
        worker::shared().forget(self.owner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wsjt::rx::tests::{audio, band};
    use crate::wsjt::worker::Done;

    fn settings(t: &WsjtType, pairs: &[(&str, Value)]) -> Settings {
        let mut s = t.defaults();
        for (k, v) in pairs {
            s.insert((*k).into(), v.clone());
        }
        t.normalize(&mut s, None);
        s
    }

    #[test]
    fn defaults_tick_every_mode_in_the_span() {
        let t = WsjtType;
        let s = settings(&t, &[]);
        assert_eq!(
            modes(&s),
            [Sub::Ft8, Sub::Ft4, Sub::Wspr],
            "the later modes are not ticked"
        );
        let s2 = settings(&t, &[("jt9", json!(true)), ("msk144", json!(true))]);
        assert_eq!(
            modes(&s2),
            [Sub::Ft8, Sub::Ft4, Sub::Wspr, Sub::Jt9, Sub::Msk144]
        );
        assert!(in_span(&s));
        assert_eq!(depth(&s), Pref::Auto);
        assert_eq!(t.summary(&s), "WSJT FT8+FT4+WSPR 1000 kHz");
        let s = settings(&t, &[("ft4", json!(false)), (CHANNELS, json!(AT_VFO))]);
        assert_eq!(t.summary(&s), "WSJT FT8+WSPR");
        assert_eq!(t.snap_hz(&s), 100);
    }

    #[test]
    fn normalize_repairs_and_tidies() {
        let t = WsjtType;
        let s = settings(
            &t,
            &[
                (CHANNELS, json!("everything")),
                (REGION, json!("R9")),
                (DEPTH, json!("deep")),
                (SPAN_KHZ, json!(1.0)),
                ("ft8", json!("yes")),
                (DIALS, json!(" FT8 7080 ;wspr 10138.7,, ")),
            ],
        );
        assert_eq!(s[CHANNELS], json!(IN_SPAN));
        assert_eq!(s[REGION], json!("R1"));
        assert_eq!(s[DEPTH], json!("Deep"));
        assert_eq!(s[SPAN_KHZ], json!(MIN_SPAN_KHZ));
        assert_eq!(s["ft8"], json!(true));
        assert_eq!(s[DIALS], json!("FT8 7080, wspr 10138.7"));
        assert_eq!(t.schema(&s).validate(&s), Ok(()));
    }

    #[test]
    fn the_span_picks_the_dials_of_the_ticked_modes_and_the_users() {
        let t = WsjtType;
        let s = settings(&t, &[("ft4", json!(false)), (DIALS, json!("FT8 14090"))]);
        let p = picked(&s, 14_100_000.0, 14_150_000.0, 250_000.0);
        let names: Vec<String> = p.chans.iter().map(Dial::name).collect();
        assert_eq!(names, ["FT8 14074", "FT8 14090", "WSPR 14095.6"]);
        let s = settings(&t, &[(CHANNELS, json!(AT_VFO)), ("ft8", json!(false))]);
        let p = picked(&s, 14_080_000.0, 14_150_000.0, 250_000.0);
        assert_eq!(
            p.chans.iter().map(Dial::name).collect::<Vec<_>>(),
            ["FT4 14080"]
        );
    }

    #[test]
    fn only_the_depth_is_taken_live() {
        let t = WsjtType;
        let s = settings(&t, &[(CHANNELS, json!(AT_VFO))]);
        let mut p = WsjtProcessor::new(
            48_000.0,
            14_000_000.0,
            Picked::default(),
            Pref::Auto,
            modes(&s),
            t.dsp_settings(&s),
        );
        let mut s2 = s.clone();
        s2.insert(DEPTH.into(), json!("Fast"));
        s2.insert(MESSAGE_DIR.into(), json!("/elsewhere"));
        assert!(p.update_settings(&s2));
        assert_eq!(p.depth, Pref::Fast);
        s2.insert("wspr".into(), json!(false));
        assert!(!p.update_settings(&s2), "a mode rebuilds");
    }

    #[test]
    fn the_processor_decodes_on_the_clock_it_is_given() {
        let t = WsjtType;
        let fs = 48_000.0;
        let center = 14_085_000.0;
        let mut s = settings(
            &t,
            &[
                ("ft4", json!(false)),
                ("wspr", json!(false)),
                (SPAN_KHZ, json!(40.0)),
            ],
        );
        s.insert(super::super::hfdl::VFO_HZ_KEY.into(), json!(14_085_000.0));
        s.insert(super::super::hfdl::CENTER_HZ_KEY.into(), json!(center));
        let mut p = t.build_processor(&s, fs, 0.0);
        // band sample 0 is 13 s into a slot; the message is in the next
        let n = 33 * 12_000;
        let a = audio(Sub::Ft8, n, &[("CQ LY2BOS KO24", 1500.0, 2.5)], 0.003);
        let iq = band(fs, center, &[(14_074_000.0, &a)], 0.01, 5);
        let utc0 = 1_800_000_013.0;
        let mut items = Vec::new();
        for (i, b) in iq.chunks(4800).enumerate() {
            p.mark(utc0 + (i * 4800) as f64 / fs, false);
            p.process(b);
            items.extend(p.take_data());
        }
        p.finish();
        items.extend(p.take_data());
        let done: Vec<&Done> = items
            .iter()
            .filter_map(|i| match i {
                DataItem::WsjtDone(d) => Some(&**d),
                _ => None,
            })
            .collect();
        let heard: Vec<(Option<i64>, &str)> = done
            .iter()
            .flat_map(|d| d.decodes.iter().map(move |x| (d.utc, x.text.as_str())))
            .collect();
        assert_eq!(heard, [(Some(1_800_000_015), "CQ LY2BOS KO24")]);
        let st = items.iter().rev().find_map(|i| match i {
            DataItem::WsjtStatus(s) => Some(s),
            _ => None,
        });
        let st = st.expect("a status");
        assert_eq!(
            st.channels.iter().map(|c| c.0.name()).collect::<Vec<_>>(),
            ["FT8 14074"]
        );
        assert_eq!(st.depth, [(Sub::Ft8, "Normal".to_string())]);
    }

    #[test]
    fn a_dial_on_the_center_is_reported_not_decoded() {
        let t = WsjtType;
        let mut s = settings(
            &t,
            &[
                (CHANNELS, json!(AT_VFO)),
                ("ft4", json!(false)),
                ("wspr", json!(false)),
            ],
        );
        s.insert(super::super::hfdl::VFO_HZ_KEY.into(), json!(14_074_000.0));
        s.insert(
            super::super::hfdl::CENTER_HZ_KEY.into(),
            json!(14_075_000.0),
        );
        let mut p = t.build_processor(&s, 48_000.0, -1000.0);
        p.process(&vec![Complex32::new(0.0, 0.0); 4800]);
        let d = p.take_data();
        let Some(DataItem::WsjtStatus(st)) = d.last() else {
            panic!("{d:?}");
        };
        assert!(st.channels.is_empty());
        assert_eq!(
            st.on_center.iter().map(Dial::name).collect::<Vec<_>>(),
            ["FT8 14074"]
        );
    }
}
